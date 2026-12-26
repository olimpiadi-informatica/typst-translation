use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_channel::{Receiver, Sender, bounded};
use futures::StreamExt;
use gloo_timers::future::sleep;
use gloo_worker::Spawnable;
use gloo_worker::reactor::ReactorBridge;
use leptos::prelude::*;
use leptos::task::spawn_local_scoped;
use tracing::info;
use web_time::Instant;

use crate::typst::{
    SyncRect, TypstCompilationMessage, TypstCompilationResult, TypstWorkerRequest,
    TypstWorkerResponse,
};
use crate::{TypstWorker, show_error};

fn spawn_typst_worker() -> ReactorBridge<TypstWorker> {
    TypstWorker::spawner()
        .with_loader(true)
        .as_module(false)
        .spawn("/typst_translation_worker_loader.js")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompilationStatus {
    Ready,
    OutOfDate,
    CompilationFailure,
}

const COMPILE_MIN_INTERVAL: Duration = Duration::from_millis(50);

type RpcQueue = Mutex<
    VecDeque<(
        TypstWorkerRequest,
        Sender<Result<TypstWorkerResponse, String>>,
    )>,
>;

pub struct CompilationManagerInner {
    result: RwSignal<TypstCompilationResult>,
    result_doc_id: RwSignal<Option<u64>>,
    got_manual_request: RwSignal<bool>,
    sender: Sender<()>,
    status: RwSignal<CompilationStatus>,
    epoch: RwSignal<usize>,
    reset_gen: AtomicUsize,
    wait_until: RwSignal<Instant>,
    inputs: Mutex<HashMap<PathBuf, Signal<Vec<u8>>>>,
    load_cjk_fonts: AtomicBool,
    rpc_queue: RpcQueue,
}

#[derive(Clone)]
pub struct CompilationManager(Arc<CompilationManagerInner>);

impl CompilationManager {
    pub fn new() -> CompilationManager {
        let (sender, recv) = bounded(1);
        let ret = CompilationManager(Arc::new(CompilationManagerInner {
            result: RwSignal::new(TypstCompilationResult::default()),
            result_doc_id: RwSignal::new(None),
            got_manual_request: RwSignal::new(false),
            sender,
            status: RwSignal::new(CompilationStatus::OutOfDate),
            epoch: RwSignal::new(0),
            reset_gen: AtomicUsize::new(0),
            wait_until: RwSignal::new(Instant::now()),
            inputs: Mutex::new(HashMap::new()),
            load_cjk_fonts: AtomicBool::new(false),
            rpc_queue: Mutex::new(VecDeque::new()),
        }));
        spawn_local_scoped(ret.clone().compile_loop(recv));
        ret
    }

    fn snapshot_files(&self) -> (HashMap<PathBuf, Vec<u8>>, bool) {
        let files = self
            .0
            .inputs
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(path, signal)| {
                signal.try_with_untracked(|bytes| (path.clone(), bytes.clone()))
            })
            .collect();
        let load_cjk_fonts = self.0.load_cjk_fonts.load(Ordering::Relaxed);
        (files, load_cjk_fonts)
    }

    fn fail_pending_rpcs(&self, msg: &str) {
        for (_, pending) in self.0.rpc_queue.lock().unwrap().drain(..) {
            let _ = pending.try_send(Err(msg.to_string()));
        }
    }

    async fn send_rpc(&self, req: TypstWorkerRequest) -> Result<TypstWorkerResponse, String> {
        let (tx, rx) = bounded(1);
        {
            let mut queue = self.0.rpc_queue.lock().unwrap();
            if self.0.sender.is_closed() {
                return Err("Typst worker exited unexpectedly".to_string());
            }
            queue.push_back((req, tx));
        }
        if let Err(async_channel::TrySendError::Closed(_)) = self.0.sender.try_send(()) {
            self.fail_pending_rpcs("Typst worker exited unexpectedly");
        }
        rx.recv()
            .await
            .map_err(|_| "Typst worker channel closed".to_string())?
    }

    pub async fn compile_pdf(&self) -> Result<Vec<u8>, String> {
        let (files, load_cjk_fonts) = self.snapshot_files();
        let response = self
            .send_rpc(TypstWorkerRequest::Compile {
                files,
                load_cjk_fonts,
                generate_svg: false,
                generate_pdf: true,
            })
            .await?;
        match response {
            TypstWorkerResponse::Compiled(result) => {
                if let Some(pdf) = result.document.and_then(|d| d.pdf) {
                    Ok(pdf)
                } else {
                    let reason = result
                        .messages
                        .iter()
                        .find(|m| m.is_fatal)
                        .map(|m| m.message.to_string())
                        .unwrap_or_else(|| "no PDF output".to_string());
                    Err(reason)
                }
            }
            _ => Err("Unexpected worker response".to_string()),
        }
    }

    pub async fn jump_from_click(
        &self,
        file: String,
        page: u16,
        x: f32,
        y: f32,
    ) -> Option<(usize, SyncRect)> {
        let doc_id = self.0.result_doc_id.try_get_untracked().flatten()?;
        match self
            .send_rpc(TypstWorkerRequest::JumpFromClick {
                doc_id,
                file,
                page,
                x,
                y,
            })
            .await
        {
            Ok(TypstWorkerResponse::JumpToSource(res))
                if self.0.result_doc_id.try_get_untracked().flatten() == Some(doc_id) =>
            {
                res
            }
            _ => None,
        }
    }

    pub async fn jump_from_cursor(&self, file: String, byte_offset: usize) -> Option<SyncRect> {
        self.0.result_doc_id.try_get_untracked().flatten()?;
        let reset_gen = self.0.reset_gen.load(Ordering::Relaxed);
        match self
            .send_rpc(TypstWorkerRequest::JumpFromCursor { file, byte_offset })
            .await
        {
            Ok(TypstWorkerResponse::JumpToPreview(res))
                if self.0.reset_gen.load(Ordering::Relaxed) == reset_gen =>
            {
                res
            }
            _ => None,
        }
    }

    pub fn set_inputs(&self, inputs: HashMap<PathBuf, Signal<Vec<u8>>>) {
        *self.0.inputs.lock().unwrap() = inputs;
    }

    pub fn reset(&self) {
        self.0.inputs.lock().unwrap().clear();
        self.0.reset_gen.fetch_add(1, Ordering::Relaxed);
        self.fail_pending_rpcs("Compilation reset");
        self.0.epoch.update(|x| *x += 1);
        self.0.result_doc_id.set(None);
        self.0.status.set(CompilationStatus::OutOfDate);
        self.0.result.set(TypstCompilationResult::default());
    }

    pub fn set_load_cjk_fonts(&self, load_cjk_fonts: bool) {
        self.0
            .load_cjk_fonts
            .store(load_cjk_fonts, Ordering::Relaxed);
    }

    pub fn get_result(&self) -> Signal<TypstCompilationResult> {
        self.0.result.read_only().into()
    }

    pub fn get_status(&self) -> Signal<CompilationStatus> {
        self.0.status.read_only().into()
    }

    pub fn do_compile(&self, manual_request: bool) {
        if self.0.sender.is_closed() {
            let _ = self.0.status.try_set(CompilationStatus::CompilationFailure);
            return;
        }
        if manual_request {
            self.0.got_manual_request.set(true);
        }
        self.0.status.set(CompilationStatus::OutOfDate);
        self.0.epoch.update(|x| *x += 1);
        let _ = self.0.sender.try_send(());
    }

    async fn compile_loop(self, compilation_requested: Receiver<()>) {
        let mut typst_worker = spawn_typst_worker();
        let mut last_compiled_epoch = 0usize;
        let restart_worker = |typst_worker: &mut ReactorBridge<TypstWorker>| {
            show_error!("Typst compiler worker crashed; restarting...");
            self.0.result_doc_id.set(None);
            self.fail_pending_rpcs("Typst worker exited unexpectedly");
            *typst_worker = spawn_typst_worker();
        };
        'outer: loop {
            let has_pending_rpc = !self.0.rpc_queue.lock().unwrap().is_empty();
            if !has_pending_rpc && self.0.epoch.get_untracked() == last_compiled_epoch {
                if compilation_requested.recv().await.is_err() {
                    break;
                }
            } else {
                let _ = compilation_requested.try_recv();
            }
            let mut flush_for_cursor_jump = false;
            while let Some((req, tx)) = {
                let mut queue = self.0.rpc_queue.lock().unwrap();
                if matches!(
                    queue.front(),
                    Some((TypstWorkerRequest::JumpFromCursor { .. }, _))
                ) && self.0.epoch.get_untracked() != last_compiled_epoch
                {
                    flush_for_cursor_jump = true;
                    None
                } else {
                    queue.pop_front()
                }
            } {
                typst_worker.send_input(req);
                let Some(response) = typst_worker.next().await else {
                    let _ = tx.try_send(Err("Typst worker exited unexpectedly".to_string()));
                    restart_worker(&mut typst_worker);
                    if !self.0.inputs.lock().unwrap().is_empty() {
                        self.do_compile(false);
                    }
                    continue 'outer;
                };
                let _ = tx.try_send(Ok(response));
            }
            if self.0.epoch.get_untracked() == last_compiled_epoch {
                continue;
            }
            let mut got_manual_request =
                flush_for_cursor_jump || *self.0.got_manual_request.read_untracked();
            if !got_manual_request {
                if let Some(delay) = self
                    .0
                    .wait_until
                    .get_untracked()
                    .checked_duration_since(Instant::now())
                {
                    sleep(delay).await;
                }
                let _ = compilation_requested.try_recv();
                got_manual_request = *self.0.got_manual_request.read_untracked();
            }
            if got_manual_request {
                self.0.got_manual_request.set(false);
            }
            self.0.wait_until.set(Instant::now() + COMPILE_MIN_INTERVAL);
            let epoch = self.0.epoch.get_untracked();
            let (files, load_cjk_fonts) = self.snapshot_files();
            if files.is_empty() {
                last_compiled_epoch = epoch;
                continue;
            }
            typst_worker.send_input(TypstWorkerRequest::Compile {
                files,
                load_cjk_fonts,
                generate_svg: true,
                generate_pdf: false,
            });
            let Some(TypstWorkerResponse::Compiled(response)) = typst_worker.next().await else {
                last_compiled_epoch = epoch;
                self.set_result(
                    TypstCompilationResult {
                        document: None,
                        messages: typst::ecow::eco_vec![TypstCompilationMessage {
                            is_fatal: true,
                            message: "Typst compiler worker exited unexpectedly".into(),
                            ..Default::default()
                        }],
                    },
                    epoch,
                );
                restart_worker(&mut typst_worker);
                continue 'outer;
            };
            last_compiled_epoch = epoch;
            self.set_result(response, epoch);
        }
        compilation_requested.close();
        let _ = self.0.status.try_set(CompilationStatus::CompilationFailure);
        self.fail_pending_rpcs("Typst worker exited unexpectedly");
    }

    fn set_result(&self, result: TypstCompilationResult, epoch: usize) {
        info!(epoch, cur_epoch = self.0.epoch.get_untracked());
        if self.0.epoch.get_untracked() != epoch {
            return;
        }
        if let Some(doc) = &result.document {
            self.0.result_doc_id.set(Some(doc.doc_id));
            self.0.status.set(CompilationStatus::Ready);
        } else {
            self.0.result_doc_id.set(None);
            self.0.status.set(CompilationStatus::CompilationFailure);
        }
        self.0.result.set(result);
    }
}

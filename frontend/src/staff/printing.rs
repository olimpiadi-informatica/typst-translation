use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use common::admin::UpdateContestantPrintStatusRequest;
use common::contest::All;
use common::contestant::Contestant;
use common::language::Language;
use common::statement_version::StatementVersion;
use common::task::Task;
use common::translation::Translation;
use futures::StreamExt;
use futures::future::{AbortHandle, Abortable};
use gloo_worker::Spawnable;
use gloo_worker::reactor::ReactorBridge;
use leptos::either::{Either, EitherOf3};
use leptos::prelude::*;
use leptos::reactive::owner::WeakOwner;
use leptos::task::spawn_local_scoped;
use wasm_bindgen::JsCast;

use crate::api_wrapper::{api_get, api_post, file_get};
use crate::util::{EmptyRow, Icon, LoadError, LoadingState};
use crate::{TypstWorker, TypstWorkerRequest, TypstWorkerResponse, show_error};

#[derive(Clone, Copy)]
struct PrintContext {
    all: LocalResource<Option<(u64, All)>>,
    latest_all: RwSignal<Option<All>>,
    mutation_epoch: StoredValue<u64>,
    worker: StoredValue<Option<ReactorBridge<TypstWorker>>, LocalStorage>,
    active_print: StoredValue<Option<AbortHandle>, LocalStorage>,
    is_printing: RwSignal<bool>,
    updating_printed: RwSignal<HashMap<(i64, i64), bool>>,
    pending_printed: StoredValue<HashMap<(i64, i64), bool>>,
    scope_owner: StoredValue<WeakOwner, LocalStorage>,
}

impl PrintContext {
    fn is_alive(&self) -> bool {
        self.is_printing.try_get_untracked().is_some()
    }

    fn spawn(&self, fut: impl std::future::Future<Output = ()> + 'static) -> bool {
        self.scope_owner
            .try_with_value(|weak| {
                let Some(owner) = weak.upgrade() else {
                    return false;
                };
                owner.with(move || {
                    spawn_local_scoped(fut);
                });
                true
            })
            .unwrap_or(false)
    }

    fn toggle_printed(&self, contest_id: i64, contestant_id: i64, printed: bool) {
        let key = (contest_id, contestant_id);
        let started = self
            .updating_printed
            .try_update(|map| match map.entry(key) {
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(printed);
                    true
                }
                std::collections::hash_map::Entry::Occupied(mut e) => {
                    e.insert(printed);
                    let _ = self.pending_printed.try_update_value(|p| {
                        p.insert(key, printed);
                    });
                    false
                }
            })
            .unwrap_or(false);
        if !started {
            return;
        }

        let this = *self;
        let spawned = this.spawn(async move {
            let mut desired = printed;
            let mut any_succeeded = false;
            loop {
                let payload = UpdateContestantPrintStatusRequest {
                    contest_id,
                    contestant_id,
                    printed: desired,
                };
                let result = api_post("/api/admin/contest/contestant/print_status", &payload).await;
                if !this.is_alive() {
                    return;
                }
                match result {
                    Ok(()) => {
                        any_succeeded = true;
                        let _ = this.mutation_epoch.try_update_value(|e| *e += 1);
                        let _ = this.latest_all.try_update(|all| {
                            if let Some(contest) = all.as_mut().and_then(|a| {
                                a.contests.iter_mut().find(|c| c.contest.id == contest_id)
                            }) {
                                if desired {
                                    if !contest.printed_contestants.contains(&contestant_id) {
                                        contest.printed_contestants.push(contestant_id);
                                    }
                                } else {
                                    contest
                                        .printed_contestants
                                        .retain(|&id| id != contestant_id);
                                }
                            }
                        });
                        let next = this
                            .pending_printed
                            .try_update_value(|p| p.remove(&key))
                            .flatten();
                        match next {
                            Some(next_val) if next_val != desired => {
                                desired = next_val;
                                continue;
                            }
                            _ => break,
                        }
                    }
                    Err(e) => {
                        show_error!("Failed to update print status: {}", e);
                        let next = this
                            .pending_printed
                            .try_update_value(|p| p.remove(&key))
                            .flatten();
                        if let Some(next_val) = next {
                            desired = next_val;
                            continue;
                        }
                        break;
                    }
                }
            }
            let _ = this.updating_printed.try_update(|map| {
                map.remove(&key);
            });
            if any_succeeded {
                this.all.refetch();
            }
        });
        if !spawned {
            let _ = self.pending_printed.try_update_value(|p| {
                p.remove(&key);
            });
            let _ = self.updating_printed.try_update(|map| {
                map.remove(&key);
            });
        }
    }

    fn print_tasks(
        &self,
        contest_id: i64,
        tasks_to_print: Vec<Task>,
        lang_id: Option<i64>,
        contestant_id_to_mark: Option<i64>,
    ) {
        if tasks_to_print.is_empty() || self.is_printing.try_get_untracked() != Some(false) {
            return;
        }
        self.is_printing.set(true);

        let (abort_handle, abort_reg) = AbortHandle::new_pair();
        let _ = self.active_print.try_update_value(|h| {
            if let Some(prev) = h.replace(abort_handle) {
                prev.abort();
            }
        });

        let this = *self;
        let spawned = this.spawn(async move {
            let _ = Abortable::new(
                async move {
                    let mut typst_worker = this
                        .worker
                        .try_update_value(|w| w.take())
                        .flatten()
                        .unwrap_or_else(|| {
                            TypstWorker::spawner()
                                .with_loader(true)
                                .as_module(false)
                                .spawn("/typst_translation_worker_loader.js")
                        });
                    let mut worker_alive = true;

                    let pdf_result = compile_tasks_pdf(
                        &mut typst_worker,
                        &mut worker_alive,
                        tasks_to_print,
                        lang_id,
                    )
                    .await;

                    if !this.is_alive() {
                        return;
                    }

                    let _ = this.active_print.try_update_value(|h| {
                        h.take();
                    });

                    if worker_alive {
                        let _ = this.worker.try_update_value(|w| *w = Some(typst_worker));
                    }

                    match pdf_result.and_then(|pdf| open_or_download_pdf(&pdf)) {
                        Ok(()) => {
                            if let Some(contestant_id) = contestant_id_to_mark {
                                this.toggle_printed(contest_id, contestant_id, true);
                            }
                        }
                        Err(msg) => {
                            show_error!("{msg}");
                        }
                    }

                    let _ = this.is_printing.try_set(false);
                },
                abort_reg,
            )
            .await;
        });

        if !spawned {
            let _ = self.active_print.try_update_value(|h| {
                h.take();
            });
            let _ = self.is_printing.try_set(false);
        }
    }
}

async fn compile_tasks_pdf(
    typst_worker: &mut ReactorBridge<TypstWorker>,
    worker_alive: &mut bool,
    tasks_to_print: Vec<Task>,
    lang_id: Option<i64>,
) -> Result<Vec<u8>, String> {
    let mut task_pdfs: Vec<Vec<u8>> = Vec::with_capacity(tasks_to_print.len());

    for task in tasks_to_print {
        let task: Task = if lang_id.is_some() {
            api_get(&format!("/api/tasks/{}", task.id))
                .await
                .map_err(|e| format!("Failed to fetch task {}: {e}", task.name))?
        } else {
            task
        };
        let url = format!("/api/tasks/{}/statement_versions/latest", task.id);
        let statement: StatementVersion = api_get(&url)
            .await
            .map_err(|e| format!("Failed to fetch statement version: {e}"))?;

        let mut futures = futures::stream::FuturesUnordered::new();
        for (key, value) in &statement.content_manifest {
            let key = key.clone();
            let value = value.clone();
            futures.push(async move {
                let name = key.rsplit('/').next().unwrap_or(&key);
                let mut content = file_get(&value, name).await?;
                if key.to_ascii_lowercase().ends_with(".typ") {
                    content = common::normalize_utf8_newlines(content);
                }
                Ok::<_, common::error::Error>((PathBuf::from(key), content))
            });
        }

        let mut files = HashMap::new();
        while let Some(res) = futures.next().await {
            let (path, content) =
                res.map_err(|e| format!("Failed to fetch statement files: {e}"))?;
            files.insert(path, content);
        }

        if let Some(lang_id) = lang_id {
            let translation = task
                .translations
                .into_iter()
                .find(|t| t.language_id == lang_id);
            let Some(Translation {
                content_hash: Some(hash),
                ..
            }) = translation
            else {
                return Err("Untranslated statement!".to_string());
            };

            let statement = file_get(&hash, "statement.typ")
                .await
                .map_err(|e| format!("Failed to fetch statement translation: {e}"))?;

            files.insert(
                PathBuf::from(format!("{}/statement/statement.typ", task.name)),
                common::normalize_utf8_newlines(statement),
            );
        }

        typst_worker.send_input(TypstWorkerRequest::Compile {
            files,
            load_cjk_fonts: true,
            generate_svg: false,
            generate_pdf: true,
        });
        let Some(TypstWorkerResponse::Compiled(response)) = typst_worker.next().await else {
            *worker_alive = false;
            return Err("Typst worker exited unexpectedly".to_string());
        };

        let Some(document) = response.document else {
            let msg = response
                .messages
                .iter()
                .find(|m| m.is_fatal)
                .map(|m| m.message.as_str())
                .unwrap_or("no output");
            return Err(format!("Failed to compile {}: {msg}", task.name));
        };
        let pdf = document
            .pdf
            .ok_or_else(|| format!("Failed to compile {}: no PDF output", task.name))?;
        task_pdfs.push(pdf);
    }

    merge_pdfs(task_pdfs).map_err(|e| format!("Failed to generate PDF: {e}"))
}

fn merge_pdfs(task_pdfs: Vec<Vec<u8>>) -> Result<Vec<u8>, String> {
    use lopdf::{Dictionary, Document, Object};

    let mut merged_doc = Document::with_version("1.7");
    let mut pages_kids = Vec::new();
    let mut total_pages = 0;

    let mut pages_dict = Dictionary::new();
    pages_dict.set("Type", Object::Name(b"Pages".to_vec()));
    pages_dict.set("Kids", Object::Array(vec![]));
    pages_dict.set("Count", Object::Integer(0));
    let pages_id = merged_doc.add_object(pages_dict);

    for (i, pdf_bytes) in task_pdfs.into_iter().enumerate() {
        let mut doc =
            Document::load_mem(&pdf_bytes).map_err(|e| format!("Failed to load PDF: {e}"))?;

        if i > 0 && total_pages % 2 != 0 {
            let last_page_ref = match pages_kids.last().ok_or("Missing previous PDF page")? {
                Object::Reference(r) => *r,
                _ => return Err("Invalid PDF page reference".to_string()),
            };
            let last_page = merged_doc
                .get_object(last_page_ref)
                .and_then(|o| o.as_dict())
                .map_err(|e| format!("Failed to read PDF page: {e}"))?;
            let media_box = last_page
                .get(b"MediaBox")
                .map_err(|e| format!("Missing MediaBox: {e}"))?
                .clone();

            let mut blank_page = Dictionary::new();
            blank_page.set("Type", Object::Name(b"Page".to_vec()));
            blank_page.set("Parent", Object::Reference(pages_id));
            blank_page.set("MediaBox", media_box);
            blank_page.set("Contents", Object::Array(vec![]));
            blank_page.set("Resources", Dictionary::new());

            let blank_page_id = merged_doc.add_object(blank_page);
            pages_kids.push(Object::Reference(blank_page_id));
            total_pages += 1;
        }

        doc.renumber_objects_with(merged_doc.max_id + 1);
        let pages = doc.get_pages();

        for (_, page_id) in pages {
            let page = doc
                .get_object_mut(page_id)
                .and_then(|o| o.as_dict_mut())
                .map_err(|e| format!("Failed to update PDF page: {e}"))?;
            page.set("Parent", Object::Reference(pages_id));
            pages_kids.push(Object::Reference(page_id));
            total_pages += 1;
        }

        for (id, object) in doc.objects {
            merged_doc.objects.insert(id, object);
        }
        merged_doc.max_id = doc.max_id;
    }

    if let Some(Object::Dictionary(dict)) = merged_doc.objects.get_mut(&pages_id) {
        dict.set("Kids", Object::Array(pages_kids));
        dict.set("Count", Object::Integer(total_pages));
    }

    let mut catalog_dict = Dictionary::new();
    catalog_dict.set("Type", Object::Name(b"Catalog".to_vec()));
    catalog_dict.set("Pages", Object::Reference(pages_id));
    let catalog_id = merged_doc.add_object(catalog_dict);
    merged_doc
        .trailer
        .set("Root", Object::Reference(catalog_id));

    let mut merged_pdf = Vec::new();
    merged_doc
        .save_to(&mut merged_pdf)
        .map_err(|e| format!("Failed to save merged PDF: {e}"))?;
    Ok(merged_pdf)
}

fn open_or_download_pdf(merged_pdf: &[u8]) -> Result<(), String> {
    let array8 = js_sys::Uint8Array::from(merged_pdf);
    let array = js_sys::Array::of1(&array8);
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type("application/pdf");
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&array, &opts)
        .map_err(|e| format!("Failed to generate PDF: {e:?}"))?;
    let url = web_sys::Url::create_object_url_with_blob(&blob)
        .map_err(|e| format!("Failed to generate PDF: {e:?}"))?;
    let revoke_url = url.clone();
    set_timeout(
        move || {
            let _ = web_sys::Url::revoke_object_url(&revoke_url);
        },
        std::time::Duration::from_secs(60),
    );
    let w = window();
    if matches!(w.open_with_url(&url), Ok(Some(_))) {
        return Ok(());
    }
    let d = w.document().ok_or("Failed to generate PDF: no document")?;
    let a = d
        .create_element("a")
        .map_err(|e| format!("Failed to generate PDF: {e:?}"))?
        .dyn_into::<web_sys::HtmlAnchorElement>()
        .map_err(|e| format!("Failed to generate PDF: {e:?}"))?;
    a.set_download("statement.pdf");
    a.set_href(&url);
    d.body()
        .ok_or("Failed to generate PDF: no body")?
        .append_child(&a)
        .map_err(|e| format!("Failed to generate PDF: {e:?}"))?;
    a.click();
    a.remove();
    Ok(())
}

#[derive(Clone, PartialEq, Eq)]
struct ContestView {
    name: String,
    tasks: Vec<Task>,
    printed_contestants: HashSet<i64>,
    queue_items: Vec<(Contestant, Language)>,
    user_statuses: Vec<(i64, String, bool)>,
    finalized_languages: Vec<(Language, Vec<Contestant>)>,
}

impl ContestView {
    fn from_all(all: &All, contest_id: i64) -> Option<Self> {
        let cwa = all.contests.iter().find(|c| c.contest.id == contest_id)?;
        let printed_contestants: HashSet<i64> = cwa.printed_contestants.iter().copied().collect();
        let status_by_user: HashMap<i64, _> = cwa
            .user_contest_status
            .iter()
            .map(|ucs| (ucs.user_id, ucs))
            .collect();
        let finalized_users: HashSet<i64> = cwa
            .user_contest_status
            .iter()
            .filter(|ucs| ucs.finalized_translations)
            .map(|ucs| ucs.user_id)
            .collect();
        let users_by_id: HashMap<i64, &str> = all
            .users
            .iter()
            .map(|u| (u.id, u.username.as_str()))
            .collect();
        let langs_by_id: HashMap<i64, &Language> =
            all.languages.iter().map(|l| (l.id, l)).collect();

        let finalized_contestants: Vec<&Contestant> = all
            .contestants
            .iter()
            .filter(|c| {
                if !c.language_decided {
                    return false;
                }
                let Some(lang_id) = c.language_id else {
                    return false;
                };
                let Some(lang) = langs_by_id.get(&lang_id) else {
                    return false;
                };
                finalized_users.contains(&c.user_id) && finalized_users.contains(&lang.user_id)
            })
            .collect();

        let mut queue_items: Vec<(Contestant, Language)> = finalized_contestants
            .iter()
            .filter(|c| !printed_contestants.contains(&c.id) && !c.online_bit)
            .filter_map(|c| {
                let lang = c.language_id.and_then(|id| langs_by_id.get(&id).copied())?;
                Some(((*c).clone(), lang.clone()))
            })
            .collect();
        queue_items.sort_by_key(|(c, lang)| {
            let contestant_finalized_at =
                status_by_user.get(&c.user_id).and_then(|s| s.finalized_at);
            let language_finalized_at = status_by_user
                .get(&lang.user_id)
                .and_then(|s| s.finalized_at);
            contestant_finalized_at.max(language_finalized_at)
        });

        let user_statuses = cwa
            .user_contest_status
            .iter()
            .map(|ucs| {
                let username = users_by_id
                    .get(&ucs.user_id)
                    .copied()
                    .unwrap_or_default()
                    .to_string();
                (ucs.id, username, ucs.finalized_translations)
            })
            .collect();

        let finalized_languages = all
            .languages
            .iter()
            .filter(|lang| finalized_users.contains(&lang.user_id))
            .filter_map(|lang| {
                let contestants: Vec<Contestant> = finalized_contestants
                    .iter()
                    .filter(|c| c.language_id == Some(lang.id))
                    .map(|c| (*c).clone())
                    .collect();
                (!contestants.is_empty()).then(|| (lang.clone(), contestants))
            })
            .collect();

        Some(Self {
            name: cwa.contest.name.clone(),
            tasks: cwa.tasks.clone(),
            printed_contestants,
            queue_items,
            user_statuses,
            finalized_languages,
        })
    }
}

#[component]
pub fn PrintingPage() -> impl IntoView {
    let latest_all = RwSignal::new(None::<All>);
    let mutation_epoch = StoredValue::new(0u64);
    let all = LocalResource::<Option<(u64, All)>>::new(move || async move {
        let start_epoch = mutation_epoch.try_get_value().unwrap_or(0);
        match api_get("/api/all").await {
            Ok(data) => Some((start_epoch, data)),
            Err(e) => {
                if !latest_all.is_disposed() {
                    show_error!("Failed to fetch translation status: {}", e);
                }
                None
            }
        }
    });
    Effect::new(move |_| {
        if let Some(Some((fetched_epoch, data))) = all.get()
            && mutation_epoch.try_get_value() == Some(fetched_epoch)
        {
            latest_all.set(Some(data));
        }
    });

    let scope_owner = Owner::current()
        .expect("PrintingPage should have an owner")
        .downgrade();
    let print_ctx = PrintContext {
        all,
        latest_all,
        mutation_epoch,
        worker: StoredValue::new_local(None),
        active_print: StoredValue::new_local(None),
        is_printing: RwSignal::new(false),
        updating_printed: RwSignal::new(HashMap::new()),
        pending_printed: StoredValue::new(HashMap::new()),
        scope_owner: StoredValue::new_local(scope_owner),
    };
    on_cleanup(move || {
        let _ = print_ctx.active_print.try_update_value(|h| {
            if let Some(handle) = h.take() {
                handle.abort();
            }
        });
    });
    provide_context(print_ctx);

    let has_data = Memo::new(move |_| latest_all.with(Option::is_some));
    let contest_ids = Memo::new(move |_| {
        latest_all.with(|all| {
            all.as_ref()
                .map(|a| a.contests.iter().map(|c| c.contest.id).collect::<Vec<_>>())
                .unwrap_or_default()
        })
    });

    view! {
        <div class="container mx-auto max-w-6xl p-2 sm:p-4">
            <Show when=move || print_ctx.is_printing.get()>
                <div class="alert alert-info mb-4 py-2 text-sm">
                    <span class="loading loading-spinner loading-sm"></span>
                    <span>"Compiling PDF..."</span>
                </div>
            </Show>
            {move || {
                if has_data.get() {
                    EitherOf3::A(
                        view! {
                            <Show when=move || contest_ids.with(Vec::is_empty)>
                                <div class="card bg-base-100 border border-base-300">
                                    <div class="card-body text-center opacity-60 italic">
                                        "No contests available."
                                    </div>
                                </div>
                            </Show>
                            <div class="flex flex-col gap-12">
                                <For each=move || contest_ids.get() key=|id| *id let:contest_id>
                                    <Contest contest_id />
                                </For>
                            </div>
                        },
                    )
                } else if matches!(all.get(), Some(None)) {
                    EitherOf3::B(
                        view! {
                            <LoadError
                                message="Failed to load printing data."
                                class="py-12"
                                on_retry=Callback::new(move |_| {
                                    all.set(None);
                                    all.refetch();
                                })
                            />
                        },
                    )
                } else {
                    EitherOf3::C(view! { <LoadingState class="py-12" /> })
                }
            }}
        </div>
    }
}

#[component]
pub fn Contest(contest_id: i64) -> impl IntoView {
    let print_ctx = expect_context::<PrintContext>();
    let contest_view = Memo::new(move |_| {
        print_ctx.latest_all.with(|all| {
            all.as_ref()
                .and_then(|a| ContestView::from_all(a, contest_id))
        })
    });

    let has_tasks =
        Memo::new(move |_| contest_view.with(|v| v.as_ref().is_some_and(|c| !c.tasks.is_empty())));
    let queue_len = Signal::derive(move || {
        contest_view.with(|v| v.as_ref().map_or(0, |c| c.queue_items.len()))
    });

    let print_all_tasks = move |lang_id: Option<i64>, contestant_id_to_mark: Option<i64>| {
        let tasks = contest_view
            .with_untracked(|v| v.as_ref().map(|c| c.tasks.clone()).unwrap_or_default());
        print_ctx.print_tasks(contest_id, tasks, lang_id, contestant_id_to_mark);
    };

    let print_single_isc = move |task_id: i64| {
        let task = contest_view.with_untracked(|v| {
            v.as_ref()
                .and_then(|c| c.tasks.iter().find(|t| t.id == task_id).cloned())
        });
        if let Some(task) = task {
            print_ctx.print_tasks(contest_id, vec![task], None, None);
        }
    };

    view! {
        <div class="flex flex-col gap-6">
            <h2 class="text-3xl font-bold border-b-2 border-primary pb-2">
                {move || {
                    contest_view.with(|v| v.as_ref().map(|c| c.name.clone()).unwrap_or_default())
                }}
            </h2>

            <div class="card bg-base-100 border border-base-300">
                <div class="card-body">
                    <div class="flex justify-between items-center gap-4">
                        <h3 class="card-title text-xl">"Task en_ISC"</h3>
                        <button
                            class="btn btn-outline btn-sm"
                            disabled=move || !has_tasks.get() || print_ctx.is_printing.get()
                            on:click=move |_| print_all_tasks(None, None)
                        >
                            "Print all en_ISC"
                        </button>
                    </div>
                    <div class="overflow-x-auto">
                        <table class="table table-sm w-full">
                            <thead>
                                <tr>
                                    <th>"Task"</th>
                                    <th>"Action"</th>
                                </tr>
                            </thead>
                            <tbody>
                                <For
                                    each=move || {
                                        contest_view
                                            .with(|v| {
                                                v.as_ref()
                                                    .map(|c| c.tasks.iter().map(|t| t.id).collect::<Vec<_>>())
                                                    .unwrap_or_default()
                                            })
                                    }
                                    key=|id| *id
                                    let:task_id
                                >
                                    <tr>
                                        <td>
                                            {move || {
                                                contest_view
                                                    .with(|v| {
                                                        v.as_ref()
                                                            .and_then(|c| {
                                                                c.tasks
                                                                    .iter()
                                                                    .find(|t| t.id == task_id)
                                                                    .map(|t| t.name.clone())
                                                            })
                                                            .unwrap_or_default()
                                                    })
                                            }}
                                        </td>
                                        <td>
                                            <button
                                                class="btn btn-outline btn-xs"
                                                disabled=move || print_ctx.is_printing.get()
                                                on:click=move |_| print_single_isc(task_id)
                                            >
                                                "Print en_ISC"
                                            </button>
                                        </td>
                                    </tr>
                                </For>
                                <EmptyRow
                                    when=move || !has_tasks.get()
                                    message="No tasks in this contest yet."
                                    colspan="2"
                                />
                            </tbody>
                        </table>
                    </div>
                </div>
            </div>

            <div class="card bg-base-200 border border-base-300 border-l-4 border-l-accent">
                <div class="card-body">
                    <h3 class="card-title text-2xl flex items-center gap-2">
                        <Icon icon=icondata::BsPrinterFill />
                        "Print Queue"
                        <span class="badge badge-accent">{queue_len}</span>
                    </h3>
                    <div class="overflow-x-auto">
                        <table class="table w-full">
                            <thead>
                                <tr>
                                    <th>"Contestant"</th>
                                    <th>"Language"</th>
                                    <th>"Action"</th>
                                </tr>
                            </thead>
                            <tbody>
                                <For
                                    each=move || {
                                        contest_view
                                            .with(|v| {
                                                v.as_ref()
                                                    .map(|c| {
                                                        c.queue_items
                                                            .iter()
                                                            .map(|(c, lang)| (c.id, lang.id))
                                                            .collect::<Vec<_>>()
                                                    })
                                                    .unwrap_or_default()
                                            })
                                    }
                                    key=|key| *key
                                    let((contestant_id, lang_id))
                                >
                                    <tr>
                                        <td>
                                            <div class="font-bold">
                                                {move || {
                                                    contest_view
                                                        .with(|v| {
                                                            v.as_ref()
                                                                .and_then(|cv| {
                                                                    cv.queue_items
                                                                        .iter()
                                                                        .find(|(c, l)| { c.id == contestant_id && l.id == lang_id })
                                                                        .map(|(c, _)| c.code.clone())
                                                                })
                                                                .unwrap_or_default()
                                                        })
                                                }}
                                            </div>
                                            <div class="text-sm opacity-50">
                                                {move || {
                                                    contest_view
                                                        .with(|v| {
                                                            v.as_ref()
                                                                .and_then(|cv| {
                                                                    cv.queue_items
                                                                        .iter()
                                                                        .find(|(c, l)| { c.id == contestant_id && l.id == lang_id })
                                                                        .map(|(c, _)| c.name.clone())
                                                                })
                                                                .unwrap_or_default()
                                                        })
                                                }}
                                            </div>
                                        </td>
                                        <td>
                                            <span class="badge badge-outline">
                                                {move || {
                                                    contest_view
                                                        .with(|v| {
                                                            v.as_ref()
                                                                .and_then(|cv| {
                                                                    cv.queue_items
                                                                        .iter()
                                                                        .find(|(c, l)| { c.id == contestant_id && l.id == lang_id })
                                                                        .map(|(_, l)| l.code.clone())
                                                                })
                                                                .unwrap_or_default()
                                                        })
                                                }}
                                            </span>
                                        </td>
                                        <td>
                                            <button
                                                class="btn btn-accent btn-sm"
                                                disabled=move || {
                                                    !has_tasks.get() || print_ctx.is_printing.get()
                                                }
                                                on:click=move |_| {
                                                    print_all_tasks(Some(lang_id), Some(contestant_id));
                                                }
                                            >
                                                "Print"
                                            </button>
                                        </td>
                                    </tr>
                                </For>
                                <EmptyRow
                                    when=move || queue_len.get() == 0
                                    message="No contestants waiting to be printed."
                                    colspan="3"
                                />
                            </tbody>
                        </table>
                    </div>
                </div>
            </div>

            <div class="card bg-base-100 border border-base-300">
                <div class="card-body">
                    <h3 class="card-title text-xl mb-2">"Finalization Status"</h3>
                    <div class="overflow-x-auto">
                        <table class="table table-zebra w-full">
                            <thead>
                                <tr>
                                    <th>"User"</th>
                                    <th>"Finalized"</th>
                                </tr>
                            </thead>
                            <tbody>
                                <For
                                    each=move || {
                                        contest_view
                                            .with(|v| {
                                                v.as_ref()
                                                    .map(|c| {
                                                        c.user_statuses
                                                            .iter()
                                                            .map(|(id, _, _)| *id)
                                                            .collect::<Vec<_>>()
                                                    })
                                                    .unwrap_or_default()
                                            })
                                    }
                                    key=|id| *id
                                    let:ucs_id
                                >
                                    <tr>
                                        <td>
                                            {move || {
                                                contest_view
                                                    .with(|v| {
                                                        v.as_ref()
                                                            .and_then(|c| {
                                                                c.user_statuses
                                                                    .iter()
                                                                    .find(|(id, _, _)| *id == ucs_id)
                                                                    .map(|(_, name, _)| name.clone())
                                                            })
                                                            .unwrap_or_default()
                                                    })
                                            }}
                                        </td>
                                        <td>
                                            {move || {
                                                let finalized = contest_view
                                                    .with(|v| {
                                                        v.as_ref()
                                                            .and_then(|c| {
                                                                c.user_statuses
                                                                    .iter()
                                                                    .find(|(id, _, _)| *id == ucs_id)
                                                                    .map(|(_, _, f)| *f)
                                                            })
                                                            .unwrap_or(false)
                                                    });
                                                if finalized {
                                                    Either::Left(
                                                        view! {
                                                            <span class="text-success">
                                                                <Icon icon=icondata::BsCheckSquare />
                                                            </span>
                                                        },
                                                    )
                                                } else {
                                                    Either::Right(())
                                                }
                                            }}
                                        </td>
                                    </tr>
                                </For>
                                <EmptyRow
                                    when=move || {
                                        contest_view
                                            .with(|v| {
                                                v.as_ref().is_none_or(|c| c.user_statuses.is_empty())
                                            })
                                    }
                                    message="No users found."
                                    colspan="2"
                                />
                            </tbody>
                        </table>
                    </div>
                </div>
            </div>

            <For
                each=move || {
                    contest_view
                        .with(|v| {
                            v.as_ref()
                                .map(|c| {
                                    c.finalized_languages
                                        .iter()
                                        .map(|(lang, _)| lang.id)
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default()
                        })
                }
                key=|lang_id| *lang_id
                let:lang_id
            >
                <div class="card bg-base-100 border border-base-300">
                    <div class="card-body">
                        <div class="flex justify-between items-center mb-4">
                            <h3 class="card-title text-xl">
                                {move || {
                                    contest_view
                                        .with(|v| {
                                            v.as_ref()
                                                .and_then(|c| {
                                                    c.finalized_languages
                                                        .iter()
                                                        .find(|(l, _)| l.id == lang_id)
                                                        .map(|(l, _)| l.code.clone())
                                                })
                                                .unwrap_or_default()
                                        })
                                }}
                            </h3>
                        </div>

                        <div class="overflow-x-auto">
                            <table class="table table-sm w-full">
                                <thead>
                                    <tr>
                                        <th>"Code"</th>
                                        <th>"Printed"</th>
                                        <th>"Action"</th>
                                    </tr>
                                </thead>
                                <tbody>
                                    <For
                                        each=move || {
                                            contest_view
                                                .with(|v| {
                                                    v.as_ref()
                                                        .and_then(|c| {
                                                            c.finalized_languages
                                                                .iter()
                                                                .find(|(l, _)| l.id == lang_id)
                                                                .map(|(_, cs)| {
                                                                    cs.iter().map(|c| c.id).collect::<Vec<_>>()
                                                                })
                                                        })
                                                        .unwrap_or_default()
                                                })
                                        }
                                        key=|id| *id
                                        children=move |contestant_id| {
                                            view! {
                                                <tr>
                                                    <td>
                                                        {move || {
                                                            contest_view
                                                                .with(|v| {
                                                                    v.as_ref()
                                                                        .and_then(|cv| {
                                                                            cv.finalized_languages
                                                                                .iter()
                                                                                .find(|(l, _)| l.id == lang_id)
                                                                                .and_then(|(_, cs)| {
                                                                                    cs.iter()
                                                                                        .find(|c| c.id == contestant_id)
                                                                                        .map(|c| c.code.clone())
                                                                                })
                                                                        })
                                                                        .unwrap_or_default()
                                                                })
                                                        }}
                                                    </td>
                                                    <td>
                                                        <input
                                                            type="checkbox"
                                                            class="checkbox checkbox-primary"
                                                            prop:checked=move || {
                                                                print_ctx
                                                                    .updating_printed
                                                                    .with(|m| m.get(&(contest_id, contestant_id)).copied())
                                                                    .unwrap_or_else(|| {
                                                                        contest_view
                                                                            .with(|v| {
                                                                                v.as_ref()
                                                                                    .is_some_and(|cv| {
                                                                                        cv.printed_contestants.contains(&contestant_id)
                                                                                    })
                                                                            })
                                                                    })
                                                            }
                                                            disabled=move || {
                                                                print_ctx
                                                                    .updating_printed
                                                                    .with(|m| m.contains_key(&(contest_id, contestant_id)))
                                                            }
                                                            on:change=move |ev| {
                                                                print_ctx
                                                                    .toggle_printed(
                                                                        contest_id,
                                                                        contestant_id,
                                                                        event_target_checked(&ev),
                                                                    );
                                                            }
                                                        />
                                                    </td>
                                                    <td>
                                                        <button
                                                            class="btn btn-primary btn-xs"
                                                            disabled=move || {
                                                                !has_tasks.get() || print_ctx.is_printing.get()
                                                            }
                                                            on:click=move |_| {
                                                                print_all_tasks(Some(lang_id), Some(contestant_id));
                                                            }
                                                        >
                                                            "Print"
                                                        </button>
                                                    </td>
                                                </tr>
                                            }
                                        }
                                    />
                                </tbody>
                            </table>
                        </div>
                    </div>
                </div>
            </For>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use common::contest::{All, Contest, ContestWithAll};
    use common::contestant::Contestant;
    use common::language::Language;
    use common::user::User;
    use common::user_contest_status::UserContestStatus;

    use super::ContestView;

    fn status(id: i64, user_id: i64, finalized: bool, hour: Option<u32>) -> UserContestStatus {
        let ts = match hour {
            Some(h) => format!("\"2026-07-01T{h:02}:00:00\""),
            None => "null".to_string(),
        };
        serde_json::from_str(&format!(
            r#"{{"id":{id},"user_id":{user_id},"contest_id":7,"finalized_translations":{finalized},"finalized_at":{ts}}}"#
        ))
        .unwrap()
    }

    #[test]
    fn contest_view_filters_finalized_online_printed_and_orders_queue() {
        let all = All {
            users: vec![
                User {
                    id: 1,
                    username: "alice".into(),
                    ..Default::default()
                },
                User {
                    id: 2,
                    username: "bob".into(),
                    ..Default::default()
                },
                User {
                    id: 3,
                    username: "carol".into(),
                    ..Default::default()
                },
            ],
            languages: vec![
                Language {
                    id: 10,
                    code: "IT".into(),
                    user_id: 1,
                    public: true,
                },
                Language {
                    id: 20,
                    code: "DE".into(),
                    user_id: 2,
                    public: true,
                },
                Language {
                    id: 30,
                    code: "FR".into(),
                    user_id: 3,
                    public: false,
                },
            ],
            contestants: vec![
                Contestant {
                    id: 101,
                    code: "ITA-1".into(),
                    name: "One".into(),
                    online_bit: false,
                    user_id: 1,
                    language_decided: true,
                    language_id: Some(10),
                },
                Contestant {
                    id: 102,
                    code: "ITA-2".into(),
                    name: "Two".into(),
                    online_bit: false,
                    user_id: 1,
                    language_decided: true,
                    language_id: Some(10),
                },
                Contestant {
                    id: 103,
                    code: "ITA-ONLINE".into(),
                    name: "Online".into(),
                    online_bit: true,
                    user_id: 1,
                    language_decided: true,
                    language_id: Some(10),
                },
                Contestant {
                    id: 104,
                    code: "BOB-IT".into(),
                    name: "SharedLang".into(),
                    online_bit: false,
                    user_id: 2,
                    language_decided: true,
                    language_id: Some(10),
                },
                Contestant {
                    id: 105,
                    code: "BOB-DE".into(),
                    name: "EarlierFinalized".into(),
                    online_bit: false,
                    user_id: 2,
                    language_decided: true,
                    language_id: Some(20),
                },
                Contestant {
                    id: 106,
                    code: "BOB-UNDECIDED".into(),
                    name: "Undecided".into(),
                    online_bit: false,
                    user_id: 2,
                    language_decided: false,
                    language_id: Some(20),
                },
                Contestant {
                    id: 107,
                    code: "CAROL-UNFINALIZED".into(),
                    name: "NotFinal".into(),
                    online_bit: false,
                    user_id: 3,
                    language_decided: true,
                    language_id: Some(10),
                },
            ],
            contests: vec![ContestWithAll {
                contest: Contest {
                    id: 7,
                    name: "Day 1".into(),
                },
                tasks: vec![],
                printed_contestants: vec![102],
                user_contest_status: vec![
                    status(1, 1, true, Some(12)),
                    status(2, 2, true, Some(10)),
                    status(3, 3, false, None),
                ],
            }],
        };

        let view = ContestView::from_all(&all, 7).expect("contest 7");
        assert_eq!(view.name, "Day 1");

        // BOB-DE (max(10, 10) = 10) sorts ahead of ITA-1 and BOB-IT (max(_, 12) = 12).
        // ITA-2 is already printed; ITA-ONLINE is online; BOB-UNDECIDED and CAROL are excluded.
        let queue_ids: Vec<i64> = view.queue_items.iter().map(|(c, _)| c.id).collect();
        assert_eq!(queue_ids, vec![105, 101, 104]);

        // IT includes ITA-1, ITA-2, ITA-ONLINE, and BOB-IT; DE includes BOB-DE; FR is empty.
        assert_eq!(view.finalized_languages.len(), 2);
        assert_eq!(view.finalized_languages[0].0.code, "IT");
        let it_ids: Vec<i64> = view.finalized_languages[0].1.iter().map(|c| c.id).collect();
        assert_eq!(it_ids, vec![101, 102, 103, 104]);
        assert_eq!(view.finalized_languages[1].0.code, "DE");
        assert_eq!(view.finalized_languages[1].1[0].id, 105);
    }
}

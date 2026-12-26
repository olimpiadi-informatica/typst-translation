use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use common::admin::UpdateTaskFilesRequest;
use common::statement_version::StatementVersion;
use common::task::Task;
use futures::StreamExt;
use leptos::either::EitherOf3;
use leptos::ev;
use leptos::prelude::*;
use leptos::server::codee::string::JsonSerdeCodec;
use leptos::task::spawn_local_scoped;
use leptos_router::components::A;
use leptos_router::hooks::use_params_map;
use leptos_use_event_listener::use_event_listener;
use leptos_use_storage::use_local_storage;

use crate::api_wrapper::{api_get, api_post, file_get};
use crate::compilation_manager::CompilationManager;
use crate::edit::layout::SplitEditorLayout;
use crate::editor::{KeyboardMode, KeyboardModeSelect};
use crate::header::Header;
use crate::util::{ErrorPage, Icon, LoadError, LoadingState};
use crate::{show_error, show_success};

fn is_editable_file(path: &str) -> bool {
    let k_lower = path.to_lowercase();
    let is_text = k_lower.ends_with(".typ")
        || k_lower.ends_with(".txt")
        || k_lower.ends_with(".rs")
        || k_lower.ends_with(".py")
        || k_lower.ends_with(".cpp")
        || k_lower.ends_with(".sh")
        || k_lower.ends_with(".yml")
        || k_lower.ends_with(".yaml")
        || k_lower.ends_with(".json")
        || k_lower.ends_with(".md")
        || k_lower.ends_with(".toml");
    if is_text {
        return true;
    }

    let filename = std::path::Path::new(path)
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or("")
        .to_lowercase();
    filename == "gen"
}

#[derive(Clone)]
struct LoadedTask {
    task: Task,
    editable_files: Vec<(String, String)>,
    binary_files: HashMap<String, Vec<u8>>,
}

#[derive(Clone)]
struct EditableFile {
    path: String,
    saved: RwSignal<String>,
    current: RwSignal<String>,
}

impl EditableFile {
    fn new(path: String, content: String) -> Self {
        Self {
            path,
            saved: RwSignal::new(content.clone()),
            current: RwSignal::new(content),
        }
    }

    fn is_modified(&self) -> bool {
        self.current.with(|c| self.saved.with(|s| c != s))
    }
}

async fn load_task(task_id: i64) -> Result<LoadedTask, String> {
    let task_url = format!("/api/tasks/{task_id}");
    let sv_url = format!("/api/tasks/{task_id}/statement_versions/latest");
    let (task, sv) = futures::future::try_join(
        api_get::<Task>(&task_url),
        api_get::<StatementVersion>(&sv_url),
    )
    .await
    .map_err(|e| format!("Failed to fetch task files: {e}"))?;

    let mut futures = futures::stream::FuturesUnordered::new();
    for (key, hash) in sv.content_manifest {
        futures.push(async move {
            let name = key.rsplit('/').next().unwrap_or(&key);
            let bytes = file_get(&hash, name).await?;
            Ok::<_, common::error::Error>((key, bytes))
        });
    }

    let mut editable_files = Vec::new();
    let mut binary_files = HashMap::new();
    while let Some(res) = futures.next().await {
        let (path, bytes) = res.map_err(|e| format!("Failed to fetch statement files: {e}"))?;
        if is_editable_file(&path) {
            let text = common::normalize_newlines(&String::from_utf8_lossy(&bytes));
            editable_files.push((path, text));
        } else {
            binary_files.insert(path, bytes);
        }
    }
    editable_files.sort_by(|a, b| a.0.cmp(&b.0));

    Ok(LoadedTask {
        task,
        editable_files,
        binary_files,
    })
}

fn back_to_tasks_button() -> AnyView {
    view! {
        <A href="/admin/tasks" attr:class="btn btn-ghost btn-sm">
            "Back to Tasks"
        </A>
    }
    .into_any()
}

#[component]
pub fn AdminEditTaskPage() -> impl IntoView {
    let params = use_params_map();
    let task_id = Memo::new(move |_| {
        params
            .read()
            .get("task")
            .and_then(|s| s.parse::<i64>().ok())
    });

    view! {
        <For each=move || [task_id.get()] key=|t| *t let:task_id>
            {match task_id {
                Some(task_id) => view! { <AdminEditTaskPageInner task_id /> }.into_any(),
                None => view! { <ErrorPage title="Invalid task parameter." /> }.into_any(),
            }}
        </For>
    }
}

#[component]
fn AdminEditTaskPageInner(task_id: i64) -> impl IntoView {
    let loaded = LocalResource::new(move || async move {
        match load_task(task_id).await {
            Ok(data) => Ok(data),
            Err(msg) => {
                show_error!("{msg}");
                Err(())
            }
        }
    });

    move || match loaded.get() {
        None => EitherOf3::A(view! {
            <div class="h-screen flex flex-col">
                <Header
                    title=Signal::derive(|| "Admin Edit: Loading...".to_string())
                    left_action=back_to_tasks_button()
                />
                <LoadingState message="Loading files..." class="flex-1" />
            </div>
        }),
        Some(Err(())) => EitherOf3::B(view! {
            <div class="h-screen flex flex-col">
                <Header
                    title=Signal::derive(|| "Admin Edit".to_string())
                    left_action=back_to_tasks_button()
                />
                <LoadError
                    message="Failed to load task files."
                    on_retry=Callback::new(move |_| {
                        loaded.set(None);
                        loaded.refetch();
                    })
                    class="flex-1"
                />
            </div>
        }),
        Some(Ok(data)) => EitherOf3::C(view! { <AdminEditTaskEditor task_id data /> }),
    }
}

#[component]
fn AdminEditTaskEditor(task_id: i64, data: LoadedTask) -> impl IntoView {
    let task_name = data.task.name;
    let files = Arc::new(
        data.editable_files
            .into_iter()
            .map(|(path, content)| EditableFile::new(path, content))
            .collect::<Vec<_>>(),
    );

    let initial_idx = files
        .iter()
        .position(|f| f.path.ends_with("statement.typ"))
        .unwrap_or(0);
    let selected_idx = RwSignal::new(initial_idx);
    let saving = RwSignal::new(false);

    let active_path = Signal::derive({
        let files = files.clone();
        move || {
            files
                .get(selected_idx.get())
                .map(|f| f.path.clone())
                .unwrap_or_default()
        }
    });

    let active_content = Signal::derive({
        let files = files.clone();
        move || {
            files
                .get(selected_idx.get())
                .map(|f| f.current.get())
                .unwrap_or_default()
        }
    });

    let on_change = Callback::new({
        let files = files.clone();
        move |new_text: String| {
            if let Some(f) = files.get(selected_idx.get_untracked()) {
                f.current.maybe_update(|x| {
                    if *x != new_text {
                        *x = new_text;
                        true
                    } else {
                        false
                    }
                });
            }
        }
    });

    let compilation_manager = expect_context::<CompilationManager>();
    compilation_manager.reset();
    {
        let mut inputs: HashMap<PathBuf, Signal<Vec<u8>>> = data
            .binary_files
            .into_iter()
            .map(|(path, bytes)| (PathBuf::from(path), Signal::stored(bytes)))
            .collect();
        for f in files.iter() {
            let current = f.current;
            inputs.insert(
                PathBuf::from(&f.path),
                Signal::derive(move || current.with(|s| s.as_bytes().to_vec())),
            );
        }
        compilation_manager.set_inputs(inputs);
        compilation_manager.set_load_cjk_fonts(true);
    }
    {
        let compilation_manager = compilation_manager.clone();
        let files = files.clone();
        Effect::new(move |_| {
            for f in files.iter() {
                f.current.track();
            }
            compilation_manager.do_compile(false);
        });
    }
    {
        let compilation_manager = compilation_manager.clone();
        on_cleanup(move || {
            compilation_manager.reset();
        });
    }

    let is_modified = Memo::new({
        let files = files.clone();
        move |_| files.iter().any(EditableFile::is_modified)
    });

    let _ = use_event_listener(
        window(),
        ev::beforeunload,
        move |ev: web_sys::BeforeUnloadEvent| {
            if is_modified.get_untracked() {
                ev.prevent_default();
                ev.set_return_value("You have unsaved changes.");
            }
        },
    );

    let save_pending = RwSignal::new(false);
    let save_all = Callback::new({
        let files = files.clone();
        move |()| {
            if saving.try_get_untracked() == Some(true) {
                let _ = save_pending.try_set(true);
                return;
            }
            if is_modified.try_get_untracked() != Some(true) {
                return;
            }

            let files = files.clone();
            saving.set(true);

            spawn_local_scoped(async move {
                let mut saved_any = false;
                let mut failed = false;
                loop {
                    let _ = save_pending.try_set(false);
                    let modified: Vec<(EditableFile, String)> = files
                        .iter()
                        .filter_map(|f| {
                            let current = f.current.try_get_untracked()?;
                            let saved = f.saved.try_get_untracked()?;
                            (current != saved).then(|| (f.clone(), current))
                        })
                        .collect();

                    if modified.is_empty() {
                        break;
                    }

                    let payload = UpdateTaskFilesRequest {
                        task_id,
                        files: modified
                            .iter()
                            .map(|(f, content)| (f.path.clone(), content.as_bytes().to_vec()))
                            .collect(),
                    };

                    match api_post("/api/admin/update_task_files", &payload).await {
                        Ok(()) => {
                            saved_any = true;
                            for (f, content) in modified {
                                let _ = f.saved.try_set(content);
                            }
                        }
                        Err(e) => {
                            failed = true;
                            show_error!("Failed to save files: {e}");
                            break;
                        }
                    }

                    if save_pending.try_get_untracked() != Some(true) {
                        break;
                    }
                }

                if saved_any && !failed {
                    if is_modified.try_get_untracked() == Some(true) {
                        show_success!("Saved previous changes; newer edits are still unsaved");
                    } else {
                        show_success!("Saved all modified files");
                    }
                }

                let _ = saving.try_set(false);
            });
        }
    });

    let ctrl_enter = {
        let cm = compilation_manager.clone();
        Box::new(move || {
            cm.do_compile(true);
            save_all.run(());
        })
    };

    let title = Signal::derive(move || format!("Admin Edit: {task_name}"));
    let readonly = Signal::derive({
        let empty = files.is_empty();
        move || empty
    });

    let (kb_mode, set_kb_mode, _) =
        use_local_storage::<KeyboardMode, JsonSerdeCodec>("typst-translation-kb-mode");

    view! {
        <div class="h-screen flex flex-col">
            <Header title left_action=back_to_tasks_button() />
            <SplitEditorLayout
                value=active_content
                on_change
                readonly
                ctrl_enter
                on_save=save_all
                current_file=Some(active_path)
                reset_key=Some(active_path)
                kb_mode=kb_mode
                toolbar=view! {
                    <div class="flex flex-wrap items-center gap-3 whitespace-nowrap">
                        <KeyboardModeSelect kb_mode set_kb_mode />
                        {move || {
                            if !is_modified.get() {
                                view! {
                                    <div class="flex items-center gap-1 text-success">
                                        <Icon icon=icondata::MdiContentSaveCheckOutline />
                                        <span class="text-sm font-medium">"Saved"</span>
                                    </div>
                                }
                            } else {
                                view! {
                                    <div class="flex items-center gap-1 text-warning">
                                        <Icon icon=icondata::FiLoader />
                                        <span class="text-sm font-medium">"Unsaved changes"</span>
                                    </div>
                                }
                            }
                        }}
                    </div>
                    <div class="flex flex-wrap items-center gap-2 min-w-0">
                        <select
                            class="select select-bordered select-sm w-auto max-w-full"
                            disabled=files.is_empty()
                            prop:value=move || selected_idx.get().to_string()
                            on:change=move |ev| {
                                if let Ok(idx) = event_target_value(&ev).parse::<usize>() {
                                    selected_idx.set(idx);
                                }
                            }
                        >
                            {files
                                .iter()
                                .enumerate()
                                .map(|(idx, f)| {
                                    let f = f.clone();
                                    view! {
                                        <option
                                            value=idx.to_string()
                                            selected=move || selected_idx.get() == idx
                                        >
                                            {move || {
                                                if f.is_modified() {
                                                    format!("● {}", f.path)
                                                } else {
                                                    f.path.clone()
                                                }
                                            }}
                                        </option>
                                    }
                                })
                                .collect_view()}
                        </select>
                        <button
                            class="btn btn-primary btn-sm shrink-0"
                            on:click=move |_| save_all.run(())
                            disabled=move || !is_modified.get() || saving.get()
                        >
                            "Save All"
                        </button>
                    </div>
                }
                    .into_any()
            />
        </div>
    }
}

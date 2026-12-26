use std::collections::HashMap;
use std::ops::Deref;
use std::path::PathBuf;

use common::language::Language;
use common::statement_version::StatementVersion;
use common::task::Task;
use common::translation::{Translation, UpdateTranslationRequest};
use common::user_contest_status::SetTranslationSessionTokenRequest;
use futures::StreamExt;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::server::codee::string::JsonSerdeCodec;
use leptos::task::{spawn_local, spawn_local_scoped};
use leptos_router::components::A;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_use_signal_debounce_throttle::signal_throttled;
use leptos_use_storage::use_local_storage;

use crate::api_wrapper::{api_get, api_post, file_get};
use crate::compilation_manager::CompilationManager;
use crate::edit::gemini::Gemini;
use crate::edit::layout::SplitEditorLayout;
use crate::edit::reset_isc::ResetIsc;
use crate::editor::{KeyboardMode, KeyboardModeSelect};
use crate::header::Header;
use crate::session_token::get_session_token;
use crate::util::{ErrorPage, Icon};
use crate::{show_error, show_success};

mod gemini;
pub mod layout;
mod reset_isc;

const INTERVAL: u32 = 5000;

#[component]
pub fn EditPage() -> impl IntoView {
    let params = use_params_map();

    let task_id = Memo::new(move |_| {
        params
            .read()
            .get("task")
            .and_then(|s| s.parse::<i32>().ok())
    });

    let lang_id = Memo::new(move |_| params.read().get("lang").map(|s| s.parse::<i64>().ok()));

    let invalid_params =
        Signal::derive(move || task_id.get().is_none() || matches!(lang_id.get(), Some(None)));

    let task = LocalResource::<Option<Task>>::new(move || async move {
        let task_id = task_id.get()?;
        let url = format!("/api/tasks/{task_id}");
        match api_get(&url).await {
            Ok(task) => Some(task),
            Err(e) => {
                show_error!("Failed to fetch task: {e}");
                None
            }
        }
    });

    let lang = LocalResource::<Option<Option<Language>>>::new(move || async move {
        let Some(lang_id) = lang_id.get() else {
            return Some(None);
        };
        let lang_id = lang_id?;
        let url = format!("/api/languages/{lang_id}");
        match api_get(&url).await {
            Ok(lang) => Some(Some(lang)),
            Err(e) => {
                show_error!("Failed to fetch language: {e}");
                None
            }
        }
    });

    let translation = Memo::new(move |_| {
        let task = task.read();
        let Some(Some(task)) = task.deref() else {
            return None;
        };
        let lang_id = lang_id.get().flatten();
        Some(
            task.translations
                .iter()
                .find(|t| Some(t.language_id) == lang_id)
                .cloned(),
        )
    });

    let readonly = Memo::new(move |_| {
        let translation = translation.read();
        let Some(Some(translation)) = translation.deref() else {
            return true;
        };
        translation.session_token != Some(get_session_token())
    });

    let statement_version = LocalResource::<Option<StatementVersion>>::new(move || async move {
        let task_id = task_id.get()?;
        let url = format!("/api/tasks/{task_id}/statement_versions/latest");
        match api_get(&url).await {
            Ok(files) => Some(files),
            Err(e) => {
                show_error!("Failed to fetch statement files: {e}");
                None
            }
        }
    });

    let statement_versions =
        LocalResource::<Option<Vec<StatementVersion>>>::new(move || async move {
            let task_id = task_id.get()?;
            let url = format!("/api/tasks/{task_id}/statement_versions/all");
            match api_get(&url).await {
                Ok(files) => Some(files),
                Err(e) => {
                    show_error!("Failed to fetch statement files: {e}");
                    None
                }
            }
        });

    let old_statement_versions = Signal::derive(move || {
        statement_versions
            .get()
            .flatten()
            .unwrap_or_default()
            .into_iter()
            .skip(1)
            .collect::<Vec<_>>()
    });

    let files = LocalResource::new(move || async move {
        let statment_version = statement_version.read();
        let Some(Some(statement_version)) = statment_version.deref() else {
            return None;
        };

        let futures = futures::stream::FuturesUnordered::new();
        for (key, value) in &statement_version.content_manifest {
            let key = key.clone();
            let value = value.clone();
            futures.push(async move {
                let name = key.rsplit('/').next().unwrap_or(&key);
                let mut content = file_get(&value, name).await?;
                if key.to_ascii_lowercase().ends_with(".typ") {
                    content = common::normalize_utf8_newlines(content);
                }
                Ok((key, content))
            });
        }

        let results: Vec<Result<(String, _), Error>> = futures.collect().await;
        let results: Result<HashMap<String, _>, Error> = results.into_iter().collect();

        match results {
            Ok(map) => Some(map),
            Err(e) => {
                show_error!("Failed to fetch statement files: {e}");
                None
            }
        }
    });

    let statement_path = Signal::derive(move || {
        format!(
            "{}/statement/statement.typ",
            task.get()
                .flatten()
                .map(|x| x.name.clone())
                .unwrap_or_default()
        )
    });

    let isc_version = Memo::new(move |_| {
        let files = files.read();
        let Some(Some(files)) = files.deref() else {
            return None;
        };
        files
            .get(statement_path.read().deref())
            .map(|x| common::normalize_newlines(&String::from_utf8_lossy(x)))
    });

    let orig_text = LocalResource::<Option<String>>::new(move || async move {
        let translation = translation.read();
        let Some(translation) = translation.deref() else {
            return None;
        };
        let Some(Translation {
            content_hash: Some(hash),
            ..
        }) = translation
        else {
            return isc_version.get();
        };
        match file_get(hash, "statement.typ").await {
            Ok(content) => Some(common::normalize_newlines(&String::from_utf8_lossy(
                &content,
            ))),
            Err(e) => {
                show_error!("Failed to fetch original statement: {e}");
                None
            }
        }
    });

    let loaded = RwSignal::new(false);

    let compilation_manager = expect_context::<CompilationManager>();
    on_cleanup({
        let cm = compilation_manager.clone();
        move || cm.reset()
    });

    Effect::new(move || {
        if task.get().flatten().is_some()
            && lang.get().flatten().is_some()
            && files.get().flatten().is_some()
            && orig_text.get().flatten().is_some()
        {
            loaded.set(true);
            compilation_manager.do_compile(true);
        } else {
            loaded.set(false);
        }
    });

    let title = Signal::derive(move || {
        let lang_code = lang
            .get()
            .flatten()
            .flatten()
            .map(|l| l.code.clone())
            .unwrap_or("en_ISC".to_owned());
        let task = task.get().flatten().map(|x| x.name).unwrap_or_default();
        format!("Task: {} - Lang: {}", task, lang_code)
    });

    let can_edit = Signal::derive(move || lang_id.get().flatten().is_some());

    let on_ask_edit = move || {
        spawn_local_scoped(async move {
            let (Some(task_val), Some(Some(lang_val))) = (task.await, lang.await) else {
                return;
            };
            let payload = SetTranslationSessionTokenRequest {
                task_id: task_val.id,
                language_id: lang_val.id,
                session_token: get_session_token(),
            };
            match api_post("/api/user/set_translation_session_token", &payload).await {
                Ok(()) => {
                    show_success!("You can now edit this translation.");
                    task.refetch();
                }
                Err(e) => {
                    show_error!("Failed to set session token: {e}");
                }
            }
        });
    };

    let contents = RwSignal::new(String::new());
    let stored = RwSignal::new(String::new());
    let initialized_for = RwSignal::new(None::<(Option<i32>, Option<Option<i64>>)>);

    Effect::new(move || {
        let key = (task_id.get(), lang_id.get());
        if let Some(text) = orig_text.get().flatten()
            && initialized_for.get_untracked() != Some(key)
        {
            contents.set(text.clone());
            stored.set(text);
            initialized_for.set(Some(key));
        }
    });

    spawn_local(async move {
        loop {
            TimeoutFuture::new(INTERVAL).await;
            match loaded.try_get_untracked() {
                None => break,
                Some(false) => continue,
                Some(true) => {}
            }
            if !readonly.try_get_untracked().unwrap_or(false) {
                continue;
            }
            let (Some(task), Some(Some(lang))) = (task.await, lang.await) else {
                continue;
            };
            let task: Task = match api_get(&format!("/api/tasks/{}", task.id)).await {
                Ok(task) => task,
                Err(e) => {
                    show_error!("Failed to fetch task: {e}");
                    continue;
                }
            };
            let Some(hash) = task
                .translations
                .into_iter()
                .find(|t| t.language_id == lang.id)
                .and_then(|t| t.content_hash)
            else {
                continue;
            };
            match file_get(&hash, "statement.typ").await {
                Ok(content) => {
                    let new_text = common::normalize_newlines(&String::from_utf8_lossy(&content));
                    if contents.try_set(new_text).is_some() {
                        break;
                    }
                }
                Err(e) => {
                    show_error!("Failed to fetch original statement: {e}");
                }
            }
        }
    });

    let throttled: Signal<String> = signal_throttled(contents, 200.0);

    let compilation_manager = expect_context::<CompilationManager>();

    {
        let compilation_manager = compilation_manager.clone();
        Effect::new(move |_| {
            throttled.with(|_| ());
            let mut files = files
                .get()
                .flatten()
                .unwrap_or_default()
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect::<HashMap<PathBuf, Signal<Vec<u8>>>>();
            files.insert(
                PathBuf::from(statement_path.get()),
                Signal::derive(move || contents.get_untracked().as_bytes().to_vec()),
            );
            compilation_manager.set_inputs(files);
            compilation_manager.do_compile(false);
        });
    }

    let throttled: Signal<String> = signal_throttled(contents, INTERVAL as f64);

    Effect::new(move |_| {
        if loaded.try_get() != Some(true) {
            return;
        }
        if readonly.get() {
            return;
        }
        throttled.with(|_| ());
        let text = contents.get_untracked();
        if text == stored.get_untracked() {
            return;
        }
        spawn_local_scoped(async move {
            let (Some(task), Some(Some(lang))) = (task.await, lang.await) else {
                return;
            };
            let payload = UpdateTranslationRequest {
                task_id: task.id,
                language_id: lang.id,
                content: text.clone().into(),
                session_token: get_session_token(),
            };
            match api_post("/api/update_translation", &payload).await {
                Ok(()) => {
                    stored.set(text);
                }
                Err(e) => {
                    show_error!("Failed to auto-save translation: {e}");
                }
            }
        });
    });

    let saved = Memo::new(move |_| stored.get() == contents.get());

    let (cjk_fonts_all, set_cjk_fonts_all, _) =
        use_local_storage::<bool, JsonSerdeCodec>("typst-translation-cjk-fonts-all");

    {
        let compilation_manager = compilation_manager.clone();
        Effect::new(move || {
            let load_cjk = cjk_fonts_all.get()
                || lang.get().flatten().flatten().is_some_and(|l| {
                    let code = l.code.to_lowercase();
                    code.contains("zh") || code.contains("ja") || code.contains("ko")
                });
            compilation_manager.set_load_cjk_fonts(load_cjk);
            compilation_manager.do_compile(false);
        });
    }

    let (kb_mode, set_kb_mode, _) =
        use_local_storage::<KeyboardMode, JsonSerdeCodec>("typst-translation-kb-mode");

    let on_change = Callback::new(move |new_text: String| {
        contents.maybe_update(|x| {
            if *x != new_text {
                *x = new_text;
                true
            } else {
                false
            }
        });
    });

    let ctrl_enter = {
        let compilation_manager = compilation_manager.clone();
        Box::new(move || compilation_manager.do_compile(true))
    };

    let selected_version = RwSignal::new(String::new());
    let navigate = use_navigate();

    let compare_versions = Callback::new(move |_| {
        let time_old = selected_version.get_untracked();
        if time_old.is_empty() {
            return;
        }
        let Some(id_cur) = statement_versions
            .read_untracked()
            .as_ref()
            .flatten()
            .and_then(|x| x.first().map(|x| x.id))
        else {
            return;
        };
        let Some(id_old) = statement_versions
            .read_untracked()
            .as_ref()
            .flatten()
            .and_then(|x| {
                x.iter()
                    .find(|x| x.created_at.to_string() == time_old)
                    .map(|x| x.id)
            })
        else {
            return;
        };
        let Some(task_name) = task
            .read_untracked()
            .as_ref()
            .flatten()
            .map(|x| x.name.clone())
        else {
            return;
        };
        navigate(
            &format!("/compare/{task_name}/{id_old}/{id_cur}"),
            Default::default(),
        );
    });

    let current_file = Signal::derive(move || {
        task.get()
            .flatten()
            .map(|t| format!("{}/statement/statement.typ", t.name))
            .unwrap_or_default()
    });
    let isc_source = Signal::derive(move || {
        lang.get()
            .flatten()
            .flatten()
            .is_some()
            .then(|| isc_version.get())
            .flatten()
    });
    let reset_key = Signal::derive(move || format!("{:?}", initialized_for.get()));

    view! {
        <Show when=move || invalid_params.get()>
            <ErrorPage title="Invalid task or language parameter." />
        </Show>
        <div
            class="flex justify-center items-center h-screen"
            class:hidden=move || loaded.get() || invalid_params.get()
        >
            <span class="loading loading-spinner loading-lg"></span>
            <span class="ml-2">"Loading statement..."</span>
        </div>
        <div
            class="h-screen flex flex-col"
            class:hidden=move || !loaded.get() || invalid_params.get()
        >
            <Header
                title
                left_action=view! {
                    <A href="/" attr:class="btn btn-ghost btn-sm">
                        "Home"
                    </A>
                }
                    .into_any()
            />
            <SplitEditorLayout
                value=contents
                on_change
                readonly
                ctrl_enter
                isc_source=Some(isc_source)
                current_file=Some(current_file)
                reset_key=Some(reset_key)
                kb_mode=kb_mode
                toolbar=view! {
                    <div class="flex flex-wrap items-center gap-3">
                        <KeyboardModeSelect kb_mode set_kb_mode />
                        <Show when=move || readonly.get() && can_edit.get()>
                            <button class="btn btn-primary btn-sm" on:click=move |_| on_ask_edit()>
                                "Edit"
                            </button>
                        </Show>
                        <Show when=move || !readonly.get()>
                            <div class="flex items-center gap-2 whitespace-nowrap">
                                {move || {
                                    if saved.get() {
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
                                                <span class="text-sm font-medium">"Unsaved changes."</span>
                                            </div>
                                        }
                                    }
                                }}
                            </div>
                            <div class="join">
                                <Gemini
                                    task_id=Signal::derive(move || {
                                        task.get().flatten().map(|x| x.id).unwrap_or_default()
                                    })
                                    lang_code=Signal::derive(move || {
                                        lang.get()
                                            .flatten()
                                            .flatten()
                                            .map(|x| x.code.clone())
                                            .unwrap_or_default()
                                    })
                                    text=contents
                                />
                                <ResetIsc
                                    text=contents
                                    isc_version=Signal::derive(move || {
                                        isc_version.get().unwrap_or_default()
                                    })
                                />
                            </div>
                        </Show>
                    </div>
                    <div class="flex flex-wrap items-center gap-x-4 gap-y-2">
                        <label class="flex items-center gap-2 text-sm whitespace-nowrap cursor-pointer">
                            <span>"CJK fonts"</span>
                            <input
                                type="checkbox"
                                class="toggle toggle-sm"
                                checked=move || cjk_fonts_all.get()
                                on:change=move |ev| {
                                    set_cjk_fonts_all.set(event_target_checked(&ev));
                                }
                            />
                        </label>
                        <Show when=move || !old_statement_versions.read().is_empty()>
                            <div class="flex items-center gap-2 whitespace-nowrap">
                                <span class="text-sm">"Compare ISC:"</span>
                                <select
                                    class="select select-bordered select-xs w-auto max-w-44"
                                    aria-label="Compare ISC version"
                                    on:change=move |ev| {
                                        selected_version.set(event_target_value(&ev));
                                    }
                                >
                                    <option value=""></option>
                                    <For
                                        each=move || old_statement_versions.get()
                                        key=|x| x.id
                                        let:s
                                    >
                                        <option value=move || {
                                            s.created_at.to_string()
                                        }>
                                            {s.created_at.format("%Y-%m-%d %H:%M:%S").to_string()}
                                        </option>
                                    </For>
                                </select>
                                <button
                                    class="btn btn-primary btn-xs"
                                    disabled=move || selected_version.get().is_empty()
                                    on:click=move |_| compare_versions.run(())
                                >
                                    "Compare"
                                </button>
                            </div>
                        </Show>
                    </div>
                }
                    .into_any()
            />
        </div>
    }
}

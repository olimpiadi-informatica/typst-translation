use std::collections::HashMap;
use std::path::PathBuf;

use common::language::Language;
use common::statement_version::StatementVersion;
use common::task::Task;
use common::translation::UpdateTranslationRequest;
use common::user_contest_status::SetTranslationSessionTokenRequest;
use futures::StreamExt;
use gloo_timers::future::TimeoutFuture;
use leptos::either::EitherOf3;
use leptos::ev;
use leptos::prelude::*;
use leptos::server::codee::string::JsonSerdeCodec;
use leptos::task::{spawn_local_scoped, spawn_local_scoped_with_cancellation};
use leptos_router::components::A;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_use_event_listener::use_event_listener;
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
use crate::util::{ErrorPage, Icon, LoadError, LoadingState};
use crate::{show_error, show_success};

mod gemini;
pub mod layout;
mod reset_isc;

const INTERVAL: u32 = 5000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditMode {
    ReadOnly,
    AcquiringLock,
    Editing,
    LockLost,
    Recovering,
}

#[derive(Clone)]
struct LoadedStatement {
    task: Task,
    lang: Option<Language>,
    latest_version_id: i64,
    old_statement_versions: Vec<StatementVersion>,
    files: HashMap<String, Vec<u8>>,
    statement_path: String,
    isc_version: String,
    initial_text: String,
    initial_hash: Option<String>,
    initial_mode: EditMode,
}

enum RemoteTranslation {
    Unchanged,
    Updated {
        hash: Option<String>,
        text: Option<String>,
    },
}

async fn load_statement(task_id: i64, lang_id: Option<i64>) -> Result<LoadedStatement, String> {
    let task_url = format!("/api/tasks/{task_id}");
    let sv_url = format!("/api/tasks/{task_id}/statement_versions/all");

    let task_fut = api_get::<Task>(&task_url);
    let lang_fut = async {
        match lang_id {
            Some(id) => api_get::<Language>(&format!("/api/languages/{id}"))
                .await
                .map(Some),
            None => Ok(None),
        }
    };
    let sv_fut = api_get::<Vec<StatementVersion>>(&sv_url);

    let (task, lang, statement_versions) = futures::future::try_join3(task_fut, lang_fut, sv_fut)
        .await
        .map_err(|e| format!("Failed to load statement: {e}"))?;

    let latest_sv = statement_versions
        .first()
        .ok_or_else(|| "No statement version found.".to_string())?;
    let latest_version_id = latest_sv.id;
    let old_statement_versions = statement_versions.iter().skip(1).cloned().collect();

    let translation = lang_id.and_then(|id| {
        task.translations
            .iter()
            .find(|t| t.language_id == id)
            .cloned()
    });
    let initial_hash = translation.as_ref().and_then(|t| t.content_hash.clone());
    let initial_mode = if translation.is_some_and(|t| t.session_token == Some(get_session_token()))
    {
        EditMode::Editing
    } else {
        EditMode::ReadOnly
    };

    let manifest_fut = async {
        let mut futures = futures::stream::FuturesUnordered::new();
        for (key, value) in &latest_sv.content_manifest {
            let key = key.clone();
            let value = value.clone();
            futures.push(async move {
                let name = key.rsplit('/').next().unwrap_or(&key);
                let mut content = file_get(&value, name).await?;
                if key.to_ascii_lowercase().ends_with(".typ") {
                    content = common::normalize_utf8_newlines(content);
                }
                Ok::<_, common::error::Error>((key, content))
            });
        }
        let mut files = HashMap::new();
        while let Some(res) = futures.next().await {
            let (k, v) = res?;
            files.insert(k, v);
        }
        Ok::<_, common::error::Error>(files)
    };

    let translation_text_fut = async {
        match &initial_hash {
            Some(hash) => {
                let bytes = file_get(hash, "statement.typ").await?;
                Ok::<_, common::error::Error>(Some(common::normalize_newlines(
                    &String::from_utf8_lossy(&bytes),
                )))
            }
            None => Ok(None),
        }
    };

    let (files, translation_text) = futures::future::try_join(manifest_fut, translation_text_fut)
        .await
        .map_err(|e| format!("Failed to fetch statement files: {e}"))?;

    let statement_path = format!("{}/statement/statement.typ", task.name);
    let isc_version = files
        .get(&statement_path)
        .map(|bytes| common::normalize_newlines(&String::from_utf8_lossy(bytes)))
        .ok_or_else(|| "Statement file not found in task manifest.".to_string())?;
    let initial_text = translation_text.unwrap_or_else(|| isc_version.clone());

    Ok(LoadedStatement {
        task,
        lang,
        latest_version_id,
        old_statement_versions,
        files,
        statement_path,
        isc_version,
        initial_text,
        initial_hash,
        initial_mode,
    })
}

async fn fetch_latest_translation(
    task_id: i64,
    lang_id: i64,
    current_hash: Option<&str>,
    force: bool,
) -> Result<RemoteTranslation, String> {
    let task: Task = api_get(&format!("/api/tasks/{task_id}"))
        .await
        .map_err(|e| format!("Failed to fetch task: {e}"))?;
    let hash = task
        .translations
        .into_iter()
        .find(|t| t.language_id == lang_id)
        .and_then(|t| t.content_hash);
    if !force && hash.as_deref() == current_hash {
        return Ok(RemoteTranslation::Unchanged);
    }
    let text = match &hash {
        Some(h) => {
            let content = file_get(h, "statement.typ")
                .await
                .map_err(|e| format!("Failed to fetch original statement: {e}"))?;
            Some(common::normalize_newlines(&String::from_utf8_lossy(
                &content,
            )))
        }
        None => None,
    };
    Ok(RemoteTranslation::Updated { hash, text })
}

fn home_button() -> AnyView {
    view! {
        <A href="/" attr:class="btn btn-ghost btn-sm">
            "Home"
        </A>
    }
    .into_any()
}

#[component]
pub fn EditPage() -> impl IntoView {
    let params = use_params_map();
    let route = Memo::new(move |_| {
        (
            params
                .read()
                .get("task")
                .and_then(|s| s.parse::<i64>().ok()),
            params.read().get("lang").map(|s| s.parse::<i64>().ok()),
        )
    });

    view! {
        <For each=move || [route.get()] key=|r| *r let:route>
            {match route {
                (Some(task_id), None) => view! { <EditPageInner task_id lang_id=None /> }.into_any(),
                (Some(task_id), Some(Some(lang_id))) => {
                    view! { <EditPageInner task_id lang_id=Some(lang_id) /> }.into_any()
                }
                _ => view! { <ErrorPage title="Invalid task or language parameter." /> }.into_any(),
            }}
        </For>
    }
}

#[component]
fn EditPageInner(task_id: i64, lang_id: Option<i64>) -> impl IntoView {
    let loaded = LocalResource::new(move || async move {
        match load_statement(task_id, lang_id).await {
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
                    title=Signal::derive(|| "Loading...".to_string())
                    left_action=home_button()
                />
                <LoadingState message="Loading statement..." class="flex-1" />
            </div>
        }),
        Some(Err(())) => EitherOf3::B(view! {
            <div class="h-screen flex flex-col">
                <Header title=Signal::derive(|| "Editor".to_string()) left_action=home_button() />
                <LoadError
                    message="Failed to load statement."
                    on_retry=Callback::new(move |_| {
                        loaded.set(None);
                        loaded.refetch();
                    })
                    class="flex-1"
                />
            </div>
        }),
        Some(Ok(data)) => EitherOf3::C(view! { <EditEditor data /> }),
    }
}

#[component]
fn EditEditor(data: LoadedStatement) -> impl IntoView {
    let task_id = data.task.id;
    let task_name = data.task.name;
    let lang_id = data.lang.as_ref().map(|l| l.id);
    let lang_code = data
        .lang
        .as_ref()
        .map(|l| l.code.clone())
        .unwrap_or_else(|| "en_ISC".to_owned());
    let lang_needs_cjk = data.lang.as_ref().is_some_and(|l| {
        let code = l.code.to_lowercase();
        code.contains("zh") || code.contains("ja") || code.contains("ko")
    });
    let latest_version_id = data.latest_version_id;
    let old_statement_versions = data.old_statement_versions;
    let statement_path = data.statement_path;
    let isc_version = data.isc_version;

    let contents = RwSignal::new(data.initial_text.clone());
    let stored = RwSignal::new(data.initial_hash.as_ref().map(|_| data.initial_text));
    let local_edits = RwSignal::new(false);
    let local_edit_seq = RwSignal::new(0u64);
    let last_hash = RwSignal::new(data.initial_hash);
    let mode = RwSignal::new(data.initial_mode);
    let doc_epoch = RwSignal::new(0u64);
    let saving = RwSignal::new(false);
    let save_pending = RwSignal::new(false);

    let compilation_manager = expect_context::<CompilationManager>();
    compilation_manager.reset();
    {
        let mut inputs: HashMap<PathBuf, Signal<Vec<u8>>> = data
            .files
            .into_iter()
            .map(|(k, v)| (PathBuf::from(k), Signal::stored(v)))
            .collect();
        inputs.insert(
            PathBuf::from(&statement_path),
            Signal::derive(move || {
                contents
                    .try_with_untracked(|s| s.as_bytes().to_vec())
                    .unwrap_or_default()
            }),
        );
        compilation_manager.set_inputs(inputs);
    }

    let (cjk_fonts_all, set_cjk_fonts_all, _) =
        use_local_storage::<bool, JsonSerdeCodec>("typst-translation-cjk-fonts-all");
    compilation_manager.set_load_cjk_fonts(lang_needs_cjk || cjk_fonts_all.get_untracked());
    compilation_manager.do_compile(true);

    {
        let compilation_manager = compilation_manager.clone();
        Effect::new(move |prev: Option<bool>| {
            let load_cjk = lang_needs_cjk || cjk_fonts_all.get();
            if prev.is_some_and(|p| p != load_cjk) {
                compilation_manager.set_load_cjk_fonts(load_cjk);
                compilation_manager.do_compile(false);
            }
            load_cjk
        });
    }
    {
        let compilation_manager = compilation_manager.clone();
        Effect::new(move |prev: Option<()>| {
            contents.track();
            if prev.is_some() {
                compilation_manager.do_compile(false);
            }
        });
    }
    {
        let compilation_manager = compilation_manager.clone();
        on_cleanup(move || {
            compilation_manager.reset();
        });
    }

    let apply_remote = Callback::new({
        let isc_version = isc_version.clone();
        move |(hash, text): (Option<String>, Option<String>)| {
            let stored_text = text.clone();
            let new_text = text.unwrap_or_else(|| isc_version.clone());
            let _ = stored.try_set(stored_text);
            let _ = local_edits.try_set(false);
            let _ = contents.try_set(new_text);
            let _ = last_hash.try_set(hash);
            let _ = doc_epoch.try_update(|n| *n += 1);
        }
    });

    let on_ask_edit = move || {
        let Some(lang_id) = lang_id else {
            return;
        };
        if mode.try_get_untracked() != Some(EditMode::ReadOnly) {
            return;
        }
        mode.set(EditMode::AcquiringLock);
        spawn_local_scoped(async move {
            let payload = SetTranslationSessionTokenRequest {
                task_id,
                language_id: lang_id,
                session_token: get_session_token(),
            };
            if let Err(e) =
                api_post::<_, ()>("/api/user/set_translation_session_token", &payload).await
            {
                if mode.try_set(EditMode::ReadOnly).is_none() {
                    show_error!("Failed to set session token: {e}");
                }
                return;
            }
            let Some(known_hash) = last_hash.try_get_untracked() else {
                return;
            };
            match fetch_latest_translation(task_id, lang_id, known_hash.as_deref(), false).await {
                Ok(RemoteTranslation::Unchanged) => {}
                Ok(RemoteTranslation::Updated { hash, text }) => {
                    if mode.try_get_untracked() != Some(EditMode::AcquiringLock) {
                        return;
                    }
                    apply_remote.run((hash, text));
                }
                Err(e) => {
                    if mode.try_set(EditMode::ReadOnly).is_none() {
                        show_error!("{e}");
                    }
                    return;
                }
            }
            if mode.try_get_untracked() != Some(EditMode::AcquiringLock) {
                return;
            }
            if mode.try_set(EditMode::Editing).is_none() {
                show_success!("You can now edit this translation.");
            }
        });
    };

    if let Some(lang_id) = lang_id {
        spawn_local_scoped_with_cancellation(async move {
            loop {
                TimeoutFuture::new(INTERVAL).await;
                match mode.try_get_untracked() {
                    None => break,
                    Some(EditMode::ReadOnly) => {}
                    Some(_) => continue,
                }
                let Some(epoch) = doc_epoch.try_get_untracked() else {
                    break;
                };
                let Some(known_hash) = last_hash.try_get_untracked() else {
                    break;
                };
                let res =
                    fetch_latest_translation(task_id, lang_id, known_hash.as_deref(), false).await;
                let still_current = mode.try_get_untracked() == Some(EditMode::ReadOnly)
                    && doc_epoch.try_get_untracked() == Some(epoch)
                    && last_hash.try_get_untracked() == Some(known_hash);
                if !still_current {
                    if mode.is_disposed() {
                        break;
                    }
                    continue;
                }
                match res {
                    Ok(RemoteTranslation::Unchanged) => {}
                    Ok(RemoteTranslation::Updated { hash, text }) => {
                        apply_remote.run((hash, text));
                    }
                    Err(e) => {
                        show_error!("{e}");
                    }
                }
            }
        });
    }

    let save_now = Callback::new(move |()| {
        let Some(lang_id) = lang_id else {
            return;
        };
        if mode.try_get_untracked() != Some(EditMode::Editing) {
            return;
        }
        if saving.try_get_untracked() == Some(true) {
            let _ = save_pending.try_set(true);
            return;
        }
        if stored
            .try_get_untracked()
            .flatten()
            .is_some_and(|s| contents.try_get_untracked().as_deref() == Some(s.as_str()))
        {
            return;
        }
        saving.set(true);
        spawn_local_scoped(async move {
            loop {
                let _ = save_pending.try_set(false);
                if mode.try_get_untracked() != Some(EditMode::Editing) {
                    break;
                }
                let Some(text) = contents.try_get_untracked() else {
                    break;
                };
                if stored.try_get_untracked().flatten().as_deref() == Some(text.as_str()) {
                    break;
                }
                let payload = UpdateTranslationRequest {
                    task_id,
                    language_id: lang_id,
                    content: text.clone().into(),
                    session_token: get_session_token(),
                };
                match api_post("/api/update_translation", &payload).await {
                    Ok(()) => {
                        if stored.try_set(Some(text)).is_some() {
                            break;
                        }
                    }
                    Err(common::error::Error::EditLockLost) => {
                        let _ = stored.try_set(None);
                        if mode.try_set(EditMode::LockLost).is_none() {
                            show_error!("Edit lock was taken by another tab.");
                        }
                        break;
                    }
                    Err(e) => {
                        if !mode.is_disposed() {
                            show_error!("Failed to save translation: {e}");
                        }
                        break;
                    }
                }
                if save_pending.try_get_untracked() != Some(true) {
                    break;
                }
            }
            let _ = saving.try_set(false);
        });
    });

    let on_take_lock_and_save = move || {
        let Some(lang_id) = lang_id else {
            return;
        };
        if mode.try_get_untracked() != Some(EditMode::LockLost) {
            return;
        }
        mode.set(EditMode::Recovering);
        spawn_local_scoped(async move {
            let payload = SetTranslationSessionTokenRequest {
                task_id,
                language_id: lang_id,
                session_token: get_session_token(),
            };
            match api_post::<_, ()>("/api/user/set_translation_session_token", &payload).await {
                Ok(()) => {
                    if mode.try_set(EditMode::Editing).is_none() {
                        save_now.run(());
                        show_success!("Re-acquired edit lock.");
                    }
                }
                Err(e) => {
                    if mode.try_set(EditMode::LockLost).is_none() {
                        show_error!("Failed to re-acquire edit lock: {e}");
                    }
                }
            }
        });
    };

    let on_discard_and_reload = move || {
        let Some(lang_id) = lang_id else {
            return;
        };
        if mode.try_get_untracked() != Some(EditMode::LockLost) {
            return;
        }
        mode.set(EditMode::Recovering);
        spawn_local_scoped(async move {
            match fetch_latest_translation(task_id, lang_id, None, true).await {
                Ok(RemoteTranslation::Updated { hash, text }) => {
                    if mode.try_get_untracked() != Some(EditMode::Recovering) {
                        return;
                    }
                    apply_remote.run((hash, text));
                    if mode.try_set(EditMode::ReadOnly).is_none() {
                        show_success!("Discarded local changes and reloaded latest translation.");
                    }
                }
                Ok(RemoteTranslation::Unchanged) => {
                    let _ = mode.try_set(EditMode::LockLost);
                }
                Err(e) => {
                    if mode.try_set(EditMode::LockLost).is_none() {
                        show_error!("{e}");
                    }
                }
            }
        });
    };

    let throttled_edit: Signal<u64> = signal_throttled(local_edit_seq, INTERVAL as f64);
    Effect::new(move |prev: Option<u64>| {
        let cur = throttled_edit.get();
        if prev.is_some_and(|p| p != cur)
            && mode.get_untracked() == EditMode::Editing
            && local_edits.get_untracked()
        {
            save_now.run(());
        }
        cur
    });

    let saved = Memo::new(move |_| {
        stored.with(|s| s.as_deref().is_some_and(|s| contents.with(|c| s == c)))
    });

    let _ = use_event_listener(
        window(),
        ev::beforeunload,
        move |ev: web_sys::BeforeUnloadEvent| {
            let has_local_edits = matches!(
                mode.get_untracked(),
                EditMode::Editing | EditMode::LockLost | EditMode::Recovering
            ) && !saved.get_untracked()
                && (stored.with_untracked(Option::is_some) || local_edits.get_untracked());
            if has_local_edits {
                ev.prevent_default();
                ev.set_return_value("You have unsaved changes.");
            }
        },
    );

    let (kb_mode, set_kb_mode, _) =
        use_local_storage::<KeyboardMode, JsonSerdeCodec>("typst-translation-kb-mode");

    let ctrl_enter = {
        let compilation_manager = compilation_manager.clone();
        Box::new(move || compilation_manager.do_compile(true))
    };

    let selected_version = RwSignal::new(String::new());
    let navigate = use_navigate();

    let compare_versions = Callback::new({
        let task_name = task_name.clone();
        move |()| {
            let Ok(id_old) = selected_version.get_untracked().parse::<i64>() else {
                return;
            };
            navigate(
                &format!("/compare/{task_name}/{id_old}/{latest_version_id}"),
                Default::default(),
            );
        }
    });

    let title = Signal::derive({
        let task_name = task_name.clone();
        let lang_code = lang_code.clone();
        move || format!("Task: {task_name} - Lang: {lang_code}")
    });
    let editor_readonly = Signal::derive(move || mode.get() != EditMode::Editing);
    let current_file = Signal::stored(statement_path);
    let reset_key = Signal::derive(move || doc_epoch.get().to_string());
    let isc_source = lang_id.map(|_| Signal::stored(Some(isc_version.clone())));

    let update_contents = Callback::new(move |new_text: String| {
        if mode.try_get_untracked() != Some(EditMode::Editing) {
            return;
        }
        let mut changed = false;
        contents.maybe_update(|x| {
            if *x != new_text {
                *x = new_text;
                changed = true;
                true
            } else {
                false
            }
        });
        if changed {
            let _ = local_edits.try_set(true);
            let _ = local_edit_seq.try_update(|n| *n += 1);
        }
    });

    let on_reset_isc = Callback::new({
        let isc_version = isc_version.clone();
        move |()| {
            update_contents.run(isc_version.clone());
        }
    });

    let has_old_versions = !old_statement_versions.is_empty();

    view! {
        <div class="h-screen flex flex-col">
            <Header title left_action=home_button() />
            <Show when=move || matches!(mode.get(), EditMode::LockLost | EditMode::Recovering)>
                <div class="alert alert-warning rounded-none border-x-0 border-t-0 py-2 px-4 flex flex-wrap items-center justify-between gap-2">
                    <span class="text-sm font-medium">
                        "Edit lock was taken by another tab. Your unsaved edits are still in the editor below."
                    </span>
                    <div class="flex items-center gap-2">
                        <button
                            type="button"
                            class="btn btn-warning btn-xs"
                            disabled=move || mode.get() == EditMode::Recovering
                            on:click=move |_| on_take_lock_and_save()
                        >
                            "Take lock & save"
                        </button>
                        <button
                            type="button"
                            class="btn btn-ghost btn-xs"
                            disabled=move || mode.get() == EditMode::Recovering
                            on:click=move |_| on_discard_and_reload()
                        >
                            "Discard & reload latest"
                        </button>
                    </div>
                </div>
            </Show>
            <SplitEditorLayout
                value=contents
                on_change=update_contents
                readonly=editor_readonly
                ctrl_enter
                on_save=save_now
                isc_source=isc_source
                current_file=Some(current_file)
                reset_key=Some(reset_key)
                kb_mode=kb_mode
                toolbar=view! {
                    <div class="flex flex-wrap items-center gap-3">
                        <KeyboardModeSelect kb_mode set_kb_mode />
                        <Show when=move || {
                            matches!(mode.get(), EditMode::ReadOnly | EditMode::AcquiringLock)
                        }>
                            <span class="badge badge-warning badge-outline text-xs">
                                "Read-only"
                            </span>
                        </Show>
                        <Show when=move || {
                            lang_id.is_some()
                                && matches!(
                                    mode.get(),
                                    EditMode::ReadOnly | EditMode::AcquiringLock
                                )
                        }>
                            <button
                                class="btn btn-primary btn-sm"
                                disabled=move || mode.get() == EditMode::AcquiringLock
                                on:click=move |_| on_ask_edit()
                            >
                                "Edit"
                            </button>
                        </Show>
                        <Show when=move || mode.get() == EditMode::Editing>
                            <div class="flex items-center gap-2 whitespace-nowrap">
                                {move || {
                                    if saved.get() {
                                        view! {
                                            <div class="flex items-center gap-1 text-success">
                                                <Icon icon=icondata::MdiContentSaveCheckOutline />
                                                <span class="text-sm font-medium">"Saved"</span>
                                            </div>
                                        }
                                            .into_any()
                                    } else {
                                        let status_label = if stored.with(Option::is_none)
                                            && !local_edits.get()
                                        {
                                            "Not saved yet."
                                        } else {
                                            "Unsaved changes."
                                        };
                                        view! {
                                            <div class="flex items-center gap-1 text-warning">
                                                <Icon icon=icondata::FiLoader />
                                                <span class="text-sm font-medium">{status_label}</span>
                                                <button
                                                    type="button"
                                                    class="btn btn-ghost btn-xs"
                                                    disabled=move || saving.get()
                                                    on:click=move |_| save_now.run(())
                                                >
                                                    "Save"
                                                </button>
                                            </div>
                                        }
                                            .into_any()
                                    }
                                }}
                            </div>
                            <div class="join">
                                <Gemini
                                    task_id=task_id
                                    lang_code=lang_code.clone()
                                    on_apply=update_contents
                                />
                                <ResetIsc on_reset=on_reset_isc />
                            </div>
                        </Show>
                    </div>
                    <div class="flex flex-wrap items-center gap-x-4 gap-y-2">
                        <label class="flex items-center gap-2 text-sm whitespace-nowrap cursor-pointer">
                            <span>"CJK fonts"</span>
                            <input
                                type="checkbox"
                                class="toggle toggle-sm"
                                prop:checked=move || cjk_fonts_all.get()
                                on:change=move |ev| {
                                    set_cjk_fonts_all.set(event_target_checked(&ev));
                                }
                            />
                        </label>
                        {has_old_versions
                            .then(|| {
                                view! {
                                    <div class="flex items-center gap-2 whitespace-nowrap">
                                        <span class="text-sm">"Compare ISC:"</span>
                                        <select
                                            class="select select-bordered select-xs w-auto max-w-44"
                                            aria-label="Compare ISC version"
                                            prop:value=move || selected_version.get()
                                            on:change=move |ev| {
                                                selected_version.set(event_target_value(&ev));
                                            }
                                        >
                                            <option value=""></option>
                                            {old_statement_versions
                                                .iter()
                                                .map(|s| {
                                                    let id = s.id.to_string();
                                                    let label = s
                                                        .created_at
                                                        .format("%Y-%m-%d %H:%M:%S")
                                                        .to_string();
                                                    view! { <option value=id>{label}</option> }
                                                })
                                                .collect_view()}
                                        </select>
                                        <button
                                            class="btn btn-primary btn-xs"
                                            disabled=move || selected_version.get().is_empty()
                                            on:click=move |_| compare_versions.run(())
                                        >
                                            "Compare"
                                        </button>
                                    </div>
                                }
                            })}
                    </div>
                }
                    .into_any()
            />
        </div>
    }
}

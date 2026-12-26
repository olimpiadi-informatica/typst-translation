use common::error::Error;
use common::statement_version::StatementVersion;
use leptos::either::EitherOf3;
use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map};
use leptos_use_color_mode::ColorMode;

use crate::api_wrapper::{api_get, file_get};
use crate::editor::DiffViewer;
use crate::header::Header;
use crate::show_error;
use crate::util::{ErrorPage, LoadError, LoadingState};

async fn fetch_compare_pair(
    task_name: &str,
    id_old: i64,
    id_new: i64,
) -> Result<(String, String), Error> {
    let statement_path = format!("{task_name}/statement/statement.typ");
    let old_url = format!("/api/statement_version/{id_old}");
    let new_url = format!("/api/statement_version/{id_new}");
    let (old, new) = futures::try_join!(
        api_get::<StatementVersion>(&old_url),
        api_get::<StatementVersion>(&new_url),
    )?;
    let old_hash = old
        .content_manifest
        .get(&statement_path)
        .ok_or(Error::NotFound)?;
    let new_hash = new
        .content_manifest
        .get(&statement_path)
        .ok_or(Error::NotFound)?;
    let (old_bytes, new_bytes) = futures::try_join!(
        file_get(old_hash, "statement.typ"),
        file_get(new_hash, "statement.typ"),
    )?;
    Ok((
        common::normalize_newlines(&String::from_utf8_lossy(&old_bytes)),
        common::normalize_newlines(&String::from_utf8_lossy(&new_bytes)),
    ))
}

#[component]
pub fn Compare() -> impl IntoView {
    let params = use_params_map();
    let route = Memo::new(move |_| {
        (
            params.read().get("task_name"),
            params
                .read()
                .get("id_old")
                .and_then(|s| s.parse::<i64>().ok()),
            params
                .read()
                .get("id_new")
                .and_then(|s| s.parse::<i64>().ok()),
        )
    });

    view! {
        <For each=move || [route.get()] key=|r| r.clone() let:route>
            {match route {
                (Some(task_name), Some(id_old), Some(id_new)) => {
                    view! { <CompareInner task_name id_old id_new /> }.into_any()
                }
                _ => view! { <ErrorPage title="Invalid comparison parameters." /> }.into_any(),
            }}
        </For>
    }
}

#[component]
fn CompareInner(task_name: String, id_old: i64, id_new: i64) -> impl IntoView {
    let navigate = use_navigate();
    let alive = RwSignal::new(());
    let title = Signal::stored(format!("Comparing ISC versions for task {task_name}"));

    let statements = LocalResource::new(move || {
        let task_name = task_name.clone();
        async move {
            match fetch_compare_pair(&task_name, id_old, id_new).await {
                Ok(pair) => Ok(pair),
                Err(e) => {
                    if !alive.is_disposed() {
                        show_error!("Failed to fetch statement files: {e}");
                    }
                    Err(())
                }
            }
        }
    });

    let color_mode = expect_context::<Signal<ColorMode>>();

    let go_back = Callback::new(move |_| {
        if let Some(window) = web_sys::window()
            && let Ok(history) = window.history()
            && history.length().unwrap_or(0) > 1
        {
            let _ = history.back();
        } else {
            navigate("/", Default::default());
        }
    });

    view! {
        <div class="h-screen flex flex-col">
            <Header
                title=title
                left_action=view! {
                    <button class="btn btn-ghost btn-sm gap-2" on:click=move |_| go_back.run(())>
                        "Back to Editing"
                    </button>
                }
                    .into_any()
            ></Header>
            <div class="flex-1 overflow-hidden">
                {move || match statements.get() {
                    None => EitherOf3::A(view! { <LoadingState class="h-full" /> }),
                    Some(Ok((first, second))) => {
                        EitherOf3::B(
                            view! {
                                <DiffViewer
                                    color_mode
                                    first=Signal::stored(first)
                                    second=Signal::stored(second)
                                    name="isc"
                                    attr:class="w-full h-full"
                                ></DiffViewer>
                            },
                        )
                    }
                    Some(Err(())) => {
                        EitherOf3::C(
                            view! {
                                <LoadError
                                    message="Failed to load statement versions."
                                    on_retry=Callback::new(move |_| {
                                        statements.set(None);
                                        statements.refetch();
                                    })
                                    class="h-full"
                                />
                            },
                        )
                    }
                }}
            </div>
        </div>
    }
}

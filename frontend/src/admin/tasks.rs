use common::admin::CreateContestRequest;
use common::contest::All;
use common::translation::ImportTaskPayload;
use js_sys::Uint8Array;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local_scoped;
use leptos_router::components::A;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

use crate::api_wrapper::{api_get, api_post};
use crate::util::{Card, EmptyRow, LoadError, LoadingState};
use crate::{show_error, show_success};

#[component]
pub fn AdminTasksPage() -> impl IntoView {
    let all_data = LocalResource::<Option<All>>::new(move || async move {
        match api_get("/api/all").await {
            Ok(all) => Some(all),
            Err(e) => {
                show_error!("Failed to fetch tasks: {e}");
                None
            }
        }
    });

    let input_ref: NodeRef<html::Input> = NodeRef::new();
    let contest_id_signal = RwSignal::new(String::new());
    let update_signal = RwSignal::new(false);
    let loading = RwSignal::new(false);

    let do_import = move || {
        spawn_local_scoped(async move {
            let contest_id = match contest_id_signal.get_untracked().parse::<i64>() {
                Ok(contest_id) => contest_id,
                Err(_) => {
                    show_error!("Please select a contest before importing.");
                    return;
                }
            };
            let update_val = update_signal.get_untracked();
            let Some(files) = input_ref.get_untracked().and_then(|input| input.files()) else {
                show_error!("Please select at least one ZIP file to import.");
                return;
            };

            if files.length() == 0 {
                show_error!("Please select at least one ZIP file to import.");
                return;
            }

            loading.set(true);

            for idx in 0..files.length() {
                let file = files.get(idx).expect("Failed to get file from FileList");
                let file_name = file.name();
                let buffer: Uint8Array =
                    JsFuture::from(file.bytes()).await.unwrap().unchecked_into();
                let zip_file = buffer.to_vec();

                let payload = ImportTaskPayload {
                    contest_id,
                    update: update_val,
                    zip_file,
                };
                match api_post("/api/tasks/import", &payload).await {
                    Ok(()) => {
                        show_success!("Imported file: {}", file_name);
                        all_data.refetch();
                    }
                    Err(e) => {
                        show_error!("Failed to import file {}: {}", file_name, e);
                    }
                }
            }

            loading.set(false);
        });
    };

    let new_contest_name = RwSignal::new(String::new());
    let contest_loading = RwSignal::new(false);

    let do_create_contest = move || {
        spawn_local_scoped(async move {
            let name = new_contest_name.get_untracked().trim().to_string();
            if name.is_empty() {
                show_error!("Please enter a contest name.");
                return;
            }

            contest_loading.set(true);
            let payload = CreateContestRequest { name };
            match api_post("/api/admin/create_contest", &payload).await {
                Ok(()) => {
                    show_success!("Created contest: {}", payload.name);
                    new_contest_name.set(String::new());
                    all_data.refetch();
                }
                Err(e) => {
                    show_error!("Failed to create contest: {e}");
                }
            }
            contest_loading.set(false);
        });
    };

    view! {
        <div class="flex flex-col gap-8">
            <div class="flex flex-col md:flex-row gap-8 items-start justify-center">
                <Card title="Import Task" class="max-w-lg w-full">
                    {move || match all_data.get() {
                        Some(Some(all)) => {
                            view! {
                                <form
                                    class="flex flex-col gap-4"
                                    on:submit=move |ev| {
                                        ev.prevent_default();
                                        do_import()
                                    }
                                >
                                    <fieldset class="fieldset w-full">
                                        <legend class="fieldset-legend">"Select Contest"</legend>
                                        <select
                                            class="select select-bordered w-full"
                                            required=true
                                            on:change=move |ev| {
                                                contest_id_signal.set(event_target_value(&ev));
                                            }
                                        >
                                            <option
                                                value=""
                                                disabled
                                                selected=move || contest_id_signal.get().is_empty()
                                            >
                                                "Choose a contest"
                                            </option>
                                            <For
                                                each=move || all.contests.clone()
                                                key=|c| c.contest.id
                                                let:c
                                            >
                                                <option value=c.contest.id>{c.contest.name}</option>
                                            </For>
                                        </select>
                                    </fieldset>

                                    <label class="label cursor-pointer justify-start gap-3">
                                        <input
                                            type="checkbox"
                                            class="checkbox checkbox-primary"
                                            checked=update_signal
                                            on:change=move |ev| {
                                                update_signal.set(event_target_checked(&ev));
                                            }
                                        />
                                        <span>"Update existing tasks"</span>
                                    </label>

                                    <fieldset class="fieldset w-full">
                                        <legend class="fieldset-legend whitespace-normal break-words">
                                            <span>
                                                "Task ZIP files ("
                                                <code class="text-primary break-all sm:break-normal">
                                                    "task-maker-tools export-booklet"
                                                </code> ")"
                                            </span>
                                        </legend>
                                        <input
                                            type="file"
                                            class="file-input file-input-bordered w-full"
                                            accept="application/zip"
                                            multiple=true
                                            required=true
                                            node_ref=input_ref
                                        />
                                    </fieldset>

                                    <div class="card-actions justify-end mt-4">
                                        <button
                                            type="submit"
                                            class="btn btn-primary w-full"
                                            disabled=loading
                                        >
                                            {move || {
                                                if loading.get() {
                                                    view! {
                                                        <span class="loading loading-spinner loading-xs"></span>
                                                        "Importing..."
                                                    }
                                                        .into_any()
                                                } else {
                                                    view! { "Import" }.into_any()
                                                }
                                            }}
                                        </button>
                                    </div>
                                </form>
                            }
                                .into_any()
                        }
                        Some(None) => {
                            view! {
                                <LoadError
                                    message="Failed to load contests."
                                    on_retry=Callback::new(move |_| all_data.refetch())
                                />
                            }
                                .into_any()
                        }
                        None => view! { <LoadingState message="Loading contests..." /> }.into_any(),
                    }}
                </Card>

                <Card title="Create Contest Day" class="max-w-lg w-full">
                    <form
                        class="flex flex-col gap-4"
                        on:submit=move |ev| {
                            ev.prevent_default();
                            do_create_contest()
                        }
                    >
                        <fieldset class="fieldset w-full">
                            <legend class="fieldset-legend">"Contest Name"</legend>
                            <input
                                type="text"
                                class="input input-bordered w-full"
                                placeholder="e.g. Day 1"
                                required=true
                                prop:value=new_contest_name
                                on:input=move |ev| {
                                    new_contest_name.set(event_target_value(&ev));
                                }
                            />
                        </fieldset>
                        <div class="card-actions justify-end mt-4">
                            <button
                                type="submit"
                                class="btn btn-primary w-full"
                                disabled=contest_loading
                            >
                                {move || {
                                    if contest_loading.get() {
                                        view! {
                                            <span class="loading loading-spinner loading-xs"></span>
                                            "Creating..."
                                        }
                                            .into_any()
                                    } else {
                                        view! { "Create" }.into_any()
                                    }
                                }}
                            </button>
                        </div>
                    </form>
                </Card>
            </div>

            <div class="w-full">
                <h2 class="text-2xl font-bold mb-4">"Tasks"</h2>
                <div class="flex flex-col gap-8">
                    {move || match all_data.get() {
                        Some(Some(all)) => {
                            let contests_empty = all.contests.is_empty();
                            view! {
                                <Show when=move || contests_empty>
                                    <div class="card bg-base-100 border border-base-300">
                                        <div class="card-body text-center opacity-60 italic">
                                            "No contests created yet."
                                        </div>
                                    </div>
                                </Show>
                                <For each=move || all.contests.clone() key=|c| c.contest.id let:c>
                                    {
                                        let tasks_empty = c.tasks.is_empty();
                                        view! {
                                            <Card header=view! {
                                                <div class="flex justify-between items-center border-b border-base-300 pb-2 mb-4">
                                                    <h3 class="card-title text-lg">
                                                        "Contest: " {c.contest.name}
                                                    </h3>
                                                    <a
                                                        class="btn btn-outline btn-sm"
                                                        href=format!(
                                                            "/api/admin/export/translations/{}",
                                                            c.contest.id,
                                                        )
                                                        target="_blank"
                                                    >
                                                        "Export Translations"
                                                    </a>
                                                </div>
                                            }
                                                .into_any()>
                                                <div class="overflow-x-auto">
                                                    <table class="table table-zebra w-full">
                                                        <thead>
                                                            <tr>
                                                                <th>"Task Name"</th>
                                                                <th class="w-32 whitespace-nowrap">"Actions"</th>
                                                            </tr>
                                                        </thead>
                                                        <tbody>
                                                            <For each=move || c.tasks.clone() key=|t| t.id let:t>
                                                                <tr>
                                                                    <td>{t.name}</td>
                                                                    <td class="whitespace-nowrap">
                                                                        <A
                                                                            href=format!("/admin/task/{}/edit", t.id)
                                                                            attr:class="btn btn-secondary btn-sm"
                                                                        >
                                                                            "Edit Files"
                                                                        </A>
                                                                    </td>
                                                                </tr>
                                                            </For>
                                                            <EmptyRow
                                                                when=move || tasks_empty
                                                                message="No tasks imported for this contest yet."
                                                                colspan="2"
                                                            />
                                                        </tbody>
                                                    </table>
                                                </div>
                                            </Card>
                                        }
                                    }
                                </For>
                            }
                                .into_any()
                        }
                        Some(None) => {
                            view! {
                                <div class="card bg-base-100 border border-base-300">
                                    <LoadError
                                        message="Failed to load tasks."
                                        on_retry=Callback::new(move |_| all_data.refetch())
                                    />
                                </div>
                            }
                                .into_any()
                        }
                        None => view! { <LoadingState message="Loading tasks..." /> }.into_any(),
                    }}
                </div>
            </div>
        </div>
    }
}

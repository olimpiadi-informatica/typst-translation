use common::admin::{
    AddUserLanguageRequest, AdminUserOverview, AdminUserOverviewResponse, ImpersonateUserRequest,
    ImportUsersRequest, SetAllBudgetsRequest, SetBudgetRequest,
    ToggleUserContestFinalizationRequest, UpdateContestantRequest, UpdatePasswordsJsonlRequest,
};
use common::contest::Contest;
use js_sys::Uint8Array;
use leptos::either::Either;
use leptos::prelude::*;
use leptos::task::spawn_local_scoped;
use leptos::{ev, html};
use leptos_router::components::A;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::HtmlInputElement;

use crate::api_wrapper::{api_get, api_post};
use crate::user::ExtUserContext;
use crate::util::{Card, EmptyRow, Icon, LoadError, LoadingState};
use crate::{show_error, show_success};

#[component]
pub fn AdminUsersPage() -> impl IntoView {
    let user_context = expect_context::<ExtUserContext>();
    let users_resource = LocalResource::new(|| async {
        match api_get::<AdminUserOverviewResponse>("/api/admin/users/overview").await {
            Ok(data) => Some(data),
            Err(e) => {
                show_error!("Failed to fetch users: {e}");
                None
            }
        }
    });

    let (jsonl_content, set_jsonl_content) = signal(String::new());
    let (all_budgets_val, set_all_budgets_val) = signal("1.00".to_string());

    let do_update_passwords = move |_| {
        let jsonl = jsonl_content.get();
        if jsonl.is_empty() {
            return;
        }
        spawn_local_scoped(async move {
            match api_post(
                "/api/admin/users/update_passwords",
                &UpdatePasswordsJsonlRequest {
                    jsonl_content: jsonl,
                },
            )
            .await
            {
                Ok(()) => {
                    show_success!("Passwords updated.");
                    users_resource.refetch();
                    if user_context.is_impersonating_untracked() {
                        user_context.refresh();
                    }
                    set_jsonl_content.set(String::new());
                }
                Err(e) => {
                    show_error!("Update failed: {e}");
                }
            }
        });
    };

    let set_all_budgets = move |_| {
        let budget_usd: f64 = all_budgets_val.get().parse().unwrap_or(0.0);
        let new_budget = (budget_usd * 1e9) as i64;
        spawn_local_scoped(async move {
            match api_post(
                "/api/admin/users/set_all_budgets",
                &SetAllBudgetsRequest { new_budget },
            )
            .await
            {
                Ok(()) => {
                    show_success!("Updated budget for all users.");
                    users_resource.refetch();
                }
                Err(e) => {
                    show_error!("Failed to set all budgets: {e}");
                }
            }
        });
    };

    let on_file_change = move |ev: ev::Event| {
        let target = ev.target().unwrap().dyn_into::<HtmlInputElement>().unwrap();
        let files = target.files().unwrap();
        if let Some(file) = files.get(0) {
            spawn_local_scoped(async move {
                let bytes: Uint8Array =
                    JsFuture::from(file.bytes()).await.unwrap().unchecked_into();
                let content = String::from_utf8(bytes.to_vec()).unwrap();
                set_jsonl_content.set(content);
            });
        }
    };

    let bulk_import_input_ref: NodeRef<html::Input> = NodeRef::new();
    let bulk_import_loading = RwSignal::new(false);

    let do_bulk_import = move || {
        spawn_local_scoped(async move {
            bulk_import_loading.set(true);
            let files = bulk_import_input_ref
                .get_untracked()
                .and_then(|input| input.files())
                .expect("No files selected");

            if let Some(file) = files.get(0) {
                let bytes: Uint8Array =
                    JsFuture::from(file.bytes()).await.unwrap().unchecked_into();
                let jsonl_content = String::from_utf8(bytes.to_vec()).unwrap();

                let payload = ImportUsersRequest { jsonl_content };
                match api_post("/api/admin/users/import", &payload).await {
                    Ok(()) => {
                        show_success!("Bulk import successful!");
                        users_resource.refetch();
                    }
                    Err(e) => {
                        show_error!("Bulk import failed: {e}");
                    }
                }
            }
            bulk_import_loading.set(false);
        });
    };

    view! {
        <div class="flex flex-col gap-8">
            <div class="grid grid-cols-1 lg:grid-cols-3 gap-6">
                <Card title="Update Passwords (JSONL)">
                    <div class="flex flex-col gap-4">
                        <p class="text-sm opacity-70">
                            "Format: {\"username\": \"...\", \"password\": \"...\"}"
                        </p>
                        <div class="flex gap-4 items-center">
                            <div class="join w-full">
                                <input
                                    type="file"
                                    class="file-input file-input-bordered min-w-0 flex-1 join-item"
                                    on:change=on_file_change
                                />
                                <button
                                    class="btn btn-primary join-item shrink-0"
                                    disabled=move || jsonl_content.get().is_empty()
                                    on:click=do_update_passwords
                                >
                                    "Update"
                                </button>
                            </div>
                        </div>
                    </div>
                </Card>

                <Card title="Bulk Import Users (JSONL)">
                    <div class="flex flex-col gap-4">
                        <div class="text-xs space-y-2 opacity-80">
                            <p>"Import countries, their languages, and contestants in bulk."</p>
                            <ul class="list-disc list-inside space-y-1">
                                <li>"One JSON object per line"</li>
                                <li>
                                    <code class="text-primary">"username"</code>
                                    ": unique country login"
                                </li>
                                <li>
                                    <code class="text-primary">"languages"</code>
                                    ": array of codes (e.g. \"it_IT\", \"it_CH\")"
                                </li>
                                <li>
                                    <code class="text-primary">"contestants"</code>
                                    ": array of objects with \"name\", \"code\", and optional \"online_bit\" (boolean)"
                                </li>
                            </ul>
                        </div>
                        <div class="flex gap-4 items-center">
                            <div class="join w-full">
                                <input
                                    type="file"
                                    class="file-input file-input-bordered min-w-0 flex-1 join-item"
                                    accept=".jsonl"
                                    node_ref=bulk_import_input_ref
                                />
                                <button
                                    class="btn btn-primary join-item shrink-0"
                                    on:click=move |_| do_bulk_import()
                                    disabled=bulk_import_loading
                                >
                                    {move || {
                                        if bulk_import_loading.get() {
                                            view! {
                                                <span class="loading loading-spinner loading-xs"></span>
                                            }
                                                .into_any()
                                        } else {
                                            view! { "Import" }.into_any()
                                        }
                                    }}
                                </button>
                            </div>
                        </div>
                    </div>
                </Card>

                <Card title="Set Everyone's Budget">
                    <div class="flex flex-col gap-4">
                        <p class="text-sm opacity-70">
                            "Set the translation budget for ALL users."
                        </p>
                        <div class="flex gap-4 items-center">
                            <div class="join w-full max-w-xs">
                                <span class="join-item btn btn-disabled shrink-0">"$"</span>
                                <input
                                    type="text"
                                    class="input input-bordered join-item min-w-0 flex-1"
                                    on:input=move |ev| {
                                        set_all_budgets_val.set(event_target_value(&ev))
                                    }
                                    prop:value=all_budgets_val
                                />
                                <button
                                    class="btn btn-primary join-item shrink-0"
                                    on:click=set_all_budgets
                                >
                                    "Set"
                                </button>
                            </div>
                        </div>
                    </div>
                </Card>
            </div>

            <Card header=view! {
                <div class="flex flex-wrap justify-between items-center gap-2 mb-4">
                    <h2 class="card-title">"Users Overview"</h2>
                    <Show when=move || user_context.get_user().is_some()>
                        <div class="flex items-center gap-2">
                            <span class="text-sm opacity-70">"Impersonating:"</span>
                            <code class="bg-base-200 px-2 py-0.5 rounded text-sm">
                                {move || {
                                    user_context.get_user().map(|u| u.username).unwrap_or_default()
                                }}
                            </code>
                            <A href="/" attr:class="btn btn-outline btn-xs">
                                "Open Home"
                            </A>
                        </div>
                    </Show>
                </div>
            }
                .into_any()>
                {move || match users_resource.get() {
                    None => view! { <LoadingState message="Loading users..." /> }.into_any(),
                    Some(None) => {
                        view! {
                            <LoadError
                                message="Failed to load users."
                                on_retry=Callback::new(move |_| users_resource.refetch())
                            />
                        }
                            .into_any()
                    }
                    Some(Some(_)) => {
                        view! {
                            <div class="overflow-x-auto">
                                <table class="table w-full">
                                    <thead>
                                        <tr>
                                            <th class="w-16"></th>
                                            <th>"ID"</th>
                                            <th>"Username"</th>
                                            <th>"Password"</th>
                                            <th>"Budget"</th>
                                            <th>"Languages"</th>
                                            <For
                                                each=move || {
                                                    users_resource
                                                        .get()
                                                        .flatten()
                                                        .map(|r| r.contests)
                                                        .unwrap_or_default()
                                                }
                                                key=|contest| contest.id
                                                let(contest)
                                            >
                                                <th class="min-w-32 text-center">{contest.name}</th>
                                            </For>
                                            <th class="w-28">"Actions"</th>
                                        </tr>
                                    </thead>
                                    <tbody>
                                        <For
                                            each=move || {
                                                users_resource
                                                    .get()
                                                    .flatten()
                                                    .map(|r| r.users)
                                                    .unwrap_or_default()
                                            }
                                            key=|u| u.user.id
                                            let(overview)
                                        >
                                            <UserRow
                                                user_id=overview.user.id
                                                users_resource
                                                contests=move || {
                                                    users_resource
                                                        .get()
                                                        .flatten()
                                                        .map(|r| r.contests)
                                                        .unwrap_or_default()
                                                }
                                                refetch=move || {
                                                    users_resource.refetch();
                                                }
                                            />
                                        </For>
                                        <EmptyRow
                                            when=move || {
                                                users_resource
                                                    .get()
                                                    .flatten()
                                                    .is_none_or(|r| r.users.is_empty())
                                            }
                                            message="No users found."
                                        />
                                    </tbody>
                                </table>
                            </div>
                        }
                            .into_any()
                    }
                }}
            </Card>
        </div>
    }
}

#[component]
fn UserRow(
    user_id: i64,
    users_resource: LocalResource<Option<AdminUserOverviewResponse>>,
    contests: impl Fn() -> Vec<Contest> + Copy + Send + 'static,
    refetch: impl Fn() + Copy + Send + 'static,
) -> impl IntoView {
    let user_context = expect_context::<ExtUserContext>();
    let overview = Memo::new(move |_| {
        users_resource
            .get()
            .flatten()
            .and_then(|r| r.users.into_iter().find(|u| u.user.id == user_id))
            .unwrap_or_default()
    });
    let (new_lang_code, set_new_lang_code) = signal(String::new());
    let (new_budget_val, set_new_budget_val) = signal(format!(
        "{:.2}",
        (overview.get_untracked().user.automatic_translation_budget as f64) / 1e9
    ));
    Effect::new(move |_| {
        let budget = overview.get().user.automatic_translation_budget as f64;
        set_new_budget_val.set(format!("{:.2}", budget / 1e9));
    });
    let (expanded, set_expanded) = signal(false);
    let contest_status_loading = RwSignal::new(None::<i64>);

    let set_budget = move |_| {
        let budget_usd: f64 = new_budget_val.get().parse().unwrap_or(0.0);
        let new_budget = (budget_usd * 1e9) as i64;
        spawn_local_scoped(async move {
            match api_post(
                "/api/admin/users/set_budget",
                &SetBudgetRequest {
                    user_id,
                    new_budget,
                },
            )
            .await
            {
                Ok(()) => {
                    show_success!("Budget updated.");
                    refetch();
                }
                Err(e) => {
                    show_error!("Failed to set budget: {e}");
                }
            }
        });
    };

    let add_language = move |_| {
        let code = new_lang_code.get();
        if code.is_empty() {
            return;
        }
        spawn_local_scoped(async move {
            match api_post(
                "/api/admin/users/add_language",
                &AddUserLanguageRequest {
                    user_id,
                    language_code: code,
                },
            )
            .await
            {
                Ok(()) => {
                    show_success!("Language added.");
                    refetch();
                    set_new_lang_code.set(String::new());
                }
                Err(e) => {
                    show_error!("Add language failed: {e}");
                }
            }
        });
    };

    let budget_dollars = move || (overview.get().user.automatic_translation_budget as f64) / 1e9;
    let used_dollars = move || (overview.get().user.tokens_used as f64) / 1e9;
    let contest_statuses = Signal::derive(move || {
        overview
            .get()
            .contest_statuses
            .into_iter()
            .map(|status| (status.contest_id, status))
            .collect::<std::collections::HashMap<_, _>>()
    });

    let impersonate_user = move |_| {
        spawn_local_scoped(async move {
            match api_post(
                "/api/admin/users/impersonate",
                &ImpersonateUserRequest { user_id },
            )
            .await
            {
                Ok(()) => {
                    user_context.refresh();
                    show_success!("Now impersonating this user.");
                }
                Err(e) => {
                    show_error!("Failed to impersonate user: {e}");
                }
            }
        });
    };

    let toggle_finalized = move |contest_id: i64, finalized: bool| {
        contest_status_loading.set(Some(contest_id));
        spawn_local_scoped(async move {
            match api_post(
                "/api/admin/users/toggle_contest_finalization",
                &ToggleUserContestFinalizationRequest {
                    user_id,
                    contest_id,
                    finalized,
                },
            )
            .await
            {
                Ok(()) => {
                    show_success!("Contest status updated.");
                    refetch();
                }
                Err(e) => {
                    show_error!("Failed to update contest status: {e}");
                }
            }
            contest_status_loading.set(None);
        });
    };

    view! {
        <tr class="hover:bg-base-200 transition-colors">
            <td>
                <button
                    class="btn btn-ghost btn-xs"
                    aria-label=move || {
                        if expanded.get() { "Collapse contestants" } else { "Expand contestants" }
                    }
                    on:click=move |_| set_expanded.update(|e| *e = !*e)
                >
                    {move || {
                        if expanded.get() {
                            view! { <Icon icon=icondata::AiCaretDownOutlined /> }.into_any()
                        } else {
                            view! { <Icon icon=icondata::AiCaretRightOutlined /> }.into_any()
                        }
                    }}
                </button>
            </td>
            <td>{user_id}</td>
            <td class="font-mono text-xs">{move || overview.get().user.username}</td>
            <td class="font-mono text-xs">{move || overview.get().user.password}</td>
            <td>
                <div class="flex flex-col gap-1">
                    <div class="text-[10px] flex justify-between">
                        <span>"Rem: $" {move || format!("{:.2}", budget_dollars())}</span>
                        <span class="opacity-50">
                            "Used: $" {move || format!("{:.2}", used_dollars())}
                        </span>
                    </div>
                    <div class="join">
                        <input
                            type="text"
                            class="input input-bordered input-sm w-24 join-item"
                            on:input=move |ev| set_new_budget_val.set(event_target_value(&ev))
                            prop:value=new_budget_val
                        />
                        <button class="btn btn-primary btn-sm join-item" on:click=set_budget>
                            "Set"
                        </button>
                    </div>
                </div>
            </td>
            <td>
                <div class="flex flex-wrap gap-1 max-w-xs">
                    <For each=move || overview.get().languages key=|l| l.id let(l)>
                        <div class="badge badge-outline badge-sm">{l.code}</div>
                    </For>
                </div>
                <div class="mt-2 flex gap-1">
                    <input
                        type="text"
                        placeholder="code"
                        class="input input-bordered input-sm w-20"
                        on:input=move |ev| set_new_lang_code.set(event_target_value(&ev))
                        prop:value=new_lang_code
                    />
                    <button
                        class="btn btn-sm btn-ghost"
                        aria-label="Add language"
                        title="Add language"
                        on:click=add_language
                    >
                        <Icon icon=icondata::AiPlusOutlined />
                    </button>
                </div>
            </td>
            <For each=move || contests() key=|contest| contest.id let(contest)>
                {
                    let status = Signal::derive(move || {
                        contest_statuses
                            .get()
                            .get(&contest.id)
                            .map(|status| status.finalized_translations)
                    });
                    let is_loading = Signal::derive(move || {
                        contest_status_loading.get() == Some(contest.id)
                    });
                    let contest_id = contest.id;
                    view! {
                        <td class="text-center">
                            <button
                                class=move || {
                                    if status.get().unwrap_or(false) {
                                        "btn btn-warning btn-xs"
                                    } else {
                                        "btn btn-success btn-xs"
                                    }
                                }
                                disabled=is_loading
                                on:click=move |_| {
                                    let finalized = !status.get().unwrap_or(false);
                                    toggle_finalized(contest_id, finalized);
                                }
                            >
                                {move || {
                                    if is_loading.get() {
                                        "Updating..."
                                    } else if status.get().unwrap_or(false) {
                                        "Unfinalize"
                                    } else {
                                        "Finalize"
                                    }
                                }}
                            </button>
                        </td>
                    }
                }
            </For>
            <td>
                <button class="btn btn-secondary btn-sm w-full" on:click=impersonate_user>
                    "Impersonate"
                </button>
            </td>
        </tr>
        {move || {
            if expanded.get() {
                Either::Left(
                    view! {
                        <tr class="bg-base-200/50">
                            <td colspan="100%" class="p-4">
                                <div class="flex flex-col gap-4 max-w-5xl mx-auto">
                                    <div class="flex justify-between items-center">
                                        <h4 class="font-bold text-sm">"Contestants Management"</h4>
                                    </div>
                                    <div class="overflow-x-auto bg-base-100 rounded-lg border border-base-300 shadow-inner">
                                        <table class="table table-sm w-full">
                                            <thead>
                                                <tr>
                                                    <th class="w-24">"Code"</th>
                                                    <th>"Name"</th>
                                                    <th class="w-32">"Online"</th>
                                                    <th class="w-20">"Action"</th>
                                                </tr>
                                            </thead>
                                            <tbody>
                                                <For
                                                    each=move || overview.get().contestants
                                                    key=|c| c.id
                                                    let(c)
                                                >
                                                    <ContestantRow contestant_id=c.id overview refetch />
                                                </For>
                                                <EmptyRow
                                                    when=move || overview.get().contestants.is_empty()
                                                    message="No contestants found for this user."
                                                    colspan="4"
                                                />
                                            </tbody>
                                        </table>
                                    </div>
                                </div>
                            </td>
                        </tr>
                    },
                )
            } else {
                Either::Right(())
            }
        }}
    }
}

#[component]
fn ContestantRow(
    contestant_id: i64,
    overview: Memo<AdminUserOverview>,
    refetch: impl Fn() + Copy + Send + 'static,
) -> impl IntoView {
    let contestant = Memo::new(move |_| {
        overview
            .get()
            .contestants
            .into_iter()
            .find(|c| c.id == contestant_id)
    });
    let initial = contestant.get_untracked();
    let (code, set_code) = signal(initial.as_ref().map(|c| c.code.clone()).unwrap_or_default());
    let (name, set_name) = signal(initial.as_ref().map(|c| c.name.clone()).unwrap_or_default());
    let (online, set_online) = signal(initial.as_ref().is_some_and(|c| c.online_bit));

    Effect::new(move |_| {
        if let Some(c) = contestant.get() {
            set_code.set(c.code);
            set_name.set(c.name);
            set_online.set(c.online_bit);
        }
    });

    let (loading, set_loading) = signal(false);

    let do_update = move |_| {
        let payload = UpdateContestantRequest {
            id: contestant_id,
            code: code.get(),
            name: name.get(),
            online_bit: online.get(),
        };
        set_loading.set(true);
        spawn_local_scoped(async move {
            match api_post("/api/admin/contestant/update", &payload).await {
                Ok(()) => {
                    show_success!("Contestant updated.");
                    refetch();
                }
                Err(e) => {
                    show_error!("Failed to update contestant: {e}");
                }
            }
            set_loading.set(false);
        });
    };

    view! {
        <tr class="hover:bg-base-200 transition-colors">
            <td>
                <input
                    type="text"
                    class="input input-bordered input-sm w-full font-mono"
                    on:input=move |ev| set_code.set(event_target_value(&ev))
                    prop:value=code
                />
            </td>
            <td>
                <input
                    type="text"
                    class="input input-bordered input-sm w-full"
                    on:input=move |ev| set_name.set(event_target_value(&ev))
                    prop:value=name
                />
            </td>
            <td>
                <label class="label cursor-pointer justify-start gap-2 py-0">
                    <input
                        type="checkbox"
                        class="checkbox checkbox-primary checkbox-sm"
                        checked=online
                        on:change=move |ev| set_online.set(event_target_checked(&ev))
                    />
                    <span class="label-text-alt opacity-70">"Online"</span>
                </label>
            </td>
            <td>
                <button class="btn btn-primary btn-sm w-full" on:click=do_update disabled=loading>
                    {move || if loading.get() { "..." } else { "Save" }}
                </button>
            </td>
        </tr>
    }
}

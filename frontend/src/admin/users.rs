use std::collections::{HashMap, HashSet};

use common::admin::{
    AddUserLanguageRequest, AdminUserOverview, AdminUserOverviewResponse, ImpersonateUserRequest,
    ImportUsersRequest, SetAllBudgetsRequest, SetBudgetRequest,
    ToggleUserContestFinalizationRequest, UpdateContestantRequest, UpdatePasswordsJsonlRequest,
};
use js_sys::Uint8Array;
use leptos::either::{Either, EitherOf3};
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

fn parse_budget_nanodollars(s: &str) -> Result<i64, &'static str> {
    let budget_usd: f64 = s.trim().parse().map_err(|_| "Invalid budget amount.")?;
    if !budget_usd.is_finite() || !(0.0..=1_000_000.0).contains(&budget_usd) {
        return Err("Budget must be between 0 and 1,000,000.");
    }
    Ok((budget_usd * 1e9).round() as i64)
}

async fn read_file_utf8(file: web_sys::File) -> Result<String, String> {
    let js_val = JsFuture::from(file.bytes())
        .await
        .map_err(|e| format!("Failed to read file: {e:?}"))?;
    let bytes: Uint8Array = js_val.unchecked_into();
    String::from_utf8(bytes.to_vec()).map_err(|e| format!("File is not valid UTF-8: {e}"))
}

#[component]
pub fn AdminUsersPage() -> impl IntoView {
    let user_context = expect_context::<ExtUserContext>();
    let latest_overview = RwSignal::new(None::<AdminUserOverviewResponse>);
    let users_resource = LocalResource::new(move || async move {
        match api_get::<AdminUserOverviewResponse>("/api/admin/users/overview").await {
            Ok(data) => Some(data),
            Err(e) => {
                if !latest_overview.is_disposed() {
                    show_error!("Failed to fetch users: {e}");
                }
                None
            }
        }
    });
    Effect::new(move |_| {
        if let Some(Some(data)) = users_resource.get() {
            latest_overview.set(Some(data));
        }
    });

    let password_input_ref: NodeRef<html::Input> = NodeRef::new();
    let has_password_file = RwSignal::new(false);
    let updating_passwords = RwSignal::new(false);

    let (all_budgets_val, set_all_budgets_val) = signal("1.00".to_string());
    let setting_all_budgets = RwSignal::new(false);

    let clear_password_input = move || {
        let _ = has_password_file.try_set(false);
        if let Some(input) = password_input_ref.try_get_untracked().flatten() {
            input.set_value("");
        }
    };

    let do_update_passwords = move |_| {
        if updating_passwords.get_untracked() {
            return;
        }
        let Some(file) = password_input_ref
            .get_untracked()
            .and_then(|input| input.files())
            .and_then(|files| files.get(0))
        else {
            show_error!("Please select a JSONL file to upload.");
            clear_password_input();
            return;
        };
        updating_passwords.set(true);
        spawn_local_scoped(async move {
            let jsonl_res = read_file_utf8(file).await;
            if updating_passwords.is_disposed() {
                return;
            }
            let jsonl = match jsonl_res {
                Ok(content) if !content.trim().is_empty() => content,
                Ok(_) => {
                    show_error!("Selected JSONL file is empty.");
                    clear_password_input();
                    let _ = updating_passwords.try_set(false);
                    return;
                }
                Err(e) => {
                    show_error!("{e}");
                    clear_password_input();
                    let _ = updating_passwords.try_set(false);
                    return;
                }
            };
            let res = api_post(
                "/api/admin/users/update_passwords",
                &UpdatePasswordsJsonlRequest {
                    jsonl_content: jsonl,
                },
            )
            .await;
            if updating_passwords.is_disposed() {
                return;
            }
            match res {
                Ok(()) => {
                    show_success!("Passwords updated.");
                    users_resource.refetch();
                    user_context.refresh();
                }
                Err(e) => {
                    show_error!("Update failed: {e}");
                }
            }
            clear_password_input();
            let _ = updating_passwords.try_set(false);
        });
    };

    let set_all_budgets = move |_| {
        if setting_all_budgets.get_untracked() {
            return;
        }
        let new_budget = match parse_budget_nanodollars(&all_budgets_val.get_untracked()) {
            Ok(budget) => budget,
            Err(msg) => {
                show_error!("{msg}");
                return;
            }
        };
        setting_all_budgets.set(true);
        spawn_local_scoped(async move {
            let res = api_post(
                "/api/admin/users/set_all_budgets",
                &SetAllBudgetsRequest { new_budget },
            )
            .await;
            if setting_all_budgets.is_disposed() {
                return;
            }
            match res {
                Ok(()) => {
                    show_success!("Updated budget for all users.");
                    users_resource.refetch();
                }
                Err(e) => {
                    show_error!("Failed to set all budgets: {e}");
                }
            }
            let _ = setting_all_budgets.try_set(false);
        });
    };

    let on_file_change = move |ev: ev::Event| {
        let has_file = ev
            .target()
            .and_then(|t| t.dyn_into::<HtmlInputElement>().ok())
            .and_then(|input| input.files())
            .is_some_and(|files| files.length() > 0);
        has_password_file.set(has_file);
    };

    let bulk_import_input_ref: NodeRef<html::Input> = NodeRef::new();
    let bulk_import_loading = RwSignal::new(false);
    let has_bulk_import_file = RwSignal::new(false);

    let on_bulk_import_file_change = move |ev: ev::Event| {
        let has_file = ev
            .target()
            .and_then(|t| t.dyn_into::<HtmlInputElement>().ok())
            .and_then(|input| input.files())
            .is_some_and(|files| files.length() > 0);
        has_bulk_import_file.set(has_file);
    };

    let do_bulk_import = move || {
        if bulk_import_loading.get_untracked() {
            return;
        }
        let Some(file) = bulk_import_input_ref
            .get_untracked()
            .and_then(|input| input.files())
            .and_then(|files| files.get(0))
        else {
            show_error!("Please select a JSONL file to import.");
            return;
        };
        bulk_import_loading.set(true);
        spawn_local_scoped(async move {
            let jsonl_res = read_file_utf8(file).await;
            if bulk_import_loading.is_disposed() {
                return;
            }
            let jsonl_content = match jsonl_res {
                Ok(content) => content,
                Err(e) => {
                    show_error!("{e}");
                    let _ = bulk_import_loading.try_set(false);
                    return;
                }
            };
            let payload = ImportUsersRequest { jsonl_content };
            let res = api_post("/api/admin/users/import", &payload).await;
            if bulk_import_loading.is_disposed() {
                return;
            }
            match res {
                Ok(()) => {
                    show_success!("Bulk import successful!");
                    users_resource.refetch();
                    if let Some(input) = bulk_import_input_ref.try_get_untracked().flatten() {
                        input.set_value("");
                    }
                    let _ = has_bulk_import_file.try_set(false);
                }
                Err(e) => {
                    show_error!("Bulk import failed: {e}");
                }
            }
            let _ = bulk_import_loading.try_set(false);
        });
    };

    let has_data = Memo::new(move |_| latest_overview.with(Option::is_some));
    let contest_ids = Memo::new(move |_| {
        latest_overview.with(|res| {
            res.as_ref()
                .map(|r| r.contests.iter().map(|c| c.id).collect::<Vec<_>>())
                .unwrap_or_default()
        })
    });
    let user_ids = Memo::new(move |_| {
        latest_overview.with(|res| {
            res.as_ref()
                .map(|r| r.users.iter().map(|u| u.user.id).collect::<Vec<_>>())
                .unwrap_or_default()
        })
    });

    let refetch = Callback::new(move |()| {
        users_resource.refetch();
    });
    let impersonating = RwSignal::new(false);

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
                                    node_ref=password_input_ref
                                    class="file-input file-input-bordered min-w-0 flex-1 join-item"
                                    disabled=updating_passwords
                                    on:change=on_file_change
                                />
                                <button
                                    class="btn btn-primary join-item shrink-0"
                                    disabled=move || {
                                        !has_password_file.get() || updating_passwords.get()
                                    }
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
                                    disabled=bulk_import_loading
                                    node_ref=bulk_import_input_ref
                                    on:change=on_bulk_import_file_change
                                />
                                <button
                                    class="btn btn-primary join-item shrink-0"
                                    on:click=move |_| do_bulk_import()
                                    disabled=move || {
                                        !has_bulk_import_file.get() || bulk_import_loading.get()
                                    }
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
                                    disabled=setting_all_budgets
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
                {move || {
                    if has_data.get() {
                        EitherOf3::A(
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
                                                    each=move || contest_ids.get()
                                                    key=|id| *id
                                                    let:contest_id
                                                >
                                                    <th class="min-w-32 text-center">
                                                        {move || {
                                                            latest_overview
                                                                .with(|res| {
                                                                    res.as_ref()
                                                                        .and_then(|r| {
                                                                            r.contests
                                                                                .iter()
                                                                                .find(|c| c.id == contest_id)
                                                                                .map(|c| c.name.clone())
                                                                        })
                                                                        .unwrap_or_default()
                                                                })
                                                        }}
                                                    </th>
                                                </For>
                                                <th class="w-28">"Actions"</th>
                                            </tr>
                                        </thead>
                                        <tbody>
                                            <For each=move || user_ids.get() key=|id| *id let:user_id>
                                                <UserRow
                                                    user_id
                                                    latest_overview
                                                    contest_ids
                                                    impersonating
                                                    refetch
                                                />
                                            </For>
                                            <EmptyRow
                                                when=move || user_ids.with(Vec::is_empty)
                                                message="No users found."
                                            />
                                        </tbody>
                                    </table>
                                </div>
                            },
                        )
                    } else if matches!(users_resource.get(), Some(None)) {
                        EitherOf3::B(
                            view! {
                                <LoadError
                                    message="Failed to load users."
                                    on_retry=Callback::new(move |_| {
                                        users_resource.set(None);
                                        users_resource.refetch();
                                    })
                                />
                            },
                        )
                    } else {
                        EitherOf3::C(view! { <LoadingState message="Loading users..." /> })
                    }
                }}
            </Card>
        </div>
    }
}

#[component]
fn UserRow(
    user_id: i64,
    latest_overview: RwSignal<Option<AdminUserOverviewResponse>>,
    contest_ids: Memo<Vec<i64>>,
    impersonating: RwSignal<bool>,
    refetch: Callback<()>,
) -> impl IntoView {
    let user_context = expect_context::<ExtUserContext>();
    let overview = Memo::new(move |_| {
        latest_overview.with(|res| {
            res.as_ref()
                .and_then(|r| r.users.iter().find(|u| u.user.id == user_id))
                .cloned()
                .unwrap_or_default()
        })
    });
    let server_budget = Memo::new(move |_| overview.with(|o| o.user.automatic_translation_budget));

    let (new_lang_code, set_new_lang_code) = signal(String::new());
    let (new_budget_val, set_new_budget_val) = signal(format!(
        "{:.2}",
        (server_budget.get_untracked() as f64) / 1e9
    ));
    Effect::new(move |prev: Option<i64>| {
        let budget = server_budget.get();
        if prev.is_some_and(|p| p != budget) {
            set_new_budget_val.set(format!("{:.2}", (budget as f64) / 1e9));
        }
        budget
    });

    let (expanded, set_expanded) = signal(false);
    let setting_budget = RwSignal::new(false);
    let adding_language = RwSignal::new(false);
    let contest_status_loading = RwSignal::new(HashSet::<i64>::new());

    let set_budget = move |_| {
        if setting_budget.get_untracked() {
            return;
        }
        let new_budget = match parse_budget_nanodollars(&new_budget_val.get_untracked()) {
            Ok(budget) => budget,
            Err(msg) => {
                show_error!("{msg}");
                return;
            }
        };
        setting_budget.set(true);
        spawn_local_scoped(async move {
            let res = api_post(
                "/api/admin/users/set_budget",
                &SetBudgetRequest {
                    user_id,
                    new_budget,
                },
            )
            .await;
            if setting_budget.is_disposed() {
                return;
            }
            match res {
                Ok(()) => {
                    show_success!("Budget updated.");
                    set_new_budget_val.set(format!("{:.2}", (new_budget as f64) / 1e9));
                    refetch.run(());
                }
                Err(e) => {
                    show_error!("Failed to set budget: {e}");
                }
            }
            let _ = setting_budget.try_set(false);
        });
    };

    let add_language = move |_| {
        if adding_language.get_untracked() {
            return;
        }
        let code = new_lang_code.get_untracked().trim().to_string();
        if code.is_empty() {
            return;
        }
        adding_language.set(true);
        spawn_local_scoped(async move {
            let res = api_post(
                "/api/admin/users/add_language",
                &AddUserLanguageRequest {
                    user_id,
                    language_code: code,
                },
            )
            .await;
            if adding_language.is_disposed() {
                return;
            }
            match res {
                Ok(()) => {
                    show_success!("Language added.");
                    set_new_lang_code.set(String::new());
                    refetch.run(());
                }
                Err(e) => {
                    show_error!("Add language failed: {e}");
                }
            }
            let _ = adding_language.try_set(false);
        });
    };

    let budget_dollars = move || (server_budget.get() as f64) / 1e9;
    let used_dollars = move || (overview.with(|o| o.user.tokens_used) as f64) / 1e9;
    let contest_statuses = Memo::new(move |_| {
        overview.with(|o| {
            o.contest_statuses
                .iter()
                .map(|status| (status.contest_id, status.finalized_translations))
                .collect::<HashMap<i64, bool>>()
        })
    });
    let contestant_ids = Memo::new(move |_| {
        overview.with(|o| o.contestants.iter().map(|c| c.id).collect::<Vec<_>>())
    });

    let impersonate_user = move |_| {
        if impersonating.get_untracked() {
            return;
        }
        impersonating.set(true);
        spawn_local_scoped(async move {
            let res = api_post(
                "/api/admin/users/impersonate",
                &ImpersonateUserRequest { user_id },
            )
            .await;
            if impersonating.is_disposed() {
                return;
            }
            match res {
                Ok(()) => {
                    crate::session_token::clear_session_token();
                    user_context.refresh_async().await;
                    if impersonating.is_disposed() {
                        return;
                    }
                    show_success!("Now impersonating this user.");
                }
                Err(e) => {
                    show_error!("Failed to impersonate user: {e}");
                }
            }
            let _ = impersonating.try_set(false);
        });
    };

    let toggle_finalized = move |contest_id: i64, finalized: bool| {
        if contest_status_loading.with_untracked(|s| s.contains(&contest_id)) {
            return;
        }
        contest_status_loading.update(|s| {
            s.insert(contest_id);
        });
        spawn_local_scoped(async move {
            let res = api_post(
                "/api/admin/users/toggle_contest_finalization",
                &ToggleUserContestFinalizationRequest {
                    user_id,
                    contest_id,
                    finalized,
                },
            )
            .await;
            if contest_status_loading.is_disposed() {
                return;
            }
            match res {
                Ok(()) => {
                    show_success!("Contest status updated.");
                    refetch.run(());
                }
                Err(e) => {
                    show_error!("Failed to update contest status: {e}");
                }
            }
            let _ = contest_status_loading.try_update(|s| {
                s.remove(&contest_id);
            });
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
            <td class="font-mono text-xs">{move || overview.with(|o| o.user.username.clone())}</td>
            <td class="font-mono text-xs">{move || overview.with(|o| o.user.password.clone())}</td>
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
                        <button
                            class="btn btn-primary btn-sm join-item"
                            disabled=setting_budget
                            on:click=set_budget
                        >
                            "Set"
                        </button>
                    </div>
                </div>
            </td>
            <td>
                <div class="flex flex-wrap gap-1 max-w-xs">
                    <For
                        each=move || overview.with(|o| o.languages.clone())
                        key=|l| (l.id, l.code.clone())
                        let(l)
                    >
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
                        disabled=adding_language
                        on:click=add_language
                    >
                        <Icon icon=icondata::AiPlusOutlined />
                    </button>
                </div>
            </td>
            <For each=move || contest_ids.get() key=|id| *id let:contest_id>
                {
                    let is_finalized = Signal::derive(move || {
                        contest_statuses.with(|m| m.get(&contest_id).copied().unwrap_or(false))
                    });
                    let is_loading = Signal::derive(move || {
                        contest_status_loading.with(|s| s.contains(&contest_id))
                    });
                    view! {
                        <td class="text-center">
                            <button
                                class=move || {
                                    if is_finalized.get() {
                                        "btn btn-warning btn-xs"
                                    } else {
                                        "btn btn-success btn-xs"
                                    }
                                }
                                disabled=is_loading
                                on:click=move |_| {
                                    toggle_finalized(contest_id, !is_finalized.get_untracked());
                                }
                            >
                                {move || {
                                    if is_loading.get() {
                                        "Updating..."
                                    } else if is_finalized.get() {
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
                <button
                    class="btn btn-secondary btn-sm w-full"
                    disabled=impersonating
                    on:click=impersonate_user
                >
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
                                                    each=move || contestant_ids.get()
                                                    key=|id| *id
                                                    let:contestant_id
                                                >
                                                    <ContestantRow contestant_id overview refetch />
                                                </For>
                                                <EmptyRow
                                                    when=move || contestant_ids.with(Vec::is_empty)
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
    refetch: Callback<()>,
) -> impl IntoView {
    let contestant_fields = Memo::new(move |_| {
        overview.with(|o| {
            o.contestants
                .iter()
                .find(|c| c.id == contestant_id)
                .map(|c| (c.code.clone(), c.name.clone(), c.online_bit))
        })
    });
    let (init_code, init_name, init_online) = contestant_fields.get_untracked().unwrap_or_default();
    let (code, set_code) = signal(init_code);
    let (name, set_name) = signal(init_name);
    let (online, set_online) = signal(init_online);

    Effect::new(move |prev: Option<Option<(String, String, bool)>>| {
        let cur = contestant_fields.get();
        if prev.is_some()
            && prev.as_ref() != Some(&cur)
            && let Some((c, n, o)) = &cur
        {
            set_code.set(c.clone());
            set_name.set(n.clone());
            set_online.set(*o);
        }
        cur
    });

    let (loading, set_loading) = signal(false);

    let do_update = move |_| {
        if loading.get_untracked() {
            return;
        }
        let payload = UpdateContestantRequest {
            id: contestant_id,
            code: code.get_untracked(),
            name: name.get_untracked(),
            online_bit: online.get_untracked(),
        };
        set_loading.set(true);
        spawn_local_scoped(async move {
            let res = api_post("/api/admin/contestant/update", &payload).await;
            if loading.is_disposed() {
                return;
            }
            match res {
                Ok(()) => {
                    show_success!("Contestant updated.");
                    refetch.run(());
                }
                Err(e) => {
                    show_error!("Failed to update contestant: {e}");
                }
            }
            let _ = set_loading.try_set(false);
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
                        prop:checked=online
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

#[cfg(test)]
mod tests {
    use super::parse_budget_nanodollars;

    #[test]
    fn parse_budget_nanodollars_validates_bounds_and_rounds() {
        assert_eq!(parse_budget_nanodollars("0"), Ok(0));
        assert_eq!(parse_budget_nanodollars(" 12.50 "), Ok(12_500_000_000));
        assert_eq!(parse_budget_nanodollars("7.25"), Ok(7_250_000_000));
        assert_eq!(
            parse_budget_nanodollars("1000000"),
            Ok(1_000_000_000_000_000)
        );
        assert!(parse_budget_nanodollars("").is_err());
        assert!(parse_budget_nanodollars("abc").is_err());
        assert!(parse_budget_nanodollars("-1").is_err());
        assert!(parse_budget_nanodollars("1000000.01").is_err());
        assert!(parse_budget_nanodollars("NaN").is_err());
        assert!(parse_budget_nanodollars("inf").is_err());
    }
}

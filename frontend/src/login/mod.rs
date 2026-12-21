use common::user::LoginParams;
use leptos::prelude::*;
use leptos::task::spawn_local_scoped;

use crate::api_wrapper::api_post;
use crate::user::ExtUserContext;
use crate::util::Card;
use crate::{show_error, show_success};

#[component]
pub fn PasswordLoginPage(
    title: &'static str,
    endpoint: &'static str,
    card_class: &'static str,
    button_class: &'static str,
) -> impl IntoView {
    let password = RwSignal::new("".to_string());

    let do_login = move || {
        spawn_local_scoped(async move {
            let params = password.get_untracked();

            match api_post(endpoint, &params).await {
                Ok(()) => {}
                Err(e) => {
                    show_error!("Login failed: {e}");
                    return;
                }
            }

            show_success!("Login successful");
            let user_context = expect_context::<ExtUserContext>();
            user_context.refetch();
        });
    };

    view! {
        <div class="flex items-center justify-center min-h-screen bg-base-200 p-4">
            <Card title=title class=card_class>
                <form on:submit=move |ev| {
                    ev.prevent_default();
                    do_login()
                }>
                    <fieldset class="fieldset w-full">
                        <legend class="fieldset-legend">"Password"</legend>
                        <input
                            type="password"
                            placeholder=format!("{} Password", title)
                            class="input input-bordered w-full"
                            autocomplete="current-password"
                            on:input=move |ev| password.set(event_target_value(&ev))
                            prop:value=password
                            required
                        />
                    </fieldset>
                    <div class="card-actions justify-end mt-6">
                        <button type="submit" class=button_class>
                            "Login"
                        </button>
                    </div>
                </form>
            </Card>
        </div>
    }
}

#[component]
pub fn UserLoginPage() -> impl IntoView {
    let username = RwSignal::new("".to_string());
    let password = RwSignal::new("".to_string());

    let do_login = move || {
        spawn_local_scoped(async move {
            let params = LoginParams {
                username: username.get_untracked(),
                password: password.get_untracked(),
            };

            match api_post("/api/login", &params).await {
                Ok(()) => {}
                Err(e) => {
                    show_error!("Login failed: {e}");
                    return;
                }
            }

            show_success!("Login successful");
            let user_context = expect_context::<ExtUserContext>();
            user_context.refetch();
        });
    };

    view! {
        <div class="flex items-center justify-center min-h-screen bg-base-200 p-4">
            <Card title="Login" class="w-full max-w-sm !shadow-xl">
                <form on:submit=move |ev| {
                    ev.prevent_default();
                    do_login()
                }>
                    <fieldset class="fieldset w-full">
                        <legend class="fieldset-legend">"Username"</legend>
                        <input
                            type="text"
                            placeholder="Username"
                            class="input input-bordered w-full"
                            autocomplete="username"
                            on:input=move |ev| username.set(event_target_value(&ev))
                            prop:value=username
                            required
                        />
                    </fieldset>
                    <fieldset class="fieldset w-full mt-2">
                        <legend class="fieldset-legend">"Password"</legend>
                        <input
                            type="password"
                            placeholder="Password"
                            class="input input-bordered w-full"
                            autocomplete="current-password"
                            on:input=move |ev| password.set(event_target_value(&ev))
                            prop:value=password
                            required
                        />
                    </fieldset>
                    <div class="card-actions justify-end mt-6">
                        <button type="submit" class="btn btn-primary w-full">
                            "Login"
                        </button>
                    </div>
                </form>
            </Card>
        </div>
    }
}

#[component]
pub fn AdminLoginPage() -> impl IntoView {
    view! {
        <PasswordLoginPage
            title="Admin"
            endpoint="/api/admin/login"
            card_class="w-full max-w-sm !shadow-xl border-t-4 border-error"
            button_class="btn btn-error w-full"
        />
    }
}

#[component]
pub fn StaffLoginPage() -> impl IntoView {
    view! {
        <PasswordLoginPage
            title="Staff"
            endpoint="/api/staff/login"
            card_class="w-full max-w-sm !shadow-xl border-t-4 border-secondary"
            button_class="btn btn-secondary w-full"
        />
    }
}

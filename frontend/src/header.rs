use leptos::prelude::*;
use leptos::task::spawn_local_scoped;
use leptos_router::hooks::use_navigate;
use leptos_use_color_mode::ColorMode;

use crate::api_wrapper::api_post;
use crate::user::ExtUserContext;
use crate::util::Icon;
use crate::{show_error, show_success};

#[component]
pub fn Header(
    #[prop(optional, into)] left_action: Option<AnyView>,
    #[prop(optional, into)] title: Option<Signal<String>>,
    #[prop(optional)] tabs: Option<AnyView>,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    let owner = Owner::current().unwrap();
    let do_logout = move |_| {
        owner.with(move || {
            spawn_local_scoped(async move {
                match api_post("/api/logout", &()).await {
                    Ok(()) => {}
                    Err(e) => {
                        show_error!("Failed to logout: {e}");
                        return;
                    }
                }

                show_success!("Logout successful");
                let user_context = expect_context::<ExtUserContext>();
                user_context.refetch();
                let navigate = use_navigate();
                navigate("/", Default::default());
            })
        })
    };

    let user_context = expect_context::<ExtUserContext>();
    let color_mode = expect_context::<Signal<ColorMode>>();
    let set_color_mode = expect_context::<WriteSignal<ColorMode>>();
    let toggle_color_mode = move |_| {
        let next = if color_mode.get_untracked() == ColorMode::Dark {
            ColorMode::Light
        } else {
            ColorMode::Dark
        };
        set_color_mode.set(next);
    };

    view! {
        <header class="shrink-0 bg-base-100 border-b border-base-300 shadow-sm px-4 py-2 flex flex-wrap items-center justify-between gap-x-4 gap-y-2 min-h-16">
            <div class="flex items-center gap-2 min-w-0">
                {left_action}
                {move || {
                    title
                        .get()
                        .map(|title| {
                            view! { <h1 class="text-lg sm:text-xl font-bold truncate">{title}</h1> }
                        })
                }}
            </div>
            {tabs
                .map(|tabs| {
                    view! {
                        <div class="order-3 w-full flex justify-center overflow-x-auto sm:order-2 sm:w-auto">
                            {tabs}
                        </div>
                    }
                })}
            <div class="order-2 sm:order-3 flex flex-wrap items-center gap-2 sm:gap-3 ml-auto sm:ml-0">
                {children.map(|c| c())} <div class="flex items-center gap-2 shrink-0">
                    <button
                        type="button"
                        class="btn btn-ghost btn-sm btn-square"
                        aria-label="Toggle color theme"
                        title="Toggle color theme"
                        on:click=toggle_color_mode
                    >
                        <Icon icon=Signal::derive(move || {
                            if color_mode.get() == ColorMode::Dark {
                                icondata::BsSunFill
                            } else {
                                icondata::BsMoonFill
                            }
                        }) />
                    </button>
                    <Show when=move || user_context.get_user().is_some()>
                        <span class="text-sm hidden sm:inline">"User:"</span>
                        <code class="bg-base-200 px-2 py-1 rounded text-sm">
                            {move || {
                                user_context.get_user().map(|u| u.username).unwrap_or_default()
                            }}
                        </code>
                    </Show>
                    <button class="btn btn-primary btn-sm" on:click=do_logout>
                        "Logout"
                    </button>
                </div>
            </div>
        </header>
    }
}

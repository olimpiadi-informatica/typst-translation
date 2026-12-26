use common::user::{ExtUser, User, WhoAmIResponse};
use futures::channel::oneshot;
use leptos::either::Either;
use leptos::prelude::*;
use leptos::reactive::owner::WeakOwner;
use leptos::task::spawn_local_scoped;
use leptos_router::components::Outlet;

use crate::api_wrapper::api_post;
use crate::header::Header;
use crate::login::{AdminLoginPage, StaffLoginPage, UserLoginPage};
use crate::session_token::clear_session_token;
use crate::show_error;
use crate::util::NavTabs;

#[derive(Clone, PartialEq, Eq)]
enum AuthState {
    Loading,
    Ready(Option<ExtUser>),
}

#[derive(Clone, Copy)]
pub struct ExtUserContext {
    state: RwSignal<AuthState>,
    generation: StoredValue<u64>,
    provider_owner: StoredValue<WeakOwner, LocalStorage>,
}

impl ExtUserContext {
    pub fn with_ext_user<R>(&self, f: impl FnOnce(Option<&ExtUser>) -> R) -> R {
        self.state.with(|s| match s {
            AuthState::Loading => f(None),
            AuthState::Ready(u) => f(u.as_ref()),
        })
    }

    pub fn get_user(&self) -> Option<User> {
        self.with_ext_user(|u| u.and_then(|u| u.user.clone()))
    }

    pub fn is_impersonating_untracked(&self) -> bool {
        self.state
            .try_with_untracked(|s| {
                matches!(
                    s,
                    AuthState::Ready(Some(u)) if u.user.is_some() && (u.is_admin || u.is_staff)
                )
            })
            .unwrap_or(false)
    }

    pub fn generation_untracked(&self) -> Option<u64> {
        self.generation.try_get_value()
    }

    pub fn clear_if_generation(&self, expected: u64) {
        if self.generation.try_get_value() == Some(expected) {
            self.clear();
        }
    }

    pub fn refresh_if_generation(&self, expected: u64) {
        if self.generation.try_get_value() == Some(expected) {
            self.refresh();
        }
    }

    fn start_refresh(&self) -> Option<oneshot::Receiver<()>> {
        let seq = self.generation.try_update_value(|g| {
            *g += 1;
            *g
        })?;
        let owner = self
            .provider_owner
            .try_with_value(WeakOwner::upgrade)
            .flatten()?;
        let (done_tx, done_rx) = oneshot::channel();
        let state = self.state;
        let generation = self.generation;
        owner.with(move || {
            spawn_local_scoped(async move {
                let res = api_post::<_, WhoAmIResponse>("/api/whoami", &()).await;
                if generation.try_get_value() != Some(seq) {
                    let _ = done_tx.send(());
                    return;
                }
                match res {
                    Ok(user) => {
                        let _ = state.try_maybe_update(|s| {
                            if let AuthState::Ready(prev) = s {
                                let prev_id = prev
                                    .as_ref()
                                    .and_then(|u| u.user.as_ref())
                                    .map(|u| (u.id, u.login_epoch));
                                let next_id = user
                                    .as_ref()
                                    .and_then(|u| u.user.as_ref())
                                    .map(|u| (u.id, u.login_epoch));
                                if prev_id != next_id {
                                    clear_session_token();
                                }
                            }
                            let next = AuthState::Ready(user);
                            if *s != next {
                                *s = next;
                                (true, ())
                            } else {
                                (false, ())
                            }
                        });
                    }
                    Err(e) => {
                        show_error!("Failed to fetch user info: {e}");
                        let _ = state.try_maybe_update(|s| {
                            if matches!(s, AuthState::Loading) {
                                *s = AuthState::Ready(None);
                                (true, ())
                            } else {
                                (false, ())
                            }
                        });
                    }
                }
                let _ = done_tx.send(());
            });
        });
        Some(done_rx)
    }

    pub fn refresh(&self) {
        let _ = self.start_refresh();
    }

    pub async fn refresh_async(&self) {
        if let Some(rx) = self.start_refresh() {
            let _ = rx.await;
        }
    }

    pub fn clear(&self) {
        let _ = self.generation.try_update_value(|g| *g += 1);
        clear_session_token();
        let _ = self.state.try_maybe_update(|s| {
            if *s != AuthState::Ready(None) {
                *s = AuthState::Ready(None);
                (true, ())
            } else {
                (false, ())
            }
        });
    }
}

#[component]
pub fn ExtUserProvider<C>(children: TypedChildrenFn<C>) -> impl IntoView
where
    C: IntoView + 'static,
{
    let state = RwSignal::new(AuthState::Loading);
    let generation = StoredValue::new(0u64);
    let provider_owner = StoredValue::new_local(
        Owner::current()
            .expect("ExtUserProvider should have an owner")
            .downgrade(),
    );
    let ctx = ExtUserContext {
        state,
        generation,
        provider_owner,
    };
    provide_context(ctx);
    ctx.refresh();

    let ready = Memo::new(move |_| !matches!(state.get(), AuthState::Loading));
    let children = children.into_inner();
    move || {
        if ready.get() {
            Either::Left(children())
        } else {
            Either::Right(view! {
                <div class="flex flex-col items-center justify-center h-screen">
                    <span class="loading loading-spinner loading-lg text-primary"></span>
                    <p class="mt-4 text-base-content/60">"Authenticating..."</p>
                </div>
            })
        }
    }
}

#[component]
pub fn ProtectedRoute<F, L, C>(
    condition: F,
    login_page: L,
    children: TypedChildrenFn<C>,
) -> impl IntoView
where
    F: Fn(&ExtUser) -> bool + 'static + Send + Sync,
    L: Fn() -> AnyView + 'static + Send,
    C: IntoView + 'static,
{
    let user_provider = use_context::<ExtUserContext>().expect("ExtUserContext should be provided");
    let allowed = Memo::new(move |_| user_provider.with_ext_user(|u| u.is_some_and(&condition)));
    let children = children.into_inner();

    move || {
        if allowed.get() {
            Either::Left(children().into_any())
        } else {
            Either::Right(login_page())
        }
    }
}

#[component]
pub fn PanelLayout(
    #[prop(into)] title: Signal<String>,
    #[prop(optional)] tabs: Option<AnyView>,
) -> impl IntoView {
    view! {
        <div class="flex flex-col h-screen">
            <Header title=title tabs=tabs.unwrap_or_else(|| ().into_any()) />
            <div class="flex-grow overflow-auto p-4">
                <Outlet />
            </div>
        </div>
    }
}

#[component]
pub fn AdminPanelLayout() -> impl IntoView {
    view! {
        <PanelLayout
            title=Signal::derive(|| "Admin Panel".to_string())
            tabs=view! {
                <NavTabs tabs=Signal::derive(|| {
                    vec![
                        ("Users".to_string(), "/admin/users".to_string()),
                        ("Tasks".to_string(), "/admin/tasks".to_string()),
                        ("Printing".to_string(), "/admin/printing".to_string()),
                    ]
                }) />
            }
                .into_any()
        />
    }
}

#[component]
pub fn AdminProvider() -> impl IntoView {
    view! {
        <ProtectedRoute
            condition=|u| u.is_admin
            login_page=|| view! { <AdminLoginPage /> }.into_any()
        >
            <Outlet />
        </ProtectedRoute>
    }
}

#[component]
pub fn UserProvider() -> impl IntoView {
    let user_provider = use_context::<ExtUserContext>().expect("ExtUserContext should be provided");
    let user_key = Memo::new(move |_| {
        user_provider.with_ext_user(|u| {
            u.and_then(|u| u.user.as_ref().map(|user| (user.id, user.login_epoch)))
        })
    });

    view! {
        <For each=move || [user_key.get()] key=|k| *k let:key>
            {match key {
                Some(_) => Either::Left(view! { <Outlet /> }),
                None => Either::Right(view! { <UserLoginPage /> }),
            }}
        </For>
    }
}

#[component]
pub fn StaffPanelLayout() -> impl IntoView {
    view! {
        <PanelLayout
            title=Signal::derive(|| "Staff Panel".to_string())
            tabs=view! {
                <NavTabs tabs=Signal::derive(|| {
                    vec![("Printing".to_string(), "/staff/printing".to_string())]
                }) />
            }
                .into_any()
        />
    }
}

#[component]
pub fn StaffProvider() -> impl IntoView {
    view! {
        <ProtectedRoute
            condition=|u| u.is_admin || u.is_staff
            login_page=|| view! { <StaffLoginPage /> }.into_any()
        >
            <Outlet />
        </ProtectedRoute>
    }
}

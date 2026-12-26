use leptos::prelude::*;
use leptos_router::components::{A, ParentRoute, Route, Router, Routes};
use leptos_router::path;
use leptos_use_color_mode::{ColorMode, UseColorModeOptions, use_color_mode_with_options};

use crate::admin::edit_task::AdminEditTaskPage;
use crate::admin::tasks::AdminTasksPage;
use crate::admin::users::AdminUsersPage;
use crate::compare::Compare;
use crate::compilation_manager::CompilationManager;
use crate::edit::EditPage;
use crate::home::HomePage;
use crate::staff::printing::PrintingPage;
use crate::toast::ToastProvider;
use crate::user::{
    AdminPanelLayout, AdminProvider, ExtUserProvider, StaffPanelLayout, StaffProvider, UserProvider,
};

#[component]
fn CompilationProvider(children: Children) -> impl IntoView {
    provide_context(CompilationManager::new());
    children()
}

#[component]
pub fn App() -> impl IntoView {
    let color_mode = use_color_mode_with_options(
        UseColorModeOptions::default()
            .cookie_enabled(true)
            .cookie_name("typst-translation-color-mode"),
    );

    provide_context(color_mode.mode);
    provide_context(color_mode.set_mode);

    Effect::new(move || {
        let mode = color_mode.mode.get();
        if let Some(document) = web_sys::window().and_then(|w| w.document())
            && let Some(root) = document.document_element()
        {
            let theme = match mode {
                ColorMode::Dark => "forest",
                ColorMode::Light => "nord",
                _ => "forest",
            };
            let _ = root.set_attribute("data-theme", theme);
        }
    });

    view! {
        <ToastProvider>
            <CompilationProvider>
                <ExtUserProvider>
                    <Router>
                        <Routes fallback=|| {
                            view! {
                                <div class="min-h-screen flex items-center justify-center bg-base-200 p-4">
                                    <div class="card bg-base-100 border border-base-300 max-w-md w-full text-center">
                                        <div class="card-body items-center">
                                            <h1 class="text-4xl font-bold">"404"</h1>
                                            <p class="opacity-70">"Page not found."</p>
                                            <div class="card-actions mt-4">
                                                <A href="/" attr:class="btn btn-primary btn-sm">
                                                    "Go to Home"
                                                </A>
                                            </div>
                                        </div>
                                    </div>
                                </div>
                            }
                        }>
                            <ParentRoute path=path!("/admin") view=AdminProvider>
                                <ParentRoute path=path!("") view=AdminPanelLayout>
                                    <Route path=path!("") view=AdminUsersPage />
                                    <Route path=path!("tasks") view=AdminTasksPage />
                                    <Route path=path!("printing") view=PrintingPage />
                                    <Route path=path!("users") view=AdminUsersPage />
                                </ParentRoute>
                                <Route path=path!("task/:task/edit") view=AdminEditTaskPage />
                            </ParentRoute>
                            <ParentRoute path=path!("/staff") view=StaffProvider>
                                <ParentRoute path=path!("") view=StaffPanelLayout>
                                    <Route path=path!("") view=PrintingPage />
                                    <Route path=path!("printing") view=PrintingPage />
                                </ParentRoute>
                            </ParentRoute>
                            <ParentRoute path=path!("") view=UserProvider>
                                <Route path=path!("/") view=HomePage />
                                <Route path=path!("/task/:task") view=EditPage />
                                <Route path=path!("/task/:task/lang/:lang") view=EditPage />
                                <Route
                                    path=path!("/compare/:task_name/:id_old/:id_new")
                                    view=Compare
                                />
                            </ParentRoute>
                        </Routes>
                    </Router>
                </ExtUserProvider>
            </CompilationProvider>
        </ToastProvider>
    }
}

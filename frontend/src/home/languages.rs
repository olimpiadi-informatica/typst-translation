use common::language::ToggleLanguagePublicStatusPayload;
use leptos::prelude::*;
use leptos::task::spawn_local_scoped;

use crate::api_wrapper::api_post;
use crate::home::HomeState;
use crate::util::Card;
use crate::{show_error, show_success};

#[component]
pub fn LanguagesTable(user_id: Memo<i64>) -> impl IntoView {
    let home = expect_context::<HomeState>();
    let transl_lang_ids = Memo::new(move |_| {
        let uid = user_id.get();
        home.data.with(|d| {
            d.as_ref()
                .map(|d| {
                    d.all_langs
                        .iter()
                        .filter(|lang| lang.user_id == uid)
                        .map(|lang| lang.id)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });

    view! {
        <Card title="Languages">
            <div class="overflow-x-auto">
                <table class="table table-zebra w-full">
                    <thead>
                        <tr>
                            <th>"Code"</th>
                            <th>"Public"</th>
                        </tr>
                    </thead>
                    <tbody>
                        <For each=move || transl_lang_ids.get() key=|id| *id let:language_id>
                            <tr>
                                <td>
                                    {move || {
                                        home.data
                                            .with(|d| {
                                                d.as_ref()
                                                    .and_then(|d| {
                                                        d.all_langs
                                                            .iter()
                                                            .find(|l| l.id == language_id)
                                                            .map(|l| l.code.clone())
                                                    })
                                                    .unwrap_or_default()
                                            })
                                    }}
                                </td>
                                <td>
                                    <LanguagePublicCheckbox language_id />
                                </td>
                            </tr>
                        </For>
                    </tbody>
                </table>
            </div>
        </Card>
    }
}

#[component]
fn LanguagePublicCheckbox(language_id: i64) -> impl IntoView {
    let home = expect_context::<HomeState>();
    let server_public = Memo::new(move |_| {
        home.data.with(|d| {
            d.as_ref()
                .and_then(|d| d.all_langs.iter().find(|l| l.id == language_id))
                .is_some_and(|l| l.public)
        })
    });
    let pending = RwSignal::new(None::<bool>);

    let on_change = move |ev: leptos::ev::Event| {
        if pending.with_untracked(Option::is_some) {
            return;
        }
        let val = event_target_checked(&ev);
        if val == server_public.get_untracked() {
            return;
        }
        pending.set(Some(val));
        spawn_local_scoped(async move {
            let payload = ToggleLanguagePublicStatusPayload {
                language_id,
                public: val,
            };
            let res = api_post("/api/user/toggle_language_public_status", &payload).await;
            if pending.is_disposed() {
                return;
            }
            match res {
                Ok(()) => {
                    home.mutate(|d| {
                        if let Some(l) = d.all_langs.iter_mut().find(|l| l.id == language_id) {
                            l.public = val;
                        }
                    });
                    let _ = pending.try_set(None);
                    show_success!("Language public status updated successfully");
                    home.trigger_refetch();
                }
                Err(e) => {
                    let _ = pending.try_set(None);
                    show_error!("Failed to update language public status: {e}");
                }
            }
        });
    };

    view! {
        <input
            type="checkbox"
            class="checkbox checkbox-primary"
            prop:checked=move || pending.get().unwrap_or_else(|| server_public.get())
            disabled=move || pending.with(Option::is_some)
            on:change=on_change
        />
    }
}

use common::contestant::Contestant;
use common::language::{AssignLanguagePayload, Language};
use leptos::prelude::*;
use leptos::task::spawn_local_scoped;

use crate::api_wrapper::api_post;
use crate::util::Card;
use crate::{show_error, show_success};

#[component]
pub fn ContestantsTable(contestants: Vec<Contestant>, avail_langs: Vec<Language>) -> impl IntoView {
    view! {
        <Card title="Contestants">
            <div class="overflow-x-auto">
                <table class="table table-zebra w-full">
                    <thead>
                        <tr>
                            <th>"Code"</th>
                            <th>"Name"</th>
                            <th>"Online"</th>
                            <th>"Language"</th>
                        </tr>
                    </thead>
                    <tbody>
                        <For
                            each=move || contestants.clone()
                            key=|contestant| contestant.id
                            let(contestant)
                        >
                            {
                                let avail_langs = avail_langs.clone();
                                view! {
                                    <tr class=("bg-warning/10", !contestant.language_decided)>
                                        <td>{contestant.code.clone()}</td>
                                        <td>{contestant.name.clone()}</td>
                                        <td>{if contestant.online_bit { "Yes" } else { "No" }}</td>
                                        <td>
                                            <ContestantLangSelect
                                                langs=avail_langs
                                                decided=contestant.language_decided
                                                selected=contestant.language_id
                                                contestant_id=contestant.id
                                                user_id=contestant.user_id
                                            />
                                        </td>
                                    </tr>
                                }
                            }
                        </For>
                    </tbody>
                </table>
            </div>
        </Card>
    }
}

#[component]
fn ContestantLangSelect(
    langs: Vec<Language>,
    decided: bool,
    selected: Option<i64>,
    contestant_id: i64,
    user_id: i64,
) -> impl IntoView {
    let initial_value = if !decided {
        "__undecided__".to_string()
    } else {
        selected.map(|id| id.to_string()).unwrap_or_default()
    };
    let (value, set_value) = signal(initial_value.clone());
    let (original, set_original) = signal((decided, selected));
    let contestants = expect_context::<LocalResource<Option<Vec<Contestant>>>>();

    Effect::new(move |_| {
        let val_str = value.get();
        if val_str == "__undecided__" {
            return;
        }

        let state = if val_str.is_empty() {
            (true, None)
        } else {
            (true, val_str.parse::<i64>().ok())
        };
        let orig = original.get_untracked();
        if state == orig {
            return;
        }

        spawn_local_scoped(async move {
            let payload = AssignLanguagePayload {
                contestant_id,
                language_id: state.1,
            };
            match api_post("/api/user/assign_language_to_contestant", &payload).await {
                Ok(()) => {
                    show_success!("Contestant language updated successfully");
                    set_original.set(state);
                    contestants.refetch();
                }
                Err(e) => {
                    show_error!("Failed to update contestant language: {e}");
                    set_value.set(if !orig.0 {
                        "__undecided__".to_string()
                    } else {
                        orig.1.map(|id| id.to_string()).unwrap_or_default()
                    });
                }
            }
        });
    });

    view! {
        <select
            class="select select-bordered select-xs w-full min-w-36 max-w-xs"
            class:select-warning=move || !original.get().0
            aria-label="Contestant language"
            on:change=move |ev| {
                set_value.set(event_target_value(&ev));
            }
        >
            {move || {
                if !original.get().0 {
                    view! {
                        <option value="__undecided__" selected=true disabled>
                            "Select a language..."
                        </option>
                    }
                        .into_any()
                } else {
                    ().into_any()
                }
            }}
            <option value="" selected=decided && selected.is_none()>
                "Original (English) - No translation requested"
            </option>
            <optgroup label="Your Languages">
                {langs
                    .iter()
                    .filter(|lang| lang.user_id == user_id)
                    .map(|lang| {
                        let id_str = lang.id.to_string();
                        view! {
                            <option value=id_str.clone() selected=Some(lang.id) == selected>
                                {lang.code.clone()}
                            </option>
                        }
                    })
                    .collect::<Vec<_>>()}
            </optgroup>
            <optgroup label="Public Languages">
                {langs
                    .iter()
                    .filter(|lang| lang.user_id != user_id)
                    .map(|lang| {
                        let id_str = lang.id.to_string();
                        view! {
                            <option value=id_str.clone() selected=Some(lang.id) == selected>
                                {lang.code.clone()}
                            </option>
                        }
                    })
                    .collect::<Vec<_>>()}
            </optgroup>
        </select>
    }
}

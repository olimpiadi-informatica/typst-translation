use common::language::{AssignLanguagePayload, Language};
use leptos::prelude::*;
use leptos::task::spawn_local_scoped;

use crate::api_wrapper::api_post;
use crate::home::HomeState;
use crate::util::Card;
use crate::{show_error, show_success};

#[component]
pub fn ContestantsTable(user_id: Memo<i64>) -> impl IntoView {
    let home = expect_context::<HomeState>();
    let contestant_ids = Memo::new(move |_| {
        home.data.with(|d| {
            d.as_ref()
                .map(|d| d.contestants.iter().map(|c| c.id).collect::<Vec<_>>())
                .unwrap_or_default()
        })
    });
    let avail_langs = Memo::new(move |_| {
        let uid = user_id.get();
        home.data.with(|d| {
            d.as_ref()
                .map(|d| {
                    d.all_langs
                        .iter()
                        .filter(|lang| lang.public || lang.user_id == uid)
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });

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
                        <For each=move || contestant_ids.get() key=|id| *id let:contestant_id>
                            <ContestantRow contestant_id avail_langs />
                        </For>
                    </tbody>
                </table>
            </div>
        </Card>
    }
}

#[component]
fn ContestantRow(contestant_id: i64, avail_langs: Memo<Vec<Language>>) -> impl IntoView {
    let home = expect_context::<HomeState>();
    let contestant = Memo::new(move |_| {
        home.data.with(|d| {
            d.as_ref()
                .and_then(|d| d.contestants.iter().find(|c| c.id == contestant_id))
                .cloned()
        })
    });

    let undecided =
        Memo::new(move |_| contestant.with(|c| c.as_ref().is_some_and(|c| !c.language_decided)));

    view! {
        <tr class=("bg-warning/10", move || undecided.get())>
            <td>
                {move || {
                    contestant.with(|c| c.as_ref().map(|c| c.code.clone()).unwrap_or_default())
                }}
            </td>
            <td>
                {move || {
                    contestant.with(|c| c.as_ref().map(|c| c.name.clone()).unwrap_or_default())
                }}
            </td>
            <td>
                {move || {
                    if contestant.with(|c| c.as_ref().is_some_and(|c| c.online_bit)) {
                        "Yes"
                    } else {
                        "No"
                    }
                }}
            </td>
            <td>
                <ContestantLangSelect contestant_id avail_langs />
            </td>
        </tr>
    }
}

#[component]
fn ContestantLangSelect(contestant_id: i64, avail_langs: Memo<Vec<Language>>) -> impl IntoView {
    let home = expect_context::<HomeState>();
    let server_state = Memo::new(move |_| {
        home.data.with(|d| {
            d.as_ref()
                .and_then(|d| d.contestants.iter().find(|c| c.id == contestant_id))
                .map(|c| (c.user_id, c.language_decided, c.language_id))
                .unwrap_or((0, false, None))
        })
    });

    let your_langs = Memo::new(move |_| {
        let uid = server_state.with(|(uid, _, _)| *uid);
        avail_langs.with(|ls| {
            ls.iter()
                .filter(|lang| lang.user_id == uid)
                .cloned()
                .collect::<Vec<_>>()
        })
    });
    let public_langs = Memo::new(move |_| {
        let uid = server_state.with(|(uid, _, _)| *uid);
        avail_langs.with(|ls| {
            ls.iter()
                .filter(|lang| lang.user_id != uid)
                .cloned()
                .collect::<Vec<_>>()
        })
    });

    let pending = RwSignal::new(None::<(bool, Option<i64>)>);

    let displayed_value = Signal::derive(move || {
        let (decided, selected) = pending
            .get()
            .unwrap_or_else(|| server_state.with(|&(_, d, s)| (d, s)));
        if !decided {
            "__undecided__".to_string()
        } else {
            selected.map(|id| id.to_string()).unwrap_or_default()
        }
    });

    let on_change = move |ev: leptos::ev::Event| {
        if pending.with_untracked(Option::is_some) {
            return;
        }
        let val_str = event_target_value(&ev);
        if val_str == "__undecided__" {
            return;
        }
        let next_lang_id = if val_str.is_empty() {
            None
        } else {
            let Ok(id) = val_str.parse::<i64>() else {
                return;
            };
            Some(id)
        };
        let (_, cur_decided, cur_selected) = server_state.get_untracked();
        if (true, next_lang_id) == (cur_decided, cur_selected) {
            return;
        }

        pending.set(Some((true, next_lang_id)));
        spawn_local_scoped(async move {
            let payload = AssignLanguagePayload {
                contestant_id,
                language_id: next_lang_id,
            };
            let res = api_post("/api/user/assign_language_to_contestant", &payload).await;
            if pending.is_disposed() {
                return;
            }
            match res {
                Ok(()) => {
                    home.mutate(|d| {
                        if let Some(c) = d.contestants.iter_mut().find(|c| c.id == contestant_id) {
                            c.language_decided = true;
                            c.language_id = next_lang_id;
                        }
                    });
                    let _ = pending.try_set(None);
                    show_success!("Contestant language updated successfully");
                    home.trigger_refetch();
                }
                Err(e) => {
                    let _ = pending.try_set(None);
                    show_error!("Failed to update contestant language: {e}");
                }
            }
        });
    };

    view! {
        <select
            class="select select-bordered select-xs w-full min-w-36 max-w-xs"
            class:select-warning=move || !server_state.with(|&(_, d, _)| d)
            aria-label="Contestant language"
            prop:value=displayed_value
            disabled=move || pending.with(Option::is_some)
            on:change=on_change
        >
            <Show when=move || !server_state.with(|&(_, d, _)| d)>
                <option
                    value="__undecided__"
                    selected=move || displayed_value.get() == "__undecided__"
                    disabled
                >
                    "Select a language..."
                </option>
            </Show>
            <option value="" selected=move || displayed_value.get().is_empty()>
                "Original (English) - No translation requested"
            </option>
            <optgroup label="Your Languages">
                <For each=move || your_langs.get() key=|lang| (lang.id, lang.code.clone()) let:lang>
                    {
                        let id_str = lang.id.to_string();
                        view! {
                            <option
                                value=id_str.clone()
                                selected=move || displayed_value.get() == id_str
                            >
                                {lang.code}
                            </option>
                        }
                    }
                </For>
            </optgroup>
            <optgroup label="Public Languages">
                <For
                    each=move || public_langs.get()
                    key=|lang| (lang.id, lang.code.clone())
                    let:lang
                >
                    {
                        let id_str = lang.id.to_string();
                        view! {
                            <option
                                value=id_str.clone()
                                selected=move || displayed_value.get() == id_str
                            >
                                {lang.code}
                            </option>
                        }
                    }
                </For>
            </optgroup>
        </select>
    }
}

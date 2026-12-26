use std::collections::HashSet;

use common::contestant::Contestant;
use common::language::Language;
use common::task::Task;
use leptos::portal::Portal;
use leptos::prelude::*;
use leptos::task::spawn_local_scoped;
use leptos_router::components::A;

use crate::api_wrapper::api_post;
use crate::home::HomeState;
use crate::util::{Card, EmptyRow, Icon};
use crate::{show_error, show_success};

fn compute_finalize_blocker(
    user_id: i64,
    tasks: &[Task],
    all_langs: &[Language],
    contestants: &[Contestant],
) -> Option<String> {
    let undecided_contestants: Vec<&str> = contestants
        .iter()
        .filter(|c| c.user_id == user_id && !c.language_decided)
        .map(|c| c.code.as_str())
        .collect();
    if !undecided_contestants.is_empty() {
        return Some(format!(
            "Cannot finalize: choose a language for contestants: {}",
            undecided_contestants.join(", ")
        ));
    }

    let assigned_lang_ids: HashSet<i64> = contestants
        .iter()
        .filter(|c| c.user_id == user_id && c.language_decided)
        .filter_map(|c| c.language_id)
        .collect();

    let mut missing_translations = Vec::new();
    for lang in all_langs.iter().filter(|l| l.user_id == user_id) {
        if !assigned_lang_ids.contains(&lang.id) && !lang.public {
            continue;
        }
        for task in tasks {
            let has_translation = task
                .translations
                .iter()
                .find(|t| t.language_id == lang.id)
                .and_then(|t| t.content_hash.as_ref())
                .is_some();
            if !has_translation {
                missing_translations.push(format!("Task '{}' in '{}'", task.name, lang.code));
            }
        }
    }

    if !missing_translations.is_empty() {
        Some(format!(
            "Cannot finalize: missing translations for {}",
            missing_translations.join(", ")
        ))
    } else {
        None
    }
}

#[component]
pub fn Translations() -> impl IntoView {
    let home = expect_context::<HomeState>();
    let contest_ids = Memo::new(move |_| {
        home.data.with(|d| {
            d.as_ref()
                .map(|d| d.contests.iter().map(|c| c.contest.id).collect::<Vec<_>>())
                .unwrap_or_default()
        })
    });

    view! {
        <div class="flex flex-col gap-8">
            <For each=move || contest_ids.get() key=|id| *id let:contest_id>
                <Contest contest_id />
            </For>
        </div>
    }
}

#[component]
fn Contest(contest_id: i64) -> impl IntoView {
    let home = expect_context::<HomeState>();
    let contest_data = Memo::new(move |_| {
        home.data.with(|d| {
            d.as_ref()
                .and_then(|d| d.contests.iter().find(|c| c.contest.id == contest_id))
                .cloned()
        })
    });

    let contest_name = Memo::new(move |_| {
        contest_data.with(|c| {
            c.as_ref()
                .map(|c| c.contest.name.clone())
                .unwrap_or_default()
        })
    });
    let finalized = Memo::new(move |_| {
        contest_data.with(|c| {
            c.as_ref()
                .is_some_and(|c| c.user_contest_status.finalized_translations)
        })
    });
    let transl_langs = Memo::new(move |_| {
        let Some(uid) = contest_data.with(|c| c.as_ref().map(|c| c.user_contest_status.user_id))
        else {
            return Vec::new();
        };
        home.data.with(|d| {
            d.as_ref()
                .map(|d| {
                    d.all_langs
                        .iter()
                        .filter(|lang| lang.user_id == uid)
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });
    let task_ids = Memo::new(move |_| {
        contest_data.with(|c| {
            c.as_ref()
                .map(|c| c.tasks.iter().map(|t| t.id).collect::<Vec<_>>())
                .unwrap_or_default()
        })
    });
    let finalize_blocker = Memo::new(move |_| {
        home.data.with(|d| {
            let d = d.as_ref()?;
            let c = d.contests.iter().find(|c| c.contest.id == contest_id)?;
            compute_finalize_blocker(
                c.user_contest_status.user_id,
                &c.tasks,
                &d.all_langs,
                &d.contestants,
            )
        })
    });

    let finalizing = RwSignal::new(false);
    let dialog_ref = NodeRef::<leptos::html::Dialog>::new();

    let do_finalize = move || {
        if finalizing.get_untracked() {
            return;
        }
        finalizing.set(true);
        spawn_local_scoped(async move {
            let res = api_post("/api/user/finalize_translation", &contest_id).await;
            if finalizing.is_disposed() {
                return;
            }
            match res {
                Ok(()) => {
                    home.mutate(|d| {
                        if let Some(c) = d.contests.iter_mut().find(|c| c.contest.id == contest_id)
                        {
                            c.user_contest_status.finalized_translations = true;
                        }
                    });
                    show_success!("Contest finalized!");
                    home.trigger_refetch();
                }
                Err(e) => {
                    show_error!("Failed to finalize contest: {e}");
                }
            }
            if let Some(dialog) = dialog_ref.try_get_untracked().flatten() {
                dialog.close();
            }
            let _ = finalizing.try_set(false);
        });
    };

    let open_dialog = move |_| {
        if let Some(dialog) = dialog_ref.get() {
            let _ = dialog.show_modal();
        }
    };

    let close_dialog = move |_| {
        if finalizing.get_untracked() {
            return;
        }
        if let Some(dialog) = dialog_ref.get() {
            dialog.close();
        }
    };

    view! {
        <Card
            header=view! {
                <div class="flex justify-between items-center mb-4">
                    <h2 class="card-title text-2xl font-bold">"Contest: " {contest_name}</h2>
                    <button
                        class="btn btn-primary btn-sm"
                        disabled=move || {
                            finalized.get() || finalizing.get()
                                || finalize_blocker.with(Option::is_some)
                        }
                        on:click=open_dialog
                    >
                        {move || if finalized.get() { "Finalized" } else { "Finalize" }}
                    </button>
                </div>
            }
                .into_any()
            class="mt-8"
        >
            {move || {
                (!finalized.get())
                    .then(|| finalize_blocker.get())
                    .flatten()
                    .map(|msg| {
                        view! {
                            <div class="alert alert-warning text-sm mb-4">
                                <Icon icon=icondata::IoWarning />
                                <span>{msg}</span>
                            </div>
                        }
                    })
            }}
            <div class="overflow-x-auto">
                <table class="table table-zebra w-full">
                    <thead>
                        <tr>
                            <th>"Task"</th>
                            <For
                                each=move || transl_langs.get()
                                key=|lang| (lang.id, lang.code.clone())
                                let:lang
                            >
                                <th>"Lang " {lang.code}</th>
                            </For>
                            <th>"ISC"</th>
                        </tr>
                    </thead>
                    <tbody>
                        <For each=move || task_ids.get() key=|id| *id let:task_id>
                            <tr>
                                <td>
                                    {move || {
                                        contest_data
                                            .with(|c| {
                                                c.as_ref()
                                                    .and_then(|c| {
                                                        c.tasks
                                                            .iter()
                                                            .find(|t| t.id == task_id)
                                                            .map(|t| t.name.clone())
                                                    })
                                                    .unwrap_or_default()
                                            })
                                    }}
                                </td>
                                <For each=move || transl_langs.get() key=|lang| lang.id let:lang>
                                    <td>
                                        <A
                                            href=format!("/task/{}/lang/{}", task_id, lang.id)
                                            attr:class="btn btn-primary btn-sm"
                                        >
                                            {move || if finalized.get() { "View" } else { "Edit" }}
                                        </A>
                                    </td>
                                </For>
                                <td>
                                    <A
                                        href=format!("/task/{}", task_id)
                                        attr:class="btn btn-secondary btn-sm"
                                    >
                                        "View"
                                    </A>
                                </td>
                            </tr>
                        </For>
                        <EmptyRow
                            when=move || task_ids.with(Vec::is_empty)
                            message="No tasks in this contest yet."
                        />
                    </tbody>
                </table>
            </div>

            <Portal>
                <dialog
                    node_ref=dialog_ref
                    class="modal"
                    on:cancel=move |ev: web_sys::Event| {
                        if finalizing.get_untracked() {
                            ev.prevent_default();
                        }
                    }
                >
                    <div class="modal-box">
                        <h3 class="font-bold text-lg">"Finalize contest " {contest_name} "?"</h3>
                        <p class="py-4">
                            "Once the contest is finalized you will not be able to edit the statements anymore."
                        </p>
                        <div class="modal-action">
                            <button
                                class="btn btn-primary"
                                disabled=finalizing
                                on:click=move |_| do_finalize()
                            >
                                {move || {
                                    if finalizing.get() {
                                        view! {
                                            <span class="loading loading-spinner loading-xs"></span>
                                        }
                                            .into_any()
                                    } else {
                                        view! { "Confirm" }.into_any()
                                    }
                                }}
                            </button>
                            <button class="btn" disabled=finalizing on:click=close_dialog>
                                "Cancel"
                            </button>
                        </div>
                    </div>
                    <form method="dialog" class="modal-backdrop">
                        <button disabled=finalizing>"close"</button>
                    </form>
                </dialog>
            </Portal>
        </Card>
    }
}

#[cfg(test)]
mod tests {
    use common::contestant::Contestant;
    use common::language::Language;
    use common::task::Task;
    use common::translation::Translation;

    use super::compute_finalize_blocker;

    fn task_with(id: i64, name: &str, translations: Vec<(i64, Option<&str>)>) -> Task {
        Task {
            id,
            contest_id: 1,
            name: name.into(),
            translations: translations
                .into_iter()
                .map(|(language_id, hash)| {
                    let hash_json = match hash {
                        Some(h) => format!("\"{h}\""),
                        None => "null".to_string(),
                    };
                    serde_json::from_str::<Translation>(&format!(
                        r#"{{"id":{language_id},"task_id":{id},"language_id":{language_id},"content_hash":{hash_json},"last_updated_at":"2026-07-01T12:00:00","session_token":null}}"#
                    ))
                    .unwrap()
                })
                .collect(),
        }
    }

    #[test]
    fn compute_finalize_blocker_checks_undecided_assigned_and_public_languages() {
        let langs = vec![
            Language {
                id: 10,
                code: "IT".into(),
                user_id: 1,
                public: false,
            },
            Language {
                id: 11,
                code: "IT_PUB".into(),
                user_id: 1,
                public: true,
            },
            Language {
                id: 12,
                code: "IT_UNUSED".into(),
                user_id: 1,
                public: false,
            },
        ];

        // Undecided contestant blocks immediately.
        let undecided = vec![Contestant {
            id: 1,
            code: "ITA-1".into(),
            name: "One".into(),
            online_bit: false,
            user_id: 1,
            language_decided: false,
            language_id: None,
        }];
        let msg = compute_finalize_blocker(1, &[], &langs, &undecided).unwrap();
        assert!(msg.contains("ITA-1"));

        // Decided contestant assigned to IT: IT (assigned) and IT_PUB (public) require translations;
        // IT_UNUSED (private and unassigned) does not.
        let decided = vec![Contestant {
            id: 1,
            code: "ITA-1".into(),
            name: "One".into(),
            online_bit: false,
            user_id: 1,
            language_decided: true,
            language_id: Some(10),
        }];
        let missing_pub = vec![task_with(1, "alpha", vec![(10, Some("h1")), (11, None)])];
        let msg = compute_finalize_blocker(1, &missing_pub, &langs, &decided).unwrap();
        assert!(msg.contains("Task 'alpha' in 'IT_PUB'"));
        assert!(!msg.contains("IT_UNUSED"));

        let complete = vec![task_with(
            1,
            "alpha",
            vec![(10, Some("h1")), (11, Some("h2"))],
        )];
        assert_eq!(
            compute_finalize_blocker(1, &complete, &langs, &decided),
            None
        );
    }
}

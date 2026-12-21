use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use common::admin::UpdateContestantPrintStatusRequest;
use common::contest::All;
use common::contestant::Contestant;
use common::statement_version::StatementVersion;
use common::task::Task;
use common::translation::Translation;
use futures::StreamExt;
use gloo_worker::Spawnable;
use gloo_worker::reactor::ReactorBridge;
use leptos::either::Either;
use leptos::prelude::*;
use leptos::task::spawn_local_scoped;

use crate::api_wrapper::{api_get, api_post, file_get};
use crate::util::{EmptyRow, Icon, LoadError, LoadingState};
use crate::{TypstWorker, TypstWorkerInput, show_error};

#[derive(Clone, Copy)]
struct PrintContext {
    worker: StoredValue<Option<ReactorBridge<TypstWorker>>, LocalStorage>,
    is_printing: RwSignal<bool>,
}

#[component]
pub fn PrintingPage() -> impl IntoView {
    let all = LocalResource::<Option<All>>::new(|| async {
        match api_get("/api/all").await {
            Ok(data) => Some(data),
            Err(e) => {
                show_error!("Failed to fetch translation status: {}", e);
                None
            }
        }
    });
    let print_ctx = PrintContext {
        worker: StoredValue::new_local(None),
        is_printing: RwSignal::new(false),
    };
    provide_context(all);
    provide_context(print_ctx);

    view! {
        <div class="container mx-auto max-w-6xl p-2 sm:p-4">
            <Show when=move || print_ctx.is_printing.get()>
                <div class="alert alert-info mb-4 py-2 text-sm">
                    <span class="loading loading-spinner loading-sm"></span>
                    <span>"Compiling PDF..."</span>
                </div>
            </Show>
            {move || match all.get() {
                Some(Some(all)) => {
                    let contests_empty = all.contests.is_empty();
                    view! {
                        <Show when=move || contests_empty>
                            <div class="card bg-base-100 border border-base-300">
                                <div class="card-body text-center opacity-60 italic">
                                    "No contests available."
                                </div>
                            </div>
                        </Show>
                        <div class="flex flex-col gap-12">
                            <For
                                each=move || all.contests.clone()
                                key=|contest| contest.contest.id
                                let:contest
                            >
                                <Contest contest_id=contest.contest.id />
                            </For>
                        </div>
                    }
                        .into_any()
                }
                Some(None) => {
                    view! {
                        <LoadError
                            message="Failed to load printing data."
                            class="py-12"
                            on_retry=Callback::new(move |_| all.refetch())
                        />
                    }
                        .into_any()
                }
                None => view! { <LoadingState class="py-12" /> }.into_any(),
            }}
        </div>
    }
}

#[component]
pub fn Contest(contest_id: i64) -> impl IntoView {
    let all = use_context::<LocalResource<Option<All>>>().expect("all resource not provided");

    let contest_with_all = Signal::derive(move || {
        all.get().flatten().and_then(|all| {
            all.contests
                .into_iter()
                .find(|c| c.contest.id == contest_id)
        })
    });

    let contest = Signal::derive(move || contest_with_all.get().map(|c| c.contest));
    let user_contest_status =
        Signal::derive(move || contest_with_all.get().map(|c| c.user_contest_status));
    let tasks = Signal::derive(move || contest_with_all.get().map(|c| c.tasks).unwrap_or_default());
    let printed_contestants = Signal::derive(move || {
        contest_with_all
            .get()
            .map(|c| c.printed_contestants.into_iter().collect::<HashSet<_>>())
            .unwrap_or_default()
    });

    let toggle_printed = move |contestant_id: i64, printed: bool| {
        spawn_local_scoped(async move {
            let payload = UpdateContestantPrintStatusRequest {
                contest_id,
                contestant_id,
                printed,
            };
            match api_post("/api/admin/contest/contestant/print_status", &payload).await {
                Ok(()) => {
                    all.refetch();
                }
                Err(e) => {
                    show_error!("Failed to update print status: {}", e);
                }
            }
        });
    };

    let user_status_map = Signal::derive(move || {
        user_contest_status
            .get()
            .unwrap_or_default()
            .into_iter()
            .map(|ucs| (ucs.user_id, ucs))
            .collect::<HashMap<_, _>>()
    });

    let finalized_users = Signal::derive(move || {
        user_contest_status
            .get()
            .unwrap_or_default()
            .iter()
            .filter(|ucs| ucs.finalized_translations)
            .map(|ucs| ucs.user_id)
            .collect::<HashSet<_>>()
    });

    let users = Signal::derive(move || {
        all.get()
            .flatten()
            .map(|all| {
                all.users
                    .into_iter()
                    .map(|u| (u.id, u))
                    .collect::<HashMap<_, _>>()
            })
            .unwrap_or_default()
    });

    let all_contestants = Signal::derive(move || {
        all.get()
            .flatten()
            .map(|all| all.contestants)
            .unwrap_or_default()
    });

    let languages = Signal::derive(move || {
        all.get()
            .flatten()
            .map(|all| all.languages)
            .unwrap_or_default()
    });

    let lang_owner_map = Signal::derive(move || {
        languages
            .get()
            .into_iter()
            .map(|l| (l.id, l.user_id))
            .collect::<HashMap<i64, i64>>()
    });

    let finalized_contestants = Signal::derive(move || {
        let finalized = finalized_users.get();
        let lang_owners = lang_owner_map.get();
        all_contestants
            .get()
            .into_iter()
            .filter(|c| {
                if !c.language_decided {
                    return false;
                }
                let Some(lang_id) = c.language_id else {
                    return false;
                };
                let Some(lang_owner_id) = lang_owners.get(&lang_id) else {
                    return false;
                };
                finalized.contains(&c.user_id) && finalized.contains(lang_owner_id)
            })
            .collect::<Vec<_>>()
    });

    let queue_items = Signal::derive(move || {
        let printed = printed_contestants.get();
        let lang_owners = lang_owner_map.get();
        let statuses = user_status_map.get();

        let mut items: Vec<_> = finalized_contestants
            .get()
            .into_iter()
            .filter(|c| !printed.contains(&c.id) && !c.online_bit)
            .collect();

        items.sort_by_key(|c| {
            let contestant_finalized_at = statuses.get(&c.user_id).and_then(|s| s.finalized_at);
            let language_finalized_at = c
                .language_id
                .and_then(|lang_id| lang_owners.get(&lang_id))
                .and_then(|owner_id| statuses.get(owner_id))
                .and_then(|s| s.finalized_at);
            contestant_finalized_at.max(language_finalized_at)
        });
        items
    });

    let finalized_languages = Signal::derive(move || {
        let finalized = finalized_users.get();
        let fc = finalized_contestants.get();
        languages
            .get()
            .into_iter()
            .filter(|lang| finalized.contains(&lang.user_id))
            .map(|lang| {
                let lang_id = Some(lang.id);
                (
                    lang,
                    fc.iter()
                        .filter(|c| c.language_id == lang_id)
                        .cloned()
                        .collect::<Vec<_>>(),
                )
            })
            .filter(|(_, contestants)| !contestants.is_empty())
            .collect::<Vec<_>>()
    });

    let print_ctx = expect_context::<PrintContext>();
    let owner = Owner::new();
    let print_document = StoredValue::new_local(
        move |tasks_to_print: Vec<Task>,
              lang_id: Option<i64>,
              contestant_id_to_mark: Option<i64>| {
            if print_ctx.is_printing.get_untracked() {
                return;
            }
            print_ctx.is_printing.set(true);
            owner.with(move || {
                spawn_local_scoped(async move {
                    let mut typst_worker = print_ctx
                        .worker
                        .try_update_value(|w| w.take())
                        .flatten()
                        .unwrap_or_else(|| {
                            TypstWorker::spawner()
                                .with_loader(true)
                                .as_module(false)
                                .spawn("/typst_translation_worker_loader.js")
                        });
                    let mut worker_alive = true;

                    let compile_result = async {
                        let mut task_pdfs: Vec<Vec<u8>> = Vec::new();

                        for task in tasks_to_print {
                            let url = format!("/api/tasks/{}/statement_versions/latest", task.id);
                            let statement: StatementVersion = api_get(&url)
                                .await
                                .map_err(|e| format!("Failed to fetch statement version: {e}"))?;

                            let futures = futures::stream::FuturesUnordered::new();
                            for (key, value) in &statement.content_manifest {
                                let key = key.clone();
                                let value = value.clone();
                                futures.push(async move {
                                    let name = key.rsplit('/').next().unwrap_or(&key);
                                    let content = file_get(&value, name).await?;
                                    Ok((key.into(), content))
                                });
                            }

                            let files: Vec<Result<(PathBuf, _), Error>> = futures.collect().await;
                            let files: Result<HashMap<PathBuf, _>, Error> =
                                files.into_iter().collect();
                            let mut files = files
                                .map_err(|e| format!("Failed to fetch statement files: {e}"))?;

                            if let Some(lang_id) = lang_id {
                                let translation = task
                                    .translations
                                    .into_iter()
                                    .find(|t| t.language_id == lang_id);
                                let Some(Translation {
                                    content_hash: Some(hash),
                                    ..
                                }) = translation
                                else {
                                    return Err("Untranslated statement!".to_string());
                                };

                                let statement =
                                    file_get(&hash, "statement.typ").await.map_err(|e| {
                                        format!("Failed to fetch statement translation: {e}")
                                    })?;

                                files.insert(
                                    PathBuf::from(format!("{}/statement/statement.typ", task.name)),
                                    statement,
                                );
                            }

                            typst_worker.send_input(TypstWorkerInput {
                                files,
                                extra_fonts: vec![
                                    "SC".into(),
                                    "TC".into(),
                                    "JP".into(),
                                    "KR".into(),
                                ],
                            });
                            let Some(response) = typst_worker.next().await else {
                                worker_alive = false;
                                return Err("Typst worker exited unexpectedly".to_string());
                            };

                            let document = response.document.ok_or_else(|| {
                                "Failed to compile statement translation: no output".to_string()
                            })?;
                            task_pdfs.push(document.pdf);
                        }

                        Ok::<_, String>(task_pdfs)
                    }
                    .await;

                    if worker_alive {
                        print_ctx
                            .worker
                            .try_update_value(|w| *w = Some(typst_worker));
                    }

                    let task_pdfs = match compile_result {
                        Ok(pdfs) => pdfs,
                        Err(msg) => {
                            show_error!("{msg}");
                            let _ = print_ctx.is_printing.try_set(false);
                            return;
                        }
                    };

                    if !task_pdfs.is_empty() {
                        use lopdf::{Dictionary, Document, Object};

                        let mut merged_doc = Document::with_version("1.7");
                        let mut pages_kids = Vec::new();
                        let mut total_pages = 0;

                        let mut pages_dict = Dictionary::new();
                        pages_dict.set("Type", Object::Name(b"Pages".to_vec()));
                        pages_dict.set("Kids", Object::Array(vec![]));
                        pages_dict.set("Count", Object::Integer(0));
                        let pages_id = merged_doc.add_object(pages_dict);

                        for (i, pdf_bytes) in task_pdfs.into_iter().enumerate() {
                            let mut doc = Document::load_mem(&pdf_bytes).unwrap();

                            if i > 0 && total_pages % 2 != 0 {
                                // Add blank page
                                let last_page_ref = match pages_kids.last().unwrap() {
                                    Object::Reference(r) => *r,
                                    _ => unreachable!(),
                                };
                                let last_page = merged_doc
                                    .get_object(last_page_ref)
                                    .unwrap()
                                    .as_dict()
                                    .unwrap();
                                let media_box = last_page.get(b"MediaBox").unwrap().clone();

                                let mut blank_page = Dictionary::new();
                                blank_page.set("Type", Object::Name(b"Page".to_vec()));
                                blank_page.set("Parent", Object::Reference(pages_id));
                                blank_page.set("MediaBox", media_box);
                                blank_page.set("Contents", Object::Array(vec![]));
                                blank_page.set("Resources", Dictionary::new());

                                let blank_page_id = merged_doc.add_object(blank_page);
                                pages_kids.push(Object::Reference(blank_page_id));
                                total_pages += 1;
                            }

                            doc.renumber_objects_with(merged_doc.max_id + 1);
                            let pages = doc.get_pages();

                            for (_, page_id) in pages {
                                let page =
                                    doc.get_object_mut(page_id).unwrap().as_dict_mut().unwrap();
                                page.set("Parent", Object::Reference(pages_id));
                                pages_kids.push(Object::Reference(page_id));
                                total_pages += 1;
                            }

                            for (id, object) in doc.objects {
                                merged_doc.objects.insert(id, object);
                            }
                            merged_doc.max_id = doc.max_id;
                        }

                        if let Some(Object::Dictionary(dict)) =
                            merged_doc.objects.get_mut(&pages_id)
                        {
                            dict.set("Kids", Object::Array(pages_kids));
                            dict.set("Count", Object::Integer(total_pages));
                        }

                        let mut catalog_dict = Dictionary::new();
                        catalog_dict.set("Type", Object::Name(b"Catalog".to_vec()));
                        catalog_dict.set("Pages", Object::Reference(pages_id));
                        let catalog_id = merged_doc.add_object(catalog_dict);
                        merged_doc
                            .trailer
                            .set("Root", Object::Reference(catalog_id));

                        let mut merged_pdf = Vec::new();
                        merged_doc.save_to(&mut merged_pdf).unwrap();

                        let array8 = js_sys::Uint8Array::from(merged_pdf.as_slice());
                        let array = js_sys::Array::of1(&array8);
                        let opts = web_sys::BlobPropertyBag::new();
                        opts.set_type("application/pdf");
                        let blob =
                            web_sys::Blob::new_with_u8_array_sequence_and_options(&array, &opts)
                                .unwrap();

                        let url = web_sys::Url::create_object_url_with_blob(&blob).unwrap();
                        web_sys::window()
                            .unwrap()
                            .open_with_url(&url)
                            .unwrap_or(None);

                        if let Some(contestant_id) = contestant_id_to_mark {
                            toggle_printed(contestant_id, true);
                        }
                    }

                    let _ = print_ctx.is_printing.try_set(false);
                });
            });
        },
    );

    let do_print = Signal::stored(move |contestant: Contestant, lang_id: Option<i64>| {
        let tasks = tasks.get();
        print_document.with_value(|print_document| {
            print_document(tasks, lang_id, Some(contestant.id));
        });
    });
    let print_isc = Signal::stored(move || {
        let tasks = tasks.get();
        print_document.with_value(|print_document| {
            print_document(tasks, None, None);
        });
    });
    let print_task_isc = Signal::stored(move |task: Task| {
        print_document.with_value(|print_document| {
            print_document(vec![task], None, None);
        });
    });

    view! {
        <div class="flex flex-col gap-6">
            <h2 class="text-3xl font-bold border-b-2 border-primary pb-2">
                {move || contest.get().map(|c| c.name).unwrap_or_default()}
            </h2>

            <div class="card bg-base-100 border border-base-300">
                <div class="card-body">
                    <div class="flex justify-between items-center gap-4">
                        <h3 class="card-title text-xl">"Task en_ISC"</h3>
                        <button
                            class="btn btn-outline btn-sm"
                            disabled=move || tasks.get().is_empty() || print_ctx.is_printing.get()
                            on:click=move |_| print_isc.read()()
                        >
                            "Print all en_ISC"
                        </button>
                    </div>
                    <div class="overflow-x-auto">
                        <table class="table table-sm w-full">
                            <thead>
                                <tr>
                                    <th>"Task"</th>
                                    <th>"Action"</th>
                                </tr>
                            </thead>
                            <tbody>
                                <For each=move || tasks.get() key=|task| task.id let:task>
                                    {
                                        let task_to_print = task.clone();
                                        view! {
                                            <tr>
                                                <td>{task.name}</td>
                                                <td>
                                                    <button
                                                        class="btn btn-outline btn-xs"
                                                        disabled=move || print_ctx.is_printing.get()
                                                        on:click=move |_| print_task_isc
                                                            .read()(task_to_print.clone())
                                                    >
                                                        "Print en_ISC"
                                                    </button>
                                                </td>
                                            </tr>
                                        }
                                    }
                                </For>
                                <EmptyRow
                                    when=move || tasks.get().is_empty()
                                    message="No tasks in this contest yet."
                                    colspan="2"
                                />
                            </tbody>
                        </table>
                    </div>
                </div>
            </div>

            <div class="card bg-base-200 border border-base-300 border-l-4 border-l-accent">
                <div class="card-body">
                    <h3 class="card-title text-2xl flex items-center gap-2">
                        <Icon icon=icondata::BsPrinterFill />
                        "Print Queue"
                        <span class="badge badge-accent">{move || queue_items.get().len()}</span>
                    </h3>
                    <div class="overflow-x-auto">
                        <table class="table w-full">
                            <thead>
                                <tr>
                                    <th>"Contestant"</th>
                                    <th>"Language"</th>
                                    <th>"Action"</th>
                                </tr>
                            </thead>
                            <tbody>
                                <For each=move || queue_items.get() key=|c| c.id let:c>
                                    {
                                        let user_lang = Signal::derive(move || {
                                            c.language_id
                                                .and_then(|lang_id| {
                                                    languages.get().into_iter().find(|l| l.id == lang_id)
                                                })
                                        });
                                        let lang_name = move || {
                                            user_lang
                                                .get()
                                                .map(|l| l.code.clone())
                                                .unwrap_or_else(|| "Original".into())
                                        };
                                        let lang_id = move || user_lang.get().map(|l| l.id);
                                        let contestant = c.clone();
                                        view! {
                                            <tr>
                                                <td>
                                                    <div class="font-bold">{c.code.clone()}</div>
                                                    <div class="text-sm opacity-50">{c.name.clone()}</div>
                                                </td>
                                                <td>
                                                    <span class="badge badge-outline">{lang_name}</span>
                                                </td>
                                                <td>
                                                    <button
                                                        class="btn btn-accent btn-sm"
                                                        disabled=move || print_ctx.is_printing.get()
                                                        on:click=move |_| do_print
                                                            .read()(contestant.clone(), lang_id())
                                                    >
                                                        "Print"
                                                    </button>
                                                </td>
                                            </tr>
                                        }
                                    }
                                </For>
                                <EmptyRow
                                    when=move || queue_items.get().is_empty()
                                    message="No contestants waiting to be printed."
                                    colspan="3"
                                />
                            </tbody>
                        </table>
                    </div>
                </div>
            </div>

            <div class="card bg-base-100 border border-base-300">
                <div class="card-body">
                    <h3 class="card-title text-xl mb-2">"Finalization Status"</h3>
                    <div class="overflow-x-auto">
                        <table class="table table-zebra w-full">
                            <thead>
                                <tr>
                                    <th>"User"</th>
                                    <th>"Finalized"</th>
                                </tr>
                            </thead>
                            <tbody>
                                <For
                                    each=move || user_contest_status.get().unwrap_or_default()
                                    key=|ucs| ucs.id
                                    let:ucs
                                >
                                    <tr>
                                        <td>
                                            {move || {
                                                users
                                                    .get()
                                                    .get(&ucs.user_id)
                                                    .map(|u| u.username.clone())
                                                    .unwrap_or_default()
                                            }}
                                        </td>
                                        <td>
                                            {move || {
                                                if ucs.finalized_translations {
                                                    Either::Left(
                                                        view! {
                                                            <span class="text-success">
                                                                <Icon icon=icondata::BsCheckSquare />
                                                            </span>
                                                        },
                                                    )
                                                } else {
                                                    Either::Right(())
                                                }
                                            }}
                                        </td>
                                    </tr>
                                </For>
                                <EmptyRow
                                    when=move || {
                                        user_contest_status.get().unwrap_or_default().is_empty()
                                    }
                                    message="No users found."
                                    colspan="2"
                                />
                            </tbody>
                        </table>
                    </div>
                </div>
            </div>

            <For
                each=move || finalized_languages.get()
                key=|(lang, _contestants)| lang.id
                let((lang, contestants))
            >
                <div class="card bg-base-100 border border-base-300">
                    <div class="card-body">
                        <div class="flex justify-between items-center mb-4">
                            <h3 class="card-title text-xl">{lang.code.clone()}</h3>
                        </div>

                        <div class="overflow-x-auto">
                            <table class="table table-sm w-full">
                                <thead>
                                    <tr>
                                        <th>"Code"</th>
                                        <th>"Printed"</th>
                                        <th>"Action"</th>
                                    </tr>
                                </thead>
                                <tbody>
                                    <For
                                        each=move || contestants.clone()
                                        key=|c| c.id
                                        children=move |c| {
                                            let lang_id = Some(lang.id);
                                            let contestant = c.clone();
                                            view! {
                                                <tr>
                                                    <td>{c.code.clone()}</td>
                                                    <td>
                                                        <input
                                                            type="checkbox"
                                                            class="checkbox checkbox-primary"
                                                            checked=move || printed_contestants.get().contains(&c.id)
                                                            on:change=move |ev| {
                                                                toggle_printed(c.id, event_target_checked(&ev));
                                                            }
                                                        />
                                                    </td>
                                                    <td>
                                                        <button
                                                            class="btn btn-primary btn-xs"
                                                            disabled=move || print_ctx.is_printing.get()
                                                            on:click=move |_| do_print
                                                                .read()(contestant.clone(), lang_id)
                                                        >
                                                            "Print"
                                                        </button>
                                                    </td>
                                                </tr>
                                            }
                                        }
                                    />
                                </tbody>
                            </table>
                        </div>
                    </div>
                </div>
            </For>
        </div>
    }
}

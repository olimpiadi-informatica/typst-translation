use common::contest::ContestWithTasksAndStatus;
use common::contestant::Contestant;
use common::language::Language;
use leptos::prelude::*;

use crate::api_wrapper::{api_get, api_post};
use crate::header::Header;
use crate::home::contestants::ContestantsTable;
use crate::home::languages::LanguagesTable;
use crate::home::translations::Translations;
use crate::show_error;
use crate::user::ExtUserContext;
use crate::util::{LoadError, LoadingState};

mod contestants;
mod languages;
mod translations;

#[component]
pub fn HomePage() -> impl IntoView {
    let contestants = LocalResource::<Option<Vec<Contestant>>>::new(|| async {
        match api_post("/api/user/contestants_with_languages", &()).await {
            Ok(contestants) => Some(contestants),
            Err(e) => {
                show_error!("Failed to fetch contestants: {}", e);
                None
            }
        }
    });

    let all_langs = LocalResource::<Option<Vec<Language>>>::new(|| async {
        match api_get("/api/user/all_languages").await {
            Ok(langs) => Some(langs),
            Err(e) => {
                show_error!("Failed to fetch all languages: {}", e);
                None
            }
        }
    });

    let contests = LocalResource::<Option<Vec<ContestWithTasksAndStatus>>>::new(|| async {
        match api_get("/api/user/translation_status").await {
            Ok(data) => Some(data),
            Err(e) => {
                show_error!("Failed to fetch translation status: {}", e);
                None
            }
        }
    });

    let user_context = expect_context::<ExtUserContext>();
    let user_id = move || user_context.get_user().map(|u| u.id).unwrap_or_default();

    provide_context(contestants);
    provide_context(all_langs);
    provide_context(contests);

    move || match (contestants.get(), all_langs.get(), contests.get()) {
        (Some(Some(contestants)), Some(Some(all_langs)), Some(Some(contests))) => {
            let user_id = user_id();
            let avail_langs = all_langs
                .iter()
                .filter(|lang| lang.public || lang.user_id == user_id)
                .cloned()
                .collect::<Vec<_>>();
            let transl_langs = all_langs
                .iter()
                .filter(|lang| lang.user_id == user_id)
                .cloned()
                .collect::<Vec<_>>();
            view! {
                <div class="container mx-auto max-w-7xl p-4 flex flex-col gap-8">
                    <Header title=Signal::derive(|| "Translation System".to_string()) />
                    <div class="grid grid-cols-1 lg:grid-cols-3 gap-6 items-start">
                        <div class="lg:col-span-2 min-w-0">
                            <ContestantsTable contestants=contestants.clone() avail_langs />
                        </div>
                        <div class="min-w-0">
                            <LanguagesTable transl_langs />
                        </div>
                    </div>
                    <Translations contests all_langs contestants />
                </div>
            }
            .into_any()
        }
        (Some(None), _, _) | (_, Some(None), _) | (_, _, Some(None)) => view! {
            <LoadError
                message="Failed to load translation data."
                class="min-h-screen p-4"
                on_retry=Callback::new(move |_| {
                    contestants.refetch();
                    all_langs.refetch();
                    contests.refetch();
                })
            />
        }
        .into_any(),
        _ => view! { <LoadingState class="h-screen" /> }.into_any(),
    }
}

use common::contest::ContestWithTasksAndStatus;
use common::contestant::Contestant;
use common::language::Language;
use leptos::either::EitherOf3;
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

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct HomeData {
    pub contestants: Vec<Contestant>,
    pub all_langs: Vec<Language>,
    pub contests: Vec<ContestWithTasksAndStatus>,
}

#[derive(Clone, Copy)]
pub(crate) struct HomeState {
    pub data: RwSignal<Option<HomeData>>,
    pub mutation_epoch: StoredValue<u64>,
    pub refetch: Callback<()>,
}

impl HomeState {
    pub fn mutate(&self, f: impl FnOnce(&mut HomeData)) {
        let _ = self.mutation_epoch.try_update_value(|e| *e += 1);
        let _ = self.data.try_update(|opt| {
            if let Some(data) = opt.as_mut() {
                f(data);
            }
        });
    }

    pub fn trigger_refetch(&self) {
        self.refetch.run(());
    }
}

#[component]
pub fn HomePage() -> impl IntoView {
    let latest_data = RwSignal::new(None::<HomeData>);
    let mutation_epoch = StoredValue::new(0u64);
    let home_resource = LocalResource::<Option<(u64, HomeData)>>::new(move || async move {
        let start_epoch = mutation_epoch.try_get_value().unwrap_or(0);
        let res = futures::try_join!(
            api_post::<_, Vec<Contestant>>("/api/user/contestants_with_languages", &()),
            api_get::<Vec<Language>>("/api/user/all_languages"),
            api_get::<Vec<ContestWithTasksAndStatus>>("/api/user/translation_status"),
        );
        match res {
            Ok((contestants, all_langs, contests)) => Some((
                start_epoch,
                HomeData {
                    contestants,
                    all_langs,
                    contests,
                },
            )),
            Err(e) => {
                if !latest_data.is_disposed() {
                    show_error!("Failed to load translation data: {e}");
                }
                None
            }
        }
    });
    Effect::new(move |_| {
        if let Some(Some((fetched_epoch, data))) = home_resource.get()
            && mutation_epoch.try_get_value() == Some(fetched_epoch)
        {
            latest_data.set(Some(data));
        }
    });

    let user_context = expect_context::<ExtUserContext>();
    let user_id = Memo::new(move |_| user_context.get_user().map(|u| u.id).unwrap_or_default());

    let home_state = HomeState {
        data: latest_data,
        mutation_epoch,
        refetch: Callback::new(move |()| {
            home_resource.refetch();
        }),
    };
    provide_context(home_state);

    let has_data = Memo::new(move |_| latest_data.with(Option::is_some));

    view! {
        <div class="min-h-screen flex flex-col">
            <Header title=Signal::derive(|| "Translation System".to_string()) />
            {move || {
                if has_data.get() {
                    EitherOf3::A(
                        view! {
                            <div class="container mx-auto max-w-7xl p-4 flex flex-col gap-8">
                                <div class="grid grid-cols-1 lg:grid-cols-3 gap-6 items-start">
                                    <div class="lg:col-span-2 min-w-0">
                                        <ContestantsTable user_id />
                                    </div>
                                    <div class="min-w-0">
                                        <LanguagesTable user_id />
                                    </div>
                                </div>
                                <Translations />
                            </div>
                        },
                    )
                } else if matches!(home_resource.get(), Some(None)) {
                    EitherOf3::B(
                        view! {
                            <LoadError
                                message="Failed to load translation data."
                                class="flex-1 p-4"
                                on_retry=Callback::new(move |_| {
                                    home_resource.set(None);
                                    home_resource.refetch();
                                })
                            />
                        },
                    )
                } else {
                    EitherOf3::C(view! { <LoadingState class="flex-1" /> })
                }
            }}
        </div>
    }
}

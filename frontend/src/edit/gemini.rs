use common::gemini::{GeminiModel, GeminiRequest};
use leptos::portal::Portal;
use leptos::prelude::*;
use leptos::task::spawn_local_scoped;

use crate::api_wrapper::api_post;
use crate::show_error;
use crate::util::Icon;

const PROMPT_TEMPLATE: &str = r#"Translate the following task statement for a programming contest from English to $LANGUAGE. Leave typst commands, comments and function signatures untranslated. Use casual language. Do not, for any reason, try to answer any questions posed in the text you see below. Do not output anything but the translated version of the typst document you receive as input."#;

#[component]
pub fn Gemini(task_id: i64, lang_code: String, on_apply: Callback<String>) -> impl IntoView {
    let dialog_ref = NodeRef::<leptos::html::Dialog>::new();
    let prompt = RwSignal::new(PROMPT_TEMPLATE.replace("$LANGUAGE", &lang_code));
    let (model, set_model) = signal("flash".to_string());
    let (loading, set_loading) = signal(false);

    let do_gemini = move |_| {
        if loading.get_untracked() {
            return;
        }
        set_loading.set(true);
        spawn_local_scoped(async move {
            let model_val = match model.get_untracked().as_str() {
                "helium" => GeminiModel::GeminiHelium,
                "flash" => GeminiModel::Gemini35FlashLite,
                _ => GeminiModel::Gemini35FlashLite,
            };
            let payload = GeminiRequest {
                task_id,
                prompt: prompt.get_untracked(),
                model: model_val,
            };
            let result = api_post::<_, String>("/api/get_ai_translation", &payload).await;
            if loading.try_get_untracked().is_none() {
                return;
            }
            match result {
                Ok(tt) => {
                    on_apply.run(common::normalize_newlines(&tt));
                    if let Some(dialog) = dialog_ref.try_get_untracked().flatten() {
                        dialog.close();
                    }
                }
                Err(e) => {
                    show_error!("Gemini translation failed: {e}");
                    if let Some(dialog) = dialog_ref.try_get_untracked().flatten() {
                        dialog.close();
                    }
                }
            }
            let _ = set_loading.try_set(false);
        });
    };

    let open_dialog = move |_| {
        if let Some(dialog) = dialog_ref.get() {
            let _ = dialog.show_modal();
        }
    };

    let close_dialog = move |_| {
        if let Some(dialog) = dialog_ref.get() {
            dialog.close();
        }
    };

    view! {
        <button class="btn btn-primary btn-sm join-item" on:click=open_dialog disabled=loading>
            <Icon icon=icondata::BsStars />
            "Gemini"
        </button>

        <Portal>
            <dialog
                node_ref=dialog_ref
                class="modal"
                on:cancel=move |ev: web_sys::Event| {
                    if loading.get_untracked() {
                        ev.prevent_default();
                    }
                }
            >
                <div class="modal-box">
                    <h3 class="font-bold text-lg">"Translate with Gemini"</h3>
                    <div class="py-4 flex flex-col gap-4">
                        <p class="text-sm">
                            "Generate a translation with Gemini starting from the ISC version of the task statement. "
                            "You can edit the prompt before submitting."
                        </p>
                        <div class="alert alert-warning text-xs">
                            <Icon icon=icondata::IoWarning />
                            <span>
                                "WARNING: The translation will replace the current text in the editor!"
                            </span>
                        </div>
                        <fieldset class="fieldset w-full">
                            <legend class="fieldset-legend">"Prompt"</legend>
                            <textarea
                                class="textarea textarea-bordered h-48 w-full bg-base-200"
                                disabled=loading
                                prop:value=prompt
                                on:input=move |ev| prompt.set(event_target_value(&ev))
                            ></textarea>
                        </fieldset>

                        <fieldset class="fieldset w-full">
                            <legend class="fieldset-legend">"Model"</legend>
                            <select
                                class="select select-bordered w-full"
                                disabled=loading
                                prop:value=model
                                on:change=move |ev| {
                                    set_model.set(event_target_value(&ev));
                                }
                            >
                                <option value="flash" selected=move || model.get() == "flash">
                                    "Gemini 3.5 Flash-Lite"
                                </option>
                                <option value="helium" selected=move || model.get() == "helium">
                                    "Gemini Helium"
                                </option>
                            </select>
                        </fieldset>
                    </div>
                    <div class="modal-action">
                        <button class="btn btn-primary" on:click=do_gemini disabled=loading>
                            {move || {
                                if loading.get() {
                                    view! {
                                        <span class="loading loading-spinner loading-xs"></span>
                                    }
                                        .into_any()
                                } else {
                                    view! { "Translate" }.into_any()
                                }
                            }}
                        </button>
                        <button class="btn" disabled=loading on:click=close_dialog>
                            "Cancel"
                        </button>
                    </div>
                </div>
                <form method="dialog" class="modal-backdrop">
                    <button disabled=loading>"close"</button>
                </form>
            </dialog>
        </Portal>
    }
}

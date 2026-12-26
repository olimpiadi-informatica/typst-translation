use std::time::Duration;

use leptos::prelude::*;
use leptos::server::codee::string::JsonSerdeCodec;
use leptos::task::spawn_local_scoped;
use leptos_use_color_mode::ColorMode;
use leptos_use_storage::use_local_storage;
use tracing::info;
use wasm_bindgen::JsCast;
use web_sys::HtmlAnchorElement;

use crate::compilation_manager::{CompilationManager, CompilationStatus};
use crate::editor::{Editor, KeyboardMode};
use crate::show_error;
use crate::typst::{TypstCompilationMessage, TypstCompilationResult};
use crate::util::Icon;

const PREVIEW: &str = "preview";
const MESSAGES: &str = "messages";
const ISC: &str = "isc";

#[component]
fn CompilationMessage(
    message: Signal<TypstCompilationMessage>,
    current_file: Option<Signal<String>>,
    on_jump: Option<Callback<usize>>,
) -> impl IntoView {
    let alert_class = move || {
        if message.read().is_fatal {
            "text-error"
        } else {
            "text-warning"
        }
    };
    let msg = move || {
        if message.read().is_fatal {
            "ERROR"
        } else {
            "WARNING"
        }
    };
    let is_current_file = move || match (message.read().file.as_deref(), current_file) {
        (Some(f), Some(cur)) => f.trim_start_matches("./") == cur.read().trim_start_matches("./"),
        (None, _) => false,
        (Some(_), None) => true,
    };
    let can_jump = move || on_jump.is_some() && is_current_file();
    let location = move || {
        let m = message.get();
        let pos = if let (Some(l), Some(c)) = (m.line, m.column) {
            format!("L{}:C{}", l, c)
        } else {
            format!("{}..{}", m.span.start, m.span.end)
        };
        if let Some(f) = m.file {
            format!("{f} {pos}")
        } else {
            pos
        }
    };
    view! {
        <div
            class="mb-2 text-sm rounded px-2 py-1.5 -mx-2 transition-colors"
            class:cursor-pointer=can_jump
            class:hover:bg-base-200=can_jump
            title=move || can_jump().then_some("Jump to location in editor")
            on:click=move |_| {
                if can_jump() && let Some(on_jump) = on_jump {
                    on_jump.run(message.read_untracked().span.start);
                }
            }
        >
            <div>
                <strong class=alert_class>{msg}</strong>
                <span class="opacity-70 mx-1">"@"</span>
                <code class="bg-base-200 px-1 rounded" class:underline=can_jump>
                    {location}
                </code>
                <span class="ml-2">{move || message.get().message.to_string()}</span>
            </div>
            {move || {
                let hints = message.get().hints;
                (!hints.is_empty())
                    .then(|| {
                        view! {
                            <div class="mt-1 ml-4 space-y-0.5 text-xs opacity-75">
                                {hints
                                    .into_iter()
                                    .map(|hint| {
                                        view! {
                                            <div>
                                                <span class="font-semibold">"Hint: "</span>
                                                {hint.to_string()}
                                            </div>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        }
                    })
            }}
        </div>
    }
}

fn download(name: &str, data: &[u8]) -> Result<(), String> {
    let array8 = js_sys::Uint8Array::from(data);
    let array = js_sys::Array::of1(&array8);
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type("application/pdf");
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&array, &opts)
        .map_err(|e| format!("{e:?}"))?;
    let url = web_sys::Url::create_object_url_with_blob(&blob).map_err(|e| format!("{e:?}"))?;
    let revoke_url = url.clone();
    set_timeout(
        move || {
            let _ = web_sys::Url::revoke_object_url(&revoke_url);
        },
        Duration::from_secs(60),
    );
    let d = window().document().ok_or("no document")?;
    let a = d
        .create_element("a")
        .map_err(|e| format!("{e:?}"))?
        .dyn_into::<HtmlAnchorElement>()
        .map_err(|e| format!("{e:?}"))?;
    a.set_download(name);
    a.set_href(&url);
    d.body()
        .ok_or("no body")?
        .append_child(&a)
        .map_err(|e| format!("{e:?}"))?;
    a.click();
    a.remove();
    Ok(())
}

fn create_svg_blob_url(svg: &str) -> Option<String> {
    let array8 = js_sys::Uint8Array::from(svg.as_bytes());
    let array = js_sys::Array::of1(&array8);
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type("image/svg+xml;charset=utf-8");
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&array, &opts).ok()?;
    web_sys::Url::create_object_url_with_blob(&blob).ok()
}

#[component]
pub fn CompilationResults(
    #[prop(into)] results: Signal<TypstCompilationResult>,
    #[prop(into)] status: Signal<CompilationStatus>,
    #[prop(default = None)] isc_source: Option<Signal<Option<String>>>,
    #[prop(default = None)] current_file: Option<Signal<String>>,
    #[prop(default = None)] on_jump: Option<Callback<usize>>,
    #[prop(optional, into)] class: Option<String>,
) -> impl IntoView {
    let (tab, set_tab) = signal(PREVIEW.to_string());
    let show_isc = Signal::derive(move || isc_source.and_then(|s| s.get()).is_some());
    Effect::new(move || {
        if !show_isc.get() && tab.get_untracked() == ISC {
            set_tab.set(PREVIEW.to_string());
        }
    });
    let (raw_zoom, set_zoom, _) =
        use_local_storage::<u32, JsonSerdeCodec>("typst-translation-preview-zoom");
    let zoom = Signal::derive(move || {
        let z = raw_zoom.get();
        if z == 0 { 100 } else { z.clamp(50, 200) }
    });
    let last_svg_urls = RwSignal::new(Vec::<String>::new());
    let last_svg_sources = StoredValue::new(Vec::<String>::new());
    let page_count = Signal::derive(move || last_svg_urls.read().len());

    on_cleanup(move || {
        last_svg_urls.try_with_untracked(|urls| {
            for url in urls {
                if !url.is_empty() {
                    let _ = web_sys::Url::revoke_object_url(url);
                }
            }
        });
    });

    let update_svg_pages = move |new_pages: &[String]| {
        let prev_urls = last_svg_urls.get_untracked();
        let prev_sources = last_svg_sources.get_value();
        let mut new_urls = Vec::with_capacity(new_pages.len());
        let mut to_revoke = Vec::new();

        for (i, svg) in new_pages.iter().enumerate() {
            let reusable = prev_sources.get(i).is_some_and(|old| old == svg)
                && prev_urls.get(i).is_some_and(|u| !u.is_empty());
            if reusable {
                new_urls.push(prev_urls[i].clone());
            } else {
                if let Some(old_url) = prev_urls.get(i)
                    && !old_url.is_empty()
                {
                    to_revoke.push(old_url.clone());
                }
                new_urls.push(create_svg_blob_url(svg).unwrap_or_default());
            }
        }

        if prev_urls.len() > new_pages.len() {
            for old_url in &prev_urls[new_pages.len()..] {
                if !old_url.is_empty() {
                    to_revoke.push(old_url.clone());
                }
            }
        }

        last_svg_sources.set_value(new_pages.to_vec());
        last_svg_urls.set(new_urls);

        if !to_revoke.is_empty() {
            request_animation_frame(move || {
                for url in to_revoke {
                    let _ = web_sys::Url::revoke_object_url(&url);
                }
            });
        }
    };

    let num_messages = Signal::derive(move || results.read().messages.len());
    let badge_class = Signal::derive(move || {
        let r = results.read();
        if r.messages.is_empty() {
            "badge-success"
        } else if r.document.is_none() {
            "badge-error"
        } else {
            "badge-warning"
        }
    });

    Effect::new(move || {
        let r = results.read();
        info!(results = ?*r);
        if let Some(doc) = &r.document {
            update_svg_pages(&doc.svg_pages);
        } else if r.messages.is_empty() {
            update_svg_pages(&[]);
        }
        let cur = tab.get_untracked();
        if cur == PREVIEW
            && r.document.is_none()
            && !r.messages.is_empty()
            && last_svg_urls.with_untracked(|p| p.is_empty())
        {
            set_tab.set(MESSAGES.to_string());
        } else if cur == MESSAGES && r.messages.is_empty() && r.document.is_some() {
            set_tab.set(PREVIEW.to_string());
        }
    });

    let compilation_manager = expect_context::<CompilationManager>();
    let (generating_pdf, set_generating_pdf) = signal(false);

    let download_pdf = move |_| {
        if generating_pdf.get_untracked() {
            return;
        }
        set_generating_pdf.set(true);
        let compilation_manager = compilation_manager.clone();
        spawn_local_scoped(async move {
            match compilation_manager.compile_pdf().await {
                Ok(pdf) => {
                    if let Err(e) = download("statement.pdf", &pdf) {
                        show_error!("Failed to download PDF: {e}");
                    }
                }
                Err(e) => {
                    show_error!("Failed to generate PDF: {e}");
                }
            }
            let _ = set_generating_pdf.try_set(false);
        });
    };

    view! {
        <div class=move || {
            format!("flex flex-col bg-base-200 {}", class.as_ref().cloned().unwrap_or_default())
        }>
            <div class="shrink-0 flex flex-wrap justify-between items-center gap-2 px-3 py-2 bg-base-100 border-b border-base-300">
                <div class="tabs tabs-box">
                    <button
                        class="tab"
                        class:tab-active=move || tab.get() == PREVIEW
                        on:click=move |_| set_tab.set(PREVIEW.to_string())
                    >
                        "Preview"
                    </button>
                    <button
                        class="tab gap-2"
                        class:tab-active=move || tab.get() == MESSAGES
                        on:click=move |_| set_tab.set(MESSAGES.to_string())
                    >
                        "Messages"
                        <span class=move || {
                            format!("badge badge-sm {}", badge_class.get())
                        }>{num_messages}</span>
                    </button>
                    <Show when=move || show_isc.get()>
                        <button
                            class="tab"
                            class:tab-active=move || tab.get() == ISC
                            on:click=move |_| set_tab.set(ISC.to_string())
                        >
                            "ISC"
                        </button>
                    </Show>
                </div>
                <div class="flex items-center gap-2">
                    {move || match status.get() {
                        CompilationStatus::OutOfDate => {
                            view! {
                                <span class="flex items-center gap-1 text-xs opacity-70">
                                    <span class="loading loading-spinner loading-xs"></span>
                                    "Compiling..."
                                </span>
                            }
                                .into_any()
                        }
                        CompilationStatus::CompilationFailure => {
                            view! { <span class="badge badge-error badge-sm">"Error"</span> }
                                .into_any()
                        }
                        CompilationStatus::Ready => ().into_any(),
                    }} <Show when=move || page_count.get() != 0>
                        <span class="text-xs opacity-70 whitespace-nowrap">
                            {move || {
                                let n = page_count.get();
                                if n == 1 { "1 page".to_string() } else { format!("{n} pages") }
                            }}
                        </span>
                    </Show> <Show when=move || tab.get() == PREVIEW>
                        <div class="join border border-base-300 rounded-field">
                            <button
                                type="button"
                                class="btn btn-ghost btn-xs join-item px-2"
                                aria-label="Zoom out"
                                disabled=move || zoom.get() <= 50
                                on:click=move |_| {
                                    set_zoom.set(zoom.get_untracked().saturating_sub(25).max(50))
                                }
                            >
                                "-"
                            </button>
                            <button
                                type="button"
                                class="btn btn-ghost btn-xs join-item tabular-nums px-1.5"
                                title="Reset zoom"
                                on:click=move |_| set_zoom.set(100)
                            >
                                {move || format!("{}%", zoom.get())}
                            </button>
                            <button
                                type="button"
                                class="btn btn-ghost btn-xs join-item px-2"
                                aria-label="Zoom in"
                                disabled=move || zoom.get() == 200
                                on:click=move |_| {
                                    set_zoom.set((zoom.get_untracked() + 25).min(200))
                                }
                            >
                                "+"
                            </button>
                        </div>
                    </Show>
                    <button
                        class="btn btn-ghost btn-sm gap-2"
                        disabled=move || results.read().document.is_none() || generating_pdf.get()
                        on:click=download_pdf
                    >
                        {move || {
                            if generating_pdf.get() {
                                view! { <span class="loading loading-spinner loading-xs"></span> }
                                    .into_any()
                            } else {
                                view! { <Icon icon=icondata::AiDownloadOutlined /> }.into_any()
                            }
                        }}
                        "PDF"
                    </button>
                </div>
            </div>
            <div class="flex-1 min-h-0 flex flex-col overflow-hidden bg-base-200">
                <div class="flex-1 min-h-0 overflow-auto p-4" class:hidden=move || tab.get() == ISC>
                    <div
                        class="transition-opacity"
                        class:hidden=move || tab.get() != PREVIEW
                        class:opacity-60=move || results.read().document.is_none()
                    >
                        <For each=move || 0..page_count.get() key=|x| *x let(idx)>
                            <div
                                class="page-svg-container bg-white shadow-sm mb-4 mx-auto"
                                style=move || {
                                    let z = zoom.get();
                                    format!("width: {z}%; max-width: {}px;", (896 * z) / 100)
                                }
                            >
                                <img
                                    src=move || {
                                        last_svg_urls.read().get(idx).cloned().unwrap_or_default()
                                    }
                                    alt=format!("Page {}", idx + 1)
                                    class="w-full h-auto block select-none"
                                    draggable="false"
                                />
                            </div>
                        </For>
                    </div>
                    <div
                        class:hidden=move || tab.get() != MESSAGES
                        class="bg-base-100 p-4 rounded-lg shadow-inner"
                    >
                        <For each=move || { 0..results.read().messages.len() } key=|x| *x let(idx)>
                            <CompilationMessage
                                message=Signal::derive(move || {
                                    results.read().messages.get(idx).cloned().unwrap_or_default()
                                })
                                current_file=current_file
                                on_jump=on_jump
                            />
                        </For>
                        <Show when=move || results.read().messages.is_empty()>
                            <p class="text-success text-center italic">
                                "No compilation messages."
                            </p>
                        </Show>
                    </div>
                </div>
                {isc_source
                    .is_some()
                    .then(|| {
                        let color_mode = expect_context::<Signal<ColorMode>>();
                        view! {
                            <div
                                class="flex-1 min-h-0 h-full overflow-hidden"
                                class:hidden=move || tab.get() != ISC
                            >
                                <Editor
                                    value=Signal::derive(move || {
                                        isc_source.and_then(|s| s.get()).unwrap_or_default()
                                    })
                                    name="isc-reference"
                                    readonly=Signal::derive(|| true)
                                    kb_mode=Signal::derive(|| KeyboardMode::Standard)
                                    color_mode=color_mode
                                    attr:class="h-full"
                                />
                            </div>
                        }
                    })}
            </div>
        </div>
    }
}

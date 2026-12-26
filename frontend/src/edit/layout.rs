use leptos::ev;
use leptos::prelude::*;
use leptos::server::codee::string::JsonSerdeCodec;
use leptos_use_color_mode::ColorMode;
use leptos_use_event_listener::use_event_listener;
use leptos_use_storage::use_local_storage;

use crate::compilation_manager::CompilationManager;
use crate::compilation_results::CompilationResults;
use crate::editor::{Editor, KeyboardMode};

#[component]
pub fn SplitEditorLayout(
    contents: RwSignal<String>,
    readonly: Memo<bool>,
    on_change: Box<dyn Fn()>,
    ctrl_enter: Box<dyn Fn()>,
    kb_mode: Signal<KeyboardMode>,
) -> impl IntoView {
    let (split_width, set_split_width, _) =
        use_local_storage::<f64, JsonSerdeCodec>("typst-translation-split-width");

    if split_width.get_untracked() == 0.0 {
        set_split_width.set(50.0);
    }

    let mobile_pane = RwSignal::new("editor");
    let container_ref = NodeRef::<leptos::html::Div>::new();
    let is_dragging = RwSignal::new(false);
    let _ = use_event_listener(
        window(),
        ev::pointermove,
        move |ev: web_sys::PointerEvent| {
            if is_dragging.get_untracked()
                && let Some(container) = container_ref.get_untracked()
            {
                let rect = container.get_bounding_client_rect();
                let width = rect.width();
                if width > 0.0 {
                    let x = ev.client_x() as f64 - rect.left();
                    let percent = ((x / width) * 100.0).clamp(25.0, 75.0);
                    set_split_width.set(percent);
                }
            }
        },
    );

    let _ = use_event_listener(window(), ev::pointerup, move |_| {
        is_dragging.set(false);
    });

    let _ = use_event_listener(window(), ev::pointercancel, move |_| {
        is_dragging.set(false);
    });

    let compilation_manager = expect_context::<CompilationManager>();
    let color_mode = expect_context::<Signal<ColorMode>>();

    let cm = compilation_manager.clone();
    let diagnostics = Signal::derive(move || {
        cm.get_result()
            .get()
            .messages
            .iter()
            .cloned()
            .collect::<Vec<_>>()
    });

    view! {
        <div class="flex-1 flex flex-col overflow-hidden min-h-0">
            <div class="lg:hidden flex justify-center p-2 bg-base-100 border-b border-base-300 shrink-0">
                <div role="tablist" class="tabs tabs-box tabs-sm">
                    <button
                        type="button"
                        role="tab"
                        class="tab"
                        class:tab-active=move || mobile_pane.get() == "editor"
                        on:click=move |_| mobile_pane.set("editor")
                    >
                        "Editor"
                    </button>
                    <button
                        type="button"
                        role="tab"
                        class="tab"
                        class:tab-active=move || mobile_pane.get() == "preview"
                        on:click=move |_| mobile_pane.set("preview")
                    >
                        "Preview"
                    </button>
                </div>
            </div>
            <div
                node_ref=container_ref
                style=move || format!("--split-width: {}%;", split_width.get())
                class="flex-1 flex overflow-hidden relative min-h-0"
                class:select-none=move || is_dragging.get()
            >
                <div
                    class="h-full w-full lg:w-[var(--split-width)] lg:shrink-0 lg:block min-w-0"
                    class:hidden=move || mobile_pane.get() != "editor"
                >
                    <Editor
                        contents
                        name="statement-editor"
                        readonly
                        ctrl_enter
                        on_change
                        kb_mode
                        diagnostics=diagnostics
                        color_mode=color_mode
                        attr:class="h-full"
                    />
                </div>
                <div
                    class="hidden lg:flex w-2 shrink-0 cursor-ew-resize hover:bg-primary/40 active:bg-primary transition-colors bg-base-300 h-full z-10 items-center justify-center touch-none"
                    on:pointerdown=move |ev: web_sys::PointerEvent| {
                        ev.prevent_default();
                        is_dragging.set(true);
                    }
                >
                    <div class="w-0.5 h-8 rounded-full bg-base-content/30" />
                </div>
                <div
                    class="h-full w-full lg:flex-1 lg:block min-w-0"
                    class:hidden=move || mobile_pane.get() != "preview"
                >
                    <CompilationResults
                        results=compilation_manager.get_result()
                        status=compilation_manager.get_status()
                        class="h-full"
                    />
                </div>
            </div>
        </div>
    }
}

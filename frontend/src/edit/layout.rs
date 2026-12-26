use leptos::ev;
use leptos::prelude::*;
use leptos::reactive::owner::WeakOwner;
use leptos::server::codee::string::JsonSerdeCodec;
use leptos::task::spawn_local_scoped;
use leptos_use_color_mode::ColorMode;
use leptos_use_event_listener::use_event_listener;
use leptos_use_storage::use_local_storage;

use crate::compilation_manager::CompilationManager;
use crate::compilation_results::{CompilationResults, PreviewHandle};
use crate::editor::{Editor, EditorHandle, KeyboardMode};

#[component]
pub fn SplitEditorLayout(
    #[prop(into)] value: Signal<String>,
    on_change: Callback<String>,
    #[prop(into)] readonly: Signal<bool>,
    ctrl_enter: Box<dyn Fn()>,
    #[prop(optional)] on_save: Option<Callback<()>>,
    #[prop(default = None)] isc_source: Option<Signal<Option<String>>>,
    #[prop(default = None)] current_file: Option<Signal<String>>,
    #[prop(default = None)] reset_key: Option<Signal<String>>,
    kb_mode: Signal<KeyboardMode>,
    toolbar: AnyView,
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

    if let Some(on_save) = on_save {
        let owner = Owner::current().map(|o| o.downgrade());
        let _ = use_event_listener(window(), ev::keydown, move |ev: web_sys::KeyboardEvent| {
            if !ev.default_prevented()
                && !ev.repeat()
                && !ev.alt_key()
                && !ev.shift_key()
                && (ev.ctrl_key() || ev.meta_key())
                && ev.key().eq_ignore_ascii_case("s")
            {
                ev.prevent_default();
                let emacs_ctrl_s = kb_mode.try_get_untracked() == Some(KeyboardMode::Emacs)
                    && ev.ctrl_key()
                    && !ev.meta_key();
                if !emacs_ctrl_s && let Some(owner) = owner.as_ref().and_then(WeakOwner::upgrade) {
                    owner.with(|| on_save.run(()));
                }
            }
        });
    }

    let compilation_manager = expect_context::<CompilationManager>();
    let color_mode = expect_context::<Signal<ColorMode>>();

    let cm = compilation_manager.clone();
    let diagnostics = Signal::derive(move || {
        let cur = current_file.map(|f| f.get());
        cm.get_result()
            .get()
            .messages
            .iter()
            .filter(|msg| match (&msg.file, &cur) {
                (Some(file), Some(cur)) => {
                    file.trim_start_matches("./") == cur.trim_start_matches("./")
                }
                (_, None) => true,
                (None, Some(_)) => false,
            })
            .cloned()
            .collect::<Vec<_>>()
    });

    let editor_handle = EditorHandle::new();
    let preview_handle = PreviewHandle::new();

    let on_jump = Callback::new(move |offset: usize| {
        mobile_pane.set("editor");
        request_animation_frame(move || editor_handle.jump_to(offset));
    });

    let cm = compilation_manager.clone();
    let on_sync_to_preview = Callback::new(move |_| {
        let Some(offset) = editor_handle.cursor_byte_offset() else {
            return;
        };
        let Some(file) = current_file.map(|f| f.get_untracked()) else {
            return;
        };
        let cm = cm.clone();
        spawn_local_scoped(async move {
            if let Some(rect) = cm.jump_from_cursor(file.clone(), offset).await
                && current_file
                    .and_then(|f| f.try_get_untracked())
                    .is_some_and(|cur| cur == file)
                && preview_handle.jump_to(rect)
            {
                let _ = mobile_pane.try_set("preview");
            }
        });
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
                class="flex-1 flex flex-col lg:grid lg:grid-cols-[var(--split-width)_8px_minmax(0,1fr)] lg:grid-rows-[auto_minmax(0,1fr)] overflow-hidden relative min-h-0"
                class:select-none=move || is_dragging.get()
            >
                <div
                    class="flex-1 flex flex-col lg:grid lg:grid-rows-subgrid lg:row-span-2 lg:col-start-1 min-w-0 min-h-0"
                    class:hidden=move || mobile_pane.get() != "editor"
                >
                    <div class="shrink-0 flex flex-wrap items-center justify-between gap-x-4 gap-y-2 px-3 py-2 bg-base-100 border-b border-base-300">
                        {toolbar}
                    </div>
                    <div class="flex-1 min-h-0 h-full overflow-hidden">
                        <Editor
                            value
                            on_change=Some(on_change)
                            name="statement-editor"
                            readonly
                            ctrl_enter
                            on_save=on_save
                            kb_mode
                            diagnostics=diagnostics
                            handle=editor_handle
                            on_sync=Some(on_sync_to_preview)
                            reset_key=reset_key
                            color_mode=color_mode
                            attr:class="h-full"
                        />
                    </div>
                </div>
                <div
                    class="hidden lg:flex lg:row-span-2 lg:col-start-2 w-2 cursor-ew-resize hover:bg-primary/40 active:bg-primary transition-colors bg-base-300 h-full z-10 items-center justify-center touch-none"
                    on:pointerdown=move |ev: web_sys::PointerEvent| {
                        ev.prevent_default();
                        is_dragging.set(true);
                    }
                >
                    <div class="w-0.5 h-8 rounded-full bg-base-content/30" />
                </div>
                <div
                    class="flex-1 flex flex-col lg:grid lg:grid-rows-subgrid lg:row-span-2 lg:col-start-3 min-w-0 min-h-0 bg-base-200"
                    class:hidden=move || mobile_pane.get() != "preview"
                >
                    <CompilationResults
                        results=compilation_manager.get_result()
                        status=compilation_manager.get_status()
                        isc_source=isc_source
                        current_file=current_file
                        on_jump=Some(on_jump)
                        preview_handle=preview_handle
                        on_sync_to_preview=Some(on_sync_to_preview)
                        class="flex-1 min-h-0 lg:contents"
                    />
                </div>
            </div>
        </div>
    }
}

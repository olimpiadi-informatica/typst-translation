use leptos::prelude::*;
use leptos_use_color_mode::ColorMode;
use serde::{Deserialize, Serialize};
use strum::VariantArray;
use wasm_bindgen::prelude::*;
use web_sys::js_sys::Function;

#[wasm_bindgen(raw_module = "./codemirror.js")]
extern "C" {
    type CM6Editor;

    #[wasm_bindgen(constructor)]
    fn new(id: &str) -> CM6Editor;

    #[wasm_bindgen(method, js_name = "setOnchange")]
    fn set_onchange(this: &CM6Editor, onchange: Function);

    #[wasm_bindgen(method, js_name = "setExec")]
    fn set_exec(this: &CM6Editor, exec: Function);

    #[wasm_bindgen(method, js_name = "setDark")]
    fn set_dark(this: &CM6Editor, dark: bool);

    #[wasm_bindgen(method, js_name = "setReadOnly")]
    fn set_readonly(this: &CM6Editor, readonly: bool);

    #[wasm_bindgen(method, js_name = "getText")]
    fn get_text(this: &CM6Editor) -> String;

    #[wasm_bindgen(method, js_name = "setText")]
    fn set_text(this: &CM6Editor, value: String);

    #[wasm_bindgen(method, js_name = "setKeymap")]
    fn set_keymap(this: &CM6Editor, kbh: &str);

    #[wasm_bindgen(method, js_name = "setDiagnostics")]
    fn set_diagnostics(this: &CM6Editor, diagnostics: JsValue);

    #[wasm_bindgen(js_name = "makeMergeView")]
    fn make_merge_view(id: &str, first: &str, second: &str, dark: bool);
}

#[derive(Serialize)]
struct JsDiagnostic {
    from: usize,
    to: usize,
    severity: &'static str,
    message: String,
}

#[derive(
    PartialEq, Eq, Clone, Copy, Hash, Debug, Serialize, Deserialize, Default, strum::VariantArray,
)]
pub enum KeyboardMode {
    #[default]
    Standard,
    Vim,
    Emacs,
}

fn select_kb_mode_str(kb_mode: KeyboardMode) -> &'static str {
    match kb_mode {
        KeyboardMode::Vim => "Vim mode",
        KeyboardMode::Emacs => "Emacs mode",
        KeyboardMode::Standard => "Standard mode",
    }
}

fn kb_mode_from_str(s: &str) -> KeyboardMode {
    KeyboardMode::VARIANTS
        .iter()
        .copied()
        .find(|x| select_kb_mode_str(*x) == s)
        .unwrap()
}

#[component]
pub fn KeyboardModeSelect(
    kb_mode: Signal<KeyboardMode>,
    set_kb_mode: WriteSignal<KeyboardMode>,
) -> impl IntoView {
    view! {
        <select
            class="select select-bordered select-sm w-auto"
            aria-label="Keyboard mode"
            on:change=move |ev| {
                set_kb_mode.set(kb_mode_from_str(&event_target_value(&ev)));
            }
        >
            <For each=move || KeyboardMode::VARIANTS key=|x| *x let(v)>
                <option selected=move || {
                    kb_mode.get() == *v
                }>{move || select_kb_mode_str(*v)}</option>
            </For>
        </select>
    }
}

#[component]
pub fn Editor(
    contents: RwSignal<String>,
    name: &'static str,
    #[prop(into)] readonly: Signal<bool>,
    #[prop(optional)] ctrl_enter: Option<Box<dyn Fn()>>,
    #[prop(optional)] on_change: Option<Box<dyn Fn()>>,
    #[prop(into)] kb_mode: Signal<KeyboardMode>,
    #[prop(optional)] diagnostics: Option<Signal<Vec<crate::typst::TypstCompilationMessage>>>,
    color_mode: Signal<ColorMode>,
) -> impl IntoView {
    let cm6 = RwSignal::new_local(None);

    let onchange = {
        move |_: JsValue| {
            cm6.with_untracked(|x: &Option<CM6Editor>| {
                let Some(cm6) = x else {
                    return;
                };
                let data = cm6.get_text();
                contents.maybe_update(|x| {
                    if *x != data {
                        *x = data;
                        true
                    } else {
                        false
                    }
                });
            });
            if let Some(on_change) = on_change.as_ref() {
                on_change();
            }
        }
    };

    let id = format!("{name}-editor");
    let editor_div_ref = NodeRef::new();
    {
        let id = id.clone();
        editor_div_ref.on_load(move |_| {
            let editor = CM6Editor::new(&id);
            if let Some(ctrl_enter) = ctrl_enter {
                editor.set_exec(Closure::wrap(ctrl_enter).into_js_value().unchecked_into());
            }
            editor.set_onchange(
                Closure::<dyn Fn(_)>::new(onchange)
                    .into_js_value()
                    .unchecked_into(),
            );
            cm6.set(Some(editor));
        });
    }

    if let Some(diagnostics) = diagnostics {
        Effect::new(move |_| {
            cm6.with(|x| {
                let Some(cm6) = x else {
                    return;
                };
                let msgs = diagnostics.get();
                let text = contents.get_untracked();
                let js_diagnostics = msgs
                    .into_iter()
                    .map(|msg| {
                        let from = text
                            .get(..msg.span.start)
                            .unwrap_or(&text)
                            .encode_utf16()
                            .count();
                        let to = text
                            .get(..msg.span.end)
                            .unwrap_or(&text)
                            .encode_utf16()
                            .count();
                        JsDiagnostic {
                            from,
                            to,
                            severity: if msg.is_fatal { "error" } else { "warning" },
                            message: msg.message.to_string(),
                        }
                    })
                    .collect::<Vec<_>>();
                cm6.set_diagnostics(serde_wasm_bindgen::to_value(&js_diagnostics).unwrap());
            });
        });
    }

    Effect::new(move |_| {
        cm6.with(|x| {
            let Some(cm6) = x else {
                return;
            };
            cm6.set_dark(color_mode.get() != ColorMode::Light);
        });
    });

    Effect::new(move |_| {
        cm6.with(|x| {
            let Some(cm6) = x else {
                return;
            };
            let text = contents.get();
            if text != cm6.get_text() {
                cm6.set_text(text);
            }
        });
    });

    Effect::new(move |_| {
        cm6.with(|x| {
            let Some(cm6) = x else {
                return;
            };
            cm6.set_readonly(readonly.get());
        });
    });

    Effect::new(move |_| {
        cm6.with(|x| {
            let Some(cm6) = x else {
                return;
            };
            match kb_mode.get() {
                KeyboardMode::Standard => cm6.set_keymap(""),
                KeyboardMode::Vim => cm6.set_keymap("vim"),
                KeyboardMode::Emacs => cm6.set_keymap("emacs"),
            }
        });
    });

    view! {
        <div
            id=id
            node_ref=editor_div_ref
            style="height: 100%; width: 100%; font-size: 1.2em;"
        ></div>
    }
}

#[component]
pub fn DiffViewer(
    first: Signal<String>,
    second: Signal<String>,
    name: &'static str,
    color_mode: Signal<ColorMode>,
) -> impl IntoView {
    let id = format!("{name}-diff-viewer");
    let editor_div_ref = NodeRef::new();
    {
        let id = id.clone();
        Effect::new(move |_| {
            let _ = editor_div_ref.get();
            make_merge_view(
                &id,
                &first.read(),
                &second.read(),
                color_mode.get() != ColorMode::Light,
            );
        });
    }
    view! {
        <div
            id=id
            node_ref=editor_div_ref
            style="height: 100%; width: 100%; font-size: 1.2em;"
        ></div>
    }
}

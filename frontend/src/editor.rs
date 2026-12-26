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
    fn new(element: &leptos::web_sys::HtmlDivElement) -> CM6Editor;

    #[wasm_bindgen(method)]
    fn destroy(this: &CM6Editor);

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
    fn set_text(this: &CM6Editor, value: &str);

    #[wasm_bindgen(method, js_name = "setKeymap")]
    fn set_keymap(this: &CM6Editor, kbh: &str);

    #[wasm_bindgen(method, js_name = "setDiagnostics")]
    fn set_diagnostics(this: &CM6Editor, diagnostics: JsValue);

    type CM6MergeView;

    #[wasm_bindgen(method)]
    fn destroy(this: &CM6MergeView);

    #[wasm_bindgen(js_name = "makeMergeView")]
    fn make_merge_view(
        parent: &leptos::web_sys::HtmlDivElement,
        first: &str,
        second: &str,
        dark: bool,
    ) -> CM6MergeView;

    #[wasm_bindgen(js_name = "registerTypstParser")]
    fn register_typst_parser(parse: Function);
}

fn highlight_tag_id(tag: typst::syntax::Tag) -> u32 {
    use typst::syntax::Tag;
    match tag {
        Tag::Comment => 1,
        Tag::Punctuation => 2,
        Tag::Escape => 3,
        Tag::Strong => 4,
        Tag::Emph => 5,
        Tag::Link => 6,
        Tag::Raw => 7,
        Tag::Label => 8,
        Tag::Ref => 9,
        Tag::Heading => 10,
        Tag::ListMarker => 11,
        Tag::ListTerm => 12,
        Tag::MathDelimiter => 13,
        Tag::MathOperator => 14,
        Tag::MathGroupingParens => 15,
        Tag::Keyword => 16,
        Tag::Operator => 17,
        Tag::Number => 18,
        Tag::String => 19,
        Tag::Function => 20,
        Tag::Interpolated => 21,
        Tag::Error => 22,
    }
}

fn parse_typst_lezer(text: &str) -> Vec<u32> {
    fn emit(node: &typst::syntax::LinkedNode, utf16: &[u32], out: &mut Vec<u32>) {
        let r = node.range();
        if r.start >= r.end {
            return;
        }
        if let Some(tag) = typst::syntax::highlight(node) {
            let start = out.len();
            for child in node.children() {
                emit(&child, utf16, out);
            }
            out.extend_from_slice(&[
                highlight_tag_id(tag),
                utf16[r.start],
                utf16[r.end],
                (out.len() - start + 4) as u32,
            ]);
        } else {
            for child in node.children() {
                emit(&child, utf16, out);
            }
        }
    }

    let mut utf16 = vec![0u32; text.len() + 1];
    let mut pos = 0u32;
    for (i, ch) in text.char_indices() {
        utf16[i] = pos;
        pos += ch.len_utf16() as u32;
    }
    utf16[text.len()] = pos;

    let root = typst::syntax::parse(text);
    let mut out = Vec::new();
    for child in typst::syntax::LinkedNode::new(&root).children() {
        emit(&child, &utf16, &mut out);
    }
    out
}

fn ensure_typst_parser_registered() {
    thread_local! {
        static REGISTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    REGISTERED.with(|registered| {
        if registered.get() {
            return;
        }
        registered.set(true);
        let closure = Closure::<dyn Fn(String) -> js_sys::Uint32Array>::new(|text: String| {
            js_sys::Uint32Array::from(parse_typst_lezer(&text).as_slice())
        });
        register_typst_parser(closure.as_ref().unchecked_ref::<Function>().clone());
        closure.forget();
    });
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
    let cm6 = RwSignal::new_local(None::<CM6Editor>);
    let closures = StoredValue::new_local(Vec::<Closure<dyn Fn()>>::new());

    let onchange = move || {
        cm6.try_with_untracked(|x: &Option<CM6Editor>| {
            let Some(cm6) = x else {
                return;
            };
            let data = cm6.get_text();
            contents.try_maybe_update(|x| {
                if *x != data {
                    *x = data;
                    (true, ())
                } else {
                    (false, ())
                }
            });
        });
        if let Some(on_change) = on_change.as_ref() {
            on_change();
        }
    };

    let id = format!("{name}-editor");
    let editor_div_ref = NodeRef::<leptos::html::Div>::new();
    editor_div_ref.on_load(move |el| {
        ensure_typst_parser_registered();
        let editor = CM6Editor::new(&el);
        let mut owned = Vec::new();
        if let Some(ctrl_enter) = ctrl_enter {
            let cb = Closure::wrap(ctrl_enter);
            editor.set_exec(cb.as_ref().unchecked_ref::<Function>().clone());
            owned.push(cb);
        }
        let cb = Closure::<dyn Fn()>::new(onchange);
        editor.set_onchange(cb.as_ref().unchecked_ref::<Function>().clone());
        owned.push(cb);
        let _ = closures.try_set_value(owned);
        let _ = cm6.try_set(Some(editor));
    });

    on_cleanup(move || {
        let _ = cm6.try_update_untracked(|ed| {
            if let Some(ed) = ed.take() {
                ed.destroy();
            }
        });
        let _ = closures.try_update_value(Vec::clear);
    });

    Effect::new(move |_| {
        cm6.with(|x| {
            let Some(cm6) = x else {
                return;
            };
            let text = contents.get();
            if text != cm6.get_text() {
                cm6.set_text(&text);
            }
        });
    });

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
    let editor_div_ref = NodeRef::<leptos::html::Div>::new();
    let merge_view = StoredValue::new_local(None::<CM6MergeView>);
    Effect::new(move |_| {
        let Some(el) = editor_div_ref.get() else {
            return;
        };
        ensure_typst_parser_registered();
        merge_view.update_value(|mv| {
            if let Some(old) = mv.take() {
                old.destroy();
            }
        });
        let next = make_merge_view(
            &el,
            &first.read(),
            &second.read(),
            color_mode.get() != ColorMode::Light,
        );
        merge_view.set_value(Some(next));
    });
    on_cleanup(move || {
        let _ = merge_view.try_update_value(|mv| {
            if let Some(old) = mv.take() {
                old.destroy();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_typst_lezer_emits_valid_utf16_postorder_buffer() {
        assert!(parse_typst_lezer("").is_empty());

        let src = "= Héllo 😀\n$x + 1$ // comment\n";
        let buf = parse_typst_lezer(src);
        assert!(!buf.is_empty());
        assert_eq!(buf.len() % 4, 0);

        let total_utf16 = src.encode_utf16().count() as u32;
        let (chunks, remainder) = buf.as_chunks::<4>();
        assert!(remainder.is_empty());
        for &[id, start, end, size] in chunks {
            assert!((1..=22).contains(&id), "unexpected tag id {id}");
            assert!(
                start < end && end <= total_utf16,
                "bad range {start}..{end}"
            );
            assert!(size >= 4 && size % 4 == 0, "bad node size {size}");
        }

        // Verify Heading (10), MathDelimiter (13), and Comment (1) are emitted.
        let ids: Vec<u32> = chunks.iter().map(|c| c[0]).collect();
        assert!(ids.contains(&highlight_tag_id(typst::syntax::Tag::Heading)));
        assert!(ids.contains(&highlight_tag_id(typst::syntax::Tag::MathDelimiter)));
        assert!(ids.contains(&highlight_tag_id(typst::syntax::Tag::Comment)));
    }
}

use leptos::prelude::*;
use leptos::reactive::owner::WeakOwner;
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

    #[wasm_bindgen(method, js_name = "setSave")]
    fn set_save(this: &CM6Editor, save: Function);

    #[wasm_bindgen(method, js_name = "setDark")]
    fn set_dark(this: &CM6Editor, dark: bool);

    #[wasm_bindgen(method, js_name = "setReadOnly")]
    fn set_readonly(this: &CM6Editor, readonly: bool);

    #[wasm_bindgen(method, js_name = "getText")]
    fn get_text(this: &CM6Editor) -> String;

    #[wasm_bindgen(method, js_name = "setText")]
    fn set_text(this: &CM6Editor, value: &str);

    #[wasm_bindgen(method, js_name = "resetText")]
    fn reset_text(this: &CM6Editor, value: &str);

    #[wasm_bindgen(method, js_name = "setKeymap")]
    fn set_keymap(this: &CM6Editor, kbh: &str);

    #[wasm_bindgen(method, js_name = "setDiagnostics")]
    fn set_diagnostics(this: &CM6Editor, diagnostics: JsValue);

    #[wasm_bindgen(method, js_name = "jumpTo")]
    fn jump_to(this: &CM6Editor, pos: usize);

    #[wasm_bindgen(method, js_name = "setSync")]
    fn set_sync(this: &CM6Editor, sync: Function);

    #[wasm_bindgen(method, js_name = "getCursorPos")]
    fn get_cursor_pos(this: &CM6Editor) -> usize;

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

fn byte_to_utf16(text: &str, mut byte_offset: usize) -> usize {
    byte_offset = byte_offset.min(text.len());
    while byte_offset > 0 && !text.is_char_boundary(byte_offset) {
        byte_offset -= 1;
    }
    text[..byte_offset].encode_utf16().count()
}

fn utf16_to_byte(text: &str, utf16_offset: usize) -> usize {
    let mut utf16 = 0;
    for (byte_idx, ch) in text.char_indices() {
        if utf16 >= utf16_offset {
            return byte_idx;
        }
        utf16 += ch.len_utf16();
    }
    text.len()
}

#[derive(Clone, Copy)]
pub struct EditorHandle {
    cm6: RwSignal<Option<CM6Editor>, LocalStorage>,
}

impl EditorHandle {
    pub fn new() -> Self {
        Self {
            cm6: RwSignal::new_local(None),
        }
    }

    pub fn jump_to(&self, byte_offset: usize) {
        self.cm6.try_with_untracked(|x| {
            if let Some(cm6) = x {
                let text = cm6.get_text();
                cm6.jump_to(byte_to_utf16(&text, byte_offset));
            }
        });
    }

    pub fn cursor_byte_offset(&self) -> Option<usize> {
        self.cm6
            .try_with_untracked(|x| {
                x.as_ref().map(|cm6| {
                    let text = cm6.get_text();
                    utf16_to_byte(&text, cm6.get_cursor_pos())
                })
            })
            .flatten()
    }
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
    #[prop(into)] value: Signal<String>,
    #[prop(default = None)] on_change: Option<Callback<String>>,
    name: &'static str,
    #[prop(into)] readonly: Signal<bool>,
    #[prop(optional)] ctrl_enter: Option<Box<dyn Fn()>>,
    #[prop(default = None)] on_save: Option<Callback<()>>,
    #[prop(into)] kb_mode: Signal<KeyboardMode>,
    #[prop(optional)] diagnostics: Option<Signal<Vec<crate::typst::TypstCompilationMessage>>>,
    #[prop(optional)] handle: Option<EditorHandle>,
    #[prop(default = None)] on_sync: Option<Callback<()>>,
    #[prop(default = None)] reset_key: Option<Signal<String>>,
    color_mode: Signal<ColorMode>,
) -> impl IntoView {
    let cm6 = handle
        .map(|h| h.cm6)
        .unwrap_or_else(|| RwSignal::new_local(None));
    let closures = StoredValue::new_local(Vec::<Closure<dyn Fn()>>::new());
    let owner = Owner::current().map(|o| o.downgrade());

    let id = format!("{name}-editor");
    let editor_div_ref = NodeRef::<leptos::html::Div>::new();
    editor_div_ref.on_load(move |el| {
        if owner.as_ref().is_some_and(|o| o.upgrade().is_none()) || closures.is_disposed() {
            return;
        }
        fn wrap_with_owner(
            owner: &Option<WeakOwner>,
            stored: &mut Vec<Closure<dyn Fn()>>,
            f: impl Fn() + 'static,
        ) -> Function {
            let owner = owner.clone();
            let cb = Closure::<dyn Fn()>::new(move || {
                if let Some(owner) = owner.as_ref().and_then(WeakOwner::upgrade) {
                    owner.with(&f);
                }
            });
            let func = cb.as_ref().unchecked_ref::<Function>().clone();
            stored.push(cb);
            func
        }

        ensure_typst_parser_registered();
        let editor = CM6Editor::new(&el);
        let mut owned = Vec::new();
        if let Some(ctrl_enter) = ctrl_enter {
            editor.set_exec(wrap_with_owner(&owner, &mut owned, ctrl_enter));
        }
        if let Some(on_save) = on_save {
            editor.set_save(wrap_with_owner(&owner, &mut owned, move || {
                on_save.run(());
            }));
        }
        if let Some(on_sync) = on_sync {
            editor.set_sync(wrap_with_owner(&owner, &mut owned, move || {
                on_sync.run(());
            }));
        }
        if let Some(on_change) = on_change {
            editor.set_onchange(wrap_with_owner(&owner, &mut owned, move || {
                let text = cm6
                    .try_with_untracked(|x| x.as_ref().map(CM6Editor::get_text))
                    .flatten();
                if let Some(text) = text {
                    on_change.run(text);
                }
            }));
        }
        if closures.try_set_value(owned).is_some() {
            editor.destroy();
            return;
        }
        let mut editor = Some(editor);
        let _ = cm6.try_update(|slot| {
            if let Some(prev) = slot.replace(editor.take().unwrap()) {
                prev.destroy();
            }
        });
        if let Some(editor) = editor {
            editor.destroy();
        }
    });

    on_cleanup(move || {
        let _ = cm6.try_update_untracked(|ed| {
            if let Some(ed) = ed.take() {
                ed.destroy();
            }
        });
        let _ = closures.try_update_value(Vec::clear);
    });

    fn apply_diagnostics(
        cm6: &CM6Editor,
        msgs: &[crate::typst::TypstCompilationMessage],
        text: &str,
    ) {
        let js_diagnostics = msgs
            .iter()
            .map(|msg| {
                let from = byte_to_utf16(text, msg.span.start);
                let to = byte_to_utf16(text, msg.span.end);
                let mut message = msg.message.to_string();
                for hint in &msg.hints {
                    message.push_str("\nHint: ");
                    message.push_str(hint);
                }
                JsDiagnostic {
                    from,
                    to,
                    severity: if msg.is_fatal { "error" } else { "warning" },
                    message,
                }
            })
            .collect::<Vec<_>>();
        cm6.set_diagnostics(serde_wasm_bindgen::to_value(&js_diagnostics).unwrap());
    }

    let initialized = StoredValue::new_local(false);
    let last_reset_key = StoredValue::new_local(None::<String>);
    Effect::new(move |_| {
        cm6.with(|x| {
            let Some(cm6) = x else {
                return;
            };
            let text = value.get();
            let key = reset_key.map(|k| k.get());
            let should_reset =
                !initialized.get_value() || last_reset_key.with_value(|prev| *prev != key);
            if should_reset {
                initialized.set_value(true);
                last_reset_key.set_value(key);
                cm6.reset_text(&text);
                if let Some(diagnostics) = diagnostics {
                    let msgs = diagnostics.get_untracked();
                    apply_diagnostics(cm6, &msgs, &text);
                }
            } else if text != cm6.get_text() {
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
                let text = value.get_untracked();
                apply_diagnostics(cm6, &msgs, &text);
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

    #[test]
    fn byte_to_utf16_clamps_non_boundary_and_oob_offsets() {
        let s = "aé😀b";
        // 'a' (1B, 1 u16), 'é' (2B, 1 u16), '😀' (4B, 2 u16), 'b' (1B, 1 u16)
        assert_eq!(byte_to_utf16(s, 0), 0);
        assert_eq!(byte_to_utf16(s, 1), 1);
        assert_eq!(byte_to_utf16(s, 2), 1); // inside 'é' -> clamps back to 1
        assert_eq!(byte_to_utf16(s, 3), 2);
        assert_eq!(byte_to_utf16(s, 5), 2); // inside '😀' -> clamps back to 2
        assert_eq!(byte_to_utf16(s, 7), 4);
        assert_eq!(byte_to_utf16(s, 8), 5);
        assert_eq!(byte_to_utf16(s, 999), 5);

        assert_eq!(utf16_to_byte(s, 0), 0);
        assert_eq!(utf16_to_byte(s, 1), 1);
        assert_eq!(utf16_to_byte(s, 2), 3);
        assert_eq!(utf16_to_byte(s, 3), 7); // inside surrogate pair advances to next char boundary
        assert_eq!(utf16_to_byte(s, 4), 7);
        assert_eq!(utf16_to_byte(s, 5), 8);
        assert_eq!(utf16_to_byte(s, 999), 8);
    }
}

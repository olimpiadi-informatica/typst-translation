import {basicSetup} from "codemirror";
import {
  EditorView,
  keymap,
} from "@codemirror/view";
import {Compartment, Prec, EditorState} from "@codemirror/state";
import {emacs, EmacsHandler} from "@replit/codemirror-emacs";
import {vim, getCM} from "@replit/codemirror-vim";
import {indentWithTab} from "@codemirror/commands";
import {solarizedLight, solarizedDark} from "@uiw/codemirror-theme-solarized";
import {MergeView} from "@codemirror/merge";
import {setDiagnostics, lintGutter, Diagnostic} from "@codemirror/lint";
import {BufferCursor, Input, NodeSet, NodeType, Parser, PartialParse, Tree} from "@lezer/common";
import {Tag, styleTags, tags as t} from "@lezer/highlight";
import {Language, LanguageSupport, defineLanguageFacet, languageDataProp} from "@codemirror/language";

let typstParseFn: ((text: string) => Uint32Array) | null = null;
export function registerTypstParser(fn: (text: string) => Uint32Array) {
  typstParseFn = fn;
}

const TYPST_TAGS: [string, Tag][] = [
  ["Comment", t.comment],
  ["Punctuation", t.separator],
  ["Escape", t.escape],
  ["Strong/...", t.strong],
  ["Emph/...", t.emphasis],
  ["Link", t.link],
  ["Raw", t.processingInstruction],
  ["Label", t.labelName],
  ["Ref", t.tagName],
  ["Heading/...", t.heading],
  ["ListMarker", t.keyword],
  ["ListTerm", t.strong],
  ["MathDelimiter", t.typeName],
  ["MathOperator", t.operator],
  ["MathGroupingParens", t.separator],
  ["Keyword", t.keyword],
  ["Operator", t.operator],
  ["Number", t.number],
  ["String", t.string],
  ["Function", t.function(t.variableName)],
  ["Interpolated", t.className],
  ["Error", t.invalid],
];

const typstDataFacet = defineLanguageFacet({
  commentTokens: {line: "//", block: {open: "/*", close: "*/"}},
});

const typstNodeSet = new NodeSet([
  NodeType.define({id: 0, name: "Document", top: true, props: [[languageDataProp, typstDataFacet]]}),
  ...TYPST_TAGS.map(([key], i) => NodeType.define({id: i + 1, name: key.split("/")[0]})),
]).extend(styleTags(Object.fromEntries(TYPST_TAGS)));

class TypedBufferCursor implements BufferCursor {
  constructor(private readonly buf: Uint32Array, public pos = buf.length) {}
  get id() { return this.buf[this.pos - 4]; }
  get start() { return this.buf[this.pos - 3]; }
  get end() { return this.buf[this.pos - 2]; }
  get size() { return this.buf[this.pos - 1]; }
  next() { this.pos -= 4; }
  fork(): BufferCursor { return new TypedBufferCursor(this.buf, this.pos); }
}

class TypstParser extends Parser {
  createParse(input: Input): PartialParse {
    return {
      parsedPos: 0,
      stoppedAt: null,
      stopAt() {},
      advance(): Tree {
        const buf = typstParseFn ? typstParseFn(input.read(0, input.length)) : new Uint32Array(0);
        (this as {parsedPos: number}).parsedPos = input.length;
        return Tree.build({buffer: new TypedBufferCursor(buf), nodeSet: typstNodeSet, topID: 0, length: input.length});
      },
    };
  }
}

const typstLanguageSupport = new LanguageSupport(new Language(typstDataFacet, new TypstParser(), [], "typst"));

const editorInstances = new WeakMap<EditorView, CM6Editor>();

EmacsHandler.bindKey("C-x C-s", {
  exec(handler: EmacsHandler) {
    const editor = editorInstances.get(handler.view);
    if (!editor) return false;
    editor.saveCallback?.();
    return true;
  },
});

export class CM6Editor {
  keymap: Compartment = new Compartment();
  dark: Compartment = new Compartment();
  execCallback: (() => void) | null = null;
  saveCallback: (() => void) | null = null;
  syncCallback: (() => void) | null = null;
  onchangeCallback: () => void = () => {};
  isReadOnly = new Compartment();
  private suppressOnchange = false;
  private currentDark = false;
  private currentReadOnly = false;
  private currentKeymap = "";
  execKeyBinding = Prec.highest(
    keymap.of([
      {
        key: "Mod-Enter",
        run: () => {
          if (!this.execCallback) return false;
          this.execCallback();
          return true;
        },
      },
      {
        key: "Mod-s",
        run: () => {
          if (this.currentKeymap === "emacs" || !this.saveCallback) return false;
          this.saveCallback();
          return true;
        },
      },
      {
        key: "Alt-j",
        run: () => {
          if (!this.syncCallback) return false;
          this.syncCallback();
          return true;
        },
      },
    ]),
  );
  tabKeyBinding = keymap.of([
    {
      ...indentWithTab,
      run: (view) => {
        if (this.currentKeymap === "vim" && !getCM(view)?.state?.vim?.insertMode) {
          return false;
        }
        return indentWithTab.run ? indentWithTab.run(view) : false;
      },
      shift: (view) => {
        if (this.currentKeymap === "vim" && !getCM(view)?.state?.vim?.insertMode) {
          return false;
        }
        return indentWithTab.shift ? indentWithTab.shift(view) : false;
      },
    },
  ]);
  view: EditorView;

  private readOnlyExtension(isReadonly: boolean) {
    return isReadonly
      ? [
          EditorState.readOnly.of(true),
          EditorState.changeFilter.of(() => this.suppressOnchange),
        ]
      : EditorState.readOnly.of(false);
  }

  private buildExtensions() {
    const km =
      this.currentKeymap === "vim"
        ? vim()
        : this.currentKeymap === "emacs"
          ? emacs()
          : [];
    return [
      this.keymap.of(km),
      this.tabKeyBinding,
      this.execKeyBinding,
      basicSetup,
      typstLanguageSupport,
      this.dark.of(this.currentDark ? solarizedDark : solarizedLight),
      this.isReadOnly.of(this.readOnlyExtension(this.currentReadOnly)),
      lintGutter(),
      EditorView.updateListener.of((update) => {
        if (update.docChanged && !this.suppressOnchange) {
          this.onchangeCallback();
        }
      }),
      EditorView.lineWrapping,
    ];
  }

  constructor(element: HTMLElement) {
    this.view = new EditorView({
      extensions: this.buildExtensions(),
      parent: element,
    });
    editorInstances.set(this.view, this);
  }

  setDark(dark: boolean) {
    this.currentDark = dark;
    this.view.dispatch({
      effects: this.dark.reconfigure(dark ? solarizedDark : solarizedLight),
    });
  }

  setReadOnly(isReadonly: boolean) {
    this.currentReadOnly = isReadonly;
    this.view.dispatch({
      effects: this.isReadOnly.reconfigure(this.readOnlyExtension(isReadonly)),
    });
  }

  setKeymap(keymap: string) {
    this.currentKeymap = keymap;
    if (keymap === "vim") {
      this.view.dispatch({effects: this.keymap.reconfigure(vim())});
    } else if (keymap === "emacs") {
      this.view.dispatch({effects: this.keymap.reconfigure(emacs())});
    } else {
      this.view.dispatch({effects: this.keymap.reconfigure([])});
    }
  }

  setDiagnostics(diagnostics: Diagnostic[]) {
    const len = this.view.state.doc.length;
    const clamped = diagnostics.map((d) => {
      const from = Math.max(0, Math.min(d.from, len));
      const to = Math.max(from, Math.min(d.to, len));
      return {...d, from, to};
    });
    this.view.dispatch(setDiagnostics(this.view.state, clamped));
  }

  jumpTo(pos: number) {
    const clamped = Math.max(0, Math.min(pos, this.view.state.doc.length));
    this.view.dispatch({
      selection: {anchor: clamped},
      effects: EditorView.scrollIntoView(clamped, {y: "center"}),
    });
    this.view.focus();
  }

  setExec(exec: () => void) {
    this.execCallback = exec;
  }

  setSave(save: () => void) {
    this.saveCallback = save;
  }

  setSync(sync: () => void) {
    this.syncCallback = sync;
  }

  getCursorPos(): number {
    return this.view.state.selection.main.head;
  }

  setOnchange(onchange: () => void) {
    this.onchangeCallback = onchange;
  }

  setText(text: string) {
    this.suppressOnchange = true;
    try {
      this.view.dispatch({
        changes: {
          from: 0,
          to: this.view.state.doc.length,
          insert: text,
        },
      });
    } finally {
      this.suppressOnchange = false;
    }
  }

  resetText(text: string) {
    this.view.setState(
      EditorState.create({
        doc: text,
        extensions: this.buildExtensions(),
      }),
    );
  }

  getText(): string {
    return this.view.state.doc.toString();
  }

  destroy() {
    editorInstances.delete(this.view);
    this.execCallback = null;
    this.saveCallback = null;
    this.syncCallback = null;
    this.onchangeCallback = () => {};
    this.view.destroy();
  }
}

export function makeMergeView(
  parent: HTMLElement,
  first: string,
  second: string,
  dark: boolean,
): MergeView {
  const color = dark ? solarizedDark : solarizedLight;
  parent.replaceChildren();
  return new MergeView({
    a: {
      doc: first,
      extensions: [
        basicSetup,
        typstLanguageSupport,
        EditorView.editable.of(false),
        EditorState.readOnly.of(true),
        EditorView.lineWrapping,
        color,
      ],
    },
    b: {
      doc: second,
      extensions: [
        basicSetup,
        typstLanguageSupport,
        EditorView.editable.of(false),
        EditorState.readOnly.of(true),
        EditorView.lineWrapping,
        color,
      ],
    },
    parent,
  });
}

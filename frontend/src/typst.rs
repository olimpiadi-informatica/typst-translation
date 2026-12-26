use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use common::fonts::embedded_font_files;
use common::typst_packages::TypstPackagePayload;
use futures::{SinkExt, StreamExt};
use gloo_worker::reactor::{ReactorScope, reactor};
use serde::{Deserialize, Serialize};
use tar::Archive;
use tracing::info;
use typst::diag::{
    FileError, FileResult, PackageError, PackageResult, Severity, SourceDiagnostic, SourceResult,
    Warned,
};
use typst::ecow::{EcoString, EcoVec};
use typst::foundations::{Bytes, Datetime, Dict, Duration, Str, Value};
use typst::syntax::package::PackageSpec;
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World, WorldExt};
use typst_layout::PagedDocument;
use typst_pdf::PdfOptions;
use typst_svg::SvgOptions;
use web_sys::XmlHttpRequest;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct TypstCompilationMessage {
    pub is_fatal: bool,
    pub message: EcoString,
    pub hints: EcoVec<EcoString>,
    pub file: Option<EcoString>,
    pub span: std::ops::Range<usize>,
    pub line: Option<usize>,
    pub column: Option<usize>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct SyncRect {
    pub page: u16,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct TypstCompiledDocument {
    pub doc_id: u64,
    pub svg_pages: Vec<String>,
    pub pdf: Option<Vec<u8>>,
}

impl Debug for TypstCompiledDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "document #{} with {} pages, {} byte PDF",
            self.doc_id,
            self.svg_pages.len(),
            self.pdf.as_ref().map_or(0, Vec::len)
        )
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct TypstCompilationResult {
    pub document: Option<TypstCompiledDocument>,
    pub messages: EcoVec<TypstCompilationMessage>,
}

impl Default for TypstCompilationResult {
    fn default() -> Self {
        Self {
            document: None,
            messages: EcoVec::new(),
        }
    }
}

fn fetch_bytes_sync(method: &str, url: &str, body: Option<&str>) -> Result<Vec<u8>, String> {
    let xhr = XmlHttpRequest::new().map_err(|e| format!("{e:?}"))?;
    xhr.open_with_async(method, url, false)
        .map_err(|e| format!("{e:?}"))?;
    if body.is_some() {
        xhr.set_request_header("Content-Type", "application/json")
            .map_err(|e| format!("{e:?}"))?;
    }
    xhr.set_response_type(web_sys::XmlHttpRequestResponseType::Arraybuffer);
    xhr.send_with_opt_str(body).map_err(|e| format!("{e:?}"))?;
    let status = xhr.status().map_err(|e| format!("{e:?}"))?;
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}"));
    }
    let res = xhr.response().map_err(|e| format!("{e:?}"))?;
    Ok(js_sys::Uint8Array::new(&res).to_vec())
}

fn normalize_project_path(mut path: &Path) -> &Path {
    while let Ok(stripped) = path.strip_prefix("./").or_else(|_| path.strip_prefix("/")) {
        path = stripped;
    }
    path
}

#[derive(Debug)]
struct FileSlot {
    bytes: Bytes,
    source: Option<Source>,
}

impl FileSlot {
    fn new(bytes: Vec<u8>) -> Self {
        Self {
            bytes: Bytes::new(bytes),
            source: None,
        }
    }

    fn update(&mut self, new_bytes: Vec<u8>) -> bool {
        if self.bytes.as_slice() == new_bytes.as_slice() {
            return false;
        }
        if let Some(source) = &mut self.source {
            match std::str::from_utf8(&new_bytes) {
                Ok(text) => {
                    source.replace(text);
                }
                Err(_) => {
                    self.source = None;
                }
            }
        }
        self.bytes = Bytes::new(new_bytes);
        true
    }

    fn source(&mut self, id: FileId) -> FileResult<Source> {
        if let Some(source) = &self.source
            && source.id() == id
        {
            return Ok(source.clone());
        }
        let text = std::str::from_utf8(self.bytes.as_slice())?;
        let source = Source::new(id, text.to_owned());
        self.source = Some(source.clone());
        Ok(source)
    }

    fn bytes(&self) -> Bytes {
        self.bytes.clone()
    }
}

#[derive(Debug, Default)]
struct PackagesCache {
    packages: HashMap<PackageSpec, HashMap<PathBuf, FileSlot>>,
}

impl PackagesCache {
    fn get_package_files(
        &mut self,
        package: &PackageSpec,
    ) -> PackageResult<&mut HashMap<PathBuf, FileSlot>> {
        match self.packages.entry(package.clone()) {
            Entry::Occupied(entry) => Ok(entry.into_mut()),
            Entry::Vacant(slot) => {
                let PackageSpec {
                    namespace,
                    name,
                    version,
                } = package;

                let payload = TypstPackagePayload {
                    namespace: namespace.into(),
                    name: name.into(),
                    version: version.to_string(),
                };

                let body = serde_json::to_string(&payload)
                    .map_err(|e| PackageError::Other(Some(EcoString::from(e.to_string()))))?;
                let bytes = fetch_bytes_sync("POST", "/api/typst_packages", Some(&body))
                    .map_err(|e| PackageError::NetworkFailed(Some(EcoString::from(e))))?;

                let mut files = HashMap::new();
                let mut archive = Archive::new(bytes.as_slice());
                let entries = archive.entries().map_err(|e| {
                    PackageError::MalformedArchive(Some(EcoString::from(e.to_string())))
                })?;
                for entry in entries {
                    let mut entry = entry.map_err(|e| {
                        PackageError::MalformedArchive(Some(EcoString::from(e.to_string())))
                    })?;
                    if !entry.header().entry_type().is_file() {
                        continue;
                    }
                    let path = entry
                        .path()
                        .map_err(|e| {
                            PackageError::MalformedArchive(Some(EcoString::from(e.to_string())))
                        })?
                        .to_path_buf();
                    let path = normalize_project_path(&path).to_path_buf();
                    let mut content = vec![];
                    std::io::copy(&mut entry, &mut content).map_err(|e| {
                        PackageError::MalformedArchive(Some(EcoString::from(e.to_string())))
                    })?;
                    files.insert(path, FileSlot::new(content));
                }

                info!("Loaded package {package:?} with {} files", files.len());

                Ok(slot.insert(files))
            }
        }
    }
}

#[derive(Debug)]
struct CachedDocument {
    doc_id: u64,
    document: PagedDocument,
    warnings: EcoVec<TypstCompilationMessage>,
    sources: HashMap<PathBuf, Source>,
}

#[derive(Debug)]
pub struct TypstCompiler {
    library: LazyHash<Library>,
    library_has_gen_toml: Option<bool>,
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
    main: FileId,
    files: Mutex<HashMap<PathBuf, FileSlot>>,
    packages: Mutex<PackagesCache>,
    next_doc_id: u64,
    last_document: Option<CachedDocument>,
    doc_dirty: bool,
}

impl TypstCompiler {
    fn new() -> TypstCompiler {
        let fonts: Vec<_> = embedded_font_files()
            .chain(typst_assets::fonts())
            .flat_map(|x| Font::iter(Bytes::new(x)))
            .collect();
        let book = FontBook::from_fonts(&fonts);
        let library = Library::builder().build();

        TypstCompiler {
            library: LazyHash::new(library),
            library_has_gen_toml: None,
            book: LazyHash::new(book),
            fonts,
            main: FileId::new(RootedPath::new(
                VirtualRoot::Project,
                VirtualPath::new("booklet.typ").unwrap(),
            )),
            files: Mutex::new(HashMap::new()),
            packages: Mutex::new(PackagesCache::default()),
            next_doc_id: 1,
            last_document: None,
            doc_dirty: true,
        }
    }

    fn set_files(&mut self, files: HashMap<PathBuf, Vec<u8>>) {
        let files: HashMap<PathBuf, Vec<u8>> = files
            .into_iter()
            .map(|(path, content)| (normalize_project_path(&path).to_path_buf(), content))
            .collect();
        let current = self.files.get_mut().unwrap();
        let prev_len = current.len();
        current.retain(|path, _| files.contains_key(path));
        let mut changed = current.len() != prev_len;
        for (path, content) in files {
            match current.entry(path) {
                Entry::Occupied(mut entry) => {
                    changed |= entry.get_mut().update(content);
                }
                Entry::Vacant(slot) => {
                    slot.insert(FileSlot::new(content));
                    changed = true;
                }
            }
        }
        if changed {
            self.doc_dirty = true;
        }
    }

    fn add_fonts(&mut self, font_bytes: Vec<u8>) {
        let new_fonts = Font::iter(Bytes::new(font_bytes));
        self.fonts.extend(new_fonts);
        self.book = LazyHash::new(FontBook::from_fonts(&self.fonts));
        self.doc_dirty = true;
    }

    fn collect_diagnostics(
        &self,
        msgs: &[SourceDiagnostic],
        out: &mut EcoVec<TypstCompilationMessage>,
    ) {
        for msg in msgs {
            let range = self.range(msg.span).unwrap_or(0..0);
            let (line, column) = if let Some(id) = msg.span.id() {
                self.source(id)
                    .ok()
                    .map(|source| {
                        (
                            source.lines().byte_to_line(range.start).map(|l| l + 1),
                            source.lines().byte_to_column(range.start).map(|c| c + 1),
                        )
                    })
                    .unwrap_or((None, None))
            } else {
                (None, None)
            };
            let file = msg.span.id().map(|id| {
                let path = id.vpath().get_without_slash().trim_start_matches("./");
                match id.root() {
                    VirtualRoot::Project => EcoString::from(path),
                    VirtualRoot::Package(pkg) => EcoString::from(format!("{pkg}/{path}")),
                }
            });
            out.push(TypstCompilationMessage {
                is_fatal: msg.severity == Severity::Error,
                message: msg.message.clone(),
                hints: msg.hints.iter().map(|h| h.v.clone()).collect(),
                file,
                span: range,
                line,
                column,
            });
        }
    }

    fn compile(&mut self, generate_svg: bool, generate_pdf: bool) -> TypstCompilationResult {
        let has_gen_toml = self
            .files
            .get_mut()
            .unwrap()
            .keys()
            .any(|x| x.file_name().map(|x| x.to_string_lossy()).as_deref() == Some("gen.toml"));
        if self.library_has_gen_toml != Some(has_gen_toml) {
            let mut inputs = Dict::new();
            if has_gen_toml {
                inputs.insert(Str::from("gen_toml"), Value::Str(Str::from("gen.toml")));
            } else {
                inputs.insert(Str::from("gen_gen"), Value::Str(Str::from("GEN")));
                inputs.insert(
                    Str::from("constraints_yaml"),
                    Value::Str(Str::from("constraints.yaml")),
                );
            }
            inputs.insert(
                Str::from("contest_yaml"),
                Value::Str(Str::from("../../contest.yaml")),
            );
            self.library = LazyHash::new(Library::builder().with_inputs(inputs).build());
            self.library_has_gen_toml = Some(has_gen_toml);
            self.doc_dirty = true;
        }

        if self.doc_dirty || self.last_document.is_none() {
            let mut messages = EcoVec::new();
            let Warned::<SourceResult<PagedDocument>> { output, warnings } = typst::compile(self);
            self.collect_diagnostics(&warnings, &mut messages);
            typst::comemo::evict(10);
            match output {
                Ok(doc) => {
                    let sources = self
                        .files
                        .get_mut()
                        .unwrap()
                        .iter()
                        .filter_map(|(p, slot)| slot.source.clone().map(|s| (p.clone(), s)))
                        .collect();
                    let doc_id = self.next_doc_id;
                    self.next_doc_id += 1;
                    self.last_document = Some(CachedDocument {
                        doc_id,
                        document: doc,
                        warnings: messages,
                        sources,
                    });
                    self.doc_dirty = false;
                }
                Err(err) => {
                    self.last_document = None;
                    self.collect_diagnostics(&err, &mut messages);
                    return TypstCompilationResult {
                        document: None,
                        messages,
                    };
                }
            }
        }

        let cached = self.last_document.as_ref().unwrap();
        let doc_id = cached.doc_id;
        let document = &cached.document;
        let mut messages = cached.warnings.clone();
        let mut svg_pages = vec![];
        if generate_svg {
            for page in document.pages() {
                svg_pages.push(typst_svg::svg(page, &SvgOptions::default()));
            }
        }

        let pdf = if generate_pdf {
            match typst_pdf::pdf(document, &PdfOptions::default()) {
                Ok(pdf) => Some(pdf),
                Err(err) => {
                    self.collect_diagnostics(&err, &mut messages);
                    return TypstCompilationResult {
                        document: None,
                        messages,
                    };
                }
            }
        } else {
            None
        };
        TypstCompilationResult {
            document: Some(TypstCompiledDocument {
                doc_id,
                svg_pages,
                pdf,
            }),
            messages,
        }
    }

    fn jump_from_click(
        &self,
        doc_id: u64,
        file: &str,
        page: u16,
        px: f32,
        py: f32,
    ) -> Option<(usize, SyncRect)> {
        let cached = self.last_document.as_ref()?;
        if cached.doc_id != doc_id {
            return None;
        }
        let source = cached
            .sources
            .get(normalize_project_path(Path::new(file)))?;
        crate::synctex::jump_from_click(&cached.document, source, page, px, py)
    }

    fn jump_from_cursor(&self, file: &str, byte_offset: usize) -> Option<SyncRect> {
        let cached = self.last_document.as_ref()?;
        let source = cached
            .sources
            .get(normalize_project_path(Path::new(file)))?;
        crate::synctex::jump_from_cursor(&cached.document, source, byte_offset)
    }

    fn with_slot<T>(
        &self,
        id: FileId,
        f: impl FnOnce(&mut FileSlot) -> FileResult<T>,
    ) -> FileResult<T> {
        let path = std::path::Path::new(id.vpath().get_without_slash());
        let path = path.strip_prefix("./").unwrap_or(path);
        match id.root() {
            VirtualRoot::Package(package) => {
                let mut packages = self.packages.lock().map_err(|_| {
                    FileError::Other(Some(EcoString::from("package cache lock poisoned")))
                })?;
                let file_store = packages.get_package_files(package)?;
                let slot = file_store
                    .get_mut(path)
                    .ok_or_else(|| FileError::NotFound(path.to_owned()))?;
                f(slot)
            }
            VirtualRoot::Project => {
                let mut files = self.files.lock().map_err(|_| {
                    FileError::Other(Some(EcoString::from("file cache lock poisoned")))
                })?;
                let slot = files
                    .get_mut(path)
                    .ok_or_else(|| FileError::NotFound(path.to_owned()))?;
                f(slot)
            }
        }
    }
}

impl World for TypstCompiler {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        &self.book
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.get(index).cloned()
    }

    fn main(&self) -> FileId {
        self.main
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        self.with_slot(id, |slot| slot.source(id))
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        self.with_slot(id, |slot| Ok(slot.bytes()))
    }

    fn today(&self, offset: Option<Duration>) -> Option<Datetime> {
        let offset = match offset {
            Some(d) => {
                let seconds = d.seconds().trunc();
                if !seconds.is_finite() || seconds < i32::MIN as f64 || seconds > i32::MAX as f64 {
                    return None;
                }
                time::UtcOffset::from_whole_seconds(seconds as i32).ok()?
            }
            None => time::UtcOffset::UTC,
        };
        time::OffsetDateTime::now_utc()
            .checked_to_offset(offset)
            .map(|time| Datetime::Date(time.date()))
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub enum TypstWorkerRequest {
    Compile {
        files: HashMap<PathBuf, Vec<u8>>,
        load_cjk_fonts: bool,
        generate_svg: bool,
        generate_pdf: bool,
    },
    JumpFromClick {
        doc_id: u64,
        file: String,
        page: u16,
        x: f32,
        y: f32,
    },
    JumpFromCursor {
        file: String,
        byte_offset: usize,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub enum TypstWorkerResponse {
    Compiled(TypstCompilationResult),
    JumpToSource(Option<(usize, SyncRect)>),
    JumpToPreview(Option<SyncRect>),
}

#[reactor]
pub async fn TypstWorker(mut scope: ReactorScope<TypstWorkerRequest, TypstWorkerResponse>) {
    let mut compiler = TypstCompiler::new();
    let mut cjk_fonts_loaded = false;

    while let Some(request) = scope.next().await {
        let response = match request {
            TypstWorkerRequest::Compile {
                files,
                load_cjk_fonts,
                generate_svg,
                generate_pdf,
            } => {
                if load_cjk_fonts && !cjk_fonts_loaded {
                    info!("Loading CJK font collection");
                    let url = "/cjk/NotoSerifCJK-VF.otf.ttc";
                    match fetch_bytes_sync("GET", url, None) {
                        Ok(bytes) => {
                            compiler.add_fonts(bytes);
                            cjk_fonts_loaded = true;
                        }
                        Err(e) => {
                            tracing::error!("Failed to load font {url}: {e}");
                        }
                    }
                }

                compiler.set_files(files);
                TypstWorkerResponse::Compiled(compiler.compile(generate_svg, generate_pdf))
            }
            TypstWorkerRequest::JumpFromClick {
                doc_id,
                file,
                page,
                x,
                y,
            } => TypstWorkerResponse::JumpToSource(
                compiler.jump_from_click(doc_id, &file, page, x, y),
            ),
            TypstWorkerRequest::JumpFromCursor { file, byte_offset } => {
                TypstWorkerResponse::JumpToPreview(compiler.jump_from_cursor(&file, byte_offset))
            }
        };
        if scope.send(response).await.is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files_map(entries: &[(&str, &[u8])]) -> HashMap<PathBuf, Vec<u8>> {
        entries
            .iter()
            .map(|(k, v)| (PathBuf::from(k), v.to_vec()))
            .collect()
    }

    #[test]
    fn unchanged_files_cache_document_for_on_demand_pdf() {
        let mut compiler = TypstCompiler::new();
        compiler.set_files(files_map(&[("booklet.typ", b"= Hello\n\nWorld.")]));
        assert!(compiler.doc_dirty);

        let svg_res = compiler.compile(true, false);
        assert!(!compiler.doc_dirty);
        let doc = svg_res.document.expect("svg compile succeeds");
        assert_eq!(doc.svg_pages.len(), 1);
        assert!(doc.pdf.is_none());

        // Identical files must not mark document dirty.
        compiler.set_files(files_map(&[("booklet.typ", b"= Hello\n\nWorld.")]));
        assert!(!compiler.doc_dirty);

        // On-demand PDF reuses cached PagedDocument without generating SVGs.
        let pdf_res = compiler.compile(false, true);
        let pdf_doc = pdf_res.document.expect("pdf compile succeeds");
        assert!(pdf_doc.svg_pages.is_empty());
        let pdf = pdf_doc.pdf.expect("pdf bytes present");
        assert!(pdf.starts_with(b"%PDF-"));

        // Modifying content dirties the document and recompiles cleanly.
        compiler.set_files(files_map(&[(
            "booklet.typ",
            b"= Updated\n\n#pagebreak()\nPage 2.",
        )]));
        assert!(compiler.doc_dirty);
        let svg_res2 = compiler.compile(true, false);
        assert_eq!(svg_res2.document.unwrap().svg_pages.len(), 2);
    }

    #[test]
    fn set_files_removes_deleted_files_and_reports_diagnostic_location() {
        let mut compiler = TypstCompiler::new();
        compiler.set_files(files_map(&[
            ("booklet.typ", b"#include \"sub.typ\""),
            ("sub.typ", b"= OK"),
        ]));
        assert!(compiler.compile(true, false).document.is_some());

        // Omitting sub.typ drops it from the world and fails the include.
        compiler.set_files(files_map(&[("booklet.typ", b"#include \"sub.typ\"")]));
        assert!(compiler.doc_dirty);
        assert!(
            !compiler
                .files
                .get_mut()
                .unwrap()
                .contains_key(Path::new("sub.typ"))
        );
        let missing_res = compiler.compile(true, false);
        assert!(missing_res.document.is_none());
        assert!(missing_res.messages.iter().any(|m| m.is_fatal));
        assert!(compiler.last_document.is_none());

        // Diagnostics carry project file path and 1-based line number.
        compiler.set_files(files_map(&[("booklet.typ", b"line 1\n#unknown_ident")]));
        let err_res = compiler.compile(true, false);
        assert!(err_res.document.is_none());
        assert_eq!(err_res.messages.len(), 1);
        let msg = &err_res.messages[0];
        assert!(msg.is_fatal);
        assert_eq!(msg.file.as_deref(), Some("booklet.typ"));
        assert_eq!(msg.line, Some(2));
    }

    #[test]
    fn file_slot_handles_binary_utf8_transitions_and_gen_toml_inputs() {
        let mut slot = FileSlot::new(b"= Title".to_vec());
        let id = FileId::new(RootedPath::new(
            VirtualRoot::Project,
            VirtualPath::new("booklet.typ").unwrap(),
        ));
        assert_eq!(slot.source(id).unwrap().text(), "= Title");
        assert!(!slot.update(b"= Title".to_vec()));
        assert!(slot.update(vec![0xff, 0xfe]));
        assert!(slot.source.is_none());
        assert!(slot.source(id).is_err());
        assert!(slot.update(b"= Restored".to_vec()));
        assert_eq!(slot.source(id).unwrap().text(), "= Restored");

        let mut compiler = TypstCompiler::new();
        compiler.set_files(files_map(&[(
            "booklet.typ",
            b"#assert(\"gen_gen\" in sys.inputs)\nHello",
        )]));
        assert!(compiler.compile(true, false).document.is_some());
        assert_eq!(compiler.library_has_gen_toml, Some(false));

        compiler.set_files(files_map(&[
            ("gen.toml", b""),
            ("booklet.typ", b"#assert(\"gen_toml\" in sys.inputs)\nHello"),
        ]));
        assert!(compiler.compile(true, false).document.is_some());
        assert_eq!(compiler.library_has_gen_toml, Some(true));
    }

    #[test]
    fn synctex_roundtrip_across_pages_and_included_file() {
        let mut compiler = TypstCompiler::new();
        let stmt = "= First Heading\n\nAlpha paragraph.\n\n#pagebreak()\n\nSecond page text.\n";
        compiler.set_files(files_map(&[
            ("./booklet.typ", b"#include \"task/statement.typ\""),
            ("/task/statement.typ", stmt.as_bytes()),
        ]));
        let res = compiler.compile(true, false);
        let doc = res.document.unwrap();
        assert_eq!(doc.svg_pages.len(), 2);
        let doc_id = doc.doc_id;

        let p2_offset = stmt.find("Second page").unwrap();
        let rect = compiler
            .jump_from_cursor("./task/statement.typ", p2_offset + 2)
            .expect("cursor on page 2 resolves");
        assert_eq!(rect.page, 1);

        let pdf_doc = compiler.compile(false, true).document.unwrap();
        assert_eq!(pdf_doc.doc_id, doc_id);

        let (clicked_offset, clicked_rect) = compiler
            .jump_from_click(
                doc_id,
                "/task/statement.typ",
                rect.page,
                rect.x + rect.w * 0.5,
                rect.y + rect.h * 0.5,
            )
            .expect("click on page 2 resolves back to source");
        assert_eq!(clicked_rect.page, 1);
        assert!(
            (p2_offset..=p2_offset + "Second page text.".len()).contains(&clicked_offset),
            "expected offset near {p2_offset}, got {clicked_offset}"
        );

        compiler.set_files(files_map(&[
            ("booklet.typ", b"#include \"task/statement.typ\""),
            ("task/statement.typ", b"= Changed\n\nNew content."),
        ]));
        let new_doc = compiler.compile(false, true).document.unwrap();
        assert_ne!(new_doc.doc_id, doc_id);
        assert!(
            compiler
                .jump_from_click(
                    doc_id,
                    "task/statement.typ",
                    rect.page,
                    rect.x + rect.w * 0.5,
                    rect.y + rect.h * 0.5,
                )
                .is_none(),
            "stale doc_id must not resolve against newer document"
        );
    }
}

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::Mutex;

use common::fonts::embedded_font_files;
use common::typst_packages::TypstPackagePayload;
use futures_util::{SinkExt, StreamExt};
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
    // TODO(veluca): handle warnings outside the main file.
    pub span: std::ops::Range<usize>,
    pub line: Option<usize>,
    pub column: Option<usize>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct TypstCompiledDocument {
    pub svg_pages: Vec<String>,
    pub pdf: Vec<u8>,
}

impl Debug for TypstCompiledDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "document with {} pages, {} byte PDF",
            self.svg_pages.len(),
            self.pdf.len()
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

#[derive(Debug, Default)]
struct PackagesCache {
    packages: HashMap<PackageSpec, HashMap<PathBuf, Vec<u8>>>,
}

impl PackagesCache {
    fn get_package_files(
        &mut self,
        package: &PackageSpec,
    ) -> PackageResult<&HashMap<PathBuf, Vec<u8>>> {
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
                    let path = path.strip_prefix("./").unwrap_or(&path).to_owned();
                    let mut content = vec![];
                    std::io::copy(&mut entry, &mut content).map_err(|e| {
                        PackageError::MalformedArchive(Some(EcoString::from(e.to_string())))
                    })?;
                    files.insert(path, content);
                }

                info!("Loaded package {package:?} with {} files", files.len());

                Ok(slot.insert(files))
            }
        }
    }
}

#[derive(Debug)]
pub struct TypstCompiler {
    library: LazyHash<Library>,
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
    main: FileId,
    files: HashMap<PathBuf, Vec<u8>>,
    packages: Mutex<PackagesCache>,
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
            book: LazyHash::new(book),
            fonts,
            main: FileId::new(RootedPath::new(
                VirtualRoot::Project,
                VirtualPath::new("booklet.typ").unwrap(),
            )),
            files: HashMap::new(),
            packages: Mutex::new(PackagesCache::default()),
        }
    }

    fn set_files(&mut self, files: HashMap<PathBuf, Vec<u8>>) {
        self.files = files;
    }

    fn add_fonts(&mut self, font_bytes: Vec<u8>) {
        let new_fonts = Font::iter(Bytes::new(font_bytes));
        self.fonts.extend(new_fonts);
        self.book = LazyHash::new(FontBook::from_fonts(&self.fonts));
    }

    /// Compile the Typst file.
    fn compile(&mut self) -> TypstCompilationResult {
        let mut inputs = Dict::new();
        let has_gen_toml = self
            .files
            .keys()
            .any(|x| x.file_name().map(|x| x.to_string_lossy()).as_deref() == Some("gen.toml"));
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

        let mut messages = EcoVec::new();
        let mut add_errors = |msgs: &[SourceDiagnostic]| {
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
                let message = TypstCompilationMessage {
                    is_fatal: msg.severity == Severity::Error,
                    message: msg.message.clone(),
                    hints: msg.hints.iter().map(|h| h.v.clone()).collect(),
                    span: range,
                    line,
                    column,
                };
                messages.push(message);
            }
        };
        let Warned::<SourceResult<PagedDocument>> { output, warnings } = typst::compile(self);
        add_errors(&warnings);
        let document = match output {
            Ok(doc) => doc,
            Err(err) => {
                add_errors(&err);
                return TypstCompilationResult {
                    document: None,
                    messages,
                };
            }
        };

        let mut svg_pages = vec![];
        for page in document.pages() {
            svg_pages.push(typst_svg::svg(page, &SvgOptions::default()));
        }

        let pdf = match typst_pdf::pdf(&document, &PdfOptions::default()) {
            Ok(pdf) => pdf,
            Err(err) => {
                add_errors(&err);
                return TypstCompilationResult {
                    document: None,
                    messages,
                };
            }
        };
        TypstCompilationResult {
            document: Some(TypstCompiledDocument { svg_pages, pdf }),
            messages,
        }
    }

    fn get_file(&self, id: FileId) -> FileResult<Vec<u8>> {
        let mut packages = self.packages.try_lock().map_err(|_| {
            FileError::Other(Some(EcoString::from("package cache lock unavailable")))
        })?;
        let file_store = match id.root() {
            VirtualRoot::Package(package) => packages.get_package_files(package)?,
            VirtualRoot::Project => &self.files,
        };
        let path = std::path::Path::new(id.vpath().get_without_slash());
        let path = path.strip_prefix("./").unwrap_or(path);
        Ok(file_store
            .get(path)
            .ok_or(FileError::NotFound(path.to_owned()))?
            .to_owned())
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
        let bytes = self.get_file(id)?;
        Ok(Source::new(id, String::from_utf8(bytes.to_vec())?))
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        let bytes = self.get_file(id)?;
        Ok(Bytes::new(bytes.to_vec()))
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
pub struct TypstWorkerInput {
    pub files: HashMap<PathBuf, Vec<u8>>,
    pub extra_fonts: Vec<String>,
}

// TODO(veluca): better interface.
#[reactor]
pub async fn TypstWorker(mut scope: ReactorScope<TypstWorkerInput, TypstCompilationResult>) {
    let mut compiler = TypstCompiler::new();
    let mut loaded_extra_fonts = std::collections::HashSet::new();

    while let Some(input) = scope.next().await {
        for font_code in input.extra_fonts {
            if loaded_extra_fonts.contains(&font_code) {
                continue;
            }
            info!("Loading extra font: {}", font_code);
            let mut all_loaded = true;
            for weight in ["Regular", "Bold"] {
                let url = format!(
                    "/cjk/NotoSerifCJK{}-{}.otf",
                    font_code.to_lowercase(),
                    weight
                );
                match fetch_bytes_sync("GET", &url, None) {
                    Ok(bytes) => compiler.add_fonts(bytes),
                    Err(e) => {
                        tracing::error!("Failed to load font {url}: {e}");
                        all_loaded = false;
                    }
                }
            }
            if all_loaded {
                loaded_extra_fonts.insert(font_code);
            }
        }

        compiler.set_files(input.files);
        let result = compiler.compile();
        if scope.send(result).await.is_err() {
            break;
        }
    }
}

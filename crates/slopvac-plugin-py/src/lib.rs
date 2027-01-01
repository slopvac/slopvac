//! The Python binding of the slopvac plugin SDK: the `slopvac_plugin._core` extension module.
//!
//! The `slopvac_plugin` package registers its hooks on a `Builder`, and the builder runs
//! the `slopvac-plugin` driver, so the Python SDK and the Rust SDK share one protocol
//! implementation (sdk-core-model design, sections 2 and 7).
//!
//! Threads and the interpreter:
//!
//! - `Builder.run` takes standard output for frames with `slopvac_plugin::take_stdout`, detaches from the
//!   interpreter and serves on the calling thread, which is the driver's reader. The reader
//!   and the driver's writer never attach. When the driver returns, the process exits from
//!   that thread with `std::process::exit`, without attaching again, so a handler that holds
//!   the interpreter lock in C code delays neither a cancel answer nor the exit (P9, P12).
//! - Each handler runs on the driver's worker thread for its request. The worker attaches
//!   only to call the Python bridge function and to convert the values it passes and gets.
//! - `Builder.serve` is for tests that pass Python file objects. Reading and writing them
//!   needs the interpreter, so on that path the reader and the writer attach for each read
//!   and write.
//!
//! The bridge functions in `slopvac_plugin/_bridge.py` build the Python values, call the
//! author's handler and answer with a `(tag, payload)` pair of plain values. This crate
//! turns the pair into the driver's types, and every rule the reply must meet is the
//! driver's. The crate has no `unsafe` of its own; the `PyO3` macros emit some, which
//! `docs/engineering.md` (approved departures) records and audits.

use std::io::{self, BufReader, Read, Write};
use std::sync::{Arc, Mutex, PoisonError};

use pyo3::exceptions::{PyOSError, PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyBytes;
use serde_json::{Map, Value};
use slopvac_plugin::{
    BinaryBudget, BinaryDocument, BinaryError, BinaryExtractor, BinaryOutcome, BinarySegment,
    BinaryUnsupported, Completion, Context, Document, Edit, Extractor, Finding, Fixer, HookError,
    INTERNAL_ERROR, Item, Plugin, Provider, Recipe, RecipeFile, Rendered, Reporter, Scorer,
    Segment, SegmentKind, Span, Tag, Tagger, Task,
};

/// A `list[str]` argument. `PyO3` refuses a bare `str` for a `Vec<String>`, so the stub says
/// `list[str]`, which `Vec`'s own `SupportsGetItem[int, str]` would not.
struct StrList(Vec<String>);

/// A bridge function the author's handler hides behind.
struct Callback(Py<PyAny>);

/// A Python binary file object.
struct BinaryIo(Py<PyAny>);

// Each wrapper extracts exactly as its inner type does, with the inner type's error, so the
// exceptions a bad argument raises are those of the plain parameter. The wrappers exist for
// `INPUT_TYPE`, the stub's type, which pyo3 compiles only with `experimental-inspect` (the
// `stub-gen` feature turns it on).
macro_rules! delegate_extract {
    ($wrapper:ident($inner:ty) => $hint:expr) => {
        impl<'a, 'py> FromPyObject<'a, 'py> for $wrapper {
            type Error = <$inner as FromPyObject<'a, 'py>>::Error;

            #[cfg(feature = "stub-gen")]
            const INPUT_TYPE: pyo3::inspect::PyStaticExpr = $hint;

            fn extract(obj: Borrowed<'a, 'py, PyAny>) -> Result<Self, Self::Error> {
                <$inner as FromPyObject<'a, 'py>>::extract(obj).map(Self)
            }
        }
    };
}

delegate_extract!(StrList(Vec<String>) => pyo3::type_hint_subscript!(
    pyo3::type_hint_identifier!("builtins", "list"),
    pyo3::type_hint_identifier!("builtins", "str")
));
delegate_extract!(Callback(Py<PyAny>) => pyo3::type_hint_subscript!(
    pyo3::type_hint_identifier!("collections.abc", "Callable"),
    pyo3::inspect::PyStaticExpr::Constant {
        value: pyo3::inspect::PyStaticConstant::Ellipsis
    },
    pyo3::type_hint_identifier!("typing", "Any")
));
delegate_extract!(BinaryIo(Py<PyAny>) => pyo3::type_hint_identifier!("typing", "BinaryIO"));

/// The return of a method that never returns, such as `run`: the stub says `NoReturn`. It has
/// no value, so no conversion ever runs.
enum Never {}

impl<'py> IntoPyObject<'py> for Never {
    type Target = PyAny;
    type Output = Bound<'py, PyAny>;
    type Error = PyErr;

    #[cfg(feature = "stub-gen")]
    const OUTPUT_TYPE: pyo3::inspect::PyStaticExpr =
        pyo3::type_hint_identifier!("typing", "NoReturn");

    fn into_pyobject(self, _py: Python<'py>) -> Result<Self::Output, Self::Error> {
        match self {}
    }
}

/// A plugin under construction: the driver's `Plugin` builder, which the Python `Plugin`
/// fills as its decorators run, until `run` or `serve` takes it. A setup the driver refuses (a bad name, version,
/// limit or hook) raises `ValueError`. A builder that `run` or `serve` has already taken, or
/// that a failed `hook` call consumed, raises `RuntimeError`.
#[pyclass(frozen, module = "slopvac_plugin._core")]
struct Builder {
    plugin: Mutex<Option<Plugin>>,
    features: Arc<[String]>,
}

/// The view of one request that a Python `Context` reads: its id, the session's offline mode
/// and features, and the cancel flag (`is_set`, as on `threading.Event`).
#[pyclass(frozen, module = "slopvac_plugin._core")]
struct Request {
    ctx: Context,
    features: Arc<[String]>,
}

#[pymethods]
impl Request {
    /// The request id.
    #[getter]
    fn request_id(&self) -> u64 {
        self.ctx.request_id()
    }

    /// Whether the host runs in offline mode.
    #[getter]
    fn offline(&self) -> bool {
        self.ctx.offline()
    }

    /// The features the host granted.
    #[getter]
    fn features(&self) -> Vec<String> {
        self.features
            .iter()
            .filter(|f| self.ctx.has_feature(f))
            .cloned()
            .collect()
    }

    /// Whether the host cancelled the request.
    fn is_set(&self) -> bool {
        self.ctx.is_cancelled()
    }
}

fn setup_error(e: &slopvac_plugin::SetupError) -> PyErr {
    PyValueError::new_err(e.to_string())
}

#[pymethods]
impl Builder {
    #[new]
    #[expect(
        clippy::too_many_arguments,
        reason = "the arguments mirror the keyword arguments of the Python Plugin"
    )]
    fn new(
        name: String,
        version: String,
        network: bool,
        required: StrList,
        optional: StrList,
        max_in_flight: usize,
        max_message_bytes: u64,
        max_batch_documents: usize,
    ) -> PyResult<Self> {
        let (required, optional) = (required.0, optional.0);
        let mut plugin = Plugin::new(name, version)
            .map_err(|e| setup_error(&e))?
            .network(network);
        for f in &required {
            plugin = plugin.require_feature(f).map_err(|e| setup_error(&e))?;
        }
        for f in &optional {
            plugin = plugin.optional_feature(f).map_err(|e| setup_error(&e))?;
        }
        let plugin = plugin
            .max_in_flight(max_in_flight)
            .and_then(|p| p.max_message_bytes(max_message_bytes))
            .and_then(|p| p.max_batch_documents(max_batch_documents))
            .map_err(|e| setup_error(&e))?;
        Ok(Self {
            plugin: Mutex::new(Some(plugin)),
            features: required.into_iter().chain(optional).collect(),
        })
    }

    /// Register `call`, a bridge function, as the hook `kind`/`id`. `values` are the tags,
    /// suffixes, harnesses or formats its declaration lists.
    fn hook(&self, kind: &str, id: &str, values: StrList, call: Callback) -> PyResult<()> {
        let (values, call) = (values.0, call.0);
        let mut slot = self.plugin.lock().unwrap_or_else(PoisonError::into_inner);
        let plugin = slot.take().ok_or_else(served)?;
        let hook = PyHook {
            call,
            features: Arc::clone(&self.features),
        };
        let values: Vec<&str> = values.iter().map(String::as_str).collect();
        let registered = match kind {
            "tagger" => plugin.tagger(id, &values, hook),
            "extractor" => plugin.extractor(id, &values, hook),
            "recipe" => plugin.recipe(id, &values, hook),
            "binary-extractor" => plugin.binary_extractor(id, &values, hook),
            "fixer" => plugin.fixer(id, hook),
            "scorer" => plugin.scorer(id, hook),
            "reporter" => plugin.reporter(id, hook),
            "provider" => plugin.provider(id, hook),
            _ => {
                *slot = Some(plugin);
                let kind = kind.to_owned();
                return Err(setup_error(&slopvac_plugin::SetupError::UnknownHookKind {
                    kind,
                }));
            }
        };
        match registered {
            Ok(plugin) => {
                *slot = Some(plugin);
                Ok(())
            }
            // The builder is consumed on a refusal, so the Python Plugin cannot be used again.
            Err(e) => Err(setup_error(&e)),
        }
    }

    /// Serve on the process's standard streams and exit the process with the protocol's
    /// status. It never returns: it raises `OSError` when standard output cannot be taken,
    /// and `RuntimeError` when this builder is already consumed, because it served or a hook
    /// failed to register.
    fn run(&self, py: Python<'_>) -> PyResult<Never> {
        let plugin = self.take()?;
        let frames = frames().map_err(|e| PyOSError::new_err(e.to_string()))?;
        py.detach(move || {
            let code = plugin.serve(io::stdin().lock(), frames);
            // The exit skips the interpreter's teardown, as `os._exit` did in 0.2: handler
            // threads may still run, and the peer is gone or has said `exit`.
            std::process::exit(code)
        })
    }

    /// Serve on two Python binary file objects and return the exit status.
    fn serve(&self, py: Python<'_>, stdin: BinaryIo, stdout: BinaryIo) -> PyResult<i32> {
        let (stdin, stdout) = (stdin.0, stdout.0);
        let plugin = self.take()?;
        Ok(py.detach(move || plugin.serve(BufReader::new(PyRead(stdin)), PyWrite(stdout))))
    }
}

impl Builder {
    fn take(&self) -> PyResult<Plugin> {
        self.plugin
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .ok_or_else(served)
    }
}

fn served() -> PyErr {
    PyRuntimeError::new_err("the plugin has already served or failed to register a hook")
}

#[cfg(unix)]
fn frames() -> io::Result<std::fs::File> {
    slopvac_plugin::take_stdout()
}

/// Native Windows is out of scope for 3.0: descriptor 1 stays shared there.
#[cfg(not(unix))]
fn frames() -> io::Result<io::Stdout> {
    Ok(io::stdout())
}

/// A Python binary file object read through `read(n)`.
struct PyRead(Py<PyAny>);

impl Read for PyRead {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        Python::attach(|py| {
            let chunk: Vec<u8> = self
                .0
                .call_method1(py, "read", (buf.len(),))
                .and_then(|b| b.extract(py))
                .map_err(|e| io::Error::other(e.to_string()))?;
            let n = chunk.len().min(buf.len());
            buf[..n].copy_from_slice(&chunk[..n]);
            Ok(n)
        })
    }
}

/// A Python binary file object written through `write` and `flush`.
struct PyWrite(Py<PyAny>);

impl Write for PyWrite {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Python::attach(|py| {
            self.0
                .call_method1(py, "write", (PyBytes::new(py, buf),))
                .map_err(|e| io::Error::other(e.to_string()))?;
            Ok(buf.len())
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        Python::attach(|py| {
            self.0
                .call_method0(py, "flush")
                .map_err(|e| io::Error::other(e.to_string()))?;
            Ok(())
        })
    }
}

/// Why a bridge call gave no value: the error the handler raised, as the bridge classified
/// it, or a failure of the call or the conversion.
enum Failure {
    Invalid(String),
    Plugin(
        i64,
        String,
        String,
        serde_json::Map<String, serde_json::Value>,
    ),
    Cancelled,
    Failed,
    Declined,
    Encrypted,
    Malformed,
    Budget(BinaryBudget, u64),
}

impl From<PyErr> for Failure {
    fn from(_: PyErr) -> Self {
        Self::Failed
    }
}

impl From<Failure> for HookError {
    fn from(f: Failure) -> Self {
        match f {
            Failure::Invalid(message) => Self::document_invalid(message),
            Failure::Plugin(code, slug, message, data) => {
                Self::plugin_with_data(code, slug, message, data)
            }
            Failure::Cancelled => Self::Cancelled,
            // The driver answers a code outside the plugin range with `internal-error`.
            _ => Self::plugin(
                INTERNAL_ERROR.number,
                INTERNAL_ERROR.name,
                "the hook failed",
            ),
        }
    }
}

impl From<Failure> for BinaryError {
    fn from(f: Failure) -> Self {
        match f {
            Failure::Declined => Self::VariantUnsupported,
            Failure::Encrypted => Self::Encrypted,
            Failure::Malformed => Self::Malformed,
            Failure::Budget(budget, limit) => Self::Budget { budget, limit },
            Failure::Cancelled => Self::Cancelled,
            _ => Self::Failed,
        }
    }
}

fn budget(name: &str) -> Option<BinaryBudget> {
    Some(match name {
        "segments" => BinaryBudget::Segments,
        "part" => BinaryBudget::Part,
        "locator" => BinaryBudget::Locator,
        "text" => BinaryBudget::Text,
        "in-flight" => BinaryBudget::InFlight,
        _ => return None,
    })
}

/// The value of a bridge answer `(tag, payload)`, or the failure it reports.
fn answer<'py>(reply: PyResult<Bound<'py, PyAny>>) -> Result<Bound<'py, PyAny>, Failure> {
    let (tag, payload): (String, Bound<'py, PyAny>) = reply?.extract()?;
    Err(match tag.as_str() {
        "ok" => return Ok(payload),
        "invalid" => Failure::Invalid(payload.extract()?),
        "plugin" => {
            // The bridge sends `RpcError.data` as JSON text; anything but an object fails.
            let (code, slug, message, data): (i64, String, String, String) = payload.extract()?;
            match serde_json::from_str(&data) {
                Ok(data) => Failure::Plugin(code, slug, message, data),
                Err(_) => Failure::Failed,
            }
        }
        "cancelled" => Failure::Cancelled,
        "declined" => Failure::Declined,
        "encrypted" => Failure::Encrypted,
        "malformed" => Failure::Malformed,
        "budget" => {
            let (name, limit): (String, u64) = payload.extract()?;
            budget(&name).map_or(Failure::Failed, |b| Failure::Budget(b, limit))
        }
        _ => Failure::Failed,
    })
}

fn span((start, end): (u64, u64)) -> Span {
    Span::new(start, end)
}

fn json(value: &Value) -> Result<String, Failure> {
    serde_json::to_string(value).map_err(|_| Failure::Failed)
}

fn json_map(value: &Map<String, Value>) -> Result<String, Failure> {
    serde_json::to_string(value).map_err(|_| Failure::Failed)
}

type DocumentArgs<'a> = (&'a str, &'a str, Option<&'a str>, Option<&'a str>);

fn document_args(doc: &Document) -> DocumentArgs<'_> {
    (
        &doc.id,
        &doc.text,
        doc.media_type.as_deref(),
        doc.path.as_deref(),
    )
}

type FindingArgs<'a> = Vec<(&'a str, &'a str, u64, u64, &'a str)>;

fn finding_args(findings: &[Finding]) -> FindingArgs<'_> {
    findings
        .iter()
        .map(|f| {
            (
                f.rule.as_str(),
                f.severity.as_str(),
                f.span.start,
                f.span.end,
                f.message.as_str(),
            )
        })
        .collect()
}

fn task_name(task: Task) -> Option<&'static str> {
    match task {
        Task::FactCheck => Some("fact-check"),
        Task::Update => Some("update"),
        Task::Rewrite => Some("rewrite"),
        _ => None,
    }
}

/// A Python handler behind its bridge function. It implements every hook trait; the kind it
/// was registered as decides which one the driver calls.
struct PyHook {
    call: Py<PyAny>,
    features: Arc<[String]>,
}

impl PyHook {
    fn request(&self, py: Python<'_>, ctx: &Context) -> PyResult<Py<Request>> {
        Py::new(
            py,
            Request {
                ctx: ctx.clone(),
                features: Arc::clone(&self.features),
            },
        )
    }
}

type TagValue = (String, (u64, u64), f64, String);
type SegmentValue = ((u64, u64), String, Option<String>);
type EditValue = (usize, (u64, u64), String);
type FileValue = (String, String, Option<String>);
type BinarySegmentValue = (
    String,
    String,
    (u64, u64),
    String,
    String,
    String,
    Option<String>,
);
type UnsupportedValue = (String, Option<String>, Option<String>);

impl Tagger for PyHook {
    fn tag(&self, doc: &Document, ctx: &Context) -> Result<Vec<Tag>, HookError> {
        Python::attach(|py| -> Result<_, Failure> {
            let (id, text, media, path) = document_args(doc);
            let req = self.request(py, ctx)?;
            let value = answer(self.call.bind(py).call1((id, text, media, path, req)))?;
            let tags: Vec<TagValue> = value.extract()?;
            Ok(tags
                .into_iter()
                .map(|(kind, s, confidence, evidence)| {
                    Tag::new(kind, span(s), confidence, evidence)
                })
                .collect())
        })
        .map_err(HookError::from)
    }
}

impl Extractor for PyHook {
    fn extract(&self, doc: &Document, ctx: &Context) -> Result<Vec<Segment>, HookError> {
        Python::attach(|py| -> Result<_, Failure> {
            let (id, text, media, path) = document_args(doc);
            let req = self.request(py, ctx)?;
            let value = answer(self.call.bind(py).call1((id, text, media, path, req)))?;
            let segments: Vec<SegmentValue> = value.extract()?;
            Ok(segments
                .into_iter()
                .map(|(s, context, text)| {
                    let segment = Segment::new(span(s), context);
                    match text {
                        Some(text) => segment.with_text(text),
                        None => segment,
                    }
                })
                .collect())
        })
        .map_err(HookError::from)
    }
}

impl Fixer for PyHook {
    fn fix(
        &self,
        doc: &Document,
        findings: &[Finding],
        ctx: &Context,
    ) -> Result<Vec<Edit>, HookError> {
        Python::attach(|py| -> Result<_, Failure> {
            let (id, text, media, path) = document_args(doc);
            let req = self.request(py, ctx)?;
            let value = answer(self.call.bind(py).call1((
                id,
                text,
                media,
                path,
                finding_args(findings),
                req,
            )))?;
            let edits: Vec<EditValue> = value.extract()?;
            Ok(edits
                .into_iter()
                .map(|(finding, s, text)| Edit::new(finding, span(s), text))
                .collect())
        })
        .map_err(HookError::from)
    }
}

impl Scorer for PyHook {
    fn score(&self, doc: &Document, findings: &[Finding], ctx: &Context) -> Result<f64, HookError> {
        Python::attach(|py| -> Result<_, Failure> {
            let (id, text, media, path) = document_args(doc);
            let req = self.request(py, ctx)?;
            let value = answer(self.call.bind(py).call1((
                id,
                text,
                media,
                path,
                finding_args(findings),
                req,
            )))?;
            Ok(value.extract()?)
        })
        .map_err(HookError::from)
    }
}

impl Reporter for PyHook {
    fn render(
        &self,
        report: &Value,
        options: &Map<String, Value>,
        ctx: &Context,
    ) -> Result<Rendered, HookError> {
        let (report, options) = (json(report)?, json_map(options)?);
        Python::attach(|py| -> Result<_, Failure> {
            let req = self.request(py, ctx)?;
            let value = answer(self.call.bind(py).call1((report, options, req)))?;
            let (output, media_type): (String, String) = value.extract()?;
            Ok(Rendered::new(output).with_media_type(media_type))
        })
        .map_err(HookError::from)
    }
}

impl Provider for PyHook {
    fn complete(
        &self,
        item: &Item,
        task: Task,
        model: &str,
        ctx: &Context,
    ) -> Result<Completion, HookError> {
        let task = task_name(task).ok_or(Failure::Failed)?;
        Python::attach(|py| -> Result<_, Failure> {
            let req = self.request(py, ctx)?;
            let value = answer(self.call.bind(py).call1((
                item.id.as_str(),
                item.text.as_str(),
                item.instruction.as_deref(),
                task,
                model,
                req,
            )))?;
            let (text, model): (String, String) = value.extract()?;
            Ok(Completion::new(text, model))
        })
        .map_err(HookError::from)
    }
}

impl Recipe for PyHook {
    fn plan(
        &self,
        harness: &str,
        options: &Map<String, Value>,
        ctx: &Context,
    ) -> Result<Vec<RecipeFile>, HookError> {
        let options = json_map(options)?;
        Python::attach(|py| -> Result<_, Failure> {
            let req = self.request(py, ctx)?;
            let value = answer(self.call.bind(py).call1((harness, options, req)))?;
            let files: Vec<FileValue> = value.extract()?;
            files
                .into_iter()
                .map(|(path, action, content)| match (action.as_str(), content) {
                    ("write", Some(content)) => Ok(RecipeFile::write(path, content)),
                    ("merge", Some(content)) => Ok(RecipeFile::merge(path, content)),
                    // Content is optional on a remove (the schema requires it only for write
                    // and merge), and the host ignores it, so a remove never carries it.
                    ("remove", _) => Ok(RecipeFile::remove(path)),
                    _ => Err(Failure::Failed),
                })
                .collect()
        })
        .map_err(HookError::from)
    }
}

impl BinaryExtractor for PyHook {
    fn extract(&self, doc: &BinaryDocument, ctx: &Context) -> Result<BinaryOutcome, BinaryError> {
        Python::attach(|py| -> Result<_, Failure> {
            let req = self.request(py, ctx)?;
            let value = answer(self.call.bind(py).call1((
                doc.id.as_str(),
                doc.format.as_str(),
                PyBytes::new(py, &doc.bytes),
                doc.media_type.as_deref(),
                doc.path.as_deref(),
                req,
            )))?;
            let (outcome, segments, unsupported): (
                String,
                Vec<BinarySegmentValue>,
                Vec<UnsupportedValue>,
            ) = value.extract()?;
            let unsupported = unsupported
                .into_iter()
                .map(|(part, locator, media_type)| {
                    let mut u = BinaryUnsupported::new(part);
                    if let Some(locator) = locator {
                        u = u.with_locator(locator);
                    }
                    if let Some(media_type) = media_type {
                        u = u.with_media_type(media_type);
                    }
                    u
                })
                .collect();
            match outcome.as_str() {
                "extracted" => {
                    let segments = segments
                        .into_iter()
                        .map(binary_segment)
                        .collect::<Result<_, _>>()?;
                    Ok(BinaryOutcome::Extracted {
                        segments,
                        unsupported,
                    })
                }
                "empty" => Ok(BinaryOutcome::Empty { unsupported }),
                "no-source" => Ok(BinaryOutcome::NoSource),
                _ => Err(Failure::Failed),
            }
        })
        .map_err(BinaryError::from)
    }
}

fn binary_segment(
    (part, locator, s, text, context, role, kind): BinarySegmentValue,
) -> Result<BinarySegment, Failure> {
    let segment = BinarySegment::new(part, locator, span(s), text, context, role);
    Ok(match kind.as_deref() {
        None => segment,
        Some("resource") => segment.with_kind(SegmentKind::Resource),
        Some("element") => segment.with_kind(SegmentKind::Element),
        Some(_) => return Err(Failure::Failed),
    })
}

/// The native driver of the SDK, built from `crates/slopvac-plugin-py`.
///
/// Authors use `slopvac_plugin.Plugin`; this module is its engine.
#[pymodule]
#[pyo3(name = "_core")]
mod core {
    // The declarative form, which pyo3's introspection (and so the stub) can see.
    #[pymodule_export]
    use super::{Builder, Request};
}

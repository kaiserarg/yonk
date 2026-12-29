//! The pyo3 layer: thin wrappers over [`crate::merge`] and
//! [`crate::parse_entities`]. Compiled only with the `python` feature.
//!
//! pyo3's `#[pymodule]`, `#[pyclass]` and `#[pyfunction]` macros expand to
//! `unsafe` FFI glue inside pyo3's own generated code; this module writes no
//! `unsafe` itself.

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use crate::InputError;

impl From<InputError> for PyErr {
    fn from(e: InputError) -> Self {
        PyValueError::new_err(e.to_string())
    }
}

/// Result of `yonk.merge`.
#[pyclass(name = "MergeResult", module = "yonk", frozen, get_all)]
struct PyMerged {
    /// The merged text, with conflict markers if `conflicts > 0`.
    text: String,
    /// Conflict blocks left in `text`; 0 means a clean merge.
    conflicts: usize,
    /// `trivial`, `entity`, `git-identical` or `line:<reason>`.
    strategy: &'static str,
}

#[pymethods]
impl PyMerged {
    /// True when the merge left no conflict.
    #[getter]
    fn clean(&self) -> bool {
        self.conflicts == 0
    }

    fn __repr__(&self) -> String {
        format!(
            "MergeResult(conflicts={}, strategy={:?}, text=<{} chars>)",
            self.conflicts,
            self.strategy,
            self.text.chars().count()
        )
    }
}

/// A named top-level entity, from `yonk.parse_entities`.
#[pyclass(name = "Entity", module = "yonk", frozen, get_all)]
struct PyEntity {
    kind: &'static str,
    name: String,
    /// Byte offsets in the UTF-8 encoding of the source.
    start: usize,
    end: usize,
    text: String,
}

#[pymethods]
impl PyEntity {
    fn __repr__(&self) -> String {
        format!("Entity(kind={:?}, name={:?})", self.kind, self.name)
    }
}

/// merge(base, ours, theirs, path) -> MergeResult
///
/// Three-way merge of one file, as the `yonk merge` git driver does it.
/// `path` picks the language. Raises ValueError on an empty path.
#[pyfunction]
fn merge(py: Python<'_>, base: &str, ours: &str, theirs: &str, path: &str) -> PyResult<PyMerged> {
    let m = py.detach(|| crate::merge(base, ours, theirs, path))?;
    Ok(PyMerged {
        text: m.text,
        conflicts: m.conflicts,
        strategy: m.strategy,
    })
}

/// parse_entities(text, path) -> list[Entity]
///
/// The named top-level entities of `text`, language detected from `path`.
/// Raises ValueError for an unsupported language or a syntax error.
#[pyfunction]
fn parse_entities(py: Python<'_>, text: &str, path: &str) -> PyResult<Vec<PyEntity>> {
    let entities = py.detach(|| crate::parse_entities(text, path))?;
    Ok(entities
        .into_iter()
        .map(|e| PyEntity {
            kind: e.kind,
            name: e.name,
            start: e.start,
            end: e.end,
            text: e.text,
        })
        .collect())
}

#[pymodule]
#[pyo3(name = "yonk")]
fn yonk_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    m.add_class::<PyMerged>()?;
    m.add_class::<PyEntity>()?;
    m.add_function(wrap_pyfunction!(merge, m)?)?;
    m.add_function(wrap_pyfunction!(parse_entities, m)?)?;
    Ok(())
}

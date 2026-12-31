//! `walk()` and `listdir()`: the tree of folders and containers, shown like
//! `os.walk` and `os.listdir` do.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::thread;

use pyo3::exceptions::{PyNotADirectoryError, PyRuntimeError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{IntoPyDict, PyList, PyType};
use unretro::{
    EntryType, Loader, TraversalDiagnosticCode, VisitAction, VisitReport, parse_virtual_path,
};

use crate::functions::{
    OpenError, emit_python_warning, report_warning_message, reportable_root_failure,
};

const FORK_FOLDER: &str = "..namedfork";
const ROOT: usize = 0;
const DEFAULT_MAX_DEPTH: u32 = 32;
// Every component of a stored path makes a folder, so a small archive can
// describe far more folders than it has members.
const MAX_FOLDERS: usize = 1_000_000;

#[derive(Default)]
struct Folder {
    name: Arc<str>,
    children: HashMap<Arc<str>, usize>,
    // Children in the order they were met.
    folders: Vec<usize>,
    // May repeat a name.
    files: Vec<Box<str>>,
    // Holds something else than a resource fork, or is a container.
    is_folder: bool,
    // How many containers a container lies in.
    level: Option<u32>,
    // False for a container that was not opened.
    opened: bool,
}

struct Tree {
    folders: Vec<Folder>,
    limit: usize,
    truncated: bool,
}

// Components of a path; `.` and empty ones name nothing.
fn components(path: &str) -> impl Iterator<Item = &str> {
    path.split(|c| c == '/' || (cfg!(windows) && c == '\\'))
        .filter(|part| !matches!(*part, "" | "."))
}

impl Tree {
    fn new(limit: usize) -> Self {
        let root = Folder {
            level: Some(0),
            is_folder: true,
            ..Folder::default()
        };
        Self {
            folders: vec![root],
            limit,
            truncated: false,
        }
    }

    fn child(&mut self, parent: usize, name: &str) -> Option<usize> {
        if let Some(&child) = self.folders[parent].children.get(name) {
            return Some(child);
        }
        if self.folders.len() >= self.limit {
            self.truncated = true;
            return None;
        }
        let child = self.folders.len();
        let name: Arc<str> = name.into();
        self.folders.push(Folder {
            name: name.clone(),
            opened: true,
            ..Folder::default()
        });
        self.folders[parent].children.insert(name, child);
        self.folders[parent].folders.push(child);
        Some(child)
    }

    // The folder at `path`, made if missing, and the level of the innermost
    // container around it.
    fn folder<'a>(&mut self, path: impl Iterator<Item = &'a str>) -> Option<(usize, u32)> {
        let mut at = ROOT;
        let mut level = 0;
        for name in path {
            level = self.folders[at].level.unwrap_or(level);
            if name != FORK_FOLDER {
                self.folders[at].is_folder = true;
            }
            at = self.child(at, name)?;
        }
        Some((at, level))
    }

    fn add_empty_folder<'a>(&mut self, path: impl Iterator<Item = &'a str>) {
        if let Some((folder, _)) = self.folder(path) {
            self.folders[folder].is_folder = true;
        }
    }

    fn add_container<'a>(&mut self, path: impl Iterator<Item = &'a str>, max_depth: u32) {
        if let Some((folder, around)) = self.folder(path) {
            let folder = &mut self.folders[folder];
            folder.is_folder = true;
            folder.level = Some(around + 1);
            folder.opened = max_depth.saturating_sub(around) > 1;
        }
    }

    fn add_file<'a>(&mut self, path: impl Iterator<Item = &'a str>) {
        let mut path = path.peekable();
        let mut at = ROOT;
        while let Some(name) = path.next() {
            if name != FORK_FOLDER {
                self.folders[at].is_folder = true;
            }
            if path.peek().is_none() {
                self.folders[at].files.push(name.into());
                return;
            }
            let Some(child) = self.child(at, name) else {
                return;
            };
            at = child;
        }
    }

    fn find<'a>(&self, mut path: impl Iterator<Item = &'a str>) -> Option<usize> {
        path.try_fold(ROOT, |at, name| {
            self.folders[at].children.get(name).copied()
        })
    }

    // Whether the contents are known, if only to be none.
    fn is_readable(&self, folder: usize) -> bool {
        let folder = &self.folders[folder];
        folder.opened || !folder.folders.is_empty() || !folder.files.is_empty()
    }

    // The folders and file names in `folder`. A fork is a folder of its
    // resources. A file with a fork is a file, as in a directory listing.
    fn listing(&self, folder: usize) -> (Vec<usize>, Vec<&str>) {
        let folder = &self.folders[folder];
        let is_fork_folder = &*folder.name == FORK_FOLDER;
        let mut seen = HashSet::new();
        let files: Vec<&str> = folder
            .files
            .iter()
            .map(|name| &**name)
            .filter(|name| seen.insert(*name))
            .filter(|name| !(is_fork_folder && folder.children.contains_key(*name)))
            .collect();
        let folders = folder
            .folders
            .iter()
            .copied()
            .filter(|&child| {
                let child = &self.folders[child];
                child.is_folder || !seen.contains(&*child.name)
            })
            .collect();
        (folders, files)
    }
}

struct Frame {
    folder: usize,
    // Length of this folder's path in `Walk::path`.
    path_len: usize,
    // Subfolders still to walk, last first.
    pending: Vec<usize>,
}

struct Walk {
    tree: Tree,
    path: String,
    stack: Vec<Frame>,
    // Top-down: the names just handed out, which the caller may change.
    handed_out: Option<Py<PyList>>,
    warnings: std::vec::IntoIter<String>,
}

// What was read for a start path.
struct Contents {
    tree: Tree,
    // The folder at the start path, if there is one that could be read.
    start: Option<usize>,
    // Below the root.
    start_path: String,
    report: VisitReport,
}

impl Contents {
    // With `recurse` off, containers inside the start folder stay closed.
    fn read(path: &str, max_depth: u32, recurse: bool) -> Result<Self, OpenError> {
        // An archive is a folder here, and may be named like one.
        let source = match path.trim_end_matches(std::path::is_separator) {
            "" => path,
            trimmed => trimmed,
        };
        let parsed = parse_virtual_path(source);
        let start_path = parsed.internal_path.unwrap_or_default();
        let root_parts = components(&parsed.archive_path).count();
        let start_parts = root_parts + components(&start_path).count();

        let mut tree = Tree::new(MAX_FOLDERS);
        let report = Loader::from_virtual_path(source)
            .with_max_depth(max_depth)
            .announcing_wrapped_archives()
            .visit_with_report(EntryType::All, |entry| {
                let parts = components(entry.path).skip(root_parts);
                if entry.container_format.is_none() {
                    tree.add_file(parts);
                    return Ok(VisitAction::Continue);
                }
                tree.add_container(parts, max_depth);
                let below_start = components(entry.path).nth(start_parts).is_some();
                Ok(if below_start && !recurse {
                    VisitAction::Handled
                } else {
                    VisitAction::Continue
                })
            })
            .map_err(|err| OpenError::Runtime(err.to_string()))?;
        if let Some(failure) = reportable_root_failure(&report) {
            return Err(OpenError::from_root_failure(failure));
        }

        for folder in &report.empty_directories {
            tree.add_empty_folder(components(folder).skip(root_parts));
        }
        tree.folders[ROOT].opened = report.root_container_path.is_some();
        for diagnostic in &report.diagnostics {
            if diagnostic.code == TraversalDiagnosticCode::NestedContainerOpenFailed {
                if let Some(folder) = tree.find(components(&diagnostic.path).skip(root_parts)) {
                    tree.folders[folder].opened = false;
                }
            }
        }

        let start = tree
            .find(components(&start_path))
            .filter(|&folder| tree.is_readable(folder));
        Ok(Self {
            tree,
            start,
            start_path,
            report,
        })
    }

    // Reads on a thread of its own: the stack of the calling one may be small.
    fn read_detached(
        py: Python<'_>,
        path: &str,
        max_depth: u32,
        recurse: bool,
    ) -> Result<Self, OpenError> {
        py.detach(|| {
            thread::scope(|scope| {
                scope
                    .spawn(|| Self::read(path, max_depth, recurse))
                    .join()
                    .unwrap_or_else(|_| {
                        Err(OpenError::Runtime("traversal thread panicked".to_string()))
                    })
            })
        })
    }

    fn warnings(&self, operation: &str, path: &str) -> Vec<String> {
        let mut warnings: Vec<String> = report_warning_message(operation, path, &self.report)
            .into_iter()
            .collect();
        if self.tree.truncated {
            warnings.push(format!(
                "unretro.{operation}('{path}') left out everything below more than {MAX_FOLDERS} folders"
            ));
        }
        warnings
    }

    // Why there is no folder at the start path.
    fn missing_start(&self, path: &str) -> PyErr {
        let found = self.tree.find(components(&self.start_path)).is_some();
        if found {
            return PyRuntimeError::new_err(format!("Container could not be opened: '{path}'"));
        }
        let parts: Vec<&str> = components(&self.start_path).collect();
        let is_file = parts.split_last().is_some_and(|(name, parents)| {
            self.tree
                .find(parents.iter().copied())
                .is_some_and(|parent| {
                    let files = &self.tree.folders[parent].files;
                    files.iter().any(|file| **file == **name)
                })
        });
        if is_file {
            PyNotADirectoryError::new_err(format!("Not a directory: '{path}'"))
        } else {
            OpenError::NotFound.into_py_err(path)
        }
    }
}

#[pyfunction]
#[pyo3(signature = (path))]
pub fn listdir(py: Python<'_>, path: &str) -> PyResult<Py<PyList>> {
    let contents = Contents::read_detached(py, path, DEFAULT_MAX_DEPTH, false)
        .map_err(|err| err.into_py_err(path))?;
    for warning in contents.warnings("listdir", path) {
        emit_python_warning(py, &warning)?;
    }
    let Some(start) = contents.start else {
        return Err(contents.missing_start(path));
    };
    let (folders, files) = contents.tree.listing(start);
    let folders: Vec<&str> = folders
        .iter()
        .map(|&folder| &*contents.tree.folders[folder].name)
        .collect();
    // One name for a member that is both, as for any other.
    let known: HashSet<&str> = folders.iter().copied().collect();
    let files = files.into_iter().filter(|name| !known.contains(name));
    let names: Vec<&str> = folders.iter().copied().chain(files).collect();
    Ok(PyList::new(py, names)?.unbind())
}

impl Walk {
    fn new(contents: Contents, path: &str) -> Self {
        let warnings = contents.warnings("walk", path);
        Self {
            stack: contents
                .start
                .map(|folder| Frame {
                    folder,
                    path_len: path.len(),
                    pending: Vec::new(),
                })
                .into_iter()
                .collect(),
            tree: contents.tree,
            path: path.to_string(),
            handed_out: None,
            warnings: warnings.into_iter(),
        }
    }

    // Moves to the next pending subfolder of the innermost frame.
    fn descend(&mut self) -> bool {
        let Some(frame) = self.stack.last_mut() else {
            return false;
        };
        while let Some(folder) = frame.pending.pop() {
            if !self.tree.is_readable(folder) {
                continue;
            }
            self.path.truncate(frame.path_len);
            if !self.path.ends_with(['/', std::path::MAIN_SEPARATOR]) {
                self.path.push('/');
            }
            self.path.push_str(&self.tree.folders[folder].name);
            let path_len = self.path.len();
            self.stack.push(Frame {
                folder,
                path_len,
                pending: Vec::new(),
            });
            return true;
        }
        false
    }

    fn result(
        &self,
        py: Python<'_>,
        folder: usize,
        path: &str,
    ) -> PyResult<(Py<PyAny>, Py<PyList>)> {
        let (folders, files) = self.tree.listing(folder);
        let names = folders.iter().map(|&child| &*self.tree.folders[child].name);
        let names = PyList::new(py, names.collect::<Vec<_>>())?;
        let result = walk_result_type(py)?.call1((path, &names, files))?;
        Ok((result.unbind(), names.unbind()))
    }

    fn next_top_down(&mut self, py: Python<'_>) -> PyResult<Option<Py<PyAny>>> {
        if let Some(names) = self.handed_out.take() {
            let names: Vec<String> = names.bind(py).extract()?;
            if let Some(frame) = self.stack.last_mut() {
                let children = &self.tree.folders[frame.folder].children;
                frame.pending = names
                    .iter()
                    .rev()
                    .filter_map(|name| children.get(name.as_str()).copied())
                    .collect();
            }
            while !self.descend() {
                if self.stack.pop().is_none() {
                    return Ok(None);
                }
            }
        }
        let Some(frame) = self.stack.last() else {
            return Ok(None);
        };
        let (result, names) = self.result(py, frame.folder, &self.path)?;
        self.handed_out = Some(names);
        Ok(Some(result))
    }

    fn next_bottom_up(&mut self, py: Python<'_>, first: bool) -> PyResult<Option<Py<PyAny>>> {
        let mut entered = first;
        loop {
            if entered {
                if let Some(frame) = self.stack.last_mut() {
                    frame.pending = self.tree.listing(frame.folder).0;
                    frame.pending.reverse();
                }
            }
            entered = self.descend();
            if !entered {
                let Some(frame) = self.stack.pop() else {
                    return Ok(None);
                };
                let path = &self.path[..frame.path_len];
                return Ok(Some(self.result(py, frame.folder, path)?.0));
            }
        }
    }
}

/// The `WalkResult` named tuple.
pub fn walk_result_type(py: Python<'_>) -> PyResult<&Bound<'_, PyType>> {
    static TYPE: PyOnceLock<Py<PyType>> = PyOnceLock::new();
    TYPE.get_or_try_init(py, || {
        let fields = ["dirpath", "dirnames", "filenames"];
        py.import("collections")?
            .getattr("namedtuple")?
            .call(
                ("WalkResult", fields),
                Some(&[("module", "unretro")].into_py_dict(py)?),
            )?
            .extract::<Py<PyType>>()
            .map_err(PyErr::from)
    })
    .map(|class| class.bind(py))
}

#[pyclass(name = "WalkIterator")]
pub struct PyWalkIterator {
    path: String,
    max_depth: u32,
    topdown: bool,
    // None until the first result is asked for.
    walk: Option<Walk>,
    finished: bool,
}

#[pymethods]
impl PyWalkIterator {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __next__(&mut self, py: Python<'_>) -> PyResult<Option<Py<PyAny>>> {
        if self.finished {
            return Ok(None);
        }
        let first = self.walk.is_none();
        if first {
            // Set again below: a failure ends the iterator.
            self.finished = true;
            let contents = Contents::read_detached(py, &self.path, self.max_depth, true)
                .map_err(|err| PyRuntimeError::new_err(err.into_message(&self.path)))?;
            self.walk = Some(Walk::new(contents, &self.path));
            self.finished = false;
        }
        let Some(walk) = &mut self.walk else {
            return Ok(None);
        };
        let result = if self.topdown {
            walk.next_top_down(py)
        } else {
            walk.next_bottom_up(py, first)
        };
        if !matches!(result, Ok(Some(_))) {
            self.finished = true;
            let walk = self.walk.take();
            result?;
            for warning in walk.into_iter().flat_map(|walk| walk.warnings) {
                emit_python_warning(py, &warning)?;
            }
            return Ok(None);
        }
        result
    }

    fn __repr__(&self) -> String {
        "WalkIterator(...)".to_string()
    }
}

#[pyfunction]
#[pyo3(signature = (path, *, max_depth=32, topdown=true))]
pub fn walk(path: String, max_depth: u32, topdown: bool) -> PyWalkIterator {
    PyWalkIterator {
        path,
        max_depth,
        topdown,
        walk: None,
        finished: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_number_of_folders_is_bounded() {
        let mut tree = Tree::new(4);
        tree.add_file(components("a/b/c/d/e/file"));
        tree.add_file(components("top"));
        tree.add_file(components("a/b/known"));
        assert!(tree.truncated);
        assert_eq!(tree.folders.len(), 4);
        assert_eq!(tree.listing(ROOT).1, ["top"]);
        assert_eq!(tree.listing(2).1, ["known"]);
    }
}

use super::{ArchiveEditor, MemberName};
use crate::formats::{fold_path, macintosh::apple_double};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Member {
    Stored(usize),
    Added(usize),
}

/// Finds the AppleDouble file of a member as the readers do: see
/// `formats::PathIndex`.
pub(super) struct Companions {
    // Every spelling by folded path, in archive order.
    names: HashMap<String, Vec<(Member, String)>>,
    exact: bool,
}

impl Companions {
    pub fn new(backend: &dyn ArchiveEditor) -> Self {
        let mut index = Self {
            names: HashMap::new(),
            exact: backend.exact_names(),
        };
        let files = |(i, member): (usize, MemberName<'_>)| {
            (!member.directory).then(|| (Member::Stored(i), member.path.to_owned()))
        };
        for (member, name) in backend.members().enumerate().filter_map(files) {
            index.push(member, name);
        }
        index
    }

    pub fn push(&mut self, member: Member, name: String) {
        let spellings = self.names.entry(fold_path(&name)).or_default();
        spellings.push((member, name));
    }

    // Take back the latest `push` of this name.
    pub fn pop(&mut self, name: &str) {
        if let Some(spellings) = self.names.get_mut(&fold_path(name)) {
            spellings.pop();
        }
    }

    fn spellings(&self, path: &str) -> &[(Member, String)] {
        self.names
            .get(&fold_path(path))
            .map_or(&[], |names| names.as_slice())
    }

    pub fn name_of(&self, member: Member, path: &str) -> Option<&str> {
        let mut spellings = self.spellings(path).iter();
        spellings
            .find(|(found, _)| *found == member)
            .map(|(_, name)| name.as_str())
    }

    // Live members with this path, in any spelling.
    pub fn owners<'a>(
        &'a self,
        path: &str,
        live: &dyn Fn(Member) -> bool,
    ) -> impl DoubleEndedIterator<Item = &'a str> {
        self.spellings(path)
            .iter()
            .filter(|(member, _)| live(*member))
            .map(|(_, name)| name.as_str())
    }

    /// The stored name of the AppleDouble file of the member stored as `owner`.
    pub fn of(&self, owner: &str, live: &dyn Fn(Member) -> bool) -> Option<&str> {
        apple_double::resource_fork_paths(owner)
            .iter()
            .find_map(|path| self.find(path, live))
    }

    fn find<'a>(&'a self, path: &str, live: &dyn Fn(Member) -> bool) -> Option<&'a str> {
        let several = |path: &str| {
            let mut names = self.owners(path, live);
            let first = names.next();
            names.any(|name| Some(name) != first)
        };
        let any = self.owners(path, live).next_back()?;
        // Which of `README` and `readme` does `._Readme` describe?
        let unclear = self.exact
            || several(path)
            || apple_double::data_fork_path(any).is_some_and(|owner| several(&owner));
        if unclear {
            self.owners(path, live).find(|name| *name == path)
        } else {
            Some(any)
        }
    }
}

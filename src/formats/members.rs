// An archive whose readable members are held unpacked. A reader fills a
// `MemberList`; `finish` turns it into the `Container`.

use crate::compat::{String, Vec, format};
use crate::error::Result;
use crate::format::ContainerFormat;
use crate::formats::{PathIndex, empty_directories};
use crate::limits::OutputBudget;
use crate::{Container, ContainerInfo, Entry, Metadata};

#[cfg(feature = "macintosh")]
use super::macintosh::resource_fork::{RESOURCE_FORK_SUFFIX, ResourceFork};

// Charged for each path, as an entry can take fewer bytes in the archive than
// in memory.
const ENTRY_COST: usize = 256;

#[derive(Default)]
pub(crate) struct Member {
    // Relative to the archive, separated by `/` and already safe: each stored
    // name has gone through `sanitize_path_component`, a stored path through
    // `sanitize_archive_path`.
    pub path: String,
    pub data: Vec<u8>,
    // Empty if there is none.
    #[cfg(feature = "macintosh")]
    pub resource_fork: Vec<u8>,
    pub metadata: Metadata,
}

#[cfg(feature = "dos")]
impl Member {
    pub(crate) const fn new(path: String, data: Vec<u8>, metadata: Metadata) -> Self {
        Self {
            path,
            data,
            #[cfg(feature = "macintosh")]
            resource_fork: Vec::new(),
            metadata,
        }
    }
}

pub(crate) struct MemberList {
    label: &'static str,
    members: Vec<Member>,
    directories: Vec<String>,
    // Paths of members that could not be read.
    unread: Vec<String>,
    budget: OutputBudget,
    problems: usize,
    first_problem: String,
    incomplete: bool,
}

#[allow(dead_code)] // Which parts are used depends on the features.
impl MemberList {
    // `label` starts the messages. All output together is limited to `ratio`
    // times `input_len` with the floor and cap of `OutputBudget`.
    pub(crate) fn new(label: &'static str, input_len: usize, ratio: u64) -> Self {
        Self {
            label,
            members: Vec::new(),
            directories: Vec::new(),
            unread: Vec::new(),
            budget: OutputBudget::for_input(input_len, ratio),
            problems: 0,
            first_problem: String::new(),
            incomplete: false,
        }
    }

    // Bytes that may still be unpacked: the output limit for a decoder.
    pub(crate) fn allowance(&self) -> usize {
        usize::try_from(self.budget.remaining()).unwrap_or(usize::MAX)
    }

    // To be called for everything unpacked, also if it is then discarded.
    pub(crate) fn charge(&mut self, bytes: usize) -> Result<()> {
        self.budget.charge(bytes, self.label)
    }

    // `parent/name`, or `name` if `parent` is empty. Joined paths count as
    // output, as a deep tree repeats every folder name.
    pub(crate) fn join(&mut self, parent: &str, name: &str) -> Result<String> {
        self.charge(ENTRY_COST + parent.len() + 1 + name.len())?;
        Ok(if parent.is_empty() {
            name.into()
        } else {
            format!("{parent}/{name}")
        })
    }

    pub(crate) fn add(&mut self, member: Member) {
        #[cfg(feature = "macintosh")]
        if !member.resource_fork.is_empty() && !ResourceFork::is_valid(&member.resource_fork) {
            self.note(|| {
                format!(
                    "'{}' has a resource fork without a resource map, which is left out",
                    member.path
                )
            });
        }
        self.members.push(member);
    }

    // A folder the archive stores by itself; the empty ones are reported.
    pub(crate) fn add_directory(&mut self, path: String) {
        self.directories.push(path);
    }

    // A member that is left out. Its folder does not count as empty.
    pub(crate) fn skip(&mut self, path: String, why: impl core::fmt::Display) {
        self.note(|| format!("'{path}': {why}"));
        self.unread.push(path);
    }

    // Anything else worth a diagnostic, such as a missing resource fork.
    pub(crate) fn note(&mut self, problem: impl FnOnce() -> String) {
        if self.problems == 0 {
            self.first_problem = problem();
        }
        self.problems += 1;
    }

    // Members may be missing from the list, so no folder is called empty.
    pub(crate) fn incomplete(&mut self, why: impl core::fmt::Display) {
        self.note(|| format!("the listing is incomplete: {why}"));
        self.incomplete = true;
    }

    pub(crate) fn finish(self, prefix: String, format: ContainerFormat) -> Members {
        let index = PathIndex::new(self.members.iter().map(|member| member.path.as_str()));
        let empty_directories = if self.incomplete {
            Vec::new()
        } else {
            let members = self.members.iter().map(|member| &member.path);
            empty_directories(
                &self.directories,
                members.chain(&self.unread).map(String::as_str),
            )
        };
        let label = self.label;
        let skipped = match self.problems {
            0 => None,
            1 => Some(format!("{label}: {}", self.first_problem)),
            more => Some(format!(
                "{label}: {} (and {} more)",
                self.first_problem,
                more - 1
            )),
        };
        Members {
            prefix,
            format,
            members: self.members,
            index,
            empty_directories,
            skipped,
        }
    }
}

pub(crate) struct Members {
    prefix: String,
    format: ContainerFormat,
    members: Vec<Member>,
    index: PathIndex,
    empty_directories: Vec<String>,
    skipped: Option<String>,
}

impl Container for Members {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        for member in &self.members {
            let path = format!("{}/{}", self.prefix, member.path);
            let mut entry = Entry::new(&path, &self.prefix, &member.data);
            if !member.metadata.is_empty() {
                entry = entry.with_metadata(&member.metadata);
            }
            if !visitor(&entry)? {
                break;
            }
            #[cfg(feature = "macintosh")]
            if ResourceFork::is_valid(&member.resource_fork) {
                let path = format!("{path}{RESOURCE_FORK_SUFFIX}");
                if !visitor(&Entry::new(&path, &self.prefix, &member.resource_fork))? {
                    break;
                }
            }
        }
        Ok(())
    }

    fn empty_directories(&self) -> &[String] {
        &self.empty_directories
    }

    fn skipped_entries(&self) -> Option<String> {
        self.skipped.clone()
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: self.format,
            entry_count: Some(self.members.len()),
        }
    }

    // `path` as in the archive or behind the prefix: the loader asks for
    // resource forks by their full path.
    fn get_file(&self, path: &str) -> Option<&[u8]> {
        let find = |path: &str| {
            #[cfg(feature = "macintosh")]
            if let Some(owner) = path.strip_suffix(RESOURCE_FORK_SUFFIX) {
                let member = &self.members[self.index.find(owner)?];
                return (!member.resource_fork.is_empty()).then_some(&*member.resource_fork);
            }
            Some(&*self.members[self.index.find(path)?].data)
        };
        find(path).or_else(|| find(path.strip_prefix(self.prefix.as_str())?.strip_prefix('/')?))
    }

    fn sibling_key(&self, path: &str) -> String {
        self.index.key(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(path: &str, data: &[u8]) -> Member {
        Member {
            path: path.into(),
            data: data.to_vec(),
            ..Member::default()
        }
    }

    #[test]
    fn lists_members_folders_and_problems() {
        let mut list = MemberList::new("Test", 100, 1);
        list.add(member("a/x", b"one"));
        list.skip("b/y".into(), "damaged");
        for path in ["a", "b", "c", "c/d"] {
            list.add_directory(path.into());
        }
        list.note(|| "other".into());
        let members = list.finish("p".into(), ContainerFormat::Unknown);
        assert_eq!(members.empty_directories(), ["c/d"]);
        assert_eq!(
            members.skipped_entries().as_deref(),
            Some("Test: 'b/y': damaged (and 1 more)")
        );
        assert_eq!(members.get_file("A/X"), Some(&b"one"[..]));
        assert_eq!(members.get_file("p/a/x"), Some(&b"one"[..]));
        assert_eq!(members.get_file("b/y"), None);
        let mut paths = Vec::new();
        members
            .visit(&mut |entry| {
                paths.push(String::from(entry.path));
                Ok(true)
            })
            .unwrap();
        assert_eq!(paths, ["p/a/x"]);
    }

    #[test]
    fn an_incomplete_listing_names_no_empty_folders() {
        let mut list = MemberList::new("Test", 0, 1);
        list.add_directory("a".into());
        list.incomplete("cut off");
        let members = list.finish("p".into(), ContainerFormat::Unknown);
        assert!(members.empty_directories().is_empty());
    }

    #[test]
    fn joined_paths_use_up_the_budget() {
        let mut list = MemberList::new("Test", 0, 1);
        let mut path = String::new();
        let name = "n".repeat(1 << 16);
        let depth = (0..1000).take_while(|_| match list.join(&path, &name) {
            Ok(joined) => {
                path = joined;
                true
            }
            Err(_) => false,
        });
        assert!((10..100).contains(&depth.count()));
    }

    #[test]
    fn short_paths_count_too() {
        let mut list = MemberList::new("Test", 0, 1);
        let count = (0..1 << 20).take_while(|_| list.join("", "x").is_ok());
        assert!((10_000..100_000).contains(&count.count()));
    }

    #[cfg(feature = "macintosh")]
    #[test]
    fn serves_resource_forks() {
        let mut fork = crate::compat::vec![0u8; 286];
        fork[2] = 1;
        fork[6] = 1;
        fork[15] = 30;
        let mut list = MemberList::new("Test", 0, 1);
        let mut good = member("good", b"");
        good.resource_fork = fork.clone();
        list.add(good);
        let mut bad = member("bad", b"");
        bad.resource_fork = b"junk".to_vec();
        list.add(bad);
        let members = list.finish("p".into(), ContainerFormat::Unknown);
        assert!(members.has_resource_fork("Good"));
        assert_eq!(members.get_file("p/good/..namedfork/rsrc"), Some(&fork[..]));
        assert!(members.skipped_entries().unwrap().contains("'bad'"));
        let mut paths = Vec::new();
        members
            .visit(&mut |entry| {
                paths.push(String::from(entry.path));
                Ok(true)
            })
            .unwrap();
        assert_eq!(paths, ["p/good", "p/good/..namedfork/rsrc", "p/bad"]);
    }
}

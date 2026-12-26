//! Finding and joining the cabinets of a set.

use super::Cabinet;
use crate::compat::{String, ToString, Vec, format, vec};

const MAX_CABINETS: usize = 1000;

pub(super) struct Set {
    // In order, each going on with the last folder of the one before.
    pub(super) cabinets: Vec<Cabinet>,
    pub(super) consumed: Vec<String>,
    pub(super) damage: Vec<String>,
}

// Whether a name from a header can be another file beside `name`.
pub(super) fn is_other_file(stored: &str, name: &str) -> bool {
    !matches!(stored, "" | "." | "..")
        && !stored.contains(['/', '\\', ':', '\0'])
        && stored.to_lowercase() != name.to_lowercase()
}

// Joins the cabinets that folders of `first`, which is called `name`, run
// over. Header names alone are no reason to open a file: they can be stale
// or name the cabinet itself. The numbers only ever move away from `first`,
// so this ends.
pub(super) fn join(first: Cabinet, name: &str, sibling: &dyn Fn(&str) -> Option<Vec<u8>>) -> Set {
    let set = first.listing.set;
    let load = |stored: Option<&str>| {
        let stored = stored.filter(|stored| is_other_file(stored, name))?;
        let cabinet = Cabinet::from_file(sibling(stored)?)?;
        (cabinet.listing.set == set).then(|| (cabinet, Some(stored.to_string())))
    };
    let mut damage = Vec::new();
    let mut chain = vec![(first, None)];

    // The name of the previous cabinet may be that of an even earlier one.
    while chain.len() < MAX_CABINETS && chain[0].0.listing.starts_inside_folder() {
        let listing = &chain[0].0.listing;
        let found = load(listing.previous.as_deref()).filter(|(cabinet, _)| {
            cabinet.listing.index < listing.index && cabinet.listing.ends_inside_folder()
        });
        match found {
            Some(found) => chain.insert(0, found),
            None => break,
        }
    }

    let mut at = 0;
    while chain[at].0.listing.ends_inside_folder() {
        let listing = &chain[at].0.listing;
        let wanted = listing.index.checked_add(1);
        if let Some((next, _)) = chain.get(at + 1) {
            if Some(next.listing.index) == wanted {
                at += 1;
                continue;
            }
        }
        let found = load(listing.next.as_deref())
            .filter(|_| chain.len() < MAX_CABINETS)
            .filter(|(cabinet, _)| {
                Some(cabinet.listing.index) == wanted && cabinet.listing.starts_inside_folder()
            });
        if let Some(found) = found {
            at += 1;
            chain.insert(at, found);
        } else if at + 1 < chain.len() {
            // A gap before `first`: what lies ahead of it is another matter.
            chain.drain(..=at);
            at = 0;
        } else {
            let next = listing.next.as_deref().unwrap_or_default();
            damage.push(format!("the next cabinet '{next}' is not available"));
            break;
        }
    }
    let listing = &chain[0].0.listing;
    if listing.starts_inside_folder() {
        let previous = listing.previous.as_deref().unwrap_or_default();
        damage.push(format!(
            "the previous cabinet '{previous}' is not available"
        ));
    }

    let (cabinets, names): (Vec<_>, Vec<_>) = chain.into_iter().unzip();
    Set {
        cabinets,
        consumed: names.into_iter().flatten().collect(),
        damage,
    }
}

//! B-tree files of Macintosh volumes, edited in memory.
//!
//! Leaves are changed one by one; the index above them is packed anew when a
//! leaf starts with another key or was added or removed.
use super::{invalid, long, unsupported, word};
use crate::Result;
use std::{borrow::Cow, cmp::Ordering, collections::BTreeSet, ops::Range};

const DESCRIPTOR: usize = 14;
const INDEX: u8 = 0;
const HEADER: u8 = 1;
const MAP: u8 = 2;
const LEAF: u8 = 255;
// Header record: its fields start behind the node descriptor.
const DEPTH: usize = 14;
const ROOT: usize = 16;
const RECORDS: usize = 20;
const FIRST: usize = 24;
const LAST: usize = 28;
const MAX_KEY: usize = 34;
const TOTAL: usize = 36;
const FREE: usize = 40;

#[derive(Clone, Copy)]
pub(super) struct Keys {
    /// Key lengths take two bytes, as on HFS Plus, instead of one.
    pub wide: bool,
    /// Index nodes pad each key to the maximum length.
    pub padded: bool,
    /// The length of the longest key that these trees hold.
    pub max: usize,
    /// Compares two keys, given with their length.
    pub order: fn(&[u8], &[u8]) -> Ordering,
}
impl Keys {
    /// The key with its length, and the data behind it.
    pub fn split(self, row: &[u8]) -> Result<(&[u8], &[u8])> {
        let end = match (self.wide, row) {
            (true, &[a, b, ..]) => usize::from(u16::from_be_bytes([a, b])) + 2,
            (false, &[n, ..]) => usize::from(n) + 1,
            _ => return Err(invalid()),
        };
        let data = row.get(end.next_multiple_of(2)..).ok_or_else(invalid)?;
        Ok((&row[..end], data))
    }
    fn index_row(self, key: &[u8], max: usize, node: usize) -> Vec<u8> {
        let mut row = key.to_vec();
        if self.padded {
            let prefix = 1 + usize::from(self.wide);
            row.resize(prefix + max, 0);
            row[..prefix].copy_from_slice(&(max as u16).to_be_bytes()[2 - prefix..]);
        }
        row.resize(row.len().next_multiple_of(2), 0);
        row.extend((node as u32).to_be_bytes());
        row
    }
}

pub(super) enum Change {
    /// A new record.
    Insert(Vec<u8>),
    /// Other data for a record, which keeps its stored key.
    Replace(Vec<u8>),
    Delete,
}

pub(super) struct Tree<'a> {
    bytes: Cow<'a, [u8]>,
    size: usize,
    total: usize,
    free: usize,
    // Where the node map is: in the header node, then in map nodes.
    map: Vec<Range<usize>>,
    // Every node before this one is in use.
    next: usize,
    dirty: BTreeSet<usize>,
}

type Row = Vec<u8>;

/// A run of records that becomes a leaf, or several.
struct Leaf {
    // None for a new one.
    id: Option<usize>,
    // None if they stay as they are.
    rows: Option<Vec<Row>>,
    size: usize,
}

// Bytes that a record takes, with its offset.
fn row_size(row: &[u8]) -> usize {
    row.len() + 2
}

// Split records of these sizes evenly into runs that fit `capacity`.
fn balance(sizes: &[usize], capacity: usize) -> Result<Vec<usize>> {
    let mut left: usize = sizes.iter().sum();
    let mut counts = Vec::new();
    let mut rest = sizes;
    while !rest.is_empty() {
        let target = left.div_ceil(left.div_ceil(capacity));
        let (mut count, mut size) = (0, 0);
        for &row in rest {
            if size + row > capacity || (count > 0 && size + row / 2 > target) {
                break;
            }
            size += row;
            count += 1;
        }
        if count == 0 {
            return Err(invalid());
        }
        counts.push(count);
        rest = &rest[count..];
        left -= size;
    }
    Ok(counts)
}

impl<'a> Tree<'a> {
    /// Read the header and the node map.
    pub fn parse(bytes: impl Into<Cow<'a, [u8]>>) -> Result<Self> {
        let bytes = bytes.into();
        if bytes.len() < 64 || bytes[8] != HEADER {
            return Err(invalid());
        }
        let size = word(&bytes, 32);
        let total = long(&bytes, TOTAL);
        if !(512..=32768).contains(&size)
            || !size.is_power_of_two()
            || total == 0
            || total > bytes.len() / size
            || word(&bytes, 10) != 3
        {
            return Err(unsupported());
        }
        let mut tree = Self {
            size,
            total,
            free: long(&bytes, FREE),
            map: Vec::new(),
            next: 0,
            dirty: BTreeSet::new(),
            bytes,
        };
        let map = tree.row(0, 2)?;
        tree.map.push(map);
        let mut seen = BTreeSet::from([0]);
        let mut next = long(&tree.bytes, 0);
        while next != 0 {
            let id = next;
            if id >= total || !seen.insert(id) {
                return Err(invalid());
            }
            let node = tree.node(id);
            if node[8] != MAP || word(node, 10) != 1 {
                return Err(invalid());
            }
            next = long(node, 0);
            let map = tree.row(id, 0)?;
            tree.map.push(map);
        }
        if tree.map_bits() < total {
            return Err(unsupported());
        }
        if !tree.used(0) {
            return Err(invalid());
        }
        Ok(tree)
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn node_size(&self) -> usize {
        self.size
    }
    /// Take the changed parts, by where they are in the file.
    pub fn take_dirty(&mut self) -> Vec<(usize, Vec<u8>)> {
        std::mem::take(&mut self.dirty)
            .into_iter()
            .map(|id| (id * self.size, self.node(id).to_vec()))
            .collect()
    }

    fn node(&self, id: usize) -> &[u8] {
        &self.bytes[id * self.size..(id + 1) * self.size]
    }
    fn node_mut(&mut self, id: usize) -> &mut [u8] {
        self.dirty.insert(id);
        &mut self.bytes.to_mut()[id * self.size..(id + 1) * self.size]
    }
    // Where a record of a node with valid offsets is in the file.
    fn row(&self, id: usize, i: usize) -> Result<Range<usize>> {
        let node = self.node(id);
        let count = word(node, 10);
        if i >= count || count > self.size / 2 - 8 {
            return Err(invalid());
        }
        let table = self.size - (count + 1) * 2;
        let start = word(node, self.size - 2 * (i + 1));
        let end = word(node, self.size - 2 * (i + 2));
        if start < DESCRIPTOR || end > table || end <= start {
            return Err(invalid());
        }
        Ok(id * self.size + start..id * self.size + end)
    }
    fn rows(&self, id: usize) -> impl Iterator<Item = Result<Range<usize>>> {
        (0..word(self.node(id), 10)).map(move |i| self.row(id, i))
    }
    fn first_key(&self, id: usize, keys: Keys) -> Result<&[u8]> {
        Ok(keys.split(&self.bytes[self.row(id, 0)?])?.0)
    }

    fn map_bits(&self) -> usize {
        self.map.iter().map(|part| part.len() * 8).sum()
    }
    fn map_bit(&self, mut id: usize) -> (usize, u8) {
        for part in &self.map {
            if id < part.len() * 8 {
                return (part.start + id / 8, 0x80 >> (id % 8));
            }
            id -= part.len() * 8;
        }
        unreachable!("nodes are within the map")
    }
    fn used(&self, id: usize) -> bool {
        let (at, bit) = self.map_bit(id);
        self.bytes[at] & bit != 0
    }
    fn mark(&mut self, id: usize, used: bool) {
        let (at, bit) = self.map_bit(id);
        self.dirty.insert(at / self.size);
        if used {
            self.bytes.to_mut()[at] |= bit;
            self.free -= 1;
        } else {
            self.bytes.to_mut()[at] &= !bit;
            self.free += 1;
        }
    }

    /// Visit each leaf record in order by where it is in the file.
    pub fn walk(&self, mut visit: impl FnMut(Range<usize>) -> Result<()>) -> Result<()> {
        let mut id = long(&self.bytes, FIRST);
        let (mut last, mut count) = (0, 0);
        let mut seen = vec![false; self.total];
        while id != 0 {
            if id >= self.total || !self.used(id) || std::mem::replace(&mut seen[id], true) {
                return Err(invalid());
            }
            let node = self.node(id);
            if node[8] != LEAF || long(node, 4) != last {
                return Err(invalid());
            }
            for row in self.rows(id) {
                visit(row?)?;
                count += 1;
            }
            last = id;
            id = long(node, 0);
        }
        if count != long(&self.bytes, RECORDS)
            || last != long(&self.bytes, LAST)
            || (1..self.total).any(|i| self.used(i) && self.node(i)[8] == LEAF && !seen[i])
        {
            return Err(invalid());
        }
        Ok(())
    }

    /// Whether the whole tree is as `apply` expects it: keys in order, an index
    /// that finds every leaf, and a map without unknown nodes.
    pub fn check(&self, keys: Keys) -> Result<()> {
        // Keys in the index are padded or cut to the length in the header.
        if keys.padded && word(&self.bytes, MAX_KEY) < keys.max {
            return Err(invalid());
        }
        let mut last: Option<Range<usize>> = None;
        self.walk(|row| {
            let (key, _) = keys.split(&self.bytes[row.clone()])?;
            if let Some(last) = last.replace(row.clone()) {
                let (last, _) = keys.split(&self.bytes[last])?;
                if (keys.order)(last, key) != Ordering::Less {
                    return Err(invalid());
                }
            }
            Ok(())
        })?;
        let mut known = self.map.len();
        for level in self.levels()? {
            known += level.len();
            for (i, &id) in level.iter().enumerate() {
                let node = self.node(id);
                let before = i.checked_sub(1).map_or(0, |i| level[i]);
                let after = level.get(i + 1).copied().unwrap_or(0);
                if long(node, 0) != after
                    || long(node, 4) != before
                    || self.row(id, 0)?.start != id * self.size + DESCRIPTOR
                {
                    return Err(invalid());
                }
                for row in self.rows(id).filter(|_| node[8] == INDEX) {
                    let (key, child) = keys.split(&self.bytes[row?])?;
                    if child.len() != 4 {
                        return Err(invalid());
                    }
                    let first = self.first_key(long(child, 0), keys)?;
                    if (keys.order)(key, first) != Ordering::Equal {
                        return Err(invalid());
                    }
                }
            }
        }
        if self.total * self.size != self.bytes.len()
            || known + self.free != self.total
            || self.free != (0..self.total).filter(|&i| !self.used(i)).count()
        {
            return Err(invalid());
        }
        Ok(())
    }

    // The nodes from the root down to the leaves.
    fn levels(&self) -> Result<Vec<Vec<usize>>> {
        let (depth, root) = (word(&self.bytes, DEPTH), long(&self.bytes, ROOT));
        if (depth == 0) != (root == 0) || (root == 0) != (long(&self.bytes, FIRST) == 0) {
            return Err(invalid());
        }
        let mut levels = Vec::new();
        let mut level = vec![root];
        for height in (1..=depth).rev() {
            let mut below = Vec::new();
            for &id in &level {
                if id == 0 || id >= self.total || !self.used(id) {
                    return Err(invalid());
                }
                let node = self.node(id);
                let kind = if height == 1 { LEAF } else { INDEX };
                if node[8] != kind || usize::from(node[9]) != height || word(node, 10) == 0 {
                    return Err(invalid());
                }
                if kind == INDEX {
                    for row in self.rows(id) {
                        let row = &self.bytes[row?];
                        // The pointer ends the record.
                        below.push(long(row, row.len().checked_sub(4).ok_or_else(invalid)?));
                    }
                }
            }
            if below.len() > self.total {
                return Err(invalid());
            }
            levels.push(std::mem::replace(&mut level, below));
        }
        Ok(levels)
    }

    /// The data of a record, in a tree that passed `check`.
    pub fn get(&self, keys: Keys, key: &[u8]) -> Result<Option<Range<usize>>> {
        let mut id = long(&self.bytes, ROOT);
        for _ in 0..word(&self.bytes, DEPTH) {
            let mut found = None;
            for row in self.rows(id) {
                let row = row?;
                let (stored, data) = keys.split(&self.bytes[row.clone()])?;
                match (keys.order)(stored, key) {
                    Ordering::Greater => break,
                    order => found = Some((order, row.end - data.len()..row.end)),
                }
            }
            let Some((order, data)) = found else {
                return Ok(None);
            };
            if self.node(id)[8] == LEAF {
                return Ok((order == Ordering::Equal).then_some(data));
            }
            id = long(&self.bytes, data.start);
        }
        Ok(None)
    }

    /// Change a tree that passed `check`. `grow` lengthens the file by at least
    /// the given number of nodes and returns its new length in bytes.
    pub fn apply(
        &mut self,
        keys: Keys,
        mut changes: Vec<(Vec<u8>, Change)>,
        grow: &mut dyn FnMut(usize) -> Result<usize>,
    ) -> Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        changes.sort_by(|a, b| (keys.order)(&a.0, &b.0));
        if changes
            .windows(2)
            .any(|pair| (keys.order)(&pair[0].0, &pair[1].0).is_eq())
        {
            return Err(invalid());
        }
        let records = changes
            .iter()
            .try_fold(long(&self.bytes, RECORDS), |n, (_, change)| match change {
                Change::Insert(_) => n.checked_add(1),
                Change::Replace(_) => Some(n),
                Change::Delete => n.checked_sub(1),
            })
            .ok_or_else(invalid)?;
        let (before, leaves) = self.change_leaves(keys, changes)?;
        let kept: BTreeSet<_> = leaves.iter().filter_map(|leaf| leaf.id).collect();
        let mut starts = Vec::with_capacity(leaves.len());
        for leaf in &leaves {
            starts.push(match (&leaf.rows, leaf.id) {
                (Some(rows), _) => keys.split(&rows[0])?.0.to_vec(),
                (None, Some(id)) => self.first_key(id, keys)?.to_vec(),
                (None, None) => return Err(invalid()),
            });
        }
        let mut same = before.len() == leaves.len();
        for ((&id, leaf), start) in before.iter().zip(&leaves).zip(&starts) {
            same = same && leaf.id == Some(id) && self.first_key(id, keys)? == start;
        }
        let mut plan = Vec::new();
        if !same {
            let max = word(&self.bytes, MAX_KEY);
            for level in self.levels()? {
                for id in level.into_iter().filter(|id| !kept.contains(id)) {
                    self.mark(id, false);
                    self.next = self.next.min(id);
                    self.node_mut(id).fill(0);
                }
            }
            plan = self.plan_index(keys, max, starts)?;
            let index: usize = plan.iter().map(Vec::len).sum();
            let needed = leaves.len() - kept.len() + index;
            while self.free < needed {
                let size = grow(needed - self.free)?;
                self.extend(size)?;
            }
        }
        let mut ids = Vec::with_capacity(leaves.len());
        for leaf in &leaves {
            ids.push(match leaf.id {
                Some(id) => id,
                None => self.allocate()?,
            });
        }
        for (i, leaf) in leaves.into_iter().enumerate() {
            let before = i.checked_sub(1).map_or(0, |i| ids[i]);
            let after = ids.get(i + 1).copied().unwrap_or(0);
            let id = ids[i];
            if let Some(rows) = leaf.rows {
                self.write(id, LEAF, 1, [after, before], &rows);
            } else if long(self.node(id), 0) != after || long(self.node(id), 4) != before {
                self.link(id, [after, before]);
            }
        }
        if !same {
            let first = ids.first().copied().unwrap_or(0);
            let last = ids.last().copied().unwrap_or(0);
            let (root, depth) = self.write_index(keys, plan, ids)?;
            let header = self.node_mut(0);
            header[DEPTH..ROOT].copy_from_slice(&(depth as u16).to_be_bytes());
            for (at, id) in [(ROOT, root), (FIRST, first), (LAST, last)] {
                header[at..at + 4].copy_from_slice(&(id as u32).to_be_bytes());
            }
        }
        let (total, free) = (self.total, self.free);
        let header = self.node_mut(0);
        for (at, n) in [(RECORDS, records), (TOTAL, total), (FREE, free)] {
            header[at..at + 4].copy_from_slice(&(n as u32).to_be_bytes());
        }
        Ok(())
    }

    // The leaves before, and those that the changes lead to.
    fn change_leaves(
        &self,
        keys: Keys,
        changes: Vec<(Vec<u8>, Change)>,
    ) -> Result<(Vec<usize>, Vec<Leaf>)> {
        let capacity = self.size - DESCRIPTOR - 2;
        let mut before = Vec::new();
        let mut leaves: Vec<Leaf> = Vec::new();
        let mut changes = changes.into_iter().peekable();
        let mut id = long(&self.bytes, FIRST);
        loop {
            let next = if id == 0 { 0 } else { long(self.node(id), 0) };
            let end = match next {
                0 => None,
                next => Some(self.first_key(next, keys)?),
            };
            let mine = std::iter::from_fn(|| {
                changes.next_if(|(key, _)| end.is_none_or(|end| (keys.order)(key, end).is_lt()))
            });
            let mine: Vec<_> = mine.collect();
            let mut leaf = Leaf {
                id: (id != 0).then_some(id),
                rows: None,
                size: 0,
            };
            if id != 0 {
                before.push(id);
                for row in self.rows(id) {
                    leaf.size += row?.len() + 2;
                }
            }
            if !mine.is_empty() {
                let rows = self.merge(keys, leaf.id, mine)?;
                leaf.size = rows.iter().map(|row| row_size(row)).sum();
                leaf.rows = Some(rows);
            }
            self.join(&mut leaves, leaf, capacity)?;
            if next == 0 {
                break;
            }
            id = next;
        }
        let mut fitting = Vec::with_capacity(leaves.len());
        for leaf in leaves {
            if leaf.size <= capacity {
                fitting.push(leaf);
                continue;
            }
            let rows = leaf.rows.ok_or_else(invalid)?;
            let sizes: Vec<_> = rows.iter().map(|row| row_size(row)).collect();
            let mut id = leaf.id;
            let mut rows = rows.into_iter();
            for count in balance(&sizes, capacity)? {
                fitting.push(Leaf {
                    id: id.take(),
                    size: 0,
                    rows: Some(rows.by_ref().take(count).collect()),
                });
            }
        }
        Ok((before, fitting))
    }

    // Append a leaf, or its records to the last one where a change left either
    // of them less than half full.
    fn join(&self, leaves: &mut Vec<Leaf>, mut leaf: Leaf, capacity: usize) -> Result<()> {
        if leaf.size == 0 {
            return Ok(());
        }
        if let Some(last) = leaves.last_mut() {
            let changed = last.rows.is_some() || leaf.rows.is_some();
            let small = last.size.min(leaf.size) < capacity / 2;
            if changed && small && last.size + leaf.size <= capacity {
                for leaf in [&mut *last, &mut leaf] {
                    if let (None, Some(id)) = (&leaf.rows, leaf.id) {
                        leaf.rows = Some(self.load(id)?);
                    }
                }
                last.id = last.id.or(leaf.id);
                last.size += leaf.size;
                last.rows
                    .get_or_insert_default()
                    .extend(leaf.rows.unwrap_or_default());
                return Ok(());
            }
        }
        leaves.push(leaf);
        Ok(())
    }

    fn load(&self, id: usize) -> Result<Vec<Row>> {
        self.rows(id)
            .map(|row| Ok(self.bytes[row?].to_vec()))
            .collect()
    }

    fn merge(
        &self,
        keys: Keys,
        id: Option<usize>,
        changes: Vec<(Vec<u8>, Change)>,
    ) -> Result<Vec<Row>> {
        let mut stored = match id {
            Some(id) => self.load(id)?,
            None => Vec::new(),
        }
        .into_iter()
        .peekable();
        let mut rows = Vec::new();
        for (key, change) in changes {
            let mut same = None;
            while let Some(row) = stored.peek() {
                match (keys.order)(keys.split(row)?.0, &key) {
                    Ordering::Less => rows.extend(stored.next()),
                    Ordering::Equal => same = stored.next(),
                    Ordering::Greater => break,
                }
            }
            let (mut row, data) = match (change, same) {
                (Change::Insert(data), None) => (key, data),
                (Change::Replace(data), Some(row)) => {
                    let end = row.len() - keys.split(&row)?.1.len();
                    (row[..end].to_vec(), data)
                }
                (Change::Delete, Some(_)) => continue,
                _ => return Err(invalid()),
            };
            row.resize(row.len().next_multiple_of(2), 0);
            row.extend(data);
            rows.push(row);
        }
        rows.extend(stored);
        Ok(rows)
    }

    // For each level above the leaves, from the lowest: the records of its
    // nodes, still without the pointers.
    fn plan_index(
        &self,
        keys: Keys,
        max: usize,
        mut starts: Vec<Vec<u8>>,
    ) -> Result<Vec<Vec<Vec<Row>>>> {
        let capacity = self.size - DESCRIPTOR - 2;
        let mut plan = Vec::new();
        while starts.len() > 1 {
            let count = starts.len();
            let rows: Vec<_> = starts
                .into_iter()
                .map(|key| keys.index_row(&key, max, 0))
                .collect();
            let sizes: Vec<_> = rows.iter().map(|row| row_size(row)).collect();
            let mut rows = rows.into_iter();
            let level: Vec<Vec<_>> = balance(&sizes, capacity)?
                .into_iter()
                .map(|count| rows.by_ref().take(count).collect())
                .collect();
            starts = Vec::with_capacity(level.len());
            for node in &level {
                starts.push(keys.split(&node[0])?.0.to_vec());
            }
            if starts.len() == count {
                return Err(unsupported());
            }
            plan.push(level);
        }
        Ok(plan)
    }

    // Returns the root and the depth of the tree.
    fn write_index(
        &mut self,
        keys: Keys,
        plan: Vec<Vec<Vec<Row>>>,
        leaves: Vec<usize>,
    ) -> Result<(usize, usize)> {
        let mut below = leaves;
        let mut height = usize::from(!below.is_empty());
        for level in plan {
            height += 1;
            let ids = level.iter().map(|_| self.allocate());
            let ids = ids.collect::<Result<Vec<_>>>()?;
            let mut children = below.into_iter();
            for (i, mut rows) in level.into_iter().enumerate() {
                for (row, child) in rows.iter_mut().zip(children.by_ref()) {
                    let at = row.len() - keys.split(row)?.1.len();
                    row[at..].copy_from_slice(&(child as u32).to_be_bytes());
                }
                let before = i.checked_sub(1).map_or(0, |i| ids[i]);
                let after = ids.get(i + 1).copied().unwrap_or(0);
                self.write(ids[i], INDEX, height, [after, before], &rows);
            }
            below = ids;
        }
        Ok((below.first().copied().unwrap_or(0), height))
    }

    fn link(&mut self, id: usize, [after, before]: [usize; 2]) {
        let node = self.node_mut(id);
        node[..4].copy_from_slice(&(after as u32).to_be_bytes());
        node[4..8].copy_from_slice(&(before as u32).to_be_bytes());
    }
    fn write(&mut self, id: usize, kind: u8, height: usize, links: [usize; 2], rows: &[Row]) {
        self.link(id, links);
        let node = self.node_mut(id);
        node[8..DESCRIPTOR].fill(0);
        node[8] = kind;
        node[9] = height as u8;
        node[10..12].copy_from_slice(&(rows.len() as u16).to_be_bytes());
        let mut at = DESCRIPTOR;
        let mut slot = node.len();
        for row in rows {
            slot -= 2;
            node[slot..slot + 2].copy_from_slice(&(at as u16).to_be_bytes());
            node[at..at + row.len()].copy_from_slice(row);
            at += row.len();
        }
        slot -= 2;
        node[slot..slot + 2].copy_from_slice(&(at as u16).to_be_bytes());
        node[at..slot].fill(0);
    }

    // `apply` makes sure that a node is free.
    fn allocate(&mut self) -> Result<usize> {
        let id = (self.next..self.total)
            .find(|&id| !self.used(id))
            .ok_or_else(invalid)?;
        self.mark(id, true);
        self.next = id;
        Ok(id)
    }

    // Take the nodes that the file got, and map nodes for them if needed.
    fn extend(&mut self, len: usize) -> Result<()> {
        let old = self.total;
        let mut id = old;
        let total = len / self.size;
        if total <= id {
            return Err(invalid());
        }
        self.bytes.to_mut().resize(total * self.size, 0);
        self.total = total;
        // The blocks can hold old data.
        self.dirty.extend(id..total);
        let mut maps = Vec::new();
        while self.map_bits() < total {
            if id == total {
                return Err(invalid());
            }
            let last = self.map.last().unwrap().start / self.size;
            self.node_mut(last)[..4].copy_from_slice(&(id as u32).to_be_bytes());
            // A map record is a multiple of four bytes long.
            let end = DESCRIPTOR + ((self.size - DESCRIPTOR - 4) & !3);
            let size = self.size;
            let node = self.node_mut(id);
            node[8] = MAP;
            node[11] = 1;
            node[size - 2..].copy_from_slice(&(DESCRIPTOR as u16).to_be_bytes());
            node[size - 4..size - 2].copy_from_slice(&(end as u16).to_be_bytes());
            self.map
                .push(id * self.size + DESCRIPTOR..id * self.size + end);
            maps.push(id);
            id += 1;
        }
        // The map can have had bits set behind the last node. This also counts
        // the new nodes as free.
        for id in old..total {
            self.mark(id, false);
        }
        for id in maps {
            self.mark(id, true);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_split_leaf_does_not_keep_the_memory_of_the_others() {
        // An empty tree: a header node whose third record is the node map.
        let mut bytes = vec![0; 512];
        bytes[8] = HEADER;
        bytes[11] = 3;
        bytes[32..34].copy_from_slice(&512_u16.to_be_bytes());
        bytes[TOTAL + 3] = 1;
        for (i, at) in [14_u16, 120, 248, 504].into_iter().enumerate() {
            let slot = 510 - 2 * i;
            bytes[slot..slot + 2].copy_from_slice(&at.to_be_bytes());
        }
        bytes[248] = 0x80;
        let tree = Tree::parse(bytes).unwrap();
        let keys = Keys {
            wide: true,
            padded: false,
            max: 4,
            order: Ord::cmp,
        };
        let changes = (0..5000_u32).map(|i| {
            let key = [&[0, 4][..], &i.to_be_bytes()].concat();
            (key, Change::Insert(vec![0; 40]))
        });
        let (_, leaves) = tree.change_leaves(keys, changes.collect()).unwrap();
        let rows = |n: fn(&Vec<Row>) -> usize| -> usize {
            leaves
                .iter()
                .filter_map(|leaf| leaf.rows.as_ref())
                .map(n)
                .sum()
        };
        assert_eq!(rows(Vec::len), 5000);
        assert!(rows(Vec::capacity) < 20_000, "{}", rows(Vec::capacity));
    }
}

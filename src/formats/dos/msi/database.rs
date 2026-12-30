//! The string pool and the tables.

use core::cell::{Cell, RefCell};

use super::codepage;
use crate::compat::{Cow, FastMap, String, Vec};
use crate::formats::dos::listing::{le16, le32, slice};
use crate::limits::OutputBudget;

// Longer texts are no names. Rows can share one text, so this bounds work.
const MAX_NAME: usize = 2048;
// Every use of a longer text counts as work.
const SHORT_NAME: usize = 256;
const MAX_COLUMNS: usize = 255;
// Bytes of names and paths to build per byte of the package.
const NAME_RATIO: u64 = 64;

const WIDE_REFERENCES: u32 = 1 << 31;

const TYPE_TEXT_OR_OBJECT: u16 = 0x0800;
const TYPE_SHORT_OR_TEXT: u16 = 0x0400;
const TYPE_SIZE: u16 = 0x00FF;

pub(super) struct Texts<'a> {
    bytes: Cow<'a, [u8]>,
    // End of each text, from number 1 on.
    ends: Vec<usize>,
    page: u32,
    wide: bool,
    pub(super) cut_short: bool,
    pub(super) bad_reference: Cell<bool>,
    pub(super) unknown_page: Cell<Option<u32>>,
    budget: RefCell<OutputBudget>,
    is_spent: Cell<bool>,
}

impl<'a> Texts<'a> {
    pub(super) fn read(pool: &[u8], bytes: Cow<'a, [u8]>, input_len: usize) -> Option<Self> {
        let header = le32(pool, 0)?;
        let mut texts = Self {
            bytes,
            ends: Vec::new(),
            page: header & !WIDE_REFERENCES,
            wide: header & WIDE_REFERENCES != 0,
            cut_short: false,
            bad_reference: Cell::new(false),
            unknown_page: Cell::new(None),
            budget: RefCell::new(OutputBudget::for_input(input_len, NAME_RATIO)),
            is_spent: Cell::new(false),
        };
        texts.ends.try_reserve_exact(pool.len() / 4).ok()?;
        let mut records = pool.chunks_exact(4).skip(1);
        let mut end = 0usize;
        while let Some(record) = records.next() {
            let mut len = usize::from(le16(record, 0)?);
            if len == 0 && le16(record, 2)? != 0 {
                // A long text: its length is the next record.
                let long = records.next().and_then(|record| le32(record, 0));
                len = usize::try_from(long.unwrap_or(u32::MAX)).unwrap_or(usize::MAX);
            }
            match end.checked_add(len).filter(|&end| end <= texts.bytes.len()) {
                Some(next) if !texts.cut_short => end = next,
                _ => texts.cut_short = true,
            }
            texts.ends.push(end);
        }
        Some(texts)
    }

    pub(super) const fn width(&self) -> usize {
        if self.wide { 3 } else { 2 }
    }

    // Text `number`, which is at most as long as a name can be. Long ones are
    // empty once the budget is spent, which also ends the list of files.
    pub(super) fn get(&self, number: usize) -> &[u8] {
        let Some(index) = number.checked_sub(1) else {
            return &[];
        };
        let Some(&end) = self.ends.get(index) else {
            self.bad_reference.set(true);
            return &[];
        };
        let start = index.checked_sub(1).map_or(0, |before| self.ends[before]);
        let text = &self.bytes[start..end.min(start.saturating_add(MAX_NAME))];
        if text.len() > SHORT_NAME && !self.allow(text.len()) {
            return &[];
        }
        text
    }

    pub(super) fn decode(&self, raw: &[u8]) -> String {
        let (text, understood) = codepage::decode(self.page, raw);
        if !understood {
            self.unknown_page.set(Some(self.page));
        }
        text
    }

    // Whether names of `bytes` more may be built. Once refused, none may.
    pub(super) fn allow(&self, bytes: usize) -> bool {
        if self.budget.borrow_mut().charge(bytes, "").is_err() {
            self.is_spent.set(true);
        }
        !self.is_spent.get()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Text,
    Object,
    Short,
    Long,
}

impl Kind {
    const fn from_type(word: u16) -> Self {
        if word & TYPE_TEXT_OR_OBJECT != 0 {
            if word & TYPE_SHORT_OR_TEXT != 0 {
                Self::Text
            } else {
                Self::Object
            }
        } else if word & TYPE_SIZE == 4 {
            Self::Long
        } else {
            Self::Short
        }
    }
}

struct Column<'t> {
    number: u16,
    name: &'t [u8],
    kind: Kind,
}

#[derive(Default)]
pub(super) struct Schema<'t> {
    tables: FastMap<&'t [u8], Vec<Column<'t>>>,
}

const TYPE_COLUMNS: [(&[u8], Kind); 4] = [
    (b"Table", Kind::Text),
    (b"Number", Kind::Short),
    (b"Name", Kind::Text),
    (b"Type", Kind::Short),
];

impl<'t> Schema<'t> {
    // From the `_Columns` table.
    pub(super) fn read(stored: Cow<'_, [u8]>, texts: &'t Texts<'_>) -> Option<Self> {
        let columns = TYPE_COLUMNS.iter().zip(1..);
        let columns: Vec<_> = columns
            .map(|(&(name, kind), number)| Column { number, name, kind })
            .collect();
        let table = Table::new(stored, &columns, texts, usize::MAX)?;
        let mut schema = Self::default();
        for row in 0..table.rows {
            let field = |column| table.word(column, row);
            let columns = schema.tables.entry(texts.get(field(0))).or_default();
            // One too many tells that there are too many.
            if columns.len() <= MAX_COLUMNS {
                columns.push(Column {
                    number: unsigned(field(1)),
                    name: texts.get(field(2)),
                    kind: Kind::from_type(unsigned(field(3))),
                });
            }
        }
        for columns in schema.tables.values_mut() {
            columns.sort_by_key(|column| column.number);
        }
        Some(schema)
    }

    pub(super) fn declares(&self, table: &str) -> bool {
        self.tables.contains_key(table.as_bytes())
    }

    pub(super) fn has_objects(&self, table: &str) -> bool {
        self.tables
            .get(table.as_bytes())
            .is_some_and(|columns| columns.iter().any(|column| column.kind == Kind::Object))
    }

    // `None` if the columns or the size make no sense.
    pub(super) fn open<'a>(
        &self,
        name: &str,
        stored: Cow<'a, [u8]>,
        texts: &Texts<'_>,
        max_rows: usize,
    ) -> Option<Table<'a, 't>> {
        Table::new(stored, self.tables.get(name.as_bytes())?, texts, max_rows)
    }
}

// Two-byte integers are stored with an offset.
fn unsigned(stored: usize) -> u16 {
    (stored & 0xFFFF) as u16 ^ 0x8000
}

pub(super) struct Table<'a, 't> {
    data: Cow<'a, [u8]>,
    pub(super) rows: usize,
    // Name, kind, sum of the widths before, width.
    columns: Vec<(&'t [u8], Kind, usize, usize)>,
}

// Position of a column of the right kind.
pub(super) type Field = usize;

impl<'a, 't> Table<'a, 't> {
    fn new(
        data: Cow<'a, [u8]>,
        columns: &[Column<'t>],
        texts: &Texts<'_>,
        max_rows: usize,
    ) -> Option<Self> {
        if columns.is_empty() || columns.len() > MAX_COLUMNS {
            return None;
        }
        let mut total = 0;
        let mut placed = Vec::new();
        for (column, number) in columns.iter().zip(1..) {
            if column.number != number {
                return None;
            }
            let width = match column.kind {
                Kind::Text => texts.width(),
                Kind::Object | Kind::Short => 2,
                Kind::Long => 4,
            };
            placed.push((column.name, column.kind, total, width));
            total += width;
        }
        let rows = data.len() / total;
        (data.len() % total == 0 && rows <= max_rows).then_some(Self {
            data,
            rows,
            columns: placed,
        })
    }

    fn field(&self, name: &str, accepts: fn(Kind) -> bool) -> Option<Field> {
        self.columns
            .iter()
            .position(|&(column, kind, ..)| column == name.as_bytes() && accepts(kind))
    }

    pub(super) fn text_field(&self, name: &str) -> Option<Field> {
        self.field(name, |kind| kind == Kind::Text)
    }

    pub(super) fn integer_field(&self, name: &str) -> Option<Field> {
        self.field(name, |kind| matches!(kind, Kind::Short | Kind::Long))
    }

    // The value as stored; `row` is one of the table's.
    fn word(&self, field: Field, row: usize) -> usize {
        let (.., before, width) = self.columns[field];
        slice(&self.data, self.rows * before + row * width, width)
            .unwrap_or_default()
            .iter()
            .rev()
            .fold(0, |value, &byte| (value << 8) | usize::from(byte))
    }

    pub(super) fn text<'s>(&self, field: Field, row: usize, texts: &'s Texts<'_>) -> &'s [u8] {
        texts.get(self.word(field, row))
    }

    pub(super) fn integer(&self, field: Field, row: usize) -> Option<i32> {
        let stored = u32::try_from(self.word(field, row)).ok()?;
        let offset = match self.columns[field].1 {
            Kind::Long => 0x8000_0000,
            _ => 0x8000,
        };
        (stored != 0).then(|| i32::from_le_bytes(stored.wrapping_sub(offset).to_le_bytes()))
    }
}

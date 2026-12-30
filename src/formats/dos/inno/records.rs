// The records of the two blocks, for layout versions 1.12 to 7.2.0. They have
// no tags, so a reader follows the tables of docs/inno/records.md to the byte.

use super::chunk::{Checksum, Filter, Method};
use super::version::{Layout, Version};
use crate::Timestamp;
use crate::compat::{Vec, vec};
use crate::limits::prealloc_hint;

const MAX_ENTRIES: u32 = 200_000;
const MAX_IMAGES: i32 = 1000;

pub(super) struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    pub layout: Layout,
}

impl<'a> Reader<'a> {
    pub(super) const fn new(data: &'a [u8], layout: Layout) -> Self {
        Self {
            data,
            pos: 0,
            layout,
        }
    }

    pub(super) const fn at_end(&self) -> bool {
        self.pos == self.data.len()
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(len)?;
        let bytes = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(bytes)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn u8(&mut self) -> Option<u8> {
        self.array().map(|[byte]| byte)
    }

    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    // 64-bit sizes and offsets are signed in the program that writes them.
    fn size64(&mut self) -> Option<u64> {
        let value = self.array().map(u64::from_le_bytes)?;
        i64::try_from(value).ok().map(|_| value)
    }

    fn u32s(&mut self, count: usize) -> Option<()> {
        self.take(4 * count).map(drop)
    }

    // 16 bits wide in the 16-bit variant.
    fn word(&mut self) -> Option<u32> {
        if self.layout.bits16 {
            self.u16().map(u32::from)
        } else {
            self.u32()
        }
    }

    fn count(&mut self) -> Option<u32> {
        self.word().filter(|&count| count <= MAX_ENTRIES)
    }

    fn choice(&mut self, values: u8) -> Option<u8> {
        self.u8().filter(|&value| value < values)
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let len = self.u32()?;
        self.take(usize::try_from(len).ok()?)
    }

    fn string(&mut self) -> Option<&'a [u8]> {
        let bytes = self.bytes()?;
        (!self.layout.unicode || bytes.len() % 2 == 0).then_some(bytes)
    }

    fn strings(&mut self, count: usize) -> Option<()> {
        for _ in 0..count {
            self.string()?;
        }
        Some(())
    }

    fn windows_versions(&mut self) -> Option<()> {
        let len = if self.layout.from(1, 3, 19) { 20 } else { 8 };
        self.take(len).map(drop)
    }

    // A set of `count` flags.
    fn flags(&mut self, count: usize) -> Option<u64> {
        let len = match count.div_ceil(8) {
            3 if !self.layout.bits16 => 4,
            len => len,
        };
        self.wide_flags(len)
    }

    fn wide_flags(&mut self, len: usize) -> Option<u64> {
        let bytes = self.take(len)?;
        Some(
            bytes
                .iter()
                .rev()
                .fold(0, |set, &byte| (set << 8) | u64::from(byte)),
        )
    }

    // Runs `fields` on one record, whose stated size counts if it has one.
    fn record<T>(&mut self, fields: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        if !self.layout.has_size_prefix() {
            return fields(self);
        }
        let len = self.u32()?;
        let end = self.pos.checked_add(usize::try_from(len).ok()?)?;
        let result = fields(self)?;
        if self.pos > end || end > self.data.len() {
            return None;
        }
        self.pos = end;
        Some(result)
    }

    fn records(&mut self, count: u32, fields: fn(&mut Self) -> Option<()>) -> Option<()> {
        for _ in 0..count {
            self.record(fields)?;
        }
        Some(())
    }

    // Components to BeforeInstall.
    fn conditions(&mut self) -> Option<()> {
        let layout = self.layout;
        let present = [
            layout.from(2, 0, 0) || layout.isx_from(1, 3, 8),
            layout.from(2, 0, 0) || layout.isx_from(1, 3, 17),
            layout.from(4, 0, 1),
            layout.from(4, 0, 0) || layout.isx_from(1, 3, 24),
            layout.from(4, 1, 0),
            layout.from(4, 1, 0),
        ];
        self.strings(count_of(&present))
    }

    // Languages and Check, of types, components and tasks.
    fn languages_and_check(&mut self) -> Option<()> {
        let layout = self.layout;
        self.strings(count_of(&[
            layout.from(4, 0, 1),
            layout.from(4, 0, 0) || layout.isx_from(1, 3, 24),
        ]))
    }

    fn level_and_used(&mut self) -> Option<()> {
        let layout = self.layout;
        if layout.from(6, 7, 0) {
            self.u8()?;
        } else if layout.from(4, 0, 0) || layout.isx_from(3, 0, 3) {
            self.u32()?;
        }
        if layout.from(4, 0, 0) || layout.isx_from(3, 0, 4) {
            self.choice(2)?;
        }
        Some(())
    }

    // 64 bits wide from 4.0.0.
    fn size(&mut self) -> Option<u64> {
        if self.layout.from(4, 0, 0) {
            self.size64()
        } else {
            self.u32().map(u64::from)
        }
    }

    fn bitness(&mut self) -> Option<()> {
        if self.layout.at_least([7, 0, 0, 3]) {
            self.choice(5)?;
        }
        Some(())
    }

    fn permission_index(&mut self) -> Option<()> {
        if self.layout.from(4, 1, 0) {
            self.u16()?;
        }
        Some(())
    }

    fn permission_text(&mut self) -> Option<()> {
        if self.layout.from(4, 0, 11) && self.layout.before(4, 1, 0) {
            self.bytes()?;
        }
        Some(())
    }
}

fn count_of(present: &[bool]) -> usize {
    present.iter().filter(|&&present| present).count()
}

struct HeaderFlag {
    from: Version,
    before: Version,
    // Present this early when made with the extensions.
    isx_from: Version,
    condition: Condition,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Condition {
    Always,
    Bits32,
    Ansi,
}

const NEVER: Version = [u16::MAX; 4];
const START: Version = [0; 4];

const fn since(from: Version) -> HeaderFlag {
    between(from, NEVER)
}

const fn until(before: Version) -> HeaderFlag {
    between(START, before)
}

const fn between(from: Version, before: Version) -> HeaderFlag {
    HeaderFlag {
        from,
        before,
        isx_from: NEVER,
        condition: Condition::Always,
    }
}

const fn only(condition: Condition, flag: HeaderFlag) -> HeaderFlag {
    HeaderFlag { condition, ..flag }
}

const fn isx(isx_from: Version, flag: HeaderFlag) -> HeaderFlag {
    HeaderFlag { isx_from, ..flag }
}

impl HeaderFlag {
    fn is_in(&self, layout: &Layout) -> bool {
        let version = layout.version;
        (version >= self.from || (layout.isx && version >= self.isx_from))
            && version < self.before
            && match self.condition {
                Condition::Always => true,
                Condition::Bits32 => !layout.bits16,
                Condition::Ansi => !layout.unicode,
            }
    }
}

const BZIP_USED: HeaderFlag = between([2, 0, 17, 0], [4, 1, 5, 0]);
const ENCRYPTION_USED: HeaderFlag = between([4, 2, 2, 0], [6, 5, 0, 0]);

const FLAGS_TO_BZIP: [HeaderFlag; 38] = [
    since(START),                                            // DisableStartupPrompt
    until([5, 3, 10, 0]),                                    // Uninstallable
    since(START),                                            // CreateAppDir
    until([5, 3, 3, 0]),                                     // DisableDirPage
    until([1, 3, 6, 0]),                                     // DisableDirExistsWarning
    until([5, 3, 3, 0]),                                     // DisableProgramGroupPage
    since(START),                                            // AllowNoIcons
    until([3, 0, 0, 0]),                                     // AlwaysRestart
    since([3, 0, 3, 0]),                                     // AlwaysRestart
    until([1, 3, 3, 0]),                                     // BackSolid
    since(START),                                            // AlwaysUsePersonalGroup
    until([6, 4, 0, 1]),                                     // WindowVisible
    until([6, 4, 0, 1]),                                     // WindowShowCaption
    until([6, 4, 0, 1]),                                     // WindowResizable
    until([6, 4, 0, 1]),                                     // WindowStartMaximized
    since(START),                                            // EnableDirDoesntExistWarning
    until([4, 1, 2, 0]),                                     // DisableAppendDir
    since(START),                                            // Password
    since([1, 2, 6, 0]),                                     // AllowRootDirectory
    since([1, 2, 14, 0]),                                    // DisableFinishedPage
    only(Condition::Bits32, until([3, 0, 4, 0])),            // AdminPrivilegesRequired
    only(Condition::Bits32, until([3, 0, 0, 0])),            // AlwaysCreateUninstallIcon
    only(Condition::Bits32, until([1, 3, 6, 0])),            // OverwriteUninstRegEntries
    only(Condition::Bits32, until([5, 6, 1, 0])),            // ChangesAssociations
    between([1, 3, 0, 0], [5, 3, 8, 0]),                     // CreateUninstallRegKey
    between([1, 3, 1, 0], [6, 7, 0, 0]),                     // UsePreviousAppDir
    between([1, 3, 3, 0], [6, 4, 0, 1]),                     // BackColorHorizontal
    between([1, 3, 10, 0], [6, 7, 0, 0]),                    // UsePreviousGroup
    since([1, 3, 20, 0]),                                    // UpdateUninstallLogAppName
    isx([1, 3, 10, 0], between([2, 0, 0, 0], [6, 7, 0, 0])), // UsePreviousSetupType
    since([2, 0, 0, 0]),                                     // DisableReadyMemo
    since([2, 0, 0, 0]),                                     // AlwaysShowComponentsList
    since([2, 0, 0, 0]),                                     // FlatComponentsList
    since([2, 0, 0, 0]),                                     // ShowComponentSizes
    between([2, 0, 0, 0], [6, 7, 0, 0]),                     // UsePreviousTasks
    since([2, 0, 0, 0]),                                     // DisableReadyPage
    since([2, 0, 7, 0]),                                     // AlwaysShowDirOnReadyPage
    since([2, 0, 7, 0]),                                     // AlwaysShowGroupOnReadyPage
];

const FLAGS_TO_ENCRYPTION: [HeaderFlag; 12] = [
    since([2, 0, 18, 0]),                   // AllowUNCPath
    since([3, 0, 0, 0]),                    // UserInfoPage
    between([3, 0, 0, 0], [6, 7, 0, 0]),    // UsePreviousUserInfo
    since([3, 0, 1, 0]),                    // UninstallRestartComputer
    since([3, 0, 3, 0]),                    // RestartIfNeededByRun
    isx([3, 0, 3, 0], since([4, 0, 0, 0])), // ShowTasksTreeLines
    between([4, 0, 0, 0], [4, 0, 10, 0]),   // ShowLanguageDialog
    between([4, 0, 1, 0], [4, 0, 10, 0]),   // DetectLanguageUsingLocale
    since([4, 0, 9, 0]),                    // AllowCancelDuringInstall
    since([4, 1, 3, 0]),                    // WizardImageStretch
    since([4, 1, 8, 0]),                    // AppendDefaultDirName
    since([4, 1, 8, 0]),                    // AppendDefaultGroupName
];

const FLAGS_TO_END: [HeaderFlag; 20] = [
    between([5, 0, 4, 0], [5, 6, 1, 0]), // ChangesEnvironment
    only(Condition::Ansi, between([5, 1, 7, 0], [6, 3, 0, 0])), // ShowUndisplayableLanguages
    since([5, 1, 13, 0]),                // SetupLogging
    since([5, 2, 1, 0]),                 // SignedUninstaller
    since([5, 3, 8, 0]),                 // UsePreviousLanguage
    since([5, 3, 9, 0]),                 // DisableWelcomePage
    since([5, 5, 0, 0]),                 // CloseApplications
    since([5, 5, 0, 0]),                 // RestartApplications
    since([5, 5, 0, 0]),                 // AllowNetworkDrive
    since([5, 5, 7, 0]),                 // ForceCloseApplications
    since([6, 0, 0, 0]),                 // AppNameHasConsts
    since([6, 0, 0, 0]),                 // UsePreviousPrivileges
    between([6, 0, 0, 0], [6, 6, 0, 0]), // WizardResizable
    since([6, 3, 0, 0]),                 // UninstallLogging
    since([6, 6, 0, 0]),                 // WizardModern
    since([6, 6, 0, 0]),                 // WizardBorderStyled
    since([6, 6, 0, 0]),                 // WizardKeepAspectRatio
    between([6, 6, 0, 0], [6, 7, 0, 0]), // WizardLightButtonsUnstyled
    since([6, 7, 0, 0]),                 // RedirectionGuard
    since([6, 7, 0, 0]),                 // WizardBevelsHidden
];

fn defined(flags: &[HeaderFlag], layout: &Layout) -> usize {
    flags.iter().filter(|flag| flag.is_in(layout)).count()
}

pub(super) struct FileEntry<'a> {
    pub destination: &'a [u8],
    // `None` if nothing is stored.
    pub location: Option<u32>,
    pub kind: u8,
}

pub(super) struct Language {
    pub id: u32,
    pub code_page: Option<u32>,
}

#[derive(Default)]
struct Counts {
    languages: u32,
    messages: u32,
    permissions: u32,
    types: u32,
    components: u32,
    tasks: u32,
    directories: u32,
    keys: u32,
    files: u32,
    icons: u32,
    ini: u32,
    registry: u32,
    deletes: [u32; 2],
    runs: [u32; 2],
}

pub(super) struct Header<'a> {
    pub base_filename: Option<&'a [u8]>,
    pub uninstall_dir: Option<&'a [u8]>,
    pub slices_per_disk: u32,
    // Of all chunks that the location does not say otherwise of.
    pub method: Method,
    pub locations: u32,
    pub languages: Vec<Language>,
    pub files: Vec<FileEntry<'a>>,
    counts: Counts,
    texts: [u32; 3],
    encryption_used: bool,
    has_7zip: bool,
}

// The whole first block. `None` unless it ends where this layout says.
pub(super) fn read_first<'a>(data: &'a [u8], layout: Layout) -> Option<Header<'a>> {
    let mut reader = Reader::new(data, layout);
    let mut header = reader.record(Reader::header)?;
    for len in header.texts {
        reader.take(usize::try_from(len).ok()?)?;
    }
    for _ in 0..header.counts.languages {
        let language = reader.language()?;
        header.languages.push(language);
    }
    if layout.before(4, 0, 0) {
        reader.images_and_helpers(&header)?;
    }
    let counts = &header.counts;
    reader.records(counts.messages, |r| {
        r.string()?;
        r.bytes()?;
        r.u32s(1)
    })?;
    reader.records(counts.permissions, |r| r.bytes().map(drop))?;
    reader.records(counts.types, Reader::setup_type)?;
    reader.records(counts.components, Reader::component)?;
    reader.records(counts.tasks, Reader::task)?;
    reader.records(counts.directories, Reader::directory)?;
    reader.records(counts.keys, |r| r.strings(3))?;
    header.files.reserve(prealloc_hint(u64::from(counts.files)));
    for _ in 0..counts.files {
        let file = reader.record(Reader::file)?;
        header.files.push(file);
    }
    reader.records(counts.icons, Reader::icon)?;
    reader.records(counts.ini, Reader::ini)?;
    reader.records(counts.registry, Reader::registry)?;
    for count in counts.deletes {
        reader.records(count, Reader::delete)?;
    }
    for count in counts.runs {
        reader.records(count, Reader::run)?;
    }
    if layout.from(4, 0, 0) {
        reader.images_and_helpers(&header)?;
    }
    reader.at_end().then_some(header)
}

pub(super) fn read_locations(
    data: &[u8],
    layout: Layout,
    count: u32,
    method: Method,
) -> Option<Vec<Location>> {
    let mut reader = Reader::new(data, layout);
    let mut locations = Vec::new();
    for _ in 0..count {
        locations.push(reader.location(method)?);
    }
    reader.at_end().then_some(locations)
}

pub(super) struct Location {
    // Counted from 0. `None` if the numbers make no sense.
    pub slices: Option<(u32, u32)>,
    pub start: u64,
    pub offset: u64,
    pub size: u64,
    pub packed: u64,
    pub checksum: Checksum,
    pub modified: Option<Timestamp>,
    pub method: Method,
    pub filter: Option<Filter>,
    pub encrypted: bool,
}

impl<'a> Reader<'a> {
    #[allow(clippy::too_many_lines)]
    fn header(&mut self) -> Option<Header<'a>> {
        let v = self.layout;
        let from = |major, minor, patch| v.from(major, minor, patch);
        let before = |major, minor, patch| v.before(major, minor, patch);
        let newer = |version| v.at_least(version);

        // AppName to DefaultGroupName.
        self.strings(match () {
            () if before(1, 3, 0) => 5,
            () if before(5, 1, 13) => 11,
            () => 12,
        })?;
        if before(3, 0, 0) {
            self.string()?;
        }
        let base_filename = if before(7, 1, 1) {
            Some(self.string()?)
        } else {
            None
        };
        if from(1, 3, 0) && before(5, 2, 5) {
            self.strings(3)?;
        }
        let uninstall_dir = if from(1, 3, 3) {
            Some(self.string()?)
        } else {
            None
        };
        self.strings(count_of(&[
            from(1, 3, 6),
            from(1, 3, 6),
            from(1, 3, 14),
            from(3, 0, 0),
            from(3, 0, 0),
            from(4, 0, 0) || (v.isx && newer([3, 0, 6, 1])),
        ]))?;
        if (from(4, 0, 0) || v.isx_from(1, 3, 24)) && before(5, 2, 5) {
            self.bytes()?;
        }
        self.strings(count_of(&[
            from(4, 2, 4),
            from(4, 2, 4),
            from(4, 2, 4),
            from(4, 2, 4),
            from(5, 3, 8),
            from(5, 3, 10),
            from(5, 5, 0),
            from(5, 5, 6),
            from(5, 6, 1),
            from(5, 6, 1),
            from(6, 3, 0),
            from(6, 3, 0),
            from(6, 4, 2),
        ]))?;
        let has_7zip = from(6, 5, 0) && !self.string()?.is_empty();
        if from(6, 7, 0) {
            self.strings(5)?;
        }
        let signature = from(5, 2, 1) && before(5, 3, 10);
        let raw_strings = usize::from(signature) + if from(5, 2, 5) { 4 } else { 0 };
        for _ in 0..raw_strings {
            self.bytes()?;
        }

        // LeadBytes.
        if from(2, 0, 6) && !v.unicode {
            self.take(32)?;
        }
        let mut counts = Counts {
            languages: u32::from(from(2, 0, 1)),
            ..Counts::default()
        };
        if from(4, 0, 0) {
            counts.languages = self.count()?;
        }
        if from(4, 2, 1) {
            counts.messages = self.count()?;
        }
        if from(4, 1, 0) {
            counts.permissions = self.count()?;
        }
        if from(2, 0, 0) || v.isx {
            counts.types = self.count()?;
            counts.components = self.count()?;
        }
        if from(2, 0, 0) || v.isx_from(1, 3, 17) {
            counts.tasks = self.count()?;
        }
        counts.directories = self.count()?;
        if from(6, 5, 0) {
            counts.keys = self.count()?;
        }
        counts.files = self.count()?;
        let locations = self.count()?;
        counts.icons = self.count()?;
        counts.ini = self.count()?;
        counts.registry = self.count()?;
        counts.deletes = [self.count()?, self.count()?];
        counts.runs = [self.count()?, self.count()?];
        let texts = if before(1, 3, 0) {
            [self.word()?, self.word()?, self.word()?]
        } else {
            [0; 3]
        };

        if newer([7, 0, 0, 3]) {
            self.u32()?;
        }
        self.windows_versions()?;
        // Colours.
        self.u32s(count_of(&[
            !newer([6, 4, 0, 1]),
            from(1, 3, 3) && !newer([6, 4, 0, 1]),
            before(5, 5, 7),
            (from(2, 0, 0) && before(5, 0, 4)) || (v.isx && before(5, 0, 0)),
        ]))?;
        if from(6, 0, 0) && before(6, 6, 0) {
            self.choice(2)?;
        }
        if from(6, 0, 0) {
            self.u32s(2)?;
        }
        if from(6, 6, 0) {
            self.choice(3)?;
        }
        if from(5, 5, 7) {
            self.choice(3)?;
        }
        self.u32s(count_of(&[
            from(6, 5, 2),
            from(6, 5, 2),
            from(6, 7, 0),
            from(6, 6, 0),
            from(6, 6, 0),
            from(6, 7, 0),
        ]))?;
        if from(6, 6, 1) {
            self.u8()?;
        }
        if from(6, 7, 0) {
            self.u8()?;
            self.choice(3)?;
        }
        // Password checks and salts.
        self.take(match () {
            () if before(4, 2, 0) => 4,
            () if before(4, 2, 2) => 16,
            () if before(5, 3, 9) => 24,
            () if before(6, 4, 0) => 28,
            () if before(6, 5, 0) => 48,
            () => 0,
        })?;
        if from(1, 2, 0) {
            self.size()?;
        }
        let slices_per_disk = if from(4, 0, 0) {
            // What makes no sense is taken for 1.
            Some(self.u32()?)
                .filter(|count| (1..=26).contains(count))
                .unwrap_or(1)
        } else {
            1
        };
        if (from(2, 0, 0) || v.isx_from(1, 3, 4)) && before(5, 0, 0) {
            self.choice(3)?;
        }
        if from(1, 3, 0) {
            self.choice(3)?;
        }
        if (from(2, 0, 0) || v.isx_from(1, 3, 13)) && before(5, 0, 0) {
            self.choice(2)?;
        }
        if from(1, 3, 6) {
            self.choice(3)?;
        }
        if v.isx_from(2, 0, 10) && before(3, 0, 0) {
            self.u32()?;
        }
        if from(3, 0, 0) && before(3, 0, 3) {
            self.choice(3)?;
        }
        if from(3, 0, 4) || v.isx_from(3, 0, 3) {
            self.choice(4)?;
        }
        if from(6, 0, 0) {
            self.choice(4)?;
        }
        if from(4, 0, 10) {
            self.choice(3)?;
            self.choice(3)?;
        }
        let mut method = Method::Zlib;
        if from(4, 1, 5) {
            method = compress_method(&v, self.u8()?)?;
        }
        if from(5, 1, 0) && before(6, 3, 0) {
            self.take(2)?;
        }
        if signature {
            self.u32s(2)?;
        }
        if from(5, 3, 3) {
            self.choice(3)?;
            self.choice(3)?;
        }
        if from(5, 3, 6) {
            self.u32s(if from(5, 5, 0) { 2 } else { 1 })?;
        }

        let bzip = defined(&FLAGS_TO_BZIP, &v);
        let encryption =
            bzip + usize::from(BZIP_USED.is_in(&v)) + defined(&FLAGS_TO_ENCRYPTION, &v);
        let total =
            encryption + usize::from(ENCRYPTION_USED.is_in(&v)) + defined(&FLAGS_TO_END, &v);
        let flags = if from(6, 7, 0) {
            self.wide_flags(8)?
        } else {
            self.flags(total)?
        };
        if BZIP_USED.is_in(&v) && flags >> bzip & 1 != 0 {
            method = Method::Bzip2;
        }
        Some(Header {
            base_filename,
            uninstall_dir,
            slices_per_disk,
            method,
            locations,
            languages: Vec::new(),
            files: vec![],
            counts,
            texts,
            encryption_used: ENCRYPTION_USED.is_in(&v) && flags >> encryption & 1 != 0,
            has_7zip,
        })
    }

    fn language(&mut self) -> Option<Language> {
        let v = self.layout;
        if v.from(4, 0, 0) {
            self.string()?;
        }
        // UTF-16 in both variants since 4.2.2.
        self.bytes()?;
        self.strings(if v.from(6, 6, 0) { 2 } else { 4 })?;
        let raw = usize::from(v.from(4, 0, 0)) + if v.from(4, 0, 1) { 3 } else { 0 };
        for _ in 0..raw {
            self.bytes()?;
        }
        let id = if v.from(6, 6, 0) {
            u32::from(self.u16()?)
        } else {
            self.u32()?
        };
        let code_page = if v.from(4, 2, 2) && (!v.unicode || v.before(5, 3, 0)) {
            Some(self.u32()?)
        } else {
            None
        };
        self.u32s(match () {
            () if v.from(6, 6, 0) => 4,
            () if v.from(4, 1, 0) => 4,
            () => 5,
        })?;
        if v.from(5, 2, 3) {
            self.choice(2)?;
        }
        Some(Language { id, code_page })
    }

    fn setup_type(&mut self) -> Option<()> {
        self.strings(2)?;
        self.languages_and_check()?;
        self.windows_versions()?;
        self.u8()?;
        if self.layout.from(4, 0, 3) {
            self.choice(4)?;
        }
        self.size().map(drop)
    }

    fn component(&mut self) -> Option<()> {
        self.strings(3)?;
        self.languages_and_check()?;
        self.size()?;
        self.level_and_used()?;
        self.windows_versions()?;
        self.u8()?;
        if self.layout.from(2, 0, 0) || self.layout.isx_from(1, 3, 24) {
            self.size()?;
        }
        Some(())
    }

    fn task(&mut self) -> Option<()> {
        self.strings(4)?;
        self.languages_and_check()?;
        self.level_and_used()?;
        self.windows_versions()?;
        self.u8().map(drop)
    }

    fn directory(&mut self) -> Option<()> {
        self.string()?;
        self.conditions()?;
        self.permission_text()?;
        if self.layout.from(2, 0, 11) {
            self.u32()?;
        }
        self.windows_versions()?;
        self.permission_index()?;
        self.u8().map(drop)
    }

    fn file(&mut self) -> Option<FileEntry<'a>> {
        let v = self.layout;
        if v.from(1, 2, 0) {
            self.string()?;
        }
        let destination = self.string()?;
        self.strings(if v.from(5, 2, 5) { 2 } else { 1 })?;
        self.conditions()?;
        if v.from(6, 5, 0) {
            self.strings(5)?;
            self.bytes()?;
            self.take(32)?;
            self.choice(3)?;
        }
        self.windows_versions()?;
        let location = self.word()?;
        let nothing = if v.bits16 {
            u32::from(u16::MAX)
        } else {
            u32::MAX
        };
        self.word()?;
        if v.from(1, 2, 10) {
            self.size()?;
        }
        if v.before(3, 0, 5) {
            self.choice(4)?;
        }
        self.permission_index()?;
        self.bitness()?;
        self.take(match () {
            () if v.before(1, 2, 0) => 1,
            () if v.before(3, 0, 5) => 2,
            () if v.before(6, 5, 0) => 4,
            () if v.before(6, 7, 0) => 5,
            () => 8,
        })?;
        let kind = self.choice(if v.from(5, 0, 0) || v.bits16 { 2 } else { 3 })?;
        Some(FileEntry {
            destination,
            location: (location != nothing).then_some(location),
            kind,
        })
    }

    fn icon(&mut self) -> Option<()> {
        let v = self.layout;
        self.strings(6)?;
        self.conditions()?;
        if v.from(5, 3, 5) {
            self.string()?;
        }
        if v.from(6, 1, 0) {
            self.take(16)?;
        }
        self.windows_versions()?;
        self.word()?;
        if v.from(1, 3, 24) {
            self.u32()?;
        }
        if v.from(1, 3, 15) {
            self.choice(3)?;
        }
        if v.from(2, 0, 7) {
            self.u16()?;
        }
        self.u8().map(drop)
    }

    fn ini(&mut self) -> Option<()> {
        self.strings(4)?;
        self.conditions()?;
        self.windows_versions()?;
        self.u8().map(drop)
    }

    fn registry(&mut self) -> Option<()> {
        let v = self.layout;
        self.strings(2)?;
        if !v.bits16 {
            self.bytes()?;
        }
        self.conditions()?;
        self.permission_text()?;
        self.windows_versions()?;
        if !v.bits16 {
            self.u32()?;
        }
        self.permission_index()?;
        self.choice(match () {
            () if v.bits16 => 2,
            () if v.from(5, 2, 5) => 7,
            () => 6,
        })?;
        self.bitness()?;
        self.take(if v.from(1, 3, 12) { 2 } else { 1 }).map(drop)
    }

    fn delete(&mut self) -> Option<()> {
        self.string()?;
        self.conditions()?;
        self.windows_versions()?;
        self.choice(3).map(drop)
    }

    fn run(&mut self) -> Option<()> {
        let v = self.layout;
        self.strings(count_of(&[
            true,
            true,
            true,
            v.from(1, 3, 9),
            v.from(2, 0, 2),
            v.from(5, 1, 13),
            v.from(2, 0, 0) || v.isx,
        ]))?;
        self.conditions()?;
        if v.at_least([7, 0, 0, 1]) {
            self.string()?;
        }
        self.windows_versions()?;
        if v.from(1, 3, 24) {
            self.u32()?;
        }
        self.choice(3)?;
        self.bitness()?;
        self.take(count_of(&[v.from(1, 2, 3), v.from(5, 1, 10)]))
            .map(drop)
    }

    fn image(&mut self) -> Option<()> {
        let image = self.bytes()?;
        (image.is_empty()
            || image.starts_with(b"BM")
            || (self.layout.from(6, 5, 2) && image.starts_with(b"\x89PNG")))
        .then_some(())
    }

    fn images_and_helpers(&mut self, header: &Header<'_>) -> Option<()> {
        let v = self.layout;
        if v.before(5, 6, 0) {
            for _ in 0..if v.from(2, 0, 0) || v.isx { 2 } else { 1 } {
                self.image()?;
            }
        } else {
            let lists = match () {
                () if v.before(6, 6, 0) => 2,
                () if v.before(6, 7, 0) => 4,
                () => 6,
            };
            for _ in 0..lists {
                let count = self.array().map(i32::from_le_bytes)?;
                if !(-1..=MAX_IMAGES).contains(&count) {
                    return None;
                }
                for _ in 0..count {
                    self.image()?;
                }
            }
        }

        let decompressor = match header.method {
            Method::Bzip2 | Method::Zstandard => true,
            Method::Zlib => v.from(4, 2, 6),
            Method::Lzma => v.from(4, 1, 5) && v.before(4, 1, 6),
            Method::Stored | Method::Lzma2 => false,
        };
        let programs = count_of(&[
            decompressor,
            header.encryption_used && v.before(6, 4, 0),
            header.has_7zip,
        ]);
        for _ in 0..programs {
            let program = self.bytes()?;
            if !program.is_empty() && !program.starts_with(b"MZ") {
                return None;
            }
        }
        Some(())
    }

    fn location(&mut self, method: Method) -> Option<Location> {
        let v = self.layout;
        let first = self.word()?;
        let last = self.word()?;
        let base = u32::from(v.before(4, 0, 0));
        let slices = first
            .checked_sub(base)
            .zip(last.checked_sub(base))
            .filter(|(first, last)| first <= last);
        let start = if v.from(6, 5, 2) {
            self.size64()?
        } else {
            u64::from(self.u32()?)
        };
        let offset = if v.from(4, 0, 1) { self.size64()? } else { 0 };
        let size = self.size()?;
        let packed = self.size()?;
        let checksum = match () {
            () if v.before(4, 0, 1) => Checksum::Adler32(self.u32()?),
            () if v.before(4, 2, 0) => Checksum::Crc32(self.u32()?),
            () if v.before(5, 3, 9) => Checksum::Md5(self.array()?),
            () if v.before(6, 4, 0) => Checksum::Sha1(self.array()?),
            () => Checksum::Sha256(self.array()?),
        };
        let modified = if v.bits16 {
            let [time, date] = [self.u16()?, self.u16()?];
            Timestamp::from_dos(date, time)
        } else {
            file_time(self.array().map(u64::from_le_bytes)?)
        };
        self.u32s(2)?;

        let present = if v.from(6, 4, 3) {
            [
                true, false, false, true, false, true, false, true, true, false, false, false,
            ]
        } else {
            [
                true,
                true,
                v.from(2, 0, 17) && v.before(4, 0, 1),
                v.from(4, 0, 10),
                v.from(4, 1, 0),
                v.from(4, 1, 8),
                v.from(4, 2, 0),
                v.from(4, 2, 2),
                v.from(4, 2, 5),
                v.from(5, 1, 13),
                v.from(5, 5, 7) && v.before(6, 3, 0),
                v.from(5, 5, 7) && v.before(6, 3, 0),
            ]
        };
        let set = self.flags(count_of(&present))?;
        let flag = |index: usize| present[index] && set >> count_of(&present[..index]) & 1 != 0;
        let [bzip, utc, filtered, encrypted, compressed] = [2, 3, 5, 7, 8].map(flag);
        if v.from(6, 3, 0) && v.before(6, 4, 3) {
            self.choice(4)?;
        }

        let method = match () {
            () if v.before(4, 0, 1) && bzip => Method::Bzip2,
            () if v.before(4, 0, 1) => Method::Zlib,
            () if v.from(4, 2, 5) && !compressed => Method::Stored,
            () => method,
        };
        Some(Location {
            slices,
            start,
            offset,
            size,
            packed,
            checksum,
            modified: modified.map(|time| Timestamp {
                local: !utc,
                ..time
            }),
            method,
            filter: filtered.then(|| Filter::of(&v)),
            encrypted,
        })
    }
}

// 100 ns units since 1601.
pub(super) fn file_time(ticks: u64) -> Option<Timestamp> {
    let seconds = i64::try_from(ticks / 10_000_000).ok()?;
    (ticks != 0).then(|| Timestamp::utc(seconds - 11_644_473_600))
}

fn compress_method(layout: &Layout, value: u8) -> Option<Method> {
    const METHODS: [Method; 6] = [
        Method::Stored,
        Method::Zlib,
        Method::Bzip2,
        Method::Lzma,
        Method::Lzma2,
        Method::Zstandard,
    ];
    let methods = match () {
        () if layout.before(4, 2, 5) => &METHODS[1..4],
        () if layout.before(4, 2, 6) => &[Method::Stored, Method::Bzip2, Method::Lzma],
        () if layout.before(5, 3, 9) => &METHODS[..4],
        () if layout.before(7, 2, 0) => &METHODS[..5],
        () => &METHODS[..],
    };
    methods.get(usize::from(value)).copied()
}

#[cfg(test)]
impl Reader<'_> {
    pub(super) const HEADER: usize = 11;

    // Length of a record of zeros, which has empty strings, without the size
    // prefix: file, language, directory, icon, ini, registry, delete, run,
    // type, component, task, header.
    pub(super) fn size_of_empty(layout: Layout, kind: usize) -> Option<usize> {
        let mut reader = Reader::new(&[0; 1000], layout);
        match kind {
            0 => reader.file().map(drop),
            1 => reader.language().map(drop),
            2 => reader.directory(),
            3 => reader.icon(),
            4 => reader.ini(),
            5 => reader.registry(),
            6 => reader.delete(),
            7 => reader.run(),
            8 => reader.setup_type(),
            9 => reader.component(),
            10 => reader.task(),
            _ => reader.header().map(drop),
        }?;
        Some(reader.pos)
    }
}

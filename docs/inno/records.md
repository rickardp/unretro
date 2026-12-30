# Inno Setup: the header records

The contents of the two compressed blocks described in
[`README.md`](README.md), section 6: every record, field by field, for
layout versions 1.12 to 7.2.0. Evidence labels, the term **layout version**
and the rules for comparing versions are defined there (sections 1 and 5).

The records have no tags and, from version 1.3 on, no lengths. One field
too many or too few makes everything after it garbage, so the tables must be
followed exactly. Sections 9 and 10 give checks for every version.

## 1. Primitive types

| Notation | Stored as |
|---|---|
| u8, u16, u32, u64, i32 | little-endian integers, unaligned |
| **cnt** | u32; u16 in the 16-bit variant |
| **str** | u32 length in bytes, then that many bytes. In the Unicode variant the bytes are UTF-16LE, and an odd length is an error. No terminator |
| **bstr** | the same, but always raw bytes, also in the Unicode variant |
| **enum *n*** | u8 with a value below *n*. A greater value means that the layout is wrong |
| **flags** | a bit set, see below |
| **win** | a pair of Windows versions, see below |

"From X" includes version X; "before X" does not. "32-bit" fields are absent
in the 16-bit variant (identifier `i1.2.10--16`). **ISX from X** means: also
present when the ISX property is set and the layout version is at least X.

**flags.** The defined flags of the version at hand are numbered from 0 in
table order, leaving out those the version does not have. Flag *k* is bit
*k* mod 8 (bit 0 is the least significant) of byte *k* div 8. The number of
bytes follows from the number of flags *n*:

| *n* | Bytes |
|---|--:|
| 0 | 0: the field does not exist |
| 1 to 8 | 1 |
| 9 to 16 | 2 |
| 17 to 32 | 4 (never 3) |
| over 32 | *n* divided by 8, rounded up |

In the 16-bit variant the number is always *n* divided by 8, rounded up. From 6.7.0 the header
flags and the file flags are always 8 bytes, whatever *n* is. Padding bits
are zero. DECISION: a set bit without a definition is no error; the byte
counts stated below are what matters. (ISX versions before 2.0.0 set
undefined header and run flags. Observed.)

**win.** Before 1.3.19: 8 bytes, namely the minimum version and the
"only below" version, each a u16 for Windows 9x and a u16 for Windows NT,
with the minor number in the low byte. From 1.3.19: 20 bytes, namely the
same two versions, each a u32 for Windows 9x, a u32 for NT and a u16 service
pack. The content is of no interest to a reader.

**Size prefix.** Before 1.3.0 each of these records starts with a u32, the
number of bytes that follow in this record: the header, and all entries of
sections 5 to 8. File location records, images and texts have none.
DECISION: read the fields as listed, then continue after the stated size. A
record whose fields need more than that, or a size that leaves the block, is
an error.

## 2. Order of the first block

| # | Contents | Number | Present |
|--:|---|---|---|
| 1 | header, section 3 | 1 | always |
| 2 | license, info-before and info-after text, raw bytes without length | sizes in the header | before 1.3.0 |
| 3 | languages, section 4 | from the header | from 2.0.1 |
| 4 | images and helper programs, section 8 | | here before 4.0.0 |
| 5 | custom messages | from the header | from 4.2.1 |
| 6 | permissions | from the header | from 4.1.0 |
| 7 | types, components, tasks | from the header | from 2.0.0, ISX |
| 8 | directories | from the header | always |
| 9 | signature keys | from the header | from 6.5.0 |
| 10 | files | from the header | always |
| 11 | icons, ini, registry, install-delete, uninstall-delete, run, uninstall-run | from the header | always |
| 12 | images and helper programs, section 8 | | here from 4.0.0 |

The block ends with the last item. Everything must be consumed exactly.

A reader that wants only the members may stop after the files. DECISION: parse to
the end nevertheless: the exact end is the only proof that the layout was
the right one (README, section 5.3).

## 3. The header

### 3.1 Strings

In this order. For **bstr** see section 1.

| Field | Versions | Type |
|---|---|---|
| (size prefix) | before 1.3.0 | u32 |
| AppName | all | str |
| AppVerName | all | str |
| AppId | from 1.3.0 | str |
| AppCopyright | all | str |
| AppPublisher | from 1.3.0 | str |
| AppPublisherURL | from 1.3.0 | str |
| AppSupportPhone | from 5.1.13 | str |
| AppSupportURL | from 1.3.0 | str |
| AppUpdatesURL | from 1.3.0 | str |
| AppVersion | from 1.3.0 | str |
| DefaultDirName | all | str |
| DefaultGroupName | all | str |
| UninstallIconName | before 3.0.0 | str |
| BaseFilename | before 7.1.1 | str |
| LicenseText | 1.3.0 to before 5.2.5 | str |
| InfoBeforeText | 1.3.0 to before 5.2.5 | str |
| InfoAfterText | 1.3.0 to before 5.2.5 | str |
| UninstallFilesDir | from 1.3.3 | str |
| UninstallDisplayName | from 1.3.6 | str |
| UninstallDisplayIcon | from 1.3.6 | str |
| AppMutex | from 1.3.14 | str |
| DefaultUserInfoName | from 3.0.0 | str |
| DefaultUserInfoOrg | from 3.0.0 | str |
| DefaultUserInfoSerial | from 4.0.0; ISX from 3.0.6.1 | str |
| CompiledCode | 4.0.0 to before 5.2.5; ISX from 1.3.24 | bstr |
| AppReadmeFile | from 4.2.4 | str |
| AppContact | from 4.2.4 | str |
| AppComments | from 4.2.4 | str |
| AppModifyPath | from 4.2.4 | str |
| CreateUninstallRegKey | from 5.3.8 | str |
| Uninstallable | from 5.3.10 | str |
| CloseApplicationsFilter | from 5.5.0 | str |
| SetupMutex | from 5.5.6 | str |
| ChangesEnvironment | from 5.6.1 | str |
| ChangesAssociations | from 5.6.1 | str |
| ArchitecturesAllowed | from 6.3.0 | str |
| ArchitecturesInstallIn64BitMode | from 6.3.0 | str |
| CloseApplicationsFilterExcludes | from 6.4.2 | str |
| SevenZipLibraryName | from 6.5.0 | str |
| UsePreviousAppDir | from 6.7.0 | str |
| UsePreviousGroup | from 6.7.0 | str |
| UsePreviousSetupType | from 6.7.0 | str |
| UsePreviousTasks | from 6.7.0 | str |
| UsePreviousUserInfo | from 6.7.0 | str |
| LicenseText | from 5.2.5 | bstr |
| InfoBeforeText | from 5.2.5 | bstr |
| InfoAfterText | from 5.2.5 | bstr |
| SignedUninstallerSignature | 5.2.1 to before 5.3.10 | bstr |
| CompiledCode | from 5.2.5 | bstr |

The four fields AppReadmeFile to AppModifyPath are in programs of release
4.2.4, whose identifier still says 4.2.3 (README, section 5.3).

### 3.2 Numbers

| Field | Versions | Type |
|---|---|---|
| LeadBytes: which byte values start a two-byte character, one bit per value | from 2.0.6, not in the Unicode variant (so never from 6.3.0) | 32 bytes |
| number of languages | from 4.0.0. Before: 1 from 2.0.1, otherwise 0, and no field | u32 |
| number of custom messages | from 4.2.1 | u32 |
| number of permissions | from 4.1.0 | u32 |
| number of types | from 2.0.0; ISX | u32 |
| number of components | from 2.0.0; ISX | u32 |
| number of tasks | from 2.0.0; ISX from 1.3.17 | u32 |
| number of directories | all | cnt |
| number of signature keys | from 6.5.0 | u32 |
| **number of files** | all | cnt |
| **number of file locations** | all | cnt |
| number of icons | all | cnt |
| number of ini entries | all | cnt |
| number of registry entries | all | cnt |
| number of install-delete entries | all | cnt |
| number of uninstall-delete entries | all | cnt |
| number of run entries | all | cnt |
| number of uninstall-run entries | all | cnt |
| license, info-before, info-after text sizes | before 1.3.0 | 3 x cnt |
| compiled code version | from 7.0.0.3 | u32 |
| Windows versions | all | win |
| BackColor | before 6.4.0.1 | u32 |
| BackColor2 | 1.3.3 to before 6.4.0.1 | u32 |
| WizardImageBackColor | before 5.5.7 | u32 |
| WizardSmallImageBackColor | 2.0.0 to before 5.0.4; ISX before 5.0.0 | u32 |
| WizardStyle | 6.0.0 to before 6.6.0 | enum 2 |
| WizardSizePercentX, WizardSizePercentY | from 6.0.0 | 2 x u32 |
| WizardDarkStyle | from 6.6.0 | enum 3 |
| WizardImageAlphaFormat | from 5.5.7 | enum 3 |
| WizardImageBackColor, WizardSmallImageBackColor | from 6.5.2 | 2 x u32 |
| WizardBackColor | from 6.7.0 | u32 |
| the two image background colours for dark mode | from 6.6.0 | 2 x u32 |
| WizardBackColor for dark mode | from 6.7.0 | u32 |
| WizardImageOpacity | from 6.6.1 | u8 |
| WizardBackImageOpacity | from 6.7.0 | u8 |
| WizardLightControlStyling | from 6.7.0 | enum 3 |
| password CRC-32 | before 4.2.0 | 4 bytes |
| password MD5 | 4.2.0 to before 5.3.9 | 16 bytes |
| password SHA-1 | 5.3.9 to before 6.4.0 | 20 bytes |
| password test | 6.4.0 to before 6.5.0 | 4 bytes |
| password salt | 4.2.2 to before 6.4.0 | 8 bytes |
| key derivation salt (16), iterations (4), base nonce (24) | 6.4.0 to before 6.5.0 | 44 bytes |
| ExtraDiskSpaceRequired | from 1.2.0 to before 4.0.0 | u32 |
| ExtraDiskSpaceRequired | from 4.0.0 | u64 |
| **SlicesPerDisk** | from 4.0.0 | i32 |
| InstallMode | 2.0.0 to before 5.0.0; ISX from 1.3.4 | enum 3 |
| UninstallLogMode | from 1.3.0 | enum 3 |
| UninstallStyle | 2.0.0 to before 5.0.0; ISX from 1.3.13 | enum 2 |
| DirExistsWarning | from 1.3.6 | enum 3 |
| CodeLineOffset | only ISX, 2.0.10 to before 3.0.0 | u32 |
| AlwaysRestart | 3.0.0 to before 3.0.3 | enum 3 |
| PrivilegesRequired | from 3.0.4; ISX from 3.0.3 | enum 4 |
| PrivilegesRequiredOverridesAllowed | from 6.0.0 | u8, bits 0 and 1 |
| ShowLanguageDialog | from 4.0.10 | enum 3 |
| LanguageDetectionMethod | from 4.0.10 | enum 3 |
| **CompressMethod** | from 4.1.5 | u8, section 3.4 |
| ArchitecturesAllowed, ArchitecturesInstallIn64BitMode | 5.1.0 to before 6.3.0 | 2 x u8, bit sets |
| SignedUninstallerOrigSize, SignedUninstallerHdrChecksum | 5.2.1 to before 5.3.10 | 2 x u32 |
| DisableDirPage, DisableProgramGroupPage | from 5.3.3 | 2 x enum 3 |
| UninstallDisplaySize | 5.3.6 to before 5.5.0 | u32 |
| UninstallDisplaySize | from 5.5.0 | u64 |
| **header flags** | all | flags, section 3.3 |

Bold fields are needed for reading members, all others only for their size.
Before 4.0.0, SlicesPerDisk is 1.

The 1.12 header has one u32 less than 1.2.0 between the colours and the
flags. That the missing one is ExtraDiskSpaceRequired and not the password
is a DECISION without consequence for a reader.

### 3.3 Header flags

Take the rows in this order and leave out those not valid for the version.
An empty cell means no limit.

| Flag | From | Before | Remark |
|---|---|---|---|
| DisableStartupPrompt | | | |
| Uninstallable | | 5.3.10 | |
| CreateAppDir | | | |
| DisableDirPage | | 5.3.3 | |
| DisableDirExistsWarning | | 1.3.6 | |
| DisableProgramGroupPage | | 5.3.3 | |
| AllowNoIcons | | | |
| AlwaysRestart | | 3.0.0 | and again from 3.0.3, at this place |
| BackSolid | | 1.3.3 | |
| AlwaysUsePersonalGroup | | | |
| WindowVisible | | 6.4.0.1 | |
| WindowShowCaption | | 6.4.0.1 | |
| WindowResizable | | 6.4.0.1 | |
| WindowStartMaximized | | 6.4.0.1 | |
| EnableDirDoesntExistWarning | | | |
| DisableAppendDir | | 4.1.2 | |
| Password | | | |
| AllowRootDirectory | 1.2.6 | | |
| DisableFinishedPage | 1.2.14 | | |
| AdminPrivilegesRequired | | 3.0.4 | 32-bit |
| AlwaysCreateUninstallIcon | | 3.0.0 | 32-bit |
| OverwriteUninstRegEntries | | 1.3.6 | 32-bit |
| ChangesAssociations | | 5.6.1 | 32-bit |
| CreateUninstallRegKey | 1.3.0 | 5.3.8 | |
| UsePreviousAppDir | 1.3.1 | 6.7.0 | |
| BackColorHorizontal | 1.3.3 | 6.4.0.1 | |
| UsePreviousGroup | 1.3.10 | 6.7.0 | |
| UpdateUninstallLogAppName | 1.3.20 | | |
| UsePreviousSetupType | 2.0.0 | 6.7.0 | ISX from 1.3.10 |
| DisableReadyMemo | 2.0.0 | | |
| AlwaysShowComponentsList | 2.0.0 | | |
| FlatComponentsList | 2.0.0 | | |
| ShowComponentSizes | 2.0.0 | | |
| UsePreviousTasks | 2.0.0 | 6.7.0 | |
| DisableReadyPage | 2.0.0 | | |
| AlwaysShowDirOnReadyPage | 2.0.7 | | |
| AlwaysShowGroupOnReadyPage | 2.0.7 | | |
| **BzipUsed** | 2.0.17 | 4.1.5 | |
| AllowUNCPath | 2.0.18 | | |
| UserInfoPage | 3.0.0 | | |
| UsePreviousUserInfo | 3.0.0 | 6.7.0 | |
| UninstallRestartComputer | 3.0.1 | | |
| RestartIfNeededByRun | 3.0.3 | | |
| ShowTasksTreeLines | 4.0.0 | | ISX from 3.0.3 |
| ShowLanguageDialog | 4.0.0 | 4.0.10 | |
| DetectLanguageUsingLocale | 4.0.1 | 4.0.10 | |
| AllowCancelDuringInstall | 4.0.9 | | |
| WizardImageStretch | 4.1.3 | | |
| AppendDefaultDirName | 4.1.8 | | |
| AppendDefaultGroupName | 4.1.8 | | |
| **EncryptionUsed** | 4.2.2 | 6.5.0 | |
| ChangesEnvironment | 5.0.4 | 5.6.1 | |
| ShowUndisplayableLanguages | 5.1.7 | 6.3.0 | not in the Unicode variant |
| SetupLogging | 5.1.13 | | |
| SignedUninstaller | 5.2.1 | | |
| UsePreviousLanguage | 5.3.8 | | |
| DisableWelcomePage | 5.3.9 | | |
| CloseApplications | 5.5.0 | | |
| RestartApplications | 5.5.0 | | |
| AllowNetworkDrive | 5.5.0 | | |
| ForceCloseApplications | 5.5.7 | | |
| AppNameHasConsts | 6.0.0 | | |
| UsePreviousPrivileges | 6.0.0 | | |
| WizardResizable | 6.0.0 | 6.6.0 | |
| UninstallLogging | 6.3.0 | | |
| WizardModern | 6.6.0 | | |
| WizardBorderStyled | 6.6.0 | | |
| WizardKeepAspectRatio | 6.6.0 | | |
| WizardLightButtonsUnstyled | 6.6.0 | 6.7.0 | |
| RedirectionGuard | 6.7.0 | | |
| WizardBevelsHidden | 6.7.0 | | |

Resulting size of the field, as a check:

| Versions | Bytes |
|---|--:|
| 16-bit variant | 3 |
| before 2.0.7 | 4 |
| 2.0.7 to before 4.0.1 | 5 |
| 4.0.1 to before 4.0.10 | 6 |
| 4.0.10 to before 4.1.8 | 5 |
| 4.1.8 to before 6.3.0 | 6 |
| 6.3.0 to before 6.4.0.1 | 7 |
| 6.4.0.1 to before 6.7.0 | 6 |
| from 6.7.0 | 8 |

### 3.4 CompressMethod

| Value | 4.1.5 to before 4.2.5 | 4.2.5 to before 4.2.6 | 4.2.6 to before 5.3.9 | 5.3.9 to before 7.2.0 | from 7.2.0 |
|--:|---|---|---|---|---|
| 0 | zlib | stored | stored | stored | stored |
| 1 | bzip2 | bzip2 | zlib | zlib | zlib |
| 2 | LZMA | LZMA | bzip2 | bzip2 | bzip2 |
| 3 | | | LZMA | LZMA | LZMA |
| 4 | | | | LZMA2 | LZMA2 |
| 5 | | | | | Zstandard |

A greater value means that the layout is wrong. Before 4.1.5 the method is
bzip2 if the flag BzipUsed is set, otherwise zlib. The column for 4.2.5 is
Observed with LZMA only.

## 4. Languages

From 2.0.1. Before 4.0.0 there is exactly one, without a count and without the
fields that start with 4.0.0.

| Field | Versions | Type |
|---|---|---|
| Name | from 4.0.0 | str |
| LanguageName | all | str. Before 4.2.2 in the ANSI code page, from 4.2.2 UTF-16LE in both variants |
| DialogFontName | all | str |
| TitleFontName | before 6.6.0 | str |
| WelcomeFontName | all | str |
| CopyrightFontName | before 6.6.0 | str |
| Data (messages) | from 4.0.0 | bstr |
| LicenseText, InfoBeforeText, InfoAfterText | from 4.0.1 | 3 x bstr |
| **LanguageID** | all | u32; u16 from 6.6.0 |
| **LanguageCodePage** | from 4.2.2, not in the Unicode variant; in the Unicode variant only before 5.3.0 | u32 |
| DialogFontSize | all | u32 |
| DialogFontBaseScaleHeight, DialogFontBaseScaleWidth | from 6.6.0 | 2 x u32 |
| DialogFontStandardHeight | before 4.1.0 | u32 |
| TitleFontSize | before 6.6.0 | u32 |
| WelcomeFontSize | all | u32 |
| CopyrightFontSize | before 6.6.0 | u32 |
| RightToLeft | from 5.2.3 | u8, 0 or 1 |

## 5. Small entries before the files

Each table lists the fields of one record in order. Before 1.3.0 a size
prefix comes first (section 1).

**Conditions.** Many entries contain the same group of strings:

| Field | Versions | Type |
|---|---|---|
| Components | from 2.0.0; ISX from 1.3.8 | str |
| Tasks | from 2.0.0; ISX from 1.3.17 | str |
| Languages | from 4.0.1 | str |
| Check | from 4.0.0; ISX from 1.3.24 | str |
| AfterInstall | from 4.1.0 | str |
| BeforeInstall | from 4.1.0 | str |

**Custom message:** Name (str), Value (str; from 4.2.2 in the encoding of the
language, not needed), language index (i32, -1 for all languages).

**Permission:** one bstr.

**Type:**

| Field | Versions | Type |
|---|---|---|
| Name, Description | all | 2 x str |
| Languages | from 4.0.1 | str |
| Check | from 4.0.0; ISX from 1.3.24 | str |
| Windows versions | all | win |
| options | all | flags, 1 byte |
| kind | from 4.0.3 | enum 4 |
| Size | all | u32; u64 from 4.0.0 |

**Component:**

| Field | Versions | Type |
|---|---|---|
| Name, Description, Types | all | 3 x str |
| Languages | from 4.0.1 | str |
| Check | from 4.0.0; ISX from 1.3.24 | str |
| ExtraDiskSpaceRequired | all | u32; u64 from 4.0.0 |
| Level | from 4.0.0; ISX from 3.0.3 | u32; u8 from 6.7.0 |
| Used | from 4.0.0; ISX from 3.0.4 | u8, 0 or 1 |
| Windows versions | all | win |
| options | all | flags, 1 byte |
| Size | from 2.0.0; ISX from 1.3.24 | u32; u64 from 4.0.0 |

**Task:**

| Field | Versions | Type |
|---|---|---|
| Name, Description, GroupDescription, Components | all | 4 x str |
| Languages | from 4.0.1 | str |
| Check | from 4.0.0; ISX from 1.3.24 | str |
| Level | from 4.0.0; ISX from 3.0.3 | u32; u8 from 6.7.0 |
| Used | from 4.0.0; ISX from 3.0.4 | u8, 0 or 1 |
| Windows versions | all | win |
| options | all | flags, 1 byte |

**Directory:**

| Field | Versions | Type |
|---|---|---|
| Name | all | str |
| conditions | see above | |
| Permissions | 4.0.11 to before 4.1.0 | bstr |
| Attributes | from 2.0.11 | u32 |
| Windows versions | all | win |
| permission index | from 4.1.0 | u16 |
| options | all | flags, 1 byte |

**Signature key** (from 6.5.0): three str.

## 6. Files

One record per file the author listed, stored or not.

| Field | Versions | Type |
|---|---|---|
| (size prefix) | before 1.3.0 | u32 |
| SourceFilename | from 1.2.0 | str |
| **DestName** | all | str |
| InstallFontName | all | str |
| StrongAssemblyName | from 5.2.5 | str |
| conditions | section 5 | |
| Excludes, DownloadISSigSource, DownloadUserName, DownloadPassword, ExtractArchivePassword | from 6.5.0 | 5 x str |
| ISSigAllowedKeys | from 6.5.0 | bstr |
| verification hash | from 6.5.0 | 32 bytes |
| verification kind | from 6.5.0 | enum 3 |
| Windows versions | all | win |
| **LocationEntry** | all | u32; u16 in the 16-bit variant |
| Attributes | all | u32; u16 in the 16-bit variant |
| ExternalSize | from 1.2.10 | u32; u64 from 4.0.0 |
| CopyMode | before 3.0.5 | enum 4 |
| permission index | from 4.1.0 | u16 |
| Bitness | from 7.0.0.3 | enum 5 |
| options | all | flags, below |
| **FileType** | all | enum 3 before 5.0.0, enum 2 from 5.0.0 and in the 16-bit variant |

ExternalSize appeared between 1.2.7 and 1.2.10; it is absent in specimens
of 1.2.6 and present in 1.2.10. DECISION: as in the table; the size prefix
makes a wrong guess harmless.

**LocationEntry** is an index into the second block. `FF FF FF FF` (`FF FF`
in the 16-bit variant) means that nothing is stored: a file expected beside
the installer, downloaded, or the uninstaller of 5.0.0 and later.

**FileType:** 0 ordinary file, 1 uninstaller, 2 helper program for
registering libraries.

**File flags,** in this order:

| Flag | Versions |
|---|---|
| ConfirmOverwrite | all |
| UninsNeverUninstall | all |
| RestartReplace | all |
| DeleteAfterInstall | all |
| RegisterServer | 32-bit |
| RegisterTypeLib | 32-bit |
| SharedFile | 32-bit |
| IsReadmeFile | before 2.0.0, not ISX |
| CompareTimeStamp | from 1.2.0 |
| FontIsntTrueType | from 1.2.0 |
| SkipIfSourceDoesntExist | from 1.2.5 |
| OverwriteReadOnly | from 1.2.6 |
| OverwriteSameVersion | from 1.3.0 |
| CustomDestName | from 1.3.21 |
| OnlyIfDestFileExists | from 1.3.25 |
| NoRegError | from 2.0.5 |
| UninsRestartDelete | from 3.0.1 |
| OnlyIfDoesntExist | from 3.0.5 |
| IgnoreVersion | from 3.0.5 |
| PromptIfOlder | from 3.0.5 |
| DontCopy | from 4.0.0; ISX from 3.0.6.1 |
| UninsRemoveReadOnly | from 4.0.5 |
| RecurseSubDirsExternal | from 4.1.8 |
| ReplaceSameVersionIfContentsDiffer | from 4.2.1 |
| DontVerifyChecksum | from 4.2.5 |
| UninsNoSharedFilePrompt | from 5.0.3 |
| CreateAllSubDirs | from 5.0.4 |
| 32Bit | 5.1.2 to before 7.0.0.3 |
| 64Bit | 5.1.2 to before 7.0.0.3 |
| ExternalSizePreset | from 5.2.0 |
| SetNTFSCompression | from 5.2.0 |
| UnsetNTFSCompression | from 5.2.0 |
| GacInstall | from 5.2.5 |
| Download | from 6.5.0 |
| ExtractArchive | from 6.5.0 |

Size of the field: 1 byte in 1.12; 2 bytes from 1.2.0 to before 3.0.5; 4 to
before 6.5.0; 5 to before 6.7.0; 8 from 6.7.0. That the 1.12 layout has at
most 8 flags is Derived.

None of the flags changes how the file is decoded.

## 7. Entries after the files

They are needed only for the exact end of the block.

**Icon:**

| Field | Versions | Type |
|---|---|---|
| IconName, Filename, Parameters, WorkingDir, IconFilename, Comment | all | 6 x str |
| conditions | section 5 | |
| AppUserModelID | from 5.3.5 | str |
| AppUserModelToastActivatorCLSID | from 6.1.0 | 16 bytes |
| Windows versions | all | win |
| IconIndex | all | u32; u16 in the 16-bit variant |
| ShowCmd | from 1.3.24 | u32 |
| CloseOnExit | from 1.3.15 | enum 3 |
| HotKey | from 2.0.7 | u16 |
| options | all | flags, 1 byte |

**Ini:** Filename, Section, Entry, Value (4 x str); conditions; win; flags, 1
byte.

**Registry:**

| Field | Versions | Type |
|---|---|---|
| Subkey, ValueName | all | 2 x str |
| ValueData | 32-bit | bstr |
| conditions | section 5 | |
| Permissions | 4.0.11 to before 4.1.0 | bstr |
| Windows versions | all | win |
| RootKey | 32-bit | u32 |
| permission index | from 4.1.0 | u16 |
| Typ | all | enum 6; enum 7 from 5.2.5; enum 2 in the 16-bit variant |
| Bitness | from 7.0.0.3 | enum 5 |
| options | all | flags: 1 byte before 1.3.12, 2 bytes from 1.3.12 |

**Install-delete and uninstall-delete:** Name (str); conditions; win; kind
(enum 3).

**Run and uninstall-run:**

| Field | Versions | Type |
|---|---|---|
| Name, Parameters, WorkingDir | all | 3 x str |
| RunOnceId | from 1.3.9 | str |
| StatusMsg | from 2.0.2 | str |
| Verb | from 5.1.13 | str |
| Description | from 2.0.0; ISX | str |
| conditions | section 5 | |
| OnLog | from 7.0.0.1 | str |
| Windows versions | all | win |
| ShowCmd | from 1.3.24 | u32 |
| Wait | all | enum 3 |
| Bitness | from 7.0.0.3 | enum 5 |
| options | from 1.2.3 | flags: 1 byte before 5.1.10, 2 bytes from 5.1.10 |

The 16-bit layouts of icon, ini, registry, delete and run entries were read
in one specimen, which has no registry entries (that layout is Reference).

## 8. Images and helper programs

**Images.** Each image is a bstr: `BM...` (BMP), from 6.5.2 also `89 50 4E 47`
(PNG), or empty.

| Versions | Contents |
|---|---|
| before 2.0.0, not ISX | 1 image |
| 2.0.0 to before 5.6.0, and ISX before 2.0.0 | 2 images: large, small |
| 5.6.0 to before 6.6.0 | 2 lists: large, small |
| 6.6.0 to before 6.7.0 | 4 lists: large, small, both again for dark mode |
| from 6.7.0 | 6 lists: large, small, background, then the same three for dark mode |

A list is an i32 count, then that many images. A count of -1 means "same as the
light one" and is followed by nothing. DECISION: any other negative
count, or one above 1000, means that the layout is wrong; so does an image that is
neither empty, BMP nor PNG.

**Helper programs** follow, each a bstr that starts with `4D 5A` (or is
empty). In this order, each only under its condition:

| Program | Condition |
|---|---|
| decompressor | method bzip2; or Zstandard; or zlib from 4.2.6; or LZMA in exactly 4.1.5 |
| decryptor | flag EncryptionUsed, before 6.4.0 |
| 7-Zip library | the header string SevenZipLibraryName is not empty |

The method is that of section 3.4 (before 4.1.5 by the flag BzipUsed). The
decryptor row is Reference.

DECISION: images and helper programs are not members.

## 9. File locations (second block)

The second block consists of exactly the stated number of these records.

| Field | Versions | Type |
|---|---|---|
| FirstSlice, LastSlice | all | 2 x u32; 2 x u16 in the 16-bit variant. Counted from 1 before 4.0.0, from 0 since |
| **StartOffset** | all | u32; u64 from 6.5.2 |
| **ChunkSuboffset** | from 4.0.1 (before: zero) | u64 |
| **OriginalSize** | all | u32; u64 from 4.0.0 |
| **ChunkCompressedSize** | all | u32; u64 from 4.0.0 |
| **checksum** | all | 4 bytes Adler-32 (u32) before 4.0.1; 4 bytes CRC-32 (u32) before 4.2.0; 16 bytes MD5 before 5.3.9; 20 bytes SHA-1 before 6.4.0; 32 bytes SHA-256 from 6.4.0 |
| time stamp | all | 8 bytes; 4 bytes in the 16-bit variant (README, section 10) |
| file version, high and low half | all | 2 x u32 |
| **flags** | all | below |
| Sign | 6.3.0 to before 6.4.3 | enum 4 |

Flags before 6.4.3:

| Flag | Versions |
|---|---|
| VersionInfoValid | all |
| VersionInfoNotValid | all |
| **BzipUsed** | 2.0.17 to before 4.0.1 |
| **TimeStampInUTC** | from 4.0.10 |
| IsUninstExe | from 4.1.0 |
| **CallInstructionOptimized** | from 4.1.8 |
| Touch | from 4.2.0 |
| **ChunkEncrypted** | from 4.2.2 |
| **ChunkCompressed** | from 4.2.5 |
| SolidBreak | from 5.1.13 |
| Sign, SignOnce | 5.5.7 to before 6.3.0 |

Flags from 6.4.3: VersionInfoValid, **TimeStampInUTC**,
**CallInstructionOptimized**, **ChunkEncrypted**, **ChunkCompressed**.

Size of one record. The second block's length must be the number of
locations times this:

| Versions | Bytes | | Versions | Bytes |
|---|--:|---|---|--:|
| 16-bit variant | 33 | | 5.3.9 to before 6.3.0 | 74 |
| before 4.0.0 | 41 | | 6.3.0 to before 6.4.0 | 75 |
| 4.0.0 to before 4.0.1 | 49 | | 6.4.0 to before 6.4.3 | 87 |
| 4.0.1 to before 4.2.0 | 57 | | 6.4.3 to before 6.5.2 | 85 |
| 4.2.0 to before 5.1.13 | 69 | | from 6.5.2 | 89 |
| 5.1.13 to before 5.3.9 | 70 | | | |

## 10. Check table: sizes without strings

Length in bytes of each record when all its strings are empty (each string
then counts 4 bytes, the size prefix before 1.3.0 also 4), not ISX. "Language" is ANSI /
Unicode. A row holds from its version until the next row. For the header, *s*
is the number of strings and *n* the number of all other bytes, size
prefix included in *n*.

| From | File | Lang. | Dir | Icon | Ini | Reg | Delete | Run | Type | Comp. | Task |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| 16-bit | 36 | | 17 | 39 | 29 | 22 | 17 | 26 | | | |
| 1.12 | 31 | | 17 | 41 | 29 | 30 | 17 | 25 | | | |
| 1.2.0 | 36 | | 17 | 41 | 29 | 30 | 17 | 25 | | | |
| 1.2.3 | 36 | | 17 | 41 | 29 | 30 | 17 | 26 | | | |
| 1.2.10 | 40 | | 17 | 41 | 29 | 30 | 17 | 26 | | | |
| 1.3.0 | 36 | | 13 | 37 | 25 | 26 | 13 | 22 | | | |
| 1.3.9 | 36 | | 13 | 37 | 25 | 26 | 13 | 26 | | | |
| 1.3.12 | 36 | | 13 | 37 | 25 | 27 | 13 | 26 | | | |
| 1.3.15 | 36 | | 13 | 38 | 25 | 27 | 13 | 26 | | | |
| 1.3.19 | 48 | | 25 | 50 | 37 | 39 | 25 | 38 | | | |
| 1.3.24 | 48 | | 25 | 54 | 37 | 39 | 25 | 42 | | | |
| 2.0.0 | 56 | | 33 | 62 | 45 | 47 | 33 | 54 | 33 | 41 | 37 |
| 2.0.1 | 56 | 44 | 33 | 62 | 45 | 47 | 33 | 54 | 33 | 41 | 37 |
| 2.0.2 | 56 | 44 | 33 | 62 | 45 | 47 | 33 | 58 | 33 | 41 | 37 |
| 2.0.7 | 56 | 44 | 33 | 64 | 45 | 47 | 33 | 58 | 33 | 41 | 37 |
| 2.0.11 | 56 | 44 | 37 | 64 | 45 | 47 | 33 | 58 | 33 | 41 | 37 |
| 3.0.5 | 57 | 44 | 37 | 64 | 45 | 47 | 33 | 58 | 33 | 41 | 37 |
| 4.0.0 | 65 | 52 | 41 | 68 | 49 | 51 | 37 | 62 | 41 | 58 | 46 |
| 4.0.1 | 69 | 64 | 45 | 72 | 53 | 55 | 41 | 66 | 45 | 62 | 50 |
| 4.0.3 | 69 | 64 | 45 | 72 | 53 | 55 | 41 | 66 | 46 | 62 | 50 |
| 4.0.11 | 69 | 64 | 49 | 72 | 53 | 59 | 41 | 66 | 46 | 62 | 50 |
| 4.1.0 | 79 | 60 | 55 | 80 | 61 | 65 | 49 | 74 | 46 | 62 | 50 |
| 4.2.2 | 79 | 64 | 55 | 80 | 61 | 65 | 49 | 74 | 46 | 62 | 50 |
| 5.1.10 | 79 | 64 | 55 | 80 | 61 | 65 | 49 | 75 | 46 | 62 | 50 |
| 5.1.13 | 79 | 64 | 55 | 80 | 61 | 65 | 49 | 79 | 46 | 62 | 50 |
| 5.2.3 | 79 | 65 | 55 | 80 | 61 | 65 | 49 | 79 | 46 | 62 | 50 |
| 5.2.5 | 83 | 65 / 65 | 55 | 80 | 61 | 65 | 49 | 79 | 46 | 62 | 50 |
| 5.3.0 | 83 | 65 / 61 | 55 | 80 | 61 | 65 | 49 | 79 | 46 | 62 | 50 |
| 5.3.5 | 83 | 65 / 61 | 55 | 84 | 61 | 65 | 49 | 79 | 46 | 62 | 50 |
| 6.1.0 | 83 | 61 | 55 | 100 | 61 | 65 | 49 | 79 | 46 | 62 | 50 |
| 6.5.0 | 141 | 61 | 55 | 100 | 61 | 65 | 49 | 79 | 46 | 62 | 50 |
| 6.6.0 | 141 | 51 | 55 | 100 | 61 | 65 | 49 | 79 | 46 | 62 | 50 |
| 6.7.0 | 144 | 51 | 55 | 100 | 61 | 65 | 49 | 79 | 46 | 59 | 47 |
| 7.0.0.1 | 144 | 51 | 55 | 100 | 61 | 65 | 49 | 83 | 46 | 59 | 47 |
| 7.0.0.3 | 145 | 51 | 55 | 100 | 61 | 66 | 49 | 84 | 46 | 59 | 47 |

Header (*s*/*n*). For 5.2.5 to 5.6.x the Unicode variant has the same *s*
and an *n* smaller by 32 (no LeadBytes).

| From | *s*/*n* | From | *s*/*n* | From | *s*/*n* | From | *s*/*n* |
|---|--:|---|--:|---|--:|---|--:|
| 1.12 | 7/80 | 4.0.0 | 23/150 | 5.1.13 | 28/178 | 6.4.0.1 | 36/177 |
| 1.2.0 | 7/84 | 4.0.1 | 23/151 | 5.2.1 | 29/186 | 6.4.2 | 37/177 |
| 1.3.0 | 16/69 | 4.0.10 | 23/152 | 5.3.3 | 29/188 | 6.5.0 | 38/133 |
| 1.3.3 | 17/73 | 4.1.0 | 23/156 | 5.3.6 | 29/192 | 6.5.2 | 38/141 |
| 1.3.6 | 19/74 | 4.1.5 | 23/157 | 5.3.8 | 30/192 | 6.6.0 | 38/149 |
| 1.3.14 | 20/74 | 4.1.8 | 23/158 | 5.3.9 | 30/196 | 6.6.1 | 38/150 |
| 1.3.19 | 20/86 | 4.2.0 | 23/170 | 5.3.10 | 30/188 | 6.7.0 | 43/162 |
| 2.0.0 | 20/104 | 4.2.1 | 23/174 | 5.5.0 | 31/192 | 7.0.0.3 | 43/166 |
| 2.0.6 | 20/136 | 4.2.2 | 23/182 | 5.5.6 | 32/192 | 7.1.1 | 42/166 |
| 2.0.7 | 20/137 | 4.2.4 | 27/182 | 5.5.7 | 32/189 | 16-bit | 7/57 |
| 3.0.0 | 21/138 | 5.0.0 | 27/180 | 5.6.1 | 34/189 |  |  |
| 3.0.3 | 21/137 | 5.0.4 | 27/176 | 6.0.0 | 34/167 |  |  |
| 3.0.4 | 21/138 | 5.1.0 | 27/178 | 6.3.0 | 36/166 |  |  |

## 11. Worked example: one header, 1.2.5

First block of a 1.2.5 installer (`mp3robot.exe`, 8465 bytes
decompressed), offsets in the decompressed block:

| Offset | Bytes | Meaning |
|--:|---|---|
| 0 | `C7 00 00 00` | size prefix: 199 bytes follow, the header ends at 203 |
| 4 | `08 00 00 00` `4D 50 33 52 6F 62 6F 74` | AppName `MP3Robot` |
| 16 | `0D 00 00 00` ... | AppVerName `MP3Robot v1.1` |
| 33 | `20 00 00 00` ... | AppCopyright, 32 bytes |
| 69 | `0D 00 00 00` ... | DefaultDirName `{pf}\mp3Robot` |
| 86 | `08 00 00 00` ... | DefaultGroupName |
| 98 | `09 00 00 00` ... | UninstallIconName `Uninstall` |
| 111 | `08 00 00 00` ... | BaseFilename `mp3robot` |
| 123 | `00 00 00 00` | 0 directories |
| 127 | `02 00 00 00` | 2 files |
| 131 | `02 00 00 00` | 2 locations |
| 135 | `04 00 00 00` | 4 icons |
| 139 | 4 x `00 00 00 00` | no ini, registry, install-delete, uninstall-delete entries |
| 155 | `01 00 00 00` | 1 run entry |
| 159 | `00 00 00 00` | 0 uninstall-run entries |
| 163 | 3 x `00 00 00 00` | the three texts are empty |
| 175 | `00 04 00 04 00 00 00 00` | Windows 4.0 / NT 4.0, no upper limit |
| 183 | `00 00 FF 00` | BackColor |
| 187 | `00 80 80 00` | WizardImageBackColor |
| 191 | `00 00 00 00` | password |
| 195 | `00 00 00 00` | ExtraDiskSpaceRequired |
| 199 | `17 3C 08 00` | header flags |
| 203 | `76 1E 00 00` `42 4D` ... | the image, 7798 bytes |
| 8005 | | first file entry |

The two file entries:

| Offset | Bytes | Meaning |
|--:|---|---|
| 8005 | `20 00 00 00` | size prefix 32 |
| 8009 | 12 zero bytes | no source, destination, font |
| 8021 | `00 04 00 04 00 00 00 00` | Windows versions |
| 8029 | `00 00 00 00` | LocationEntry 0 |
| 8033 | `00 00 00 00` | Attributes |
| 8037 | `00` | CopyMode |
| 8038 | `00 00` | file flags |
| 8040 | `01` | FileType 1: the uninstaller |
| 8041 | `32 00 00 00` | size prefix 50 |
| 8045 | `00 00 00 00` | no source name |
| 8049 | `12 00 00 00` `7B 61 70 70 7D 5C 6D 70 33 72 6F 62 6F 74 2E 65 78 65` | `{app}\mp3robot.exe` |
| 8071 | `00 00 00 00` | no font |
| 8075 | `00 04 00 04 00 00 00 00` | Windows versions |
| 8083 | `01 00 00 00` | LocationEntry 1 |
| 8087 | `00 00 00 00` `02` `00 00` `00` | Attributes, CopyMode 2, flags, FileType 0 |

## 12. Worked example: file and location records, 7.2.0

The file entry of `{app}\data\noise.dat` in a self-made 7.2.0 installer, 185
bytes:

| Bytes | Meaning |
|---|---|
| `00 00 00 00` | SourceFilename |
| `28 00 00 00` `7B 00 61 00 70 00 70 00 7D 00 5C 00 64 00 61 00 74 00 61 00 5C 00 6E 00 6F 00 69 00 73 00 65 00 2E 00 64 00 61 00 74 00` | DestName, 40 bytes |
| 2 x `00 00 00 00` | InstallFontName, StrongAssemblyName |
| 6 x `00 00 00 00` | the six conditions |
| 6 x `00 00 00 00` | Excludes to ISSigAllowedKeys |
| 32 zero bytes, `00` | verification |
| `00 00 00 00` `00 00 01 06` `00 01` | minimum version: NT 6.1 service pack 1 |
| 10 zero bytes | only-below version |
| `01 00 00 00` | LocationEntry 1 |
| `01 00 00 00` | Attributes: read-only |
| 8 zero bytes | ExternalSize |
| `FF FF` | no permission entry |
| `00` | Bitness |
| 8 zero bytes | file flags |
| `00` | FileType |

Its location record, 89 bytes, in an installer without compression:

| Bytes | Meaning |
|---|---|
| `00 00 00 00` `00 00 00 00` | first and last slice 0 |
| `3E 5B 01 00 00 00 00 00` | StartOffset 88894: the previous chunk took 4 + 88890 bytes |
| 8 zero bytes | ChunkSuboffset |
| `20 D6 13 00 00 00 00 00` | OriginalSize 1300000 |
| `20 D6 13 00 00 00 00 00` | ChunkCompressedSize 1300000 |
| `A2 D4 4C E2 23 38 DD E0 A8 40 53 FA 42 8B DE 94 AF A8 2B 9F 79 1D 48 AC A3 EB A1 FF 2B 8B 95 3C` | SHA-256 |
| `00 89 B8 6D E8 97 DD 01` | time stamp |
| `00 00 00 00` `00 00 00 00` | no file version |
| `02` | flags: TimeStampInUTC. ChunkCompressed is clear: stored |

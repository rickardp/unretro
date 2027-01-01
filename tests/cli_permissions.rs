//! `--preserve-*` in the command-line tool, on files their mode makes read-only.
#![cfg(all(unix, feature = "std", feature = "full"))]

use std::io::{Cursor, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Output;

use tempfile::TempDir;

struct Member<'a> {
    name: &'a str,
    data: &'a [u8],
    mode: u32,
}

fn member<'a>(name: &'a str, data: &'a [u8], mode: u32) -> Member<'a> {
    Member { name, data, mode }
}

fn zip(members: &[Member]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for member in members {
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .unix_permissions(member.mode & 0o777);
        writer.start_file(member.name, options).unwrap();
        writer.write_all(member.data).unwrap();
    }
    let mut bytes = writer.finish().unwrap().into_inner();
    // The writer drops the special bits; put them in the central directory.
    let mut at = 0;
    for member in members {
        at += bytes[at..]
            .windows(4)
            .position(|w| w == b"PK\x01\x02")
            .unwrap();
        let attributes = (0o100_000 | member.mode) << 16;
        bytes[at + 38..at + 42].copy_from_slice(&attributes.to_le_bytes());
        at += 46;
    }
    bytes
}

fn tar(members: &[Member]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for member in members {
        let mut header = tar::Header::new_ustar();
        header.set_size(member.data.len() as u64);
        header.set_mode(member.mode);
        builder
            .append_data(&mut header, member.name, member.data)
            .unwrap();
    }
    builder.into_inner().unwrap()
}

/// Finder info with a type and creator, and a resource fork.
fn apple_double(fork: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(0x0005_1607_u32.to_be_bytes());
    out.extend(0x0002_0000_u32.to_be_bytes());
    out.extend([0; 16]);
    out.extend(2_u16.to_be_bytes());
    for (id, offset, length) in [(9_u32, 50_u32, 32_u32), (2, 82, fork.len() as u32)] {
        for field in [id, offset, length] {
            out.extend(field.to_be_bytes());
        }
    }
    out.extend(b"APPLttxt");
    out.extend([0; 24]);
    out.extend(fork);
    out
}

/// One `CODE` resource; an empty map would be taken as no fork.
fn resource_fork() -> Vec<u8> {
    let mut fork = Vec::new();
    for field in [256_u32, 262, 6, 50] {
        fork.extend(field.to_be_bytes());
    }
    fork.resize(256, 0);
    fork.extend(2_u32.to_be_bytes());
    fork.extend([0x4e, 0x75]);
    fork.extend([0; 24]);
    for field in [28_u16, 50, 0] {
        fork.extend(field.to_be_bytes());
    }
    fork.extend(b"CODE");
    for field in [0_u16, 10, 1, 0xffff, 0, 0, 0, 0] {
        fork.extend(field.to_be_bytes());
    }
    fork
}

fn extract(dir: &Path, name: &str, option: &str) -> Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_unretro"))
        .args(["xf", name, "-C", "out", option])
        .current_dir(dir)
        .output()
        .unwrap()
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

/// Readable again, to check the contents.
fn contents(path: &Path) -> Vec<u8> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::read(path).unwrap()
}

fn archives(members: &[Member]) -> [(&'static str, Vec<u8>); 2] {
    [("a.zip", zip(members)), ("a.tar", tar(members))]
}

#[test]
fn read_only_files_get_their_data_and_fork_before_their_mode() {
    let fork = resource_fork();
    let double = apple_double(&fork);
    for wanted in [0o444, 0o000, 0o4555, 0o644] {
        // Native forks need macOS; elsewhere writing one is an error.
        for with_fork in [false, true] {
            if with_fork && !cfg!(target_os = "macos") {
                continue;
            }
            // TAR has the AppleDouble file first, as macOS writes it.
            let mut in_zip = vec![member("first", b"1", 0o600), member("app", b"data", wanted)];
            let mut in_tar = vec![member("first", b"1", 0o600)];
            if with_fork {
                in_zip.push(member("__MACOSX/._app", &double, 0o644));
                in_tar.push(member("._app", &double, 0o644));
            }
            in_tar.push(member("app", b"data", wanted));
            for members in [&mut in_zip, &mut in_tar] {
                members.push(member("zlast", b"2", 0o755));
            }

            for (name, bytes) in [("a.zip", zip(&in_zip)), ("a.tar", tar(&in_tar))] {
                let label = format!("{name} {wanted:o} fork={with_fork}");
                let dir = TempDir::new().unwrap();
                std::fs::write(dir.path().join(name), bytes).unwrap();
                let option = if cfg!(target_os = "macos") {
                    "--preserve-all"
                } else {
                    "--preserve-permissions"
                };
                let output = extract(dir.path(), name, option);
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert!(output.status.success(), "{label}: {stderr}");
                assert_eq!(stderr, "", "{label}");

                let out = dir.path().join("out");
                assert_eq!(mode(&out.join("first")), 0o600, "{label}");
                assert_eq!(mode(&out.join("app")), wanted & 0o777, "{label}");
                assert_eq!(mode(&out.join("zlast")), 0o755, "{label}");
                assert_eq!(contents(&out.join("app")), b"data", "{label}");
                assert_eq!(contents(&out.join("zlast")), b"2", "{label}");
                #[cfg(target_os = "macos")]
                if with_fork {
                    let native = out.join("app/..namedfork/rsrc");
                    assert_eq!(std::fs::read(native).unwrap(), fork, "{label}");
                    let info = xattr::get(out.join("app"), "com.apple.FinderInfo").unwrap();
                    assert_eq!(&info.unwrap()[..8], b"APPLttxt", "{label}");
                }
            }
        }
    }
}

#[test]
fn a_later_failure_leaves_no_file_without_its_mode() {
    for (name, bytes) in archives(&[
        member("app", b"data", 0o444),
        member("blocked", b"x", 0o644),
        member("zlast", b"2", 0o644),
    ]) {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(name), bytes).unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        std::os::unix::fs::symlink("../outside", out.join("blocked")).unwrap();
        let output = extract(dir.path(), name, "--preserve-permissions");
        assert_eq!(output.status.code(), Some(1), "{name}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("out/blocked: "), "{name}: {stderr}");
        assert_eq!(mode(&out.join("app")), 0o444, "{name}");
        assert!(!out.join("zlast").exists(), "{name}");
    }
}

#[test]
fn a_second_extraction_names_the_read_only_file_and_keeps_it() {
    for (name, bytes) in archives(&[member("app", b"data", 0o444)]) {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(name), bytes).unwrap();
        assert!(
            extract(dir.path(), name, "--preserve-permissions")
                .status
                .success()
        );
        let app = dir.path().join("out/app");
        // Root can write to read-only files.
        if std::fs::OpenOptions::new().write(true).open(&app).is_ok() {
            return;
        }
        let output = extract(dir.path(), name, "--preserve-permissions");
        assert_eq!(output.status.code(), Some(1), "{name}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("out/app: "), "{name}: {stderr}");
        assert_eq!(mode(&app), 0o444, "{name}");
        assert_eq!(contents(&app), b"data", "{name}");
    }
}

#[test]
fn many_read_only_files_need_few_descriptors() {
    let names: Vec<String> = (0..20_000).map(|n| format!("d{}/{n}", n % 50)).collect();
    let members: Vec<Member> = names.iter().map(|n| member(n, b"x", 0o444)).collect();
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("a.tar"), tar(&members)).unwrap();
    let output = std::process::Command::new("sh")
        .args(["-c", "ulimit -n 256 && exec \"$@\"", "sh"])
        .arg(env!("CARGO_BIN_EXE_unretro"))
        .args(["xf", "a.tar", "-C", "out", "--preserve-permissions"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(stderr, "");
    for name in &names {
        assert_eq!(mode(&dir.path().join("out").join(name)), 0o444, "{name}");
    }
}

/// The data is an archive, which is extracted to a folder with its name.
#[test]
fn the_fork_of_an_opened_archive_is_left_out_with_a_warning() {
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let archive = std::fs::read(testdata.join("diskdoubler/dda.dd")).unwrap();
    let fork = resource_fork();
    // MacBinary I.
    let mut file = vec![0u8; 128];
    file[1] = 5;
    file[2..7].copy_from_slice(b"a.sea");
    file[65..73].copy_from_slice(b"DDARDDEX");
    file[83..87].copy_from_slice(&(archive.len() as u32).to_be_bytes());
    file[87..91].copy_from_slice(&(fork.len() as u32).to_be_bytes());
    for data in [&archive, &fork] {
        file.extend_from_slice(data);
        file.resize(file.len().next_multiple_of(128), 0);
    }
    let folder = TempDir::new().unwrap();
    let archive = zip(&[member("a.bin", &file, 0o644), member("z", b"last", 0o644)]);
    std::fs::write(folder.path().join("x.zip"), archive).unwrap();
    let options: &[&str] = if cfg!(target_os = "macos") {
        &["--preserve-resource-fork", "--preserve-all"]
    } else {
        // The fork inside the archive cannot be written elsewhere.
        &[]
    };
    for option in options {
        let output = extract(folder.path(), "x.zip", option);
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{errors}");
        assert!(
            errors.contains("resource fork of 'a.bin/a.sea'"),
            "{errors}"
        );
        let out = folder.path().join("out");
        assert_eq!(contents(&out.join("a.bin/a.sea/a")), b"Testing 123\r");
        assert_eq!(contents(&out.join("z")), b"last");
    }
}

#[test]
fn names_that_differ_in_case_do_not_overwrite_each_other() {
    let folder = TempDir::new().unwrap();
    let members = [
        member("d/README.txt", b"upper", 0o444),
        member("D/readme.txt", b"lower", 0o644),
        member("d/Readme.txt", b"mixed", 0o644),
        member("d/other", b"other", 0o644),
    ];
    let mut wanted: Vec<_> = members.iter().map(|m| (m.data.to_vec(), m.mode)).collect();
    wanted.sort();
    for (name, bytes) in archives(&members) {
        std::fs::write(folder.path().join(name), bytes).unwrap();
        // Files of an earlier extraction are replaced.
        for _ in 0..2 {
            let output = extract(folder.path(), name, "--preserve-permissions");
            let errors = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{errors}");
            let mut found = Vec::new();
            for dir in std::fs::read_dir(folder.path().join("out")).unwrap() {
                for file in std::fs::read_dir(dir.unwrap().path()).unwrap() {
                    let path = file.unwrap().path();
                    let mode = mode(&path);
                    found.push((contents(&path), mode));
                }
            }
            found.sort();
            assert_eq!(found, wanted, "{name}");
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn forks_go_to_the_file_they_belong_to() {
    let fork = |last: u8| {
        let mut fork = resource_fork();
        fork[260] = last;
        fork
    };
    let (first, second) = (fork(1), fork(2));
    let (double_1, double_2) = (apple_double(&first), apple_double(&second));
    let folder = TempDir::new().unwrap();
    let archive = tar(&[
        member("README", b"upper", 0o644),
        member("._README", &double_1, 0o644),
        member("readme", b"lower", 0o644),
        member("._readme", &double_2, 0o644),
    ]);
    std::fs::write(folder.path().join("a.tar"), archive).unwrap();
    std::fs::write(folder.path().join("probe"), b"").unwrap();
    let one_case = folder.path().join("PROBE").exists();
    let output = extract(folder.path(), "a.tar", "--preserve-resource-fork");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    let out = folder.path().join("out");
    let other = if one_case { "readme.2" } else { "readme" };
    for (name, data, fork) in [("README", b"upper", first), (other, b"lower", second)] {
        assert_eq!(contents(&out.join(name)), data);
        let path = out.join(name).join("..namedfork/rsrc");
        assert_eq!(std::fs::read(path).unwrap(), fork);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn only_a_container_extracted_whole_gets_its_fork() {
    let fork = resource_fork();
    let double = apple_double(&fork);
    let testdata = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let broken = std::fs::read(testdata.join("7z/encrypted-headers.7z")).unwrap();
    let (empty, inner) = (zip(&[]), zip(&[member("text", b"text", 0o644)]));
    let archive = tar(&[
        member("plain", b"data", 0o644),
        member("._plain", &double, 0o644),
        member("empty.zip", &empty, 0o644),
        member("._empty.zip", &double, 0o644),
        member("in.zip", &inner, 0o644),
        member("._in.zip", &double, 0o644),
        member("broken.7z", &broken, 0o644),
        member("._broken.7z", &double, 0o644),
    ]);
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("a.tar"), archive).unwrap();
    let output = extract(folder.path(), "a.tar", "--preserve-resource-fork");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");

    let out = folder.path().join("out");
    for (name, data) in [("plain", &b"data"[..]), ("broken.7z", &broken)] {
        assert_eq!(contents(&out.join(name)), data);
        let path = out.join(name).join("..namedfork/rsrc");
        assert_eq!(std::fs::read(path).unwrap(), fork, "{name}");
    }
    assert!(!out.join("empty.zip").exists());
    assert_eq!(contents(&out.join("in.zip/text")), b"text");
    for name in ["empty.zip", "in.zip"] {
        let message = format!("resource fork of '{name}' not written");
        assert!(errors.contains(&message), "{errors}");
    }

    // The name of a container that is the target is no part of the paths.
    std::fs::remove_dir_all(&out).unwrap();
    let output = extract(folder.path(), "a.tar/in.zip", "--preserve-resource-fork");
    assert!(output.status.success());
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);
}

#[test]
fn a_container_that_makes_way_keeps_its_mode() {
    let broken = [b"Rar!\x1a\x07\x01\x00".as_slice(), &[0x55; 60]].concat();
    for (name, archive) in archives(&[
        member("x.rar", &broken, 0o444),
        member("x.rar/file", b"file", 0o644),
    ]) {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(name), archive).unwrap();
        let output = extract(dir.path(), name, "--preserve-permissions");
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.starts_with(b"Warning: traversal"));
        let moved = dir.path().join("out/x.2.rar");
        assert_eq!(mode(&moved), 0o444);
        assert_eq!(contents(&moved), broken);
        assert_eq!(contents(&dir.path().join("out/x.rar/file")), b"file");
    }
}

#[test]
fn a_file_with_only_a_fork_counts_as_read() {
    let sidecar = apple_double(&resource_fork());
    let mut inner = zip(&[
        member("app", b"", 0o644),
        member("._app", &sidecar, 0o644),
        member("lost", b"to be damaged", 0o644),
    ]);
    let at = inner.windows(5).position(|it| it == b"to be").unwrap();
    inner[at] ^= 1;
    let archive = zip(&[member("x.zip", &inner, 0o644)]);
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("a.zip"), archive).unwrap();
    let output = extract(dir.path(), "a.zip", "--verbose");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"out/x.zip/app\n");
}

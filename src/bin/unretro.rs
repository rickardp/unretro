//! Command-line interface for `unretro`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::env;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

#[path = "../fs_access.rs"]
mod fs_access;

use unretro::cli::{TreeOptions, print_tree_with_options};
use unretro::{EntryType, VisitReport, parse_virtual_path, sanitize_path_component};

#[derive(Default)]
struct ExtractOptions {
    verbose: bool,
    output_dir: Option<String>,
    strip_components: usize,
    exec_command: Option<String>,
    preserve_permissions: bool,
    preserve_resource_fork: bool,
    preserve_attributes: bool,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum ListFormat {
    #[default]
    Tree,
    Tsv,
    Json,
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();

    if args.len() < 2 {
        print_usage(&args[0]);
        return ExitCode::from(1);
    }

    // Parse tar-style arguments
    // tar semantics: flags like -f and -C consume the NEXT argument immediately
    // So "xvf archive.tar -C /tmp" is correct, not "xvf -C /tmp archive.tar"
    let mut list_format: Option<ListFormat> = None;
    let mut extract = false;
    let mut verbose = false;
    let mut numeric = false;
    let mut output_dir: Option<String> = None;
    let mut strip_components: usize = 0;
    let mut exec_command: Option<String> = None;
    let mut file_path: Option<String> = None;
    let mut preserve_permissions = false;
    let mut preserve_resource_fork = false;
    let mut preserve_attributes = false;

    let mut i = 1;
    while i < args.len() {
        let arg = &args[i];

        // Handle --help first
        if arg == "--help" || arg == "-h" || arg == "-?" {
            print_usage(&args[0]);
            return ExitCode::SUCCESS;
        }

        // Handle long options first
        if arg == "--numeric" {
            numeric = true;
            i += 1;
            continue;
        }

        if arg == "--list" {
            list_format = Some(ListFormat::Tree);
            i += 1;
            continue;
        }

        if let Some(format) = arg.strip_prefix("--list=") {
            list_format = Some(match format.to_lowercase().as_str() {
                "tree" => ListFormat::Tree,
                "tsv" => ListFormat::Tsv,
                "json" => ListFormat::Json,
                _ => {
                    eprintln!(
                        "Error: Unknown list format '{}'. Valid formats: tree, tsv, json",
                        format
                    );
                    return ExitCode::from(1);
                }
            });
            i += 1;
            continue;
        }

        if arg == "--extract" {
            extract = true;
            i += 1;
            continue;
        }

        if arg == "--verbose" {
            verbose = true;
            i += 1;
            continue;
        }

        if arg == "--file" {
            if i + 1 < args.len() {
                file_path = Some(args[i + 1].clone());
                i += 2;
            } else {
                eprintln!("Error: --file requires an argument");
                return ExitCode::from(1);
            }
            continue;
        }

        if let Some(val) = arg.strip_prefix("--file=") {
            file_path = Some(val.to_string());
            i += 1;
            continue;
        }

        if arg == "--directory" {
            if i + 1 < args.len() {
                output_dir = Some(args[i + 1].clone());
                i += 2;
            } else {
                eprintln!("Error: --directory requires an argument");
                return ExitCode::from(1);
            }
            continue;
        }

        if let Some(val) = arg.strip_prefix("--directory=") {
            output_dir = Some(val.to_string());
            i += 1;
            continue;
        }

        if arg.starts_with("--strip-components=") {
            if let Some(val) = arg.strip_prefix("--strip-components=") {
                strip_components = val.parse().unwrap_or(0);
            }
            i += 1;
            continue;
        }

        if arg == "--strip-components" {
            if i + 1 < args.len() {
                strip_components = args[i + 1].parse().unwrap_or(0);
                i += 2;
            } else {
                eprintln!("Error: --strip-components requires an argument");
                return ExitCode::from(1);
            }
            continue;
        }

        if arg == "--exec" {
            if i + 1 < args.len() {
                exec_command = Some(args[i + 1].clone());
                i += 2;
            } else {
                eprintln!("Error: --exec requires an argument");
                return ExitCode::from(1);
            }
            continue;
        }

        if let Some(val) = arg.strip_prefix("--exec=") {
            exec_command = Some(val.to_string());
            i += 1;
            continue;
        }

        // Handle --preserve-* options
        if arg == "--preserve-permissions" {
            preserve_permissions = true;
            i += 1;
            continue;
        }

        if arg == "--preserve-resource-fork" {
            preserve_resource_fork = true;
            i += 1;
            continue;
        }

        if arg == "--preserve-attributes" {
            preserve_attributes = true;
            i += 1;
            continue;
        }

        if arg == "--preserve-all" {
            preserve_permissions = true;
            preserve_resource_fork = true;
            preserve_attributes = true;
            i += 1;
            continue;
        }

        // Handle standalone -C option (after file has been set)
        if arg == "-C" {
            if i + 1 < args.len() {
                output_dir = Some(args[i + 1].clone());
                i += 2;
            } else {
                eprintln!("Error: -C requires an argument");
                return ExitCode::from(1);
            }
            continue;
        }

        // Handle tar-style flags (with or without leading dash)
        let is_flag_block = if arg.starts_with('-') && !arg.starts_with("--") {
            true
        } else if !arg.starts_with('-') && file_path.is_none() {
            // Could be "tvf" style without dash, or the file path
            // It's flags if ALL chars are valid flag chars and it's at the start
            arg.chars().all(|c| "txvfC".contains(c))
                && (i == 1 || args.iter().take(i).any(|a| a == "--numeric"))
        } else {
            false
        };

        if is_flag_block {
            let flags = arg.strip_prefix('-').unwrap_or(arg);
            let mut chars = flags.chars().peekable();

            while let Some(c) = chars.next() {
                match c {
                    't' => list_format = Some(ListFormat::Tree),
                    'x' => extract = true,
                    'v' => verbose = true,
                    'f' => {
                        // -f consumes the next argument as the file
                        // If there are more chars in this block, that's an error (like tar)
                        if chars.peek().is_some() {
                            // Remaining chars after f - in tar this would try to open a file
                            // named with remaining chars, but we'll be stricter
                            eprintln!("Error: -f must be followed by filename");
                            return ExitCode::from(1);
                        }
                        i += 1;
                        if i < args.len() {
                            file_path = Some(args[i].clone());
                        } else {
                            eprintln!("Error: -f requires an argument");
                            return ExitCode::from(1);
                        }
                    }
                    'C' => {
                        // -C consumes the next argument as the directory
                        if chars.peek().is_some() {
                            eprintln!("Error: -C must be followed by directory");
                            return ExitCode::from(1);
                        }
                        i += 1;
                        if i < args.len() {
                            output_dir = Some(args[i].clone());
                        } else {
                            eprintln!("Error: -C requires an argument");
                            return ExitCode::from(1);
                        }
                    }
                    _ => {
                        eprintln!("Unknown option: {}", c);
                        return ExitCode::from(1);
                    }
                }
            }
        } else if file_path.is_none() {
            // Not a flag block and no file yet - this is the file
            file_path = Some(arg.clone());
        } else {
            // Already have a file, this is an extra argument (could be pattern, ignored for now)
            eprintln!("Warning: ignoring extra argument: {}", arg);
        }

        i += 1;
    }

    // Get the file path
    let file_path = match file_path {
        Some(p) => p,
        None => {
            eprintln!("Error: No file specified");
            print_usage(&args[0]);
            return ExitCode::from(1);
        }
    };

    // Validate we have an action
    // --exec implies extraction mode (pipes to command instead of writing files)
    if exec_command.is_some() {
        extract = true;
    }
    if list_format.is_none() && !extract {
        eprintln!("Error: Must specify -t (list) or -x (extract)");
        print_usage(&args[0]);
        return ExitCode::from(1);
    }

    // Execute the action
    let mut unwritten = 0;
    let result_report = if let Some(format) = list_format {
        match format {
            ListFormat::Tree => {
                let opts = TreeOptions {
                    numeric_identifiers: numeric,
                };
                print_tree_with_options(&file_path, opts)
            }
            ListFormat::Tsv => print_list_tsv(&file_path, numeric),
            ListFormat::Json => print_list_json(&file_path, numeric),
        }
    } else if extract {
        let options = ExtractOptions {
            verbose,
            output_dir,
            strip_components,
            exec_command,
            preserve_permissions,
            preserve_resource_fork,
            preserve_attributes,
        };
        extract_files(&file_path, options, &mut unwritten)
    } else {
        unreachable!("validated above: one action must be selected");
    };

    match result_report {
        Ok(report) => {
            if let Err(err) = handle_cli_report(&report, verbose) {
                eprintln!("Error: {}", err);
                return ExitCode::from(1);
            }
            if unwritten > 0 {
                eprintln!("Error: {unwritten} item(s) not written");
                return ExitCode::from(1);
            }
        }
        Err(err) => {
            eprintln!("Error: {}", err);
            return ExitCode::from(1);
        }
    }

    ExitCode::SUCCESS
}

// `unwritten` counts what could not be created under its name.
fn extract_files(
    path: &str,
    options: ExtractOptions,
    unwritten: &mut usize,
) -> Result<VisitReport, Box<dyn std::error::Error>> {
    use std::fs;
    use unretro::attributes;
    use unretro::{Loader, VisitAction};

    // Parse path to get the archive path and internal (virtual) path
    let parsed = parse_virtual_path(path);

    // Build the full virtual path that was requested
    let mut full_virtual_path = match &parsed.internal_path {
        Some(internal) => format!("{}/{}", parsed.archive_path, internal),
        // A directory may be named with a trailing slash; entry paths have none.
        None => match parsed.archive_path.trim_end_matches('/') {
            "" => parsed.archive_path.clone(),
            trimmed => trimmed.to_string(),
        },
    };
    let target_is_root = parsed.internal_path.is_none();
    // A file with no data fork is fork-only when it has a native resource fork.
    let root_has_empty_data_fork =
        fs::metadata(&parsed.archive_path).is_ok_and(|meta| meta.is_file() && meta.len() == 0);
    let mut root_fork_is_target = false;

    // Output directory: -C path or current directory.
    let output_root = options
        .output_dir
        .clone()
        .unwrap_or_else(|| ".".to_string());
    let output_root_path = PathBuf::from(&output_root);
    let output_directory = if options.exec_command.is_none() {
        fs::create_dir_all(&output_root_path)?;
        Some(fs_access::ConfinedDir::open(&output_root_path)?)
    } else {
        None
    };

    let mut names = OutputNames::new(&output_root_path);
    let mut nonfatal_warnings: Vec<String> = Vec::new();
    let mut read_only = ReadOnlyFiles::default();
    let mut opened_containers: HashSet<String> = HashSet::new();

    // Use from_virtual_path which handles prefix filtering automatically.
    // `All` rather than `Leaves`: raw resource forks and fork-only files are
    // containers, and must be written or skipped whole instead of descended.
    let extraction_result = Loader::from_virtual_path(path)
        .omitting_wrapped_archives()
        .revisiting_unread_containers()
        .visit_with_report(EntryType::All, |entry| {
            // A fork-only file named as the archive has no owner to attach its
            // fork to, so the fork becomes the target and its resources are
            // extracted.
            if target_is_root
                && entry.is_root_resource_fork()
                && (entry.container_format == Some(unretro::ContainerFormat::ResourceFork)
                    || root_has_empty_data_fork)
                && entry.path.strip_suffix("/..namedfork/rsrc") == Some(full_virtual_path.as_str())
            {
                full_virtual_path = entry.path.to_string();
                root_fork_is_target = true;
                return Ok(VisitAction::Continue);
            }

            // One that could not be read is written as the file it is.
            let is_unread = entry.is_unread_container();
            let is_container = entry.container_format.is_some() && !is_unread;
            let is_target = entry.path == full_virtual_path;
            let below_target = below_target_path(entry.path, &full_virtual_path).is_some();
            // --exec gets the individual resources instead.
            let is_fork_file = options.exec_command.is_none()
                && (is_target || below_target)
                && !is_unread
                && is_fork_only_file(entry);
            // These give a folder, which can have no fork.
            if options.preserve_resource_fork && (is_target || below_target) {
                if is_container && !is_fork_file {
                    opened_containers.insert(entry.path.to_string());
                } else {
                    opened_containers.remove(entry.path);
                }
            }
            // Ancestors of the target (and the target, if a container) are only
            // descended into.
            if !below_target && !(is_target && (!is_container || is_fork_file)) {
                return Ok(VisitAction::Continue);
            }

            // Compute the relative path
            //
            // The stripping logic depends on whether we're extracting:
            // 1. An entire archive (internal_path=None): strip archive_path
            // 2. A container inside an archive: strip full path to container
            // 3. A single file: strip path to parent directory, keep filename
            //
            // We determine case 3 when entry.path exactly equals full_virtual_path
            // (meaning the virtual path pointed to this exact file, not a container)
            let rel_path = path_from_target(entry.path, &full_virtual_path).unwrap_or(entry.path);

            // Skip if this is exactly the prefix (the container itself, not its contents)
            if rel_path.is_empty() {
                return Ok(VisitAction::Continue);
            }

            // Apply --strip-components
            let stripped_path = strip_path_components(rel_path, options.strip_components);

            // Skip if everything was stripped
            if stripped_path.is_empty() {
                return Ok(VisitAction::Continue);
            }

            // If --exec is set, pipe entry data to command instead of writing files.
            if let Some(ref cmd) = options.exec_command {
                if is_container {
                    return Ok(VisitAction::Continue);
                }
                let sanitized_exec_path = match normalize_output_relative_path(&stripped_path) {
                    Ok(path) => path,
                    Err(reason) => {
                        nonfatal_warnings.push(format!(
                            "skipped unsafe entry path '{}': {}",
                            stripped_path, reason
                        ));
                        return Ok(VisitAction::Continue);
                    }
                };
                let escaped_rel_path = shell_escape_single_quoted(&sanitized_exec_path);
                let expanded_cmd = cmd.replace("{}", &escaped_rel_path);

                if options.verbose {
                    println!("exec: {} < {}", expanded_cmd, sanitized_exec_path);
                }

                match run_exec_command(&expanded_cmd, entry.data) {
                    Ok(()) => {}
                    Err(err) => {
                        nonfatal_warnings.push(format!(
                            "exec failed for '{}': {}",
                            sanitized_exec_path, err
                        ));
                    }
                }
                return Ok(VisitAction::Continue);
            }

            // Check if this is a resource fork entry
            // Resource forks have paths like "file/..namedfork/rsrc" or "file/..namedfork/rsrc/TYPE/id"
            // Note: stripped_path might be just "..namedfork/rsrc" (without leading /)
            let is_resource_fork = stripped_path.contains("..namedfork/rsrc");

            // If this is a resource fork entry, we may handle it specially
            if is_resource_fork {
                // The raw resource fork is at "file/..namedfork/rsrc" or just "..namedfork/rsrc"
                // (not /TYPE/id subpaths which have content after rsrc)
                let is_raw_resource_fork = stripped_path.ends_with("/..namedfork/rsrc")
                    || stripped_path == "..namedfork/rsrc";

                if is_raw_resource_fork && options.preserve_resource_fork {
                    // Extract the base file path (remove /..namedfork/rsrc suffix)
                    let base_path = if stripped_path == "..namedfork/rsrc" {
                        // The data fork file is at the same level - we need to look at rel_path
                        // to get the actual filename. The parent container gave us this rsrc entry.
                        // Use entry.path to find the data fork file path.
                        let data_file = &entry.path[..entry
                            .path
                            .rfind("/..namedfork/rsrc")
                            .unwrap_or(entry.path.len())];
                        Path::new(data_file)
                            .file_name()
                            .and_then(|f| f.to_str())
                            .unwrap_or("")
                    } else {
                        stripped_path
                            .strip_suffix("/..namedfork/rsrc")
                            .unwrap_or(&stripped_path)
                    };

                    // Skip if base_path is empty
                    if base_path.is_empty() {
                        return Ok(VisitAction::Continue);
                    }

                    // The fork of the archive itself has no extracted owner either.
                    let is_opened = entry.is_root_resource_fork()
                        || entry
                            .path
                            .strip_suffix("/..namedfork/rsrc")
                            .is_some_and(|owner| opened_containers.contains(owner));
                    if is_opened {
                        nonfatal_warnings.push(format!(
                            "resource fork of '{base_path}' not written: \
                             only its contents were extracted"
                        ));
                        return Ok(VisitAction::Handled);
                    }

                    let sanitized_base = match normalize_output_relative_path(base_path) {
                        Ok(path) => path,
                        Err(reason) => {
                            *unwritten += 1;
                            nonfatal_warnings.push(format!(
                                "skipped unsafe resource fork path '{}': {}",
                                base_path, reason
                            ));
                            return Ok(VisitAction::Handled);
                        }
                    };
                    let sanitized_base = names.for_fork(&sanitized_base);
                    let out_base_path = output_root_path.join(&sanitized_base);
                    if !out_base_path.starts_with(&output_root_path) {
                        *unwritten += 1;
                        nonfatal_warnings.push(format!(
                            "skipped unsafe resource fork path '{}': resolved outside output root",
                            base_path
                        ));
                        return Ok(VisitAction::Handled);
                    }

                    // Try to write resource fork
                    let created = names.create(
                        output_directory.as_ref().unwrap(),
                        &mut read_only,
                        &sanitized_base,
                        false,
                    );
                    let base_file = match created {
                        Ok(file) => file,
                        Err(e) if is_path_error(&e, &out_base_path) => {
                            *unwritten += 1;
                            nonfatal_warnings
                                .push(format!("resource fork of '{base_path}' not written: {e}"));
                            return Ok(VisitAction::Handled);
                        }
                        Err(e) => return Err(at_path(&out_base_path, &e).into()),
                    };
                    names.written(sanitized_base, &base_file)?;
                    match attributes::write_resource_fork_file(&base_file, entry.data) {
                        Ok(()) => {
                            if options.verbose {
                                println!("{}/..namedfork/rsrc", out_base_path.display());
                            }
                        }
                        Err(e) => {
                            // --preserve-resource-fork fails on unsupported filesystems
                            return Err(unretro::Error::invalid_format(format!(
                                "{}: {}",
                                out_base_path.display(),
                                e
                            )));
                        }
                    }

                    // Return Handled to prevent recursion into the resource fork
                    // (we wrote the raw data, don't also extract individual resources)
                    return Ok(VisitAction::Handled);
                }

                // Without --preserve-resource-fork the fork is skipped: its
                // resources would need the owning file's path as a directory.
                if is_raw_resource_fork {
                    return Ok(VisitAction::Handled);
                }
            }

            // Other containers are not written; their contents are. One that
            // turns out to be unreadable is visited again.
            if is_container && !is_fork_file {
                return Ok(VisitAction::Continue);
            }

            let sanitized = match normalize_output_relative_path(&stripped_path) {
                Ok(path) => path,
                Err(reason) => {
                    *unwritten += 1;
                    nonfatal_warnings.push(format!(
                        "skipped unsafe entry path '{}': {}",
                        stripped_path, reason
                    ));
                    return Ok(VisitAction::Continue);
                }
            };

            let unique_path = names.for_data(&sanitized, is_unread);

            // Build full output path
            let out_path = output_root_path.join(&unique_path);
            if !out_path.starts_with(&output_root_path) {
                *unwritten += 1;
                nonfatal_warnings.push(format!(
                    "skipped unsafe entry path '{}': resolved outside output root",
                    stripped_path
                ));
                return Ok(VisitAction::Continue);
            }

            let created = names.create(
                output_directory.as_ref().unwrap(),
                &mut read_only,
                &unique_path,
                true,
            );
            let mut output_file = match created {
                Ok(file) => file,
                Err(e) if is_path_error(&e, &out_path) => {
                    *unwritten += 1;
                    nonfatal_warnings.push(format!("'{unique_path}' not written: {e}"));
                    return Ok(VisitAction::Continue);
                }
                Err(e) => return Err(at_path(&out_path, &e).into()),
            };
            names.written(unique_path.clone(), &output_file)?;
            if is_unread {
                names.may_move(&sanitized, &unique_path, &output_file)?;
            }
            output_file.write_all(entry.data)?;

            // Preserve Finder attributes (type/creator codes)
            #[cfg(feature = "macintosh")]
            if options.preserve_attributes {
                if let Some(metadata) = &entry.metadata {
                    if let (Some(type_code), Some(creator_code)) =
                        (metadata.type_code, metadata.creator_code)
                    {
                        if let Err(e) = attributes::set_finder_info_file(
                            &output_file,
                            &type_code,
                            &creator_code,
                        ) {
                            eprintln!("Warning: {}: {}", out_path.display(), e);
                        }
                    }
                }
            }

            if options.preserve_attributes {
                let list = entry
                    .metadata
                    .and_then(|m| m.extended_attributes.as_deref())
                    .unwrap_or_default();
                let failures: Vec<String> = list
                    .iter()
                    .filter_map(|a| {
                        attributes::set_extended_attribute_file(&output_file, &a.name, &a.value)
                            .err()
                            .map(|e| format!("'{}': {e}", a.name.escape_debug()))
                    })
                    .collect();
                if let Some(first) = failures.first() {
                    nonfatal_warnings.push(format!(
                        "{}: {} extended attribute(s) not stored, first: {first}",
                        out_path.display(),
                        failures.len()
                    ));
                }
            }

            // Preserve Unix permissions
            if options.preserve_permissions {
                if let Some(mode) = entry.metadata.as_ref().and_then(|m| m.mode.as_deref()) {
                    if let Err(e) = read_only.set_mode(&output_file, &unique_path, mode) {
                        eprintln!("Warning: {}: {}", out_path.display(), e);
                    }
                }
            }

            if options.verbose {
                println!("{}", out_path.display());
            }

            Ok(if is_fork_file {
                VisitAction::Handled
            } else {
                VisitAction::Continue
            })
        });

    // Also when a later entry failed.
    if let Some(output_directory) = &output_directory {
        read_only.finish(output_directory, &output_root_path);
    }
    if extraction_result.is_err() {
        print_warnings(&nonfatal_warnings, options.verbose);
    }
    let mut report = extraction_result?;
    *unwritten += report.lost_entries;

    // The empty data fork is not a container, but the fork was the archive.
    if root_fork_is_target && root_has_empty_data_fork {
        report
            .diagnostics
            .retain(|diag| diag.code != unretro::TraversalDiagnosticCode::RootUnsupportedFormat);
    }

    if let Some(output_directory) = &output_directory {
        let mut folders: HashSet<String> = HashSet::new();
        for folder in &report.empty_directories {
            let Some(rel_path) = path_from_target(folder, &full_virtual_path) else {
                continue;
            };
            let stripped_path = strip_path_components(rel_path, options.strip_components);
            if stripped_path.is_empty() {
                continue;
            }
            let sanitized = match normalize_output_relative_path(&stripped_path) {
                Ok(path) => path,
                Err(reason) => {
                    *unwritten += 1;
                    nonfatal_warnings.push(format!(
                        "skipped unsafe entry path '{}': {}",
                        stripped_path, reason
                    ));
                    continue;
                }
            };
            let out_path = output_root_path.join(&sanitized);
            let mut created = output_directory.create_dir(Path::new(&sanitized));
            if !matches!(created, Ok(true))
                && names.make_way(output_directory, &sanitized).is_some()
            {
                created = output_directory.create_dir(Path::new(&sanitized));
            }
            let created = match created {
                Err(e) if is_path_error(&e, &out_path) => {
                    *unwritten += 1;
                    nonfatal_warnings.push(format!("empty folder '{sanitized}' not created: {e}"));
                    continue;
                }
                result => result?,
            };
            if !created {
                *unwritten += 1;
                nonfatal_warnings.push(format!(
                    "skipped empty folder '{}': a file has its name or the name of a parent folder",
                    stripped_path
                ));
                continue;
            }
            if folders.insert(sanitized) && options.verbose {
                println!("{}", out_path.display());
            }
        }
    }

    print_warnings(&nonfatal_warnings, options.verbose);
    Ok(report)
}

fn print_warnings(warnings: &[String], verbose: bool) {
    if !warnings.is_empty() {
        eprintln!(
            "Warning: extraction completed with {} non-fatal issue(s)",
            warnings.len()
        );
        print_issues(warnings, verbose);
    }
}

// Whether only the name or place of this file is at fault. Others, such as a
// full disk or missing permission, would meet every further file.
fn is_path_error(error: &std::io::Error, path: &Path) -> bool {
    use std::io::ErrorKind;
    // Without a stable `ErrorKind` in all supported Rust versions.
    #[cfg(unix)]
    let codes = [libc::ENAMETOOLONG, libc::ELOOP, libc::EILSEQ];
    // ERROR_INVALID_NAME, ERROR_FILENAME_EXCED_RANGE and ERROR_DIRECTORY.
    #[cfg(windows)]
    let codes = [123, 206, 267];
    #[cfg(not(any(unix, windows)))]
    let codes: [i32; 0] = [];
    match error.kind() {
        ErrorKind::AlreadyExists
        | ErrorKind::IsADirectory
        | ErrorKind::NotADirectory
        | ErrorKind::NotFound
        | ErrorKind::InvalidInput
        | ErrorKind::InvalidData => true,
        // What Windows says of a folder that is opened as a file.
        ErrorKind::PermissionDenied => cfg!(windows) && path.is_dir(),
        _ => error
            .raw_os_error()
            .is_some_and(|code| codes.contains(&code)),
    }
}

fn at_path(path: &Path, error: &std::io::Error) -> std::io::Error {
    std::io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

/// Files whose mode denies writing to the owner. A resource fork can follow at
/// any later point, so they stay writable until all entries are written.
#[derive(Default)]
struct ReadOnlyFiles(BTreeMap<(u64, u64), (String, String)>);

impl ReadOnlyFiles {
    fn set_mode(
        &mut self,
        file: &std::fs::File,
        path: &str,
        mode: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        use unretro::attributes::set_unix_permissions_file;

        let id = file_id(&file.metadata()?);
        // The third character is the write permission of the owner.
        let writable: String = mode
            .chars()
            .enumerate()
            .map(|(i, c)| if i == 2 { 'w' } else { c })
            .collect();
        set_unix_permissions_file(file, &writable)?;
        // Hard links that were there before can be the same file; the last mode
        // counts.
        if writable == mode {
            self.0.remove(&id);
        } else {
            self.0.insert(id, (path.to_owned(), mode.to_owned()));
        }
        Ok(())
    }

    fn moved(&mut self, id: (u64, u64), to: String) {
        if let Some((path, _)) = self.0.get_mut(&id) {
            *path = to;
        }
    }

    // Reopened by path, as holding every file open could exhaust descriptors.
    fn finish(self, directory: &fs_access::ConfinedDir, root: &Path) {
        for (id, (path, mode)) in self.0 {
            let out_path = root.join(&path);
            if let Err(e) = Self::finish_file(directory, &out_path, &path, id, &mode) {
                eprintln!("Warning: {}: {}", out_path.display(), e);
            }
        }
    }

    fn finish_file(
        directory: &fs_access::ConfinedDir,
        out_path: &Path,
        path: &str,
        id: (u64, u64),
        mode: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        // The first check keeps `create` from making a file that was removed;
        // the check of the open file decides.
        if file_id(&std::fs::metadata(out_path)?) == id {
            let file = directory.create(Path::new(path), false)?;
            if file_id(&file.metadata()?) == id {
                unretro::attributes::set_unix_permissions_file(&file, mode)?;
                return Ok(());
            }
        }
        Err("replaced during extraction, mode not set".into())
    }
}

#[cfg(unix)]
fn file_id(metadata: &std::fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (metadata.dev(), metadata.ino())
}

// Modes are not applied here, and names are compared instead.
#[cfg(not(unix))]
fn file_id(_metadata: &std::fs::Metadata) -> (u64, u64) {
    (0, 0)
}

// A file that is nothing but a resource fork (bare fork or standalone
// AppleDouble) is extracted as the plain file it is.
fn is_fork_only_file(entry: &unretro::Entry<'_>) -> bool {
    use unretro::ContainerFormat;
    match entry.container_format {
        Some(ContainerFormat::AppleDouble) => true,
        Some(ContainerFormat::ResourceFork) => !entry.path.ends_with("/..namedfork/rsrc"),
        _ => false,
    }
}

fn strip_path_components(path: &str, n: usize) -> String {
    if n == 0 {
        return path.to_string();
    }

    let parts: Vec<&str> = path.split('/').collect();
    if n >= parts.len() {
        return String::new();
    }

    parts[n..].join("/")
}

fn below_target_path<'a>(path: &'a str, target: &str) -> Option<&'a str> {
    let rest = path.strip_prefix(target)?;
    if rest.is_empty() {
        return None;
    }
    if target.ends_with(['/', '\\']) || rest.starts_with(['/', '\\']) {
        let relative = rest.trim_start_matches(['/', '\\']);
        (!relative.is_empty()).then_some(relative)
    } else {
        None
    }
}

// The output path of an entry: relative to the target, or the last component
// of the target itself. `None` outside the target.
fn path_from_target<'a>(path: &'a str, target: &str) -> Option<&'a str> {
    if path == target {
        let name = Path::new(path).file_name().and_then(|f| f.to_str());
        return Some(name.unwrap_or(path));
    }
    below_target_path(path, target)
}

fn normalize_output_relative_path(path: &str) -> Result<String, String> {
    let normalized = path.replace('\\', "/");

    if normalized.starts_with('/') || normalized.starts_with("//") {
        return Err("absolute paths are not allowed".to_string());
    }

    if has_windows_drive_prefix(&normalized) {
        return Err("Windows drive prefixes are not allowed".to_string());
    }

    let mut parts = Vec::new();
    for component in Path::new(&normalized).components() {
        match component {
            Component::Normal(value) => {
                let raw = value.to_string_lossy();
                if raw.is_empty() {
                    continue;
                }
                parts.push(sanitize_path_component(&raw));
            }
            Component::CurDir => {}
            Component::ParentDir => {
                return Err("parent path components ('..') are not allowed".to_string());
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err("absolute paths are not allowed".to_string());
            }
        }
    }

    if parts.is_empty() {
        return Err("path resolves to an empty output name".to_string());
    }

    Ok(parts.join("/"))
}

fn has_windows_drive_prefix(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.len() < 2 {
        return false;
    }
    bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn shell_escape_single_quoted(value: &str) -> String {
    let mut escaped = String::from("'");
    for ch in value.chars() {
        if ch == '\'' {
            escaped.push_str("'\"'\"'");
        } else {
            escaped.push(ch);
        }
    }
    escaped.push('\'');
    escaped
}

/// Names of the files of this extraction. No file is written over another one
/// of it, also where the file system takes two names for the same, as most on
/// macOS and Windows do if they differ in case. Older files are replaced.
/// A container written whole gives its name up to a folder that needs it.
struct OutputNames<'a> {
    root: &'a Path,
    // In lower case if `file_id` cannot tell files apart.
    paths: HashSet<String>,
    files: HashSet<(u64, u64)>,
    // By the name in the archive, where its latest file went, and whether only
    // the resource fork of that has been seen.
    latest: HashMap<String, (String, bool)>,
    // Containers written whole: the name in the archive and the path.
    movable: HashMap<FileKey, (String, String)>,
    // By name, the number to start looking for a free one at.
    numbers: HashMap<String, u32>,
}

// The path in lower case where `file_id` cannot tell files apart.
type FileKey = ((u64, u64), String);

fn file_key(path: &str, metadata: &std::fs::Metadata) -> FileKey {
    let path = if cfg!(unix) {
        String::new()
    } else {
        path.to_lowercase()
    };
    (file_id(metadata), path)
}

impl<'a> OutputNames<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            paths: HashSet::new(),
            files: HashSet::new(),
            latest: HashMap::new(),
            movable: HashMap::new(),
            numbers: HashMap::new(),
        }
    }

    fn key(path: &str) -> String {
        if cfg!(unix) {
            path.to_owned()
        } else {
            path.to_lowercase()
        }
    }

    fn is_taken(&self, path: &str) -> bool {
        self.paths.contains(&Self::key(path))
            || cfg!(unix)
                && std::fs::metadata(self.root.join(path))
                    .is_ok_and(|metadata| self.files.contains(&file_id(&metadata)))
    }

    // `or_folder`: a folder takes the name as well.
    fn free_path(&mut self, name: &str, or_folder: bool) -> String {
        let first = self.numbers.get(name).copied().unwrap_or(2);
        let (path, number) = make_unique_path(name, first, |path| {
            self.is_taken(path) || or_folder && self.root.join(path).is_dir()
        });
        if number > first {
            self.numbers.insert(name.to_owned(), number);
        }
        path
    }

    // An unread container can have left a folder with its name.
    fn for_data(&mut self, name: &str, is_unread: bool) -> String {
        if let Some((path, only_fork @ true)) = self.latest.get_mut(name) {
            *only_fork = false;
            return path.clone();
        }
        let path = self.free_path(name, is_unread);
        self.latest.insert(name.to_owned(), (path.clone(), false));
        path
    }

    fn for_fork(&mut self, name: &str) -> String {
        if let Some((path, _)) = self.latest.get(name) {
            return path.clone();
        }
        let path = self.free_path(name, false);
        self.latest.insert(name.to_owned(), (path.clone(), true));
        path
    }

    fn written(&mut self, path: String, file: &std::fs::File) -> std::io::Result<()> {
        self.files.insert(file_id(&file.metadata()?));
        self.paths.insert(Self::key(&path));
        Ok(())
    }

    fn may_move(&mut self, name: &str, path: &str, file: &std::fs::File) -> std::io::Result<()> {
        let key = file_key(path, &file.metadata()?);
        self.movable.insert(key, (name.to_owned(), path.to_owned()));
        Ok(())
    }

    fn create(
        &mut self,
        directory: &fs_access::ConfinedDir,
        read_only: &mut ReadOnlyFiles,
        path: &str,
        truncate: bool,
    ) -> std::io::Result<std::fs::File> {
        let created = directory.create(Path::new(path), truncate);
        let Some((parent, _)) = path.rsplit_once('/').filter(|_| created.is_err()) else {
            return created;
        };
        let Some((id, moved_to)) = self.make_way(directory, parent) else {
            return created;
        };
        read_only.moved(id, moved_to);
        directory.create(Path::new(path), truncate)
    }

    // Renames a container written whole that is in the way of this folder.
    fn make_way(
        &mut self,
        directory: &fs_access::ConfinedDir,
        folder: &str,
    ) -> Option<((u64, u64), String)> {
        if self.movable.is_empty() {
            return None;
        }
        let ends = folder.match_indices('/').map(|(at, _)| at);
        let (key, (name, from)) = ends.chain([folder.len()]).find_map(|end| {
            let path = &folder[..end];
            let metadata = std::fs::metadata(self.root.join(path)).ok()?;
            self.movable.remove_entry(&file_key(path, &metadata))
        })?;
        let to = self.free_path(&name, true);
        if directory.rename(Path::new(&from), Path::new(&to)).is_err() {
            self.movable.insert(key, (name, from));
            return None;
        }
        self.paths.remove(&Self::key(&from));
        self.paths.insert(Self::key(&to));
        if let Some((path, _)) = self.latest.get_mut(&name).filter(|(path, _)| *path == from) {
            path.clone_from(&to);
        }
        let id = key.0;
        let metadata = std::fs::metadata(self.root.join(&to)).ok()?;
        self.movable
            .insert(file_key(&to, &metadata), (name, to.clone()));
        Some((id, to))
    }
}

// Also returns the number that the path got, or `first` if none.
fn make_unique_path(path: &str, first: u32, is_taken: impl Fn(&str) -> bool) -> (String, u32) {
    if !is_taken(path) {
        return (path.to_string(), first);
    }

    // Find the extension point (if any)
    let (base, ext) = if let Some(dot_pos) = path.rfind('.') {
        // Check if the dot is in the filename, not the directory
        if let Some(slash_pos) = path.rfind('/') {
            if dot_pos > slash_pos {
                (&path[..dot_pos], Some(&path[dot_pos..]))
            } else {
                (path, None)
            }
        } else {
            (&path[..dot_pos], Some(&path[dot_pos..]))
        }
    } else {
        (path, None)
    };

    // Try .2, .3, etc. until we find a free name
    for suffix in first..10000 {
        let candidate = match ext {
            Some(e) => format!("{}.{}{}", base, suffix, e),
            None => format!("{}.{}", base, suffix),
        };

        if !is_taken(&candidate) {
            return (candidate, suffix);
        }
    }

    // Fallback (should never happen in practice)
    (format!("{}.{}", path, rand_suffix()), 10000)
}

fn rand_suffix() -> u32 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u32)
        .unwrap_or(12345)
}

fn run_exec_command(cmd: &str, data: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()?;

    let written = child
        .stdin
        .take()
        .map_or(Ok(()), |mut stdin| stdin.write_all(data));
    let status = child.wait()?;
    // A command may end without reading all its input; its status decides.
    if let Err(err) = written {
        if err.kind() != std::io::ErrorKind::BrokenPipe {
            return Err(err.into());
        }
    }
    if !status.success() {
        return Err(format!("Command exited with status: {}", status).into());
    }

    Ok(())
}

// A file whose data fork is not a container can still list its native
// resource fork; that is not a failure.
fn forgive_unsupported_root_with_entries(report: &mut VisitReport) {
    if report.visited_entries > 0 {
        report
            .diagnostics
            .retain(|diag| diag.code != unretro::TraversalDiagnosticCode::RootUnsupportedFormat);
    }
}

// The first few only, unless `verbose`; the number of the others is given.
fn print_issues(issues: &[impl std::fmt::Display], verbose: bool) {
    let shown = if verbose { issues.len() } else { 5 };
    for issue in issues.iter().take(shown) {
        eprintln!("  {issue}");
    }
    if issues.len() > shown {
        eprintln!(
            "  ... and {} more; --verbose shows all",
            issues.len() - shown
        );
    }
}

fn handle_cli_report(report: &VisitReport, verbose: bool) -> Result<(), String> {
    if let Some(root_failure) = report
        .diagnostics
        .iter()
        .find(|diag| diag.is_root_failure())
    {
        return Err(format!("{} ({})", root_failure.message, root_failure.path));
    }

    let recoverable: Vec<_> = report
        .diagnostics
        .iter()
        .filter(|diag| diag.is_recoverable())
        .collect();

    if !recoverable.is_empty() {
        eprintln!(
            "Warning: traversal completed with {} recoverable issue(s)",
            recoverable.len()
        );
        print_issues(&recoverable, verbose);
    }

    Ok(())
}

fn print_list_tsv(path: &str, numeric: bool) -> Result<VisitReport, Box<dyn std::error::Error>> {
    use unretro::{Loader, VisitAction};

    // Parse path to handle virtual paths
    let parsed = parse_virtual_path(path);

    let full_virtual_path = match &parsed.internal_path {
        Some(internal) => format!("{}/{}", parsed.archive_path, internal),
        None => parsed.archive_path.clone(),
    };
    let mut rows: Vec<String> = Vec::new();

    // EntryType::Leaves means we only see non-container entries
    let mut report = Loader::from_virtual_path(path)
        .with_numeric_identifiers(numeric)
        .visit_with_report(EntryType::Leaves, |entry| {
            // Get relative path
            let rel_path = entry
                .path
                .strip_prefix(&full_virtual_path)
                .unwrap_or(entry.path)
                .trim_start_matches('/');

            if rel_path.is_empty() {
                return Ok(VisitAction::Continue);
            }

            // All entries are leaves (non-containers) due to EntryType::Leaves
            let size = entry.data.len();
            // container_format is None for leaves
            let format_str = entry
                .container_format
                .map(|f| format!("{:?}", f))
                .unwrap_or_default();
            let metadata_str = entry
                .metadata
                .as_ref()
                .map(|m| m.to_string())
                .unwrap_or_default();

            // Escape tabs and newlines in path
            let escaped_path = rel_path.replace('\t', "\\t").replace('\n', "\\n");
            let escaped_metadata = metadata_str.replace('\t', "\\t").replace('\n', "\\n");

            rows.push(format!(
                "{}\t{}\t{}\t{}",
                escaped_path, size, format_str, escaped_metadata
            ));

            Ok(VisitAction::Continue)
        })?;

    forgive_unsupported_root_with_entries(&mut report);
    if report.has_root_failures() {
        return Ok(report);
    }

    println!("path\tsize\tformat\tmetadata");
    for row in rows {
        println!("{row}");
    }

    Ok(report)
}

// `text` as a JSON string literal.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn print_list_json(path: &str, numeric: bool) -> Result<VisitReport, Box<dyn std::error::Error>> {
    use std::collections::HashMap;
    use std::fs;
    use unretro::{ContainerFormat, Loader, VisitAction};

    #[derive(Default)]
    struct JsonNode {
        name: String,
        size: u64,
        format: Option<ContainerFormat>,
        metadata: Option<String>,
        attributes: Vec<String>,
        audio: Vec<String>,
        is_folder: bool,
        children: Vec<JsonNode>,
    }

    fn audio_fields(tags: &unretro::AudioTags) -> Vec<String> {
        let number = tags.track_number.map(|n| format!("\"track_number\": {n}"));
        let texts = [
            ("title", &tags.title),
            ("performer", &tags.performer),
            ("songwriter", &tags.songwriter),
            ("composer", &tags.composer),
            ("arranger", &tags.arranger),
            ("message", &tags.message),
            ("isrc", &tags.isrc),
            ("album", &tags.album),
            ("album_performer", &tags.album_performer),
            ("catalog", &tags.catalog),
            ("genre", &tags.genre),
            ("date", &tags.date),
        ];
        let texts = texts.into_iter().filter_map(|(name, value)| {
            Some(format!("\"{name}\": {}", json_string(value.as_deref()?)))
        });
        number.into_iter().chain(texts).collect()
    }

    impl JsonNode {
        fn to_json(&self, indent: usize) -> String {
            let pad = "  ".repeat(indent);
            let pad1 = "  ".repeat(indent + 1);

            let mut parts = vec![format!("{}\"name\": {}", pad1, json_string(&self.name))];
            parts.push(format!("{}\"size\": {}", pad1, self.size));

            if let Some(ref fmt) = self.format {
                parts.push(format!("{}\"format\": \"{:?}\"", pad1, fmt));
            }

            if let Some(ref meta) = self.metadata {
                parts.push(format!("{}\"metadata\": {}", pad1, json_string(meta)));
            }

            if !self.attributes.is_empty() {
                let pad2 = "  ".repeat(indent + 2);
                parts.push(format!(
                    "{pad1}\"extended_attributes\": [\n{pad2}{}\n{pad1}]",
                    self.attributes.join(&format!(",\n{pad2}"))
                ));
            }

            if !self.audio.is_empty() {
                parts.push(format!("{pad1}\"audio\": {{{}}}", self.audio.join(", ")));
            }

            if self.is_folder && self.children.is_empty() {
                parts.push(format!("{pad1}\"children\": []"));
            } else if !self.children.is_empty() {
                let children_json: Vec<String> = self
                    .children
                    .iter()
                    .map(|c| c.to_json(indent + 2))
                    .collect();
                parts.push(format!(
                    "{}\"children\": [\n{}\n{}]",
                    pad1,
                    children_json.join(",\n"),
                    pad1
                ));
            }

            format!("{}{{\n{}\n{}}}", pad, parts.join(",\n"), pad)
        }
    }

    // Parse path to handle virtual paths
    let parsed = parse_virtual_path(path);

    // Root size is best-effort; root open/format issues are surfaced via VisitReport.
    let root_size = fs::metadata(&parsed.archive_path).map_or(0, |metadata| metadata.len());

    // Get root file info
    let file_name = Path::new(&parsed.archive_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&parsed.archive_path);

    let mut root = JsonNode {
        name: file_name.to_string(),
        size: root_size,
        ..Default::default()
    };

    let full_virtual_path = match &parsed.internal_path {
        Some(internal) => format!("{}/{}", parsed.archive_path, internal),
        None => parsed.archive_path.clone(),
    };

    // Map from relative path to indices in tree
    let mut path_to_indices: HashMap<String, Vec<usize>> = HashMap::new();

    // Use EntryType::All to see containers before their children
    let mut report = Loader::from_virtual_path(path)
        .with_numeric_identifiers(numeric)
        .announcing_wrapped_archives()
        .visit_with_report(EntryType::All, |entry| {
            let rel_path = entry
                .path
                .strip_prefix(&full_virtual_path)
                .unwrap_or(entry.path)
                .trim_start_matches('/');

            if rel_path.is_empty() {
                return Ok(VisitAction::Continue);
            }

            // Get container path relative to root
            let rel_container_path = entry
                .container_path
                .strip_prefix(&full_virtual_path)
                .unwrap_or(entry.container_path)
                .trim_start_matches('/');

            // Find parent node (with EntryType::All, parent containers are visited first).
            // A fork nests under the file it belongs to; depending on the source,
            // its container is that file or the archive holding both.
            let parent_indices = rel_path
                .strip_suffix("/..namedfork/rsrc")
                .and_then(|owner| path_to_indices.get(owner))
                .or_else(|| path_to_indices.get(rel_container_path))
                .cloned()
                .unwrap_or_default();

            // Extract entry name from path
            let entry_name = rel_path.rsplit('/').next().unwrap_or(rel_path);

            // Create node - use container_format from the API instead of re-detecting
            let new_node = JsonNode {
                name: entry_name.to_string(),
                size: entry.size(),
                format: entry.container_format,
                metadata: entry
                    .metadata
                    .as_ref()
                    .map(|m| m.to_string())
                    .filter(|text| !text.is_empty()),
                audio: entry
                    .metadata
                    .and_then(|m| m.audio.as_deref())
                    .map(audio_fields)
                    .unwrap_or_default(),
                attributes: entry
                    .metadata
                    .and_then(|m| m.extended_attributes.as_deref())
                    .unwrap_or_default()
                    .iter()
                    .map(|a| {
                        let code = a
                            .type_code_text()
                            .map_or_else(|| "null".into(), |text| json_string(&text));
                        format!(
                            "{{\"name\": {}, \"type_code\": {code}, \"size\": {}}}",
                            json_string(&a.name),
                            a.value.len()
                        )
                    })
                    .collect(),
                ..Default::default()
            };

            // Insert into tree
            let parent = if parent_indices.is_empty() {
                &mut root
            } else {
                let mut node = &mut root;
                for &idx in &parent_indices {
                    node = &mut node.children[idx];
                }
                node
            };

            let child_idx = parent.children.len();
            parent.children.push(new_node);

            let mut entry_indices = parent_indices.clone();
            entry_indices.push(child_idx);
            path_to_indices.insert(rel_path.to_string(), entry_indices);

            Ok(VisitAction::Continue)
        })?;

    for (late, size) in &report.late_sizes {
        let late = late.strip_prefix(&full_virtual_path).unwrap_or(late);
        if let Some(indices) = path_to_indices.get(late.trim_start_matches('/')) {
            let mut node = &mut root;
            for &index in indices {
                node = &mut node.children[index];
            }
            node.size = *size;
        }
    }

    root.format = report.root_format;

    // Like files, folders are listed by their last component directly in the
    // container that holds them.
    let node_at = |indices: &[usize]| indices.iter().fold(&root, |node, &i| &node.children[i]);
    let containers: HashMap<&str, &Vec<usize>> = path_to_indices
        .iter()
        .filter(|(_, indices)| node_at(indices).format.is_some())
        .map(|(path, indices)| (path.as_str(), indices))
        .collect();
    let container_lengths: BTreeSet<usize> = containers.keys().map(|path| path.len()).collect();
    let mut listed: HashSet<&str> = HashSet::new();
    for folder in &report.empty_directories {
        let Some(rel_path) = below_target_path(folder, &full_virtual_path) else {
            continue;
        };
        if path_to_indices.contains_key(rel_path) || !listed.insert(rel_path) {
            continue;
        }
        // By length, as trying every parent of a long path takes quadratic time.
        let container = container_lengths
            .iter()
            .rev()
            .filter(|&&length| rel_path.as_bytes().get(length) == Some(&b'/'))
            .find_map(|&length| containers.get(&rel_path[..length]).copied());
        let mut parent = &mut root;
        for &index in container.into_iter().flatten() {
            parent = &mut parent.children[index];
        }
        parent.children.push(JsonNode {
            name: rel_path.rsplit('/').next().unwrap_or(rel_path).to_string(),
            is_folder: true,
            ..Default::default()
        });
    }

    forgive_unsupported_root_with_entries(&mut report);
    if report.has_root_failures() {
        return Ok(report);
    }

    println!("{}", root.to_json(0));

    Ok(report)
}

fn print_usage(program: &str) {
    let prog = Path::new(program)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(program);
    eprintln!("Usage: {} [OPTION...] [FILE]...", prog);
    eprintln!(
        "'{}' extracts files from retro container formats including nested archives.",
        prog
    );
    eprintln!();
    eprintln!("Examples:");
    eprintln!(
        "  {} -tvf archive.sit.hqx       # List all files in archive verbosely.",
        prog
    );
    eprintln!(
        "  {} --list=json -f a.sit       # List contents as JSON.",
        prog
    );
    eprintln!(
        "  {} -xvf archive.sit.hqx       # Extract all files from archive.",
        prog
    );
    eprintln!(
        "  {} -xf a.hqx/inner.sit        # Extract contents of nested archive.",
        prog
    );
    eprintln!(
        "  {} -xf a.hqx/inner.sit/song   # Extract single file from nested archive.",
        prog
    );
    eprintln!();
    eprintln!(" Main operation mode:");
    eprintln!("  -t, --list[=FORMAT]        list the contents of an archive");
    eprintln!("                             FORMAT: tree (default), tsv, json");
    eprintln!("  -x, --extract              extract files from an archive");
    eprintln!();
    eprintln!(" Operation modifiers:");
    eprintln!("  -f, --file=ARCHIVE         use archive file ARCHIVE");
    eprintln!("  -v, --verbose              verbosely list files processed");
    eprintln!("  -C, --directory=DIR        change to directory DIR before extracting");
    eprintln!("      --strip-components=N   strip N leading components from file names");
    eprintln!();
    eprintln!(" Format-specific options:");
    eprintln!("      --numeric              use numeric IDs instead of names for resources");
    eprintln!();
    eprintln!(" Attribute preservation:");
    eprintln!("      --preserve-permissions     set Unix file permissions from archive");
    eprintln!("      --preserve-resource-fork   write HFS resource forks (macOS only)");
    eprintln!("                                 fails if filesystem doesn't support them");
    eprintln!("      --preserve-attributes      preserve Finder metadata (type/creator codes,");
    eprintln!(
        "                                 file flags) and BeOS attributes as user.unretro.NAME."
    );
    eprintln!("                                 Warns if attribute not supported");
    eprintln!("      --preserve-all             enable all preservation options");
    eprintln!();
    eprintln!(" Execution:");
    eprintln!("      --exec=COMMAND         run COMMAND for each extracted file");
    eprintln!("                             {{}} is replaced with the file's relative path");
    eprintln!("                             using POSIX single-quote escaping");
    eprintln!("                             file contents are piped to COMMAND's stdin");
    eprintln!();
    eprintln!(" Virtual paths:");
    eprintln!("  Archive paths can reference files inside nested containers:");
    eprintln!("    archive.zip              extracts full archive contents");
    eprintln!("    archive.zip/inner.sit    extracts only inner.sit's contents");
    eprintln!("    archive.zip/inner.sit/a  extracts just file 'a'");
    eprintln!();
    eprintln!(" Supported formats:");
    eprintln!("  ZIP, TAR, cpio, gzip, bzip2, Zstandard, XZ/LZMA, compress (.Z), LHA, ARJ, RAR,");
    eprintln!("  7z, ARC/PKARC/PAK/Spark, ZOO, FreeArc, xar (.pkg), Microsoft CAB,");
    eprintln!("  InstallShield (.Z, .cab/.hdr, setup.exe), NSIS, Inno Setup, Wise,");
    eprintln!("  Windows Installer (.msi, .msm), Microsoft COMPRESS (SZDD, KWAJ),");
    eprintln!("  Installer VISE, Apple Installer tomes, pbzx, StuffIt (.sit, .sitx),");
    eprintln!("  Compact Pro, PackIt, DiskDoubler, BinHex (.hqx), MacBinary, AppleSingle,");
    eprintln!("  AppleDouble, Mac resource forks; disk and disc images: HFS/HFS+/MFS,");
    eprintln!("  Apple Partition Map, Toast, DiskCopy, Lisa, Amiga ADF, RDB and DMS, FAT,");
    eprintln!("  MBR, GPT, ISO 9660, UDF, CUE/BIN, Nero NRG, NeXT/UFS, BeOS BFS; game data:");
    eprintln!("  SCUMM, DOOM WAD, Quake PAK and WAD2, Half-Life WAD3, Build GRP, Descent HOG,");
    eprintln!("  Wolf3D, iMUSE bundles.");
    eprintln!("  What is built in depends on the enabled features; see docs/USAGE.md.");
}

#[cfg(test)]
mod tests {
    use super::{
        below_target_path, json_string, normalize_output_relative_path, shell_escape_single_quoted,
    };

    #[test]
    fn the_search_for_a_free_name_goes_on_where_it_ended() {
        let mut names = super::OutputNames::new("no such folder".as_ref());
        for number in 1..1000u32 {
            let path = names.free_path("d/x.rar", false);
            let expected = match number {
                1 => "d/x.rar".to_string(),
                _ => format!("d/x.{number}.rar"),
            };
            assert_eq!(path, expected);
            assert!(names.numbers.get("d/x.rar").is_none_or(|&n| n == number));
            names.paths.insert(super::OutputNames::key(&path));
        }
        assert_eq!(names.numbers["d/x.rar"], 999);
    }

    #[test]
    fn only_errors_of_one_path_let_extraction_go_on() {
        use std::io::{Error, ErrorKind};
        let is_path_error = |kind| super::is_path_error(&Error::from(kind), "x".as_ref());
        for kind in [ErrorKind::NotADirectory, ErrorKind::IsADirectory] {
            assert!(is_path_error(kind), "{kind:?}");
        }
        for kind in [
            ErrorKind::StorageFull,
            ErrorKind::QuotaExceeded,
            ErrorKind::PermissionDenied,
            ErrorKind::ReadOnlyFilesystem,
            ErrorKind::Other,
        ] {
            assert!(!is_path_error(kind), "{kind:?}");
        }
    }

    #[test]
    fn json_strings_keep_text_and_escape_only_what_json_requires() {
        assert_eq!(
            json_string("Cafe\u{301} Menu.txt"),
            "\"Cafe\u{301} Menu.txt\""
        );
        assert_eq!(json_string("a\"b\\c"), r#""a\"b\\c""#);
        assert_eq!(
            json_string("Icon\r\n\t\u{1}\u{7f}"),
            "\"Icon\\r\\n\\t\\u0001\u{7f}\""
        );
    }

    #[test]
    fn normalize_path_rejects_parent_components() {
        assert!(normalize_output_relative_path("../evil.txt").is_err());
        assert!(normalize_output_relative_path("a/../../b").is_err());
        assert!(normalize_output_relative_path("a\\..\\b").is_err());
    }

    #[test]
    fn normalize_path_rejects_absolute_and_windows_prefixes() {
        assert!(normalize_output_relative_path("/tmp/evil.txt").is_err());
        assert!(normalize_output_relative_path("C:/Windows/system.ini").is_err());
        assert!(normalize_output_relative_path("C:\\Windows\\system.ini").is_err());
    }

    #[test]
    fn normalize_path_allows_namedfork_components() {
        let path = normalize_output_relative_path("file/..namedfork/rsrc").unwrap();
        assert_eq!(path, "file/..namedfork/rsrc");
    }

    #[test]
    fn shell_escape_matches_posix_single_quote_rules() {
        let escaped = shell_escape_single_quoted("name';$(touch x);`id`");
        assert_eq!(escaped, "'name'\"'\"';$(touch x);`id`'");
    }

    // ========================================================================
    // Security: Path traversal tests (5a)
    // ========================================================================

    #[test]
    fn normalize_path_rejects_simple_parent_traversal() {
        let result = normalize_output_relative_path("../evil.txt");
        assert!(result.is_err());
        assert!(result.unwrap_err().contains(".."));
    }

    #[test]
    fn normalize_path_rejects_nested_parent_traversal() {
        // Enters subdir then escapes above the root
        assert!(normalize_output_relative_path("a/../../evil.txt").is_err());
    }

    #[test]
    fn normalize_path_rejects_deep_nested_traversal() {
        assert!(normalize_output_relative_path("a/b/../../c/../../evil.txt").is_err());
    }

    #[test]
    fn normalize_path_rejects_absolute_unix_path() {
        let result = normalize_output_relative_path("/etc/passwd");
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("absolute"));
    }

    #[test]
    fn normalize_path_rejects_windows_absolute_path() {
        assert!(normalize_output_relative_path("C:\\Windows\\evil.txt").is_err());
        assert!(normalize_output_relative_path("D:/autoexec.bat").is_err());
    }

    #[test]
    fn normalize_path_accepts_safe_deeply_nested_path() {
        let result = normalize_output_relative_path("a/b/c/d/file.txt");
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), "a/b/c/d/file.txt");
    }

    // ========================================================================
    // Security: Shell escaping robustness (5c)
    // ========================================================================

    #[test]
    fn shell_escape_neutralizes_command_injection() {
        let escaped = shell_escape_single_quoted("file';rm -rf /;'.txt");
        // Inside single quotes, the only special char is single-quote itself.
        // The escaping should break out and re-enter single quotes around each '.
        assert!(escaped.starts_with('\''));
        assert!(escaped.ends_with('\''));
        // The single quotes in the input are escaped, so the shell will never
        // see an unquoted semicolon or command. Verify the quotes are handled:
        // Each embedded ' becomes '"'"' (end-quote, double-quoted-quote, start-quote).
        assert_eq!(escaped, "'file'\"'\"';rm -rf /;'\"'\"'.txt'");
        // The ;rm -rf /; part is always inside single quotes — neutralized.
    }

    #[test]
    fn shell_escape_neutralizes_backtick_injection() {
        let escaped = shell_escape_single_quoted("file`id`.txt");
        // Backticks inside single quotes are literal, so this should be safe.
        // Verify it's wrapped in single quotes.
        assert!(escaped.starts_with('\''));
        assert!(escaped.ends_with('\''));
        assert_eq!(escaped, "'file`id`.txt'");
    }

    #[test]
    fn shell_escape_neutralizes_command_substitution() {
        let escaped = shell_escape_single_quoted("file$(whoami).txt");
        assert_eq!(escaped, "'file$(whoami).txt'");
    }

    #[test]
    fn shell_escape_preserves_newline_literally() {
        let escaped = shell_escape_single_quoted("file\necho pwned.txt");
        // Inside single quotes, newlines are literal
        assert!(escaped.starts_with('\''));
        assert!(escaped.ends_with('\''));
        assert!(escaped.contains('\n'));
    }

    #[test]
    fn shell_escape_handles_empty_string() {
        assert_eq!(shell_escape_single_quoted(""), "''");
    }

    #[test]
    fn shell_escape_handles_only_single_quotes() {
        let escaped = shell_escape_single_quoted("'''");
        // Each ' becomes '"'"'
        assert!(!escaped.is_empty());
        // Verify round-trip: the escaped string should not contain unbalanced quotes
        // that would allow injection. Each ' is replaced by '(end quote)"'"'(start quote)
        assert_eq!(escaped, "''\"'\"''\"'\"''\"'\"''");
    }

    // ========================================================================
    // Security: Extraction boundary verification (5d)
    // ========================================================================

    #[test]
    fn target_prefix_handles_native_separators_and_roots() {
        assert_eq!(below_target_path("/dir/file", "/"), Some("dir/file"));
        assert_eq!(
            below_target_path("C:\\input\\file", "C:\\input"),
            Some("file")
        );
        assert_eq!(below_target_path("C:\\file", "C:\\"), Some("file"));
        assert_eq!(below_target_path("input/file", "input"), Some("file"));
        assert_eq!(below_target_path("input-more/file", "input"), None);
    }

    #[test]
    fn normalize_path_strips_current_dir_components() {
        let result = normalize_output_relative_path("./a/./b/./file.txt").unwrap();
        assert_eq!(result, "a/b/file.txt");
    }

    #[test]
    fn normalize_path_rejects_empty_after_sanitization() {
        assert!(normalize_output_relative_path("").is_err());
        assert!(normalize_output_relative_path(".").is_err());
        assert!(normalize_output_relative_path("./").is_err());
    }

    #[test]
    fn normalize_path_handles_backslash_traversal() {
        // Backslashes converted to forward slashes, then .. detected
        assert!(normalize_output_relative_path("a\\..\\..\\evil.txt").is_err());
    }

    #[test]
    fn normalize_path_rejects_double_slash_absolute() {
        assert!(normalize_output_relative_path("//server/share/file").is_err());
    }
}

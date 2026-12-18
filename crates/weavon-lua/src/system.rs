//! The functions of `pandoc.system`, `pandoc.path.exists` and
//! `pandoc.pipe` that use the host: files, directories, the environment and
//! processes.
//!
//! Only full mode has them (ADR 11). The texts of the errors are the texts
//! of GHC (oracle matrix `tests/replay/system.txt`).

use std::io;

use mlua::{Lua, Value};
use weavon_core::search_path::Platform;
use weavon_core::{Host, PathKind, StartGuard, Timestamp};

use crate::construct::Call;
use crate::os::{self, ErrorStream, Os, ProcessOptions, Variables};
use crate::peek::{Cx, Peek, PeekError, is_none_or_nil, mismatch, retrieving};
use crate::push;

/// Runs the operation `name` of the prelude with its Lua arguments. The
/// files use `host`; the copy, the environment and the processes use `os`.
pub(crate) fn call(
    cx: &Cx,
    host: &mut dyn Host,
    os: &mut Os,
    guard: Option<&dyn StartGuard>,
    name: &str,
    arguments: &[Value],
) -> Peek<Vec<Value>> {
    let lua = cx.lua;
    let call = Call {
        cx,
        name: haskell_name(name),
        arguments,
    };
    os.set_host_directory(scoped_working_directory(host));
    weavon_ast::match_name! { name,
        "read_file" => {
            let file = call.text(0, "filepath")?;
            check_nul_binary_file(&file)?;
            let bytes = host
                .read_file(&file)
                .map_err(|e| ghc_error(Some(&file), "withBinaryFile", &e, true))?;
            Ok(vec![Value::String(lua.create_string(bytes)?)])
        },
        "write_file" => {
            let file = call.text(0, "filepath")?;
            let contents = call.required(1, "contents", |v| bytes(cx, v))?;
            check_nul_binary_file(&file)?;
            host.write_file(&file, &contents)
                .map_err(|e| ghc_error(Some(&file), "withBinaryFile", &e, false))?;
            Ok(Vec::new())
        },
        "list_directory" => list_directory(&call, host),
        "make_directory" => {
            let directory = call.text(0, "dirname")?;
            check_nul_posix(&directory, None)?;
            host.create_directory(&directory, truthy(&call, 1))
                .map_err(|e| ghc_error(Some(&directory), "createDirectory", &e, false))?;
            Ok(Vec::new())
        },
        "remove" => {
            let file = call.text(0, "filename")?;
            check_nul_posix(&file, None)?;
            host.remove_file(&file)
                .map_err(|e| ghc_error(Some(&file), "removeLink", &e, false))?;
            Ok(Vec::new())
        },
        "remove_directory" => remove_directory(&call, host, os),
        "rename" => rename(&call, host),
        "copy" => copy(&call, os),
        "times" => {
            let file = call.text(0, "filepath")?;
            check_nul_posix(&file, Some("getModificationTime"))?;
            let times = host.path_times(&file).map_err(|e| {
                ghc_error(Some(&file), "getModificationTime:getFileStatus", &e, false)
            })?;
            Ok(vec![
                push::text(lua, &iso_time(&times.modified))?,
                push::text(lua, &iso_time(&times.accessed))?,
            ])
        },
        "get_working_directory" => {
            let directory = host
                .working_directory()
                .map_err(|e| ghc_error(None, "getCurrentDirectory", &e, false))?;
            text(lua, &directory)
        },
        "set_working_directory" => {
            let directory = call.text(0, "directory")?;
            check_nul_posix(&directory, None)?;
            host.set_working_directory(&directory)
                .map_err(|e| ghc_error(Some(&directory), "changeWorkingDirectory", &e, false))?;
            Ok(Vec::new())
        },
        "environment" => {
            let table = lua.create_table()?;
            for (variable, value) in os.variables() {
                push::set_text(lua, &table, &variable, &value)?;
            }
            Ok(vec![Value::Table(table)])
        },
        "getenv" => {
            let variable = call.text(0, "name")?;
            Ok(vec![match os.variable(&variable) {
                Some(value) => Value::String(lua.create_string(value)?),
                None => Value::Nil,
            }])
        },
        "shell_command" => match os.shell_command(&call.text(0, "command")?) {
            Some(command) => text(lua, &command),
            None => Ok(vec![Value::Nil]),
        },
        "run_shell" => run_shell(&call, os),
        "with_working_directory" => {
            let directory = call.text(0, "directory")?;
            callback(&call, 1)?;
            check_nul_posix(&directory, None)?;
            let old = host
                .working_directory()
                .map_err(|e| ghc_error(None, "getCurrentDirectory", &e, false))?;
            host.set_working_directory(&directory)
                .map_err(|e| ghc_error(Some(&directory), "changeWorkingDirectory", &e, false))?;
            let own = match scoped_working_directory(host) {
                Some(directory) => push::text(lua, &directory)?,
                None => Value::Nil,
            };
            Ok(vec![push::text(lua, &old)?, own])
        },
        "with_environment" => {
            let wanted = call.required(0, "environment", |v| string_pairs(cx, v))?;
            callback(&call, 1)?;
            os.enter(set_env_semantics(wanted)?);
            Ok(Vec::new())
        },
        "leave_environment" => {
            os.leave();
            Ok(Vec::new())
        },
        "with_temporary_directory" => with_temporary_directory(&call, host, os),
        "remove_tree" => {
            // Pandoc ignores an error of the removal of a temporary directory.
            let directory = call.text(0, "directory")?;
            let _ = remove_dir_tree(std::path::Path::new(&os.resolve(&directory)));
            Ok(Vec::new())
        },
        "exists" => exists(&call, host, os),
        "command" | "pipe" => {
            let program = call.text(0, "command")?;
            let arguments = call.required(1, "args", |v| {
                cx.list(v, |item| Ok(cx.text(item)?.into_string()))
            })?;
            let (input, options, errors, operation) = if name == "pipe" {
                let input = call.required(2, "input", |v| bytes(cx, v))?;
                (
                    input,
                    ProcessOptions::default(),
                    ErrorStream::Inherit,
                    "createProcess",
                )
            } else {
                let input = call.optional(2, "input", |v| bytes(cx, v))?;
                let options = call.optional(3, "opts", |v| process_options(cx, v))?;
                (
                    input.unwrap_or_default(),
                    options.unwrap_or_default(),
                    ErrorStream::Capture,
                    "readCreateProcessWithExitCode",
                )
            };
            let output = os
                .run_process(guard, &program, &arguments, &input, &options, errors)
                .map_err(|e| {
                    let err = ghc_error(
                        Some(&program),
                        &weavon_ast::join_text!(operation, ": posix_spawnp"),
                        &e,
                        false,
                    );
                    if name == "command" {
                        crate::runtime::trigger_fatal(lua, err.text())
                    } else {
                        err
                    }
                })?;
            let code = if output.exit_code == 0 {
                Value::Boolean(false)
            } else {
                Value::Integer(i64::from(output.exit_code))
            };
            Ok(vec![
                code,
                Value::String(lua.create_string(&output.stdout)?),
                Value::String(lua.create_string(&output.stderr)?),
            ])
        },
        "cputime" => {
            let picoseconds =
                crate::c_os::picoseconds(host).map_err(|e| PeekError::throw(e.to_string()))?;
            Ok(vec![Value::Integer(picoseconds)])
        },
        "xdg" => xdg(cx, os, &call),
        other => Err(PeekError::throw(weavon_ast::join_text!(
            "internal error: unknown function ",
            other
        ))),
    }
}

fn list_directory(call: &Call, host: &mut dyn Host) -> Peek<Vec<Value>> {
    let cx = call.cx;
    let lua = cx.lua;
    let directory = call.optional(0, "directory", |v| cx.text(v))?;
    let directory = directory.unwrap_or_else(|| weavon_core::shared::text_from("."));
    check_nul_posix(&directory, Some("getDirectoryContents"))?;
    let names = host.list_directory(&directory).map_err(|e| {
        ghc_error(
            Some(&directory),
            "getDirectoryContents:openDirStream",
            &e,
            false,
        )
    })?;
    let mut values = Vec::with_capacity(names.len());
    for name in &names {
        values.push(push::text(lua, name)?);
    }
    Ok(vec![Value::Table(push::seq(lua, values)?)])
}

fn remove_directory(call: &Call, host: &mut dyn Host, os: &Os) -> Peek<Vec<Value>> {
    let directory = call.text(0, "dirname")?;
    let recursive = truthy(call, 1);
    if recursive {
        check_nul_posix(&directory, Some("removeDirectoryRecursive"))?;
        let path = os.resolve(&directory);
        let meta = std::fs::symlink_metadata(&path).map_err(|e| {
            ghc_error(
                Some(&directory),
                "removeDirectoryRecursive:getSymbolicLinkStatus",
                &e,
                false,
            )
        })?;
        if !meta.file_type().is_dir() {
            return Err(PeekError::throw(weavon_ast::join_text!(
                directory,
                ": removeDirectoryRecursive: inappropriate type (not a directory)"
            )));
        }
        remove_dir_tree(std::path::Path::new(&path))
            .map_err(|e| ghc_error(Some(&directory), "removeDirectoryRecursive", &e, false))?;
    } else {
        check_nul_posix(&directory, None)?;
        host.remove_directory(&directory, false)
            .map_err(|e| ghc_error(Some(&directory), "removeDirectory", &e, false))?;
    }
    Ok(Vec::new())
}

fn rename(call: &Call, host: &mut dyn Host) -> Peek<Vec<Value>> {
    let old = call.text(0, "old")?;
    let new = call.text(1, "new")?;
    check_nul_posix(&old, Some("renameFile:renamePath"))?;
    check_nul_posix(&new, Some("renameFile:renamePath"))?;
    // GHC names the operation by the kind of the source.
    let directory = host.path_kind(&old, false).ok() == Some(PathKind::Directory);
    if cfg!(windows) && directory && host.path_kind(&new, false).ok() == Some(PathKind::File) {
        let err = io::Error::new(io::ErrorKind::NotADirectory, "Not a directory");
        return Err(ghc_error(
            None,
            &weavon_ast::join_text!(
                "renameDirectory:renamePath:rename '",
                old,
                "' to '",
                new,
                "'"
            ),
            &err,
            false,
        ));
    }
    host.rename(&old, &new).map_err(|e| {
        let target_kind = host.path_kind(&new, false).ok();
        let mapped = if cfg!(windows) && e.kind() == io::ErrorKind::PermissionDenied {
            match (directory, target_kind) {
                (false, Some(PathKind::Directory)) => {
                    io::Error::new(io::ErrorKind::IsADirectory, "is a directory")
                }
                (true, Some(PathKind::File)) => {
                    io::Error::new(io::ErrorKind::NotADirectory, "Not a directory")
                }
                (true, Some(PathKind::Directory)) => {
                    io::Error::new(io::ErrorKind::DirectoryNotEmpty, "Directory not empty")
                }
                _ => e,
            }
        } else {
            e
        };
        if mapped.kind() == io::ErrorKind::IsADirectory && !directory {
            ghc_error(Some(&new), "renameFile", &mapped, true)
        } else {
            let operation = if directory {
                "renameDirectory"
            } else {
                "renameFile"
            };
            ghc_error(
                None,
                &format!("{}:renamePath:rename '{}' to '{}'", operation, old, new),
                &mapped,
                false,
            )
        }
    })?;
    Ok(Vec::new())
}

fn copy(call: &Call, os: &Os) -> Peek<Vec<Value>> {
    let source = call.text(0, "source")?;
    let target = call.text(1, "target")?;
    check_nul_posix(
        &source,
        Some("copyFile:atomicCopyFileContents:withReplacementFile:copyFileToHandle"),
    )?;
    check_nul_posix(
        &target,
        Some("copyFile:atomicCopyFileContents:withReplacementFile:renameFile:renamePath"),
    )?;
    os::copy_file(&os.resolve(&source), &os.resolve(&target)).map_err(|failure| {
        ghc_error(
            failure.path.as_deref(),
            &failure.operation,
            &failure.error,
            true,
        )
    })?;
    Ok(Vec::new())
}

/// Runs the `os.execute` or `io.popen` command of a `with_environment` call
/// on Windows, and gives the result of `os.execute` and the output.
fn run_shell(call: &Call, os: &mut Os) -> Peek<Vec<Value>> {
    let cx = call.cx;
    let lua = cx.lua;
    let command = call.text(0, "command")?;
    let input = call.optional(1, "input", |v| bytes(cx, v))?;
    let output = os
        .run_shell(&command, input.as_deref(), truthy(call, 2))
        .map_err(|e| PeekError::throw(e.to_string()))?;
    let (ok, kind, code) = match output.exit_code {
        0 => (Value::Boolean(true), "exit", 0i64),
        #[cfg(unix)]
        code if code < 0 => (Value::Nil, "signal", i64::from(code).abs()),
        code => (Value::Nil, "exit", i64::from(code)),
    };
    Ok(vec![
        ok,
        push::text(lua, kind)?,
        Value::Integer(code),
        Value::String(lua.create_string(&output.stdout)?),
    ])
}

fn with_temporary_directory(call: &Call, host: &mut dyn Host, os: &mut Os) -> Peek<Vec<Value>> {
    let lua = call.cx.lua;
    // Without a third argument the parent is the temporary
    // directory of the system, canonicalized as in GHC.
    let (parent, template, function) = if call.arguments.len() < 3 {
        (None, call.text(0, "templ")?, 1)
    } else {
        (Some(call.text(0, "parent_dir")?), call.text(1, "templ")?, 2)
    };
    callback(call, function)?;
    let parent = parent.unwrap_or_else(|| {
        let raw = os
            .variable_text("TMPDIR")
            .or_else(|| os.variable_text("TEMP"))
            .or_else(|| os.variable_text("TMP"))
            .filter(|dir| !dir.is_empty())
            .unwrap_or_else(default_temp_dir);
        let canonical = weavon_core::canonicalize_real_path(std::path::Path::new(&raw))
            .ok()
            .and_then(|path| path.to_str().map(str::to_owned))
            .unwrap_or(raw);
        weavon_core::shared::text_owned(canonical)
    });
    if parent.contains('\0') || template.contains('\0') {
        let candidate = weavon_ast::join_text!(
            parent.trim_end_matches('/'),
            "/",
            template,
            "-0000000000000000"
        );
        let message = weavon_ast::join_text!(
            candidate,
            ": createDirectory: invalid argument (POSIX filepaths must not contain internal NUL octets.)"
        );
        return Err(crate::runtime::trigger_fatal(lua, message));
    }
    let directory = host
        .create_temporary_directory(&parent, &template)
        .map_err(|e| {
            let candidate = format!(
                "{}/{}-{:016x}",
                parent.trim_end_matches('/'),
                template,
                u64::from(std::process::id())
            );
            let message = ghc_error(Some(&candidate), "createDirectory", &e, false).text();
            crate::runtime::trigger_fatal(lua, message)
        })?;
    text(lua, &directory)
}

fn exists(call: &Call, host: &mut dyn Host, os: &Os) -> Peek<Vec<Value>> {
    let cx = call.cx;
    let file = call.text(0, "path")?;
    let kind = call.optional(1, "type", |v| cx.text(v))?;
    let mut found = |follow: bool| host.path_kind(&file, follow).unwrap_or(PathKind::Missing);
    let exists = match kind.map(|kind| kind.to_lowercase()).as_deref() {
        None => found(true) != PathKind::Missing,
        Some("directory") => found(true) == PathKind::Directory,
        Some("file") => found(true) == PathKind::File,
        Some("symlink") => {
            check_nul_posix(&file, Some("pathIsSymbolicLink"))?;
            let path = os.resolve(&file);
            let meta = std::fs::symlink_metadata(&path).map_err(|e| {
                ghc_error(
                    Some(&file),
                    "pathIsSymbolicLink:getSymbolicLinkStatus",
                    &e,
                    false,
                )
            })?;
            meta.file_type().is_symlink() && std::fs::metadata(&path).is_ok()
        }
        Some(other) => {
            return Err(PeekError::throw(weavon_ast::join_text!(
                "Unsupported filesystem object type: ",
                other
            )));
        }
    };
    Ok(vec![Value::Boolean(exists)])
}

fn scoped_working_directory(host: &mut dyn Host) -> Option<String> {
    let own = host.working_directory().ok()?;
    let process = weavon_core::NativeHost.working_directory().ok()?;
    (own != process).then(|| own.to_string())
}

fn text(lua: &Lua, value: &str) -> Peek<Vec<Value>> {
    Ok(vec![push::text(lua, value)?])
}

fn truthy(call: &Call, index: usize) -> bool {
    let value = call.argument(index);
    !is_none_or_nil(&value) && value != Value::Boolean(false)
}

/// The name of the Haskell function in the messages of argument errors.
fn haskell_name(name: &str) -> &str {
    weavon_ast::match_name! { name,
        "command" => "cmd",
        "copy" => "cp",
        "list_directory" => "ls",
        "make_directory" => "mkdir",
        "remove" => "rm",
        "remove_directory" => "rmdir",
        "with_environment" => "with_env",
        "with_temporary_directory" => "with_tmpdir",
        "with_working_directory" => "with_wd",
        other => other,
    }
}

/// Checks that argument `index` is a function, as the callback of the
/// `with_*` functions must be.
fn callback(call: &Call, index: usize) -> Peek<()> {
    call.required(index, "callback", |value| match value {
        Value::Function(_) => Ok(()),
        other => Err(mismatch("function", other)),
    })
}

/// The bytes of a string or a number argument.
fn bytes(cx: &Cx, value: &Value) -> Peek<Vec<u8>> {
    match value {
        Value::String(text) => Ok(text.as_bytes().to_vec()),
        Value::Integer(_) | Value::Number(_) => Ok(cx.text(value)?.into_string().into_bytes()),
        _ => Err(mismatch("string", value)),
    }
}

/// The string keys and values of a table, as `peekKeyValuePairs` of HsLua
/// reads them.
fn string_pairs(cx: &Cx, value: &Value) -> Peek<Vec<(String, String)>> {
    let Value::Table(table) = value else {
        return Err(mismatch("table", value));
    };
    let mut pairs = Vec::new();
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let read = || {
            let key = retrieving("key", cx.text(&key))?.into_string();
            let value = retrieving("value", cx.text(&value))?.into_string();
            Ok((key, value))
        };
        pairs.push(retrieving("key-value pair", read())?);
    }
    Ok(pairs)
}

/// The environment that `setEnv` of GHC makes from the pairs: an empty
/// value removes the variable, a NUL character ends a name or a value, and
/// an empty name or a name with `=` is an error.
fn set_env_semantics(pairs: Vec<(String, String)>) -> Peek<Variables> {
    let mut variables = Variables::new();
    for (name, value) in pairs {
        if name.is_empty() || name.contains('=') {
            return Err(PeekError::throw("setEnv: invalid argument".into()));
        }
        if value.is_empty() {
            continue;
        }
        let before_nul = |text: &str| text.split('\0').next().unwrap_or_default().to_string();
        os::set_variable(&mut variables, before_nul(&name), before_nul(&value));
    }
    Ok(variables)
}

/// The options table of `pandoc.system.command`: `env` and `cwd`.
fn process_options(cx: &Cx, value: &Value) -> Peek<ProcessOptions> {
    let Value::Table(table) = value else {
        return Err(mismatch("table", value));
    };
    let field = |name: &str| -> Peek<Value> { Ok(crate::push::raw_get_value(table, name)?) };
    let environment = match field("env")? {
        Value::Nil => None,
        value => Some(within_field("env", string_pairs(cx, &value))?),
    };
    let cwd = match field("cwd")? {
        Value::Nil => None,
        value => Some(within_field("cwd", cx.text(&value))?.into_string()),
    };
    Ok(ProcessOptions {
        cwd,
        environment: environment.map(os::variables_from_pairs),
    })
}

fn within_field<T>(name: &str, result: Peek<T>) -> Peek<T> {
    retrieving(&weavon_ast::join_text!("raw field '", name, "'"), result)
}

/// The message of an input or output error as GHC shows it:
/// `PATH: OPERATION: KIND (REASON)`. GHC writes its own reason `is a
/// directory` for some operations (`own_directory_text`); else the reason is
/// the text of the C library.
fn ghc_error(
    path: Option<&str>,
    operation: &str,
    error: &io::Error,
    own_directory_text: bool,
) -> PeekError {
    use io::ErrorKind;
    let kind = match error.kind() {
        ErrorKind::NotFound => "does not exist",
        ErrorKind::AlreadyExists => "already exists",
        ErrorKind::NotADirectory | ErrorKind::IsADirectory => "inappropriate type",
        ErrorKind::DirectoryNotEmpty => "unsatisfied constraints",
        ErrorKind::PermissionDenied => "permission denied",
        ErrorKind::InvalidInput => "invalid argument",
        ErrorKind::ResourceBusy => "resource busy",
        _ => "failed",
    };
    let reason = match error.kind() {
        ErrorKind::IsADirectory if own_directory_text => "is a directory".to_string(),
        ErrorKind::IsADirectory => "Is a directory".to_string(),
        ErrorKind::NotADirectory => "Not a directory".to_string(),
        ErrorKind::NotFound => "No such file or directory".to_string(),
        ErrorKind::AlreadyExists => "File exists".to_string(),
        ErrorKind::DirectoryNotEmpty => "Directory not empty".to_string(),
        _ => {
            let shown = error.to_string();
            match shown.find(" (os error") {
                Some(end) => shown.get(..end).unwrap_or_default().to_string(),
                None => shown,
            }
        }
    };
    let prefix = path
        .map(|path| weavon_ast::join_text!(path, ": "))
        .unwrap_or_default();
    PeekError::throw(format!("{prefix}{operation}: {kind} ({reason})"))
}

/// A time in the ISO 8601 form of Pandoc, in UTC, with the fraction of a
/// second without its final zeros: `2026-11-12T02:35:45.93Z`.
fn iso_time(time: &Timestamp) -> String {
    let days = time.unix_seconds.div_euclid(86_400);
    let seconds = time.unix_seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let mut text = format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    );
    if time.nanoseconds > 0 {
        let fraction = format!("{:09}", time.nanoseconds);
        text.push('.');
        text.push_str(fraction.trim_end_matches('0'));
    }
    text.push('Z');
    text
}

/// The date of a day number, with day 0 at 1970-01-01 (the algorithm of
/// Howard Hinnant, `civil_from_days`).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// `pandoc.system.xdg`: the directories of the XDG Base Directory
/// Specification from the environment.
fn xdg(cx: &Cx, os: &Os, call: &Call) -> Peek<Vec<Value>> {
    let lua = cx.lua;
    let key = call.required(0, "xdg_directory_type", |v| {
        let wanted: String = cx
            .text(v)?
            .chars()
            .filter(|c| *c != '_')
            .flat_map(char::to_lowercase)
            .collect();
        let key = wanted.strip_prefix("xdg").unwrap_or(&wanted).to_string();
        weavon_ast::match_name! { key.as_str(),
            "config" | "data" | "cache" | "state" | "datadirs" | "configdirs" => Ok(key),
            _ => Err(PeekError::failure(format!(
                "Expected 'cache', 'config', 'data', or 'state', got: {}",
                key
            ))),
        }
    })?;
    let file = call.optional(1, "filepath", |v| cx.text(v))?;
    if Platform::current() == Platform::Windows {
        let found = crate::xdg::windows(&key, file.as_deref(), &|name| os.variable_text(name));
        return Ok(vec![match found {
            crate::xdg::Found::One(directory) => push::text(lua, &directory)?,
            crate::xdg::Found::Many(directories) => {
                push::list(lua, &directories, |lua, d| push::text(lua, d))?
            }
        }]);
    }
    let home = os
        .variable_text("HOME")
        .filter(|dir| !dir.is_empty())
        .or_else(crate::bridge::user_home_dir)
        .unwrap_or_default();
    let mut variable = |name: &str| os.variable_text(name);
    let single = |name: &str, default: &str, variable: &mut dyn FnMut(&str) -> Option<String>| {
        let base = match variable(name) {
            Some(value) if value.starts_with('/') => value,
            _ => weavon_ast::join_text!(home, "/", default),
        };
        match &file {
            Some(file) if file.starts_with('/') => file.clone(),
            Some(file) if !file.is_empty() => weavon_core::shared::text_owned(
                weavon_ast::join_text!(base.trim_end_matches('/'), "/", file),
            ),
            _ => weavon_core::shared::text_owned(base),
        }
    };
    let list = |name: &str, defaults: &[&str], variable: &mut dyn FnMut(&str) -> Option<String>| {
        match variable(name) {
            Some(value) if !value.is_empty() => value
                .split(':')
                .map(|part| {
                    if part.is_empty() {
                        ".".to_string()
                    } else {
                        part.to_string()
                    }
                })
                .collect(),
            _ => defaults.iter().map(|d| d.to_string()).collect::<Vec<_>>(),
        }
    };
    let result = weavon_ast::match_name! { key.as_str(),
        "config" => single("XDG_CONFIG_HOME", ".config", &mut variable),
        "data" => single("XDG_DATA_HOME", ".local/share", &mut variable),
        "cache" => single("XDG_CACHE_HOME", ".cache", &mut variable),
        "datadirs" => {
            let dirs = list(
                "XDG_DATA_DIRS",
                &["/usr/local/share/", "/usr/share/"],
                &mut variable,
            );
            return Ok(vec![push::list(lua, &dirs, |lua, d| push::text(lua, d))?]);
        },
        "configdirs" => {
            let dirs = list("XDG_CONFIG_DIRS", &["/etc/xdg"], &mut variable);
            return Ok(vec![push::list(lua, &dirs, |lua, d| push::text(lua, d))?]);
        },
        _ => single("XDG_STATE_HOME", ".local/state", &mut variable),
    };
    Ok(vec![push::text(lua, &result)?])
}

/// Checks for interior NUL bytes on POSIX-style path operations (I-LUA-18).
fn check_nul_posix(path: &str, op: Option<&str>) -> Peek<()> {
    if path.contains('\0') {
        let mid = match op {
            Some(op) => weavon_ast::join_text!(op, ":checkForInteriorNuls"),
            None => "checkForInteriorNuls".to_string(),
        };
        return Err(PeekError::throw(weavon_ast::join_text!(
            path,
            ": ",
            mid,
            ": invalid argument (POSIX filepaths must not contain internal NUL octets.)"
        )));
    }
    Ok(())
}

/// Checks for interior NUL bytes on binary-file operations (`read_file`/`write_file`, I-LUA-18).
fn check_nul_binary_file(path: &str) -> Peek<()> {
    if path.contains('\0') {
        return Err(PeekError::throw(weavon_ast::join_text!(
            path,
            ": withBinaryFile: invalid argument (FilePaths must not contain internal NUL code units.)"
        )));
    }
    Ok(())
}

/// Default system temporary directory when `TMPDIR` is unset (I-LUA-19).
fn default_temp_dir() -> String {
    #[cfg(unix)]
    {
        "/tmp".to_string()
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir().to_string_lossy().into_owned()
    }
}

/// Removes a directory tree iteratively without following symlinks, retrying
/// when macOS exFAT AppleDouble `._*` companion files appear during cleanup
/// (I-LUA-24).
fn remove_dir_tree(root: &std::path::Path) -> io::Result<()> {
    let mut last_error = None;
    for attempt in 0..4 {
        match std::fs::remove_dir_all(root) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                sweep_directory_entries(root);
                last_error = Some(error);
                if attempt < 3 {
                    std::thread::yield_now();
                }
            }
        }
    }
    if std::fs::symlink_metadata(root).is_err() {
        return Ok(());
    }
    Err(last_error.unwrap_or_else(|| io::Error::other("could not remove directory")))
}

fn sweep_directory_entries(root: &std::path::Path) {
    let mut dirs = vec![root.to_path_buf()];
    let mut to_remove = Vec::new();
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_dir() {
                dirs.push(path);
            } else {
                let _ = std::fs::remove_file(&path);
            }
        }
        to_remove.push(dir);
    }
    for dir in to_remove.into_iter().rev() {
        let _ = std::fs::remove_dir(&dir);
    }
}

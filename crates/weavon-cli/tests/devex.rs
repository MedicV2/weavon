//! End-to-end tests of `weavon completions`, `weavon init`, `weavon setup`,
//! the `pandoc` check of `weavon doctor` and the native `--help`.

#![allow(
    clippy::expect_used,
    reason = "a failed program start or file write stops the test"
)]

use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(unix)]
mod tool_path;

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");

/// A private work folder. `Drop` removes it.
struct Work(PathBuf);

impl Work {
    fn new(name: &str) -> Work {
        let dir = std::env::temp_dir().join(format!("weavon-devex-{name}-{}", std::process::id()));
        if dir.exists() {
            std::fs::remove_dir_all(&dir).expect("the old work folder is removed");
        }
        std::fs::create_dir_all(dir.join(".git")).expect("the work folder is made");
        Work(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run(work: &Work, args: &[&str], setup: impl FnOnce(&mut Command)) -> Run {
    let mut command = Command::new(WEAVON);
    command
        .args(args)
        .current_dir(&work.0)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", work.path(".home"))
        .env("LOCALAPPDATA", work.path(".home"));
    setup(&mut command);
    let output = command.output().expect("weavon runs");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn completions(work: &Work, shell: &str) -> String {
    let result = run(work, &["completions", shell], |_| {});
    assert_eq!(result.code, 0, "{shell}: {}", result.stderr);
    result.stdout
}

#[test]
fn completions_prints_a_script_for_each_shell() {
    let work = Work::new("shells");
    let markers = [
        ("bash", "complete -o default -F _weavon weavon"),
        ("zsh", "#compdef weavon"),
        (
            "fish",
            "complete -c weavon -s f -s r -l from -l read -x -a '",
        ),
        (
            "powershell",
            "Register-ArgumentCompleter -Native -CommandName 'weavon'",
        ),
    ];
    for (shell, marker) in markers {
        let script = completions(&work, shell);
        assert!(script.contains(marker), "{shell}: {script}");
        for word in [
            "init",
            "setup",
            "build",
            "watch",
            "chunk",
            "inspect",
            "doctor",
            "completions",
            "server",
            "--pdf-engine",
            "--citeproc",
            "--lua-filter",
            "--compat",
            "--math-svg",
            "--main-content",
            "--sandbox",
            "gfm",
            "llm-markdown",
            "embedded",
        ] {
            let word = match word.strip_prefix("--") {
                Some(long) if shell == "fish" => format!("-l {long}"),
                _ => word.to_owned(),
            };
            assert!(script.contains(&word), "{shell}: {word}");
        }
    }
}

#[cfg(unix)]
fn bash_complete(script: &Path, words: &[&str]) -> Vec<String> {
    let output = Command::new("bash")
        .arg("-c")
        .arg(
            "source \"$1\"; shift; COMP_WORDS=(\"$@\"); COMP_CWORD=$(( $# - 1 )); \
             _weavon; printf '%s\\n' \"${COMPREPLY[@]}\"",
        )
        .arg("bash")
        .arg(script)
        .args(words)
        .output()
        .expect("bash runs");
    assert!(output.status.success(), "{output:?}");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(unix)]
#[test]
fn the_bash_script_completes_commands_options_and_values() {
    let work = Work::new("bash");
    let script = work.path("weavon.bash");
    std::fs::write(&script, completions(&work, "bash")).expect("the script is written");
    let cases: [(&[&str], &[&str]); 7] = [
        (&["weavon", "bu"], &["build"]),
        (&["weavon", "-t", "html"], &["html", "html4", "html5"]),
        (
            &["weavon", "--from", "=", "commonmark"],
            &["commonmark", "commonmark_x"],
        ),
        (&["weavon", "--pdf-engine", "emb"], &["embedded"]),
        (
            &["weavon", "--compat", "=", "pan"],
            &["pandoc-3.14", "pandoc-3.13"],
        ),
        (&["weavon", "completions", "p"], &["powershell"]),
        (&["weavon", "--math-s"], &["--math-svg"]),
    ];
    for (words, expected) in cases {
        assert_eq!(bash_complete(&script, words), expected, "{words:?}");
    }
    assert!(bash_complete(&script, &["weavon", "-o", ""]).is_empty());
}

#[test]
fn completions_rejects_a_bad_shell_and_a_missing_shell() {
    let work = Work::new("bad-shell");
    let bad = run(&work, &["completions", "tcsh"], |_| {});
    assert_eq!(bad.code, 6);
    assert!(bad.stdout.is_empty());
    assert_eq!(
        bad.stderr,
        "weavon completions: unknown shell 'tcsh'. Use bash, zsh, fish or powershell.\n\
         Try weavon completions --help for more information.\n"
    );
    let missing = run(&work, &["completions"], |_| {});
    assert_eq!(missing.code, 6);
    assert!(
        missing.stderr.contains("a SHELL is necessary"),
        "{}",
        missing.stderr
    );
    let help = run(&work, &["completions", "--help"], |_| {});
    assert_eq!(help.code, 0);
    assert!(
        help.stdout
            .contains("weavon completions zsh > \"${fpath[1]}/_weavon\"")
    );
}

#[test]
fn compat_mode_reads_completions_as_an_input_file() {
    let work = Work::new("compat");
    let runs = [
        run(
            &work,
            &["--compat=pandoc-3.14", "completions", "bash"],
            |_| {},
        ),
        run(&work, &["completions", "bash"], |command| {
            command.env("WEAVON_COMPAT", "pandoc-3.14");
        }),
        #[cfg(unix)]
        run(&work, &["completions", "bash"], |command| {
            use std::os::unix::process::CommandExt;
            command.arg0("pandoc");
        }),
    ];
    for result in runs {
        assert_eq!(result.code, 1, "{}", result.stderr);
        assert!(result.stdout.is_empty());
        assert!(
            result.stderr.ends_with(
                "completions: withBinaryFile: does not exist (No such file or directory)\n"
            ),
            "{}",
            result.stderr
        );
    }
}

fn doctor_json(work: &Work, path: &Path) -> serde_json::Value {
    let result = run(work, &["doctor", "--json"], |command| {
        command.env("PATH", path);
    });
    assert_eq!(result.code, 0, "{}", result.stderr);
    serde_json::from_str(&result.stdout).expect("doctor prints JSON")
}

#[test]
fn doctor_reports_the_pandoc_on_the_path() {
    let work = Work::new("doctor");
    let empty = work.path("empty");
    std::fs::create_dir_all(&empty).expect("the folder is made");
    let report = doctor_json(&work, &empty);
    for key in [
        "version",
        "mode",
        "lua",
        "lpeg",
        "server",
        "highlight_syntaxes",
        "user_data_dir",
        "user_data_dir_exists",
        "csl_locales",
        "config",
        "pdf_engines",
    ] {
        assert!(report.get(key).is_some(), "{key}");
    }
    assert_eq!(report["pandoc_on_path"], serde_json::Value::Null);
    assert_eq!(report["pandoc_is_weavon"], false);
    let text = run(&work, &["doctor"], |command| {
        command.env("PATH", &empty);
    });
    assert!(
        text.stdout.contains(
            "pandoc on path: not found\n  hint: run weavon setup pandoc to turn drop-in mode on\n"
        ),
        "{}",
        text.stdout
    );

    let linked = work.path("linked");
    std::fs::create_dir_all(&linked).expect("the folder is made");
    #[cfg(unix)]
    let pandoc = {
        let pandoc = linked.join("pandoc");
        std::os::unix::fs::symlink(WEAVON, &pandoc).expect("the link is made");
        pandoc
    };
    #[cfg(windows)]
    let pandoc = {
        let pandoc = linked.join("pandoc.exe");
        std::fs::copy(WEAVON, &pandoc).expect("the copy is made");
        linked.join("pandoc")
    };
    let report = doctor_json(&work, &linked);
    assert_eq!(report["pandoc_is_weavon"], true);
    assert_eq!(report["pandoc_on_path"], pandoc.display().to_string());
    let text = run(&work, &["doctor"], |command| {
        command.env("PATH", &linked);
    });
    assert!(
        text.stdout.contains(
            "(weavon, drop-in mode is on)\n  hint: run weavon setup pandoc --undo to turn drop-in mode off\n"
        ),
        "{}",
        text.stdout
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let other = work.path("other");
        std::fs::create_dir_all(&other).expect("the folder is made");
        let fake = other.join("pandoc");
        std::fs::write(&fake, tool_path::sh_script("echo pandoc 3.13\n"))
            .expect("the file is written");
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
            .expect("the mode is set");
        let report = doctor_json(&work, &other);
        assert_eq!(report["pandoc_is_weavon"], false);
        assert_eq!(report["pandoc_on_path"], fake.display().to_string());
        let text = run(&work, &["doctor"], |command| {
            command.env("PATH", &other);
        });
        assert!(
            text.stdout.contains(&format!(
                "{} (another program)\n  hint: run weavon setup pandoc to turn drop-in mode on\n",
                fake.display()
            )),
            "{}",
            text.stdout
        );
    }
}

#[test]
fn native_help_leads_with_the_quick_start_and_compat_help_is_unchanged() {
    let work = Work::new("help");
    let native = run(&work, &["--help"], |_| {});
    assert_eq!(native.code, 0);
    assert!(
        native.stdout.starts_with("Weavon converts documents"),
        "{}",
        native.stdout
    );
    let quick = native.stdout.find("Quick start:").expect("a quick start");
    let commands = native.stdout.find("Commands:").expect("a command list");
    assert!(quick < commands);
    let edit_lines = native
        .stdout
        .lines()
        .filter(|line| line.starts_with("    edit "))
        .count();
    assert_eq!(edit_lines, usize::from(cfg!(feature = "office-edit")));
    let search_group_lines = if cfg!(feature = "index") { 4 } else { 0 };
    let edit = "    edit         Edit DOCX, XLSX and PPTX files";
    assert_eq!(
        native.stdout.lines().any(|line| line == edit),
        cfg!(feature = "office-edit")
    );
    assert!(
        native.stdout.lines().count() <= 46 + search_group_lines + edit_lines,
        "{}",
        native.stdout
    );
    let native_stdout = native.stdout.replace("\r\n", "\n");
    for line in [
        "  weavon notes.md -s -o notes.html",
        "  weavon notes.md -o notes.pdf",
        "  weavon build docs --output-dir site",
        "  weavon setup pandoc",
        "    init         Write a starter weavon.yaml or project template\n",
        "    setup        Set up drop-in mode (weavon as pandoc) or fonts\n",
        "    completions  Print a shell completion script\n",
        "    server       Run the HTTP conversion server\n",
        "weavon --help-all",
        "weavon help COMMAND",
    ] {
        assert!(native_stdout.contains(line), "{line}\n{}", native.stdout);
    }
    let native_all = run(&work, &["--help-all"], |_| {});
    assert_eq!(native_all.code, 0, "{}", native_all.stderr);
    let native_all_stdout = native_all.stdout.replace("\r\n", "\n");
    let options = native_all_stdout
        .find("Pandoc options:")
        .expect("the Pandoc options");
    assert!(native_all_stdout.find("Commands:").unwrap() < options);
    let compat = run(&work, &["--compat=pandoc-3.14", "--help"], |_| {});
    assert_eq!(compat.code, 0);
    let compat_stdout = compat.stdout.replace("\r\n", "\n");
    assert!(compat_stdout.starts_with("pandoc [OPTIONS] [FILES]\n"));
    assert!(!compat_stdout.contains("Quick start"));
    assert!(!compat_stdout.contains("--help-all"));
    assert!(!compat_stdout.contains("completions"));
    assert!(!compat_stdout.contains("weavon setup") && !compat_stdout.contains("weavon init"));
    let (_, pandoc_options) = compat_stdout.split_once('\n').expect("a usage line");
    assert!(native_all_stdout.ends_with(pandoc_options));
}

#[test]
fn compat_mode_reads_init_and_setup_as_input_files() {
    let work = Work::new("compat-new");
    for word in ["init", "setup"] {
        let result = run(
            &work,
            &["--compat=pandoc-3.14", word, "--as-pandoc"],
            |_| {},
        );
        assert_eq!(result.code, 6, "{word}: {}", result.stderr);
        assert!(
            result.stderr.contains("Unknown option --as-pandoc."),
            "{}",
            result.stderr
        );
        let result = run(&work, &["--compat=pandoc-3.14", word], |_| {});
        assert_eq!(result.code, 1, "{word}: {}", result.stderr);
        assert!(
            result.stderr.ends_with(&format!(
                "{word}: withBinaryFile: does not exist (No such file or directory)\n"
            )),
            "{}",
            result.stderr
        );
    }
    assert!(!work.path("weavon.yaml").exists());
    assert!(!work.path("pandoc").exists());
}

#[test]
fn init_writes_a_starter_file_that_the_profiles_use() {
    let work = Work::new("init");
    let first = run(&work, &["init"], |_| {});
    assert_eq!(first.code, 0, "{}", first.stderr);
    assert!(
        first
            .stdout
            .starts_with("Created weavon.yaml with the profiles web, pdf and llm.\n"),
        "{}",
        first.stdout
    );
    for line in ["  weavon build .\n", "  weavon doctor\n"] {
        assert!(first.stdout.contains(line), "{line}");
    }
    let starter = std::fs::read_to_string(work.path("weavon.yaml")).expect("the file is written");
    assert!(starter.contains("profiles:\n"));

    std::fs::write(
        work.path("page.html"),
        "<p>Hi <span class=\"x\">there</span></p>\n",
    )
    .expect("the input is written");
    let llm = run(&work, &["page.html", "--profile", "llm"], |_| {});
    assert_eq!(llm.code, 0, "{}", llm.stderr);
    assert_eq!(llm.stdout.replace("\r\n", "\n"), "Hi there\n");
    let web = run(&work, &["page.html", "--profile", "web"], |_| {});
    assert_eq!(web.code, 0, "{}", web.stderr);
    assert!(web.stdout.starts_with("<!DOCTYPE html>"), "{}", web.stdout);
    assert!(!web.stderr.contains("weavon trust"), "{}", web.stderr);
    let config = run(
        &work,
        &["page.html", "--profile", "pdf", "--print-config"],
        |_| {},
    );
    assert_eq!(config.code, 0, "{}", config.stderr);
    assert!(config.stdout.contains("to: pdf"), "{}", config.stdout);
    assert!(!config.stderr.contains("unknown key"), "{}", config.stderr);

    std::fs::write(work.path("weavon.yaml"), "to: docx\n").expect("the file is written");
    let again = run(&work, &["init"], |_| {});
    assert_eq!(again.code, 4);
    assert!(again.stdout.is_empty());
    assert_eq!(
        again.stderr,
        "weavon init: weavon.yaml already exists, so weavon init left it unchanged.\n\
         Use --force to replace it.\n"
    );
    assert_eq!(
        std::fs::read_to_string(work.path("weavon.yaml")).expect("the file is read"),
        "to: docx\n"
    );
    let forced = run(&work, &["init", "--force"], |_| {});
    assert_eq!(forced.code, 0, "{}", forced.stderr);
    assert_eq!(
        std::fs::read_to_string(work.path("weavon.yaml")).expect("the file is read"),
        starter
    );
}

#[test]
fn init_writes_in_a_new_folder_and_rejects_bad_arguments() {
    let work = Work::new("init-dir");
    let made = run(&work, &["init", "--dir", "site/docs"], |_| {});
    assert_eq!(made.code, 0, "{}", made.stderr);
    let path = Path::new("site/docs").join("weavon.yaml");
    assert!(
        made.stdout
            .starts_with(&format!("Created {}", path.display())),
        "{}",
        made.stdout
    );
    assert!(work.path("site/docs/weavon.yaml").is_file());
    assert!(!work.path("weavon.yaml").exists());
    let extra = run(&work, &["init", "notes"], |_| {});
    assert_eq!(extra.code, 6);
    assert!(
        extra.stderr.contains("unexpected argument 'notes'"),
        "{}",
        extra.stderr
    );
    let typo = run(&work, &["init", "--forse"], |_| {});
    assert_eq!(typo.code, 6);
    assert!(
        typo.stderr.contains("Did you mean '--force'?"),
        "{}",
        typo.stderr
    );
    let help = run(&work, &["init", "--help"], |_| {});
    assert_eq!(help.code, 0);
    assert!(
        help.stdout
            .starts_with("Usage: weavon init [--dir DIR] [--force]\n")
    );
}

#[cfg(unix)]
fn pandoc_output(work: &Work, pandoc: &Path, args: &[&str], path: &Path) -> std::process::Output {
    Command::new(pandoc)
        .args(args)
        .current_dir(&work.0)
        .env_clear()
        .env("PATH", path)
        .env("HOME", work.path(".home"))
        .output()
        .expect("pandoc runs")
}

#[cfg(unix)]
#[test]
fn setup_pandoc_links_and_undo_removes_the_link() {
    let work = Work::new("setup");
    let bin = work.path("bin");
    let tools = work.path("tools");
    std::fs::create_dir_all(&bin).expect("the folder is made");
    std::fs::create_dir_all(&tools).expect("the folder is made");
    std::os::unix::fs::symlink(WEAVON, tools.join("weavon")).expect("the link is made");
    let pandoc = bin.join("pandoc");
    let path = std::env::join_paths([&bin, &tools]).expect("a PATH");
    let on_path = |command: &mut Command| {
        command.env("PATH", &path);
    };

    let off = run(&work, &["setup"], on_path);
    assert_eq!(off.code, 0, "{}", off.stderr);
    assert!(
        off.stdout.contains(
            "Drop-in mode is off. No pandoc is on the PATH.\n  Turn it on    weavon setup pandoc\n"
        ),
        "{}",
        off.stdout
    );
    assert!(
        off.stdout.contains("\nShell completions\n"),
        "{}",
        off.stdout
    );

    let dir = bin.to_string_lossy().into_owned();
    let linked = run(&work, &["setup", "pandoc", "--dir", &dir], on_path);
    assert_eq!(linked.code, 0, "{}", linked.stderr);
    assert_eq!(
        linked.stdout,
        format!(
            "Created {}, which runs weavon as pandoc.\n\
             Drop-in mode is on. The command pandoc now runs Weavon in Pandoc {} mode.\n\
             PDF note: 'pandoc notes.md -o notes.pdf' keeps Pandoc's pdflatex default; run 'weavon notes.md -o notes.pdf' to use the built-in PDF engine with no TeX.\n\
             To undo, run 'weavon setup pandoc --undo --dir {dir}'.\n",
            pandoc.display(),
            weavon::PANDOC_VERSION
        )
    );
    assert_eq!(
        std::fs::read_link(&pandoc).expect("pandoc is a link"),
        tools.join("weavon")
    );
    let version = pandoc_output(&work, &pandoc, &["--version"], &bin);
    let version = String::from_utf8_lossy(&version.stdout).into_owned();
    assert!(
        version.starts_with(&format!("pandoc {}\nWeavon ", weavon::PANDOC_VERSION)),
        "{version}"
    );

    std::fs::write(
        work.path("notes.md"),
        "# Title\n\nSome *text*, a [link](https://example.org) and `code`.\n",
    )
    .expect("the file is written");
    let html = ["-f", "markdown", "-t", "html", "notes.md"];
    let through_link = pandoc_output(&work, &pandoc, &html, &bin);
    let compat = Command::new(WEAVON)
        .arg("--compat=pandoc")
        .args(html)
        .current_dir(&work.0)
        .env_clear()
        .output()
        .expect("weavon runs");
    assert!(through_link.status.success() && compat.status.success());
    assert!(
        String::from_utf8_lossy(&through_link.stdout).contains("<h1 id=\"title\">Title</h1>"),
        "{through_link:?}"
    );
    assert_eq!(through_link.stdout, compat.stdout);

    let again = run(&work, &["setup", "pandoc", "--dir", &dir], on_path);
    assert_eq!(again.code, 0, "{}", again.stderr);
    assert!(
        again
            .stdout
            .contains("already runs weavon. Nothing changed.")
    );

    let on = run(&work, &["setup"], on_path);
    assert!(
        on.stdout.contains(&format!(
            "Drop-in mode is on. The pandoc at {} runs weavon.\n  Turn it off   weavon setup pandoc --undo\n",
            pandoc.display()
        )),
        "{}",
        on.stdout
    );

    let removed = run(
        &work,
        &["setup", "pandoc", "--undo", "--dir", &dir],
        on_path,
    );
    assert_eq!(removed.code, 0, "{}", removed.stderr);
    assert_eq!(
        removed.stdout,
        format!(
            "Removed {}. Drop-in mode is off in {dir}.\n\
             Drop-in mode is off. No pandoc is on the PATH.\n",
            pandoc.display()
        )
    );
    assert!(std::fs::symlink_metadata(&pandoc).is_err());
    let nothing = run(&work, &["setup", "pandoc", "--undo"], on_path);
    assert_eq!(nothing.code, 0);
    assert_eq!(
        nothing.stdout,
        "Found no pandoc link to weavon. Nothing changed.\n\
         Drop-in mode is off. No pandoc is on the PATH.\n"
    );

    let old_link = run(&work, &["setup", "--as-pandoc", "--dir", &dir], on_path);
    assert_eq!(old_link.code, 0, "{}", old_link.stderr);
    assert!(std::fs::read_link(&pandoc).is_ok());
    let old_unlink = run(&work, &["setup", "--unlink", "--dir", &dir], on_path);
    assert_eq!(old_unlink.code, 0, "{}", old_unlink.stderr);
    assert!(std::fs::symlink_metadata(&pandoc).is_err());
}

#[cfg(unix)]
#[test]
fn setup_pandoc_saves_another_pandoc_and_undo_restores_its_bytes() {
    use std::os::unix::fs::PermissionsExt;
    let work = Work::new("setup-other");
    let bin = work.path("bin");
    std::fs::create_dir_all(&bin).expect("the folder is made");
    std::os::unix::fs::symlink(WEAVON, bin.join("weavon")).expect("the link is made");
    let pandoc = bin.join("pandoc");
    let saved = bin.join("pandoc.weavon-saved");
    let upstream = tool_path::sh_script("echo pandoc 3.14 from the fixture\n").into_bytes();
    std::fs::write(&pandoc, &upstream).expect("the file is written");
    std::fs::set_permissions(&pandoc, std::fs::Permissions::from_mode(0o755))
        .expect("the mode is set");
    let on_path = |command: &mut Command| {
        command.env("PATH", &bin);
    };
    let kept = |what: &str| {
        assert_eq!(
            std::fs::read(&pandoc).expect("the file is read"),
            upstream,
            "{what}"
        );
        let mode = std::fs::metadata(&pandoc)
            .expect("the file exists")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755, "{what}");
        assert!(std::fs::symlink_metadata(&saved).is_err(), "{what}");
        let version = pandoc_output(&work, &pandoc, &["--version"], &bin);
        assert_eq!(version.stdout, b"pandoc 3.14 from the fixture\n", "{what}");
    };

    let status = run(&work, &["setup"], on_path);
    assert!(
        status.stdout.contains(&format!(
            "Drop-in mode is off. The pandoc at {} is another program.\n  Turn it on    weavon setup pandoc\n",
            pandoc.display()
        )),
        "{}",
        status.stdout
    );

    let linked = run(&work, &["setup", "pandoc"], on_path);
    assert_eq!(linked.code, 0, "{}", linked.stderr);
    assert!(
        linked.stdout.starts_with(&format!(
            "Saved the old {} as {}.\nCreated {}, which runs weavon as pandoc.\nDrop-in mode is on.",
            pandoc.display(),
            saved.display(),
            pandoc.display()
        )),
        "{}",
        linked.stdout
    );
    assert!(
        linked
            .stdout
            .ends_with("To undo, run 'weavon setup pandoc --undo'.\n"),
        "{}",
        linked.stdout
    );
    assert_eq!(
        std::fs::read_link(&pandoc).expect("pandoc is a link"),
        Path::new("weavon")
    );
    assert_eq!(std::fs::read(&saved).expect("the file is read"), upstream);
    let version = pandoc_output(&work, &pandoc, &["--version"], &bin);
    assert!(
        String::from_utf8_lossy(&version.stdout).contains("\nWeavon "),
        "{version:?}"
    );

    let undone = run(&work, &["setup", "pandoc", "--undo"], on_path);
    assert_eq!(undone.code, 0, "{}", undone.stderr);
    assert_eq!(
        undone.stdout,
        format!(
            "Restored {} from {}.\nDrop-in mode is off. The command pandoc now runs {}.\n",
            pandoc.display(),
            saved.display(),
            pandoc.display()
        )
    );
    kept("after setup pandoc --undo");
    let again = run(&work, &["setup", "pandoc", "--undo"], on_path);
    assert_eq!(again.code, 0, "{}", again.stderr);
    assert!(
        again
            .stdout
            .starts_with("Found no pandoc link to weavon. Nothing changed.\n"),
        "{}",
        again.stdout
    );
    kept("after a second undo");

    let dir = bin.to_string_lossy().into_owned();
    let old_refused = run(&work, &["setup", "--as-pandoc"], on_path);
    assert_eq!(old_refused.code, 4);
    assert!(old_refused.stdout.is_empty());
    assert!(
        old_refused.stderr.starts_with(&format!(
            "weavon setup: {} is another program, so weavon setup left it in place.\n\
             Run 'weavon setup pandoc --dir {dir}' to move it to pandoc.weavon-saved and make the link.\n",
            pandoc.display()
        )),
        "{}",
        old_refused.stderr
    );
    kept("after --as-pandoc without --force");
    let unlink_refused = run(&work, &["setup", "--unlink"], on_path);
    assert_eq!(unlink_refused.code, 4);
    assert!(
        unlink_refused
            .stderr
            .contains("is another program, so weavon setup left it in place."),
        "{}",
        unlink_refused.stderr
    );
    kept("after --unlink on another program");

    let forced = run(
        &work,
        &["setup", "--as-pandoc", "--dir", &dir, "--force"],
        on_path,
    );
    assert_eq!(forced.code, 0, "{}", forced.stderr);
    assert_eq!(std::fs::read(&saved).expect("the file is read"), upstream);
    let unlinked = run(&work, &["setup", "--unlink"], on_path);
    assert_eq!(unlinked.code, 0, "{}", unlinked.stderr);
    kept("after the old spellings");

    std::fs::write(&saved, "another saved file").expect("the file is written");
    let refused = run(&work, &["setup", "pandoc"], on_path);
    assert_eq!(refused.code, 4);
    assert!(refused.stdout.is_empty());
    assert!(
        refused
            .stderr
            .contains("then run 'weavon setup pandoc' again."),
        "{}",
        refused.stderr
    );
    assert_eq!(std::fs::read(&pandoc).expect("the file is read"), upstream);
    assert_eq!(
        std::fs::read(&saved).expect("the file is read"),
        b"another saved file"
    );
    std::fs::remove_file(&saved).expect("the file is removed");

    let stale = work.path("stale");
    std::fs::create_dir_all(&stale).expect("the folder is made");
    std::os::unix::fs::symlink("/removed/weavon", stale.join("pandoc")).expect("the link is made");
    let stale_dir = stale.to_string_lossy().into_owned();
    let cleaned = run(
        &work,
        &["setup", "pandoc", "--undo", "--dir", &stale_dir],
        on_path,
    );
    assert_eq!(cleaned.code, 0, "{}", cleaned.stderr);
    assert!(std::fs::symlink_metadata(stale.join("pandoc")).is_err());
    kept("after an undo in another folder");
}

#[cfg(unix)]
#[test]
fn setup_as_pandoc_keeps_its_old_folder_and_leaves_another_pandoc_alone() {
    use std::os::unix::fs::PermissionsExt;
    let work = Work::new("setup-old");
    let first = work.path("first");
    let tools = work.path("tools");
    std::fs::create_dir_all(&first).expect("the folder is made");
    std::fs::create_dir_all(&tools).expect("the folder is made");
    std::os::unix::fs::symlink(WEAVON, tools.join("weavon")).expect("the link is made");
    let other = first.join("pandoc");
    let script = tool_path::sh_script("echo pandoc 3.13\n").into_bytes();
    std::fs::write(&other, &script).expect("the file is written");
    std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o755))
        .expect("the mode is set");
    let path = std::env::join_paths([&first, &tools]).expect("a PATH");
    let on_path = |command: &mut Command| {
        command.env("PATH", &path);
    };
    let link = tools.join("pandoc");
    let untouched = |what: &str| {
        assert_eq!(
            std::fs::read(&other).expect("the file is read"),
            script,
            "{what}"
        );
        assert!(
            std::fs::symlink_metadata(first.join("pandoc.weavon-saved")).is_err(),
            "{what}"
        );
    };

    let linked = run(&work, &["setup", "--as-pandoc"], on_path);
    assert_eq!(linked.code, 0, "{}", linked.stderr);
    assert_eq!(
        std::fs::read_link(&link).expect("pandoc is a link"),
        Path::new("weavon")
    );
    assert!(
        linked
            .stdout
            .contains(&format!("The PATH finds {} first.", other.display())),
        "{}",
        linked.stdout
    );
    assert!(
        linked.stdout.ends_with(&format!(
            "To undo, run 'weavon setup pandoc --undo --dir {}'.\n",
            tools.display()
        )),
        "{}",
        linked.stdout
    );
    untouched("after --as-pandoc");

    let second = run(&work, &["setup", "--as-pandoc"], on_path);
    assert_eq!(second.code, 0, "{}", second.stderr);
    assert!(
        second.stdout.starts_with(&format!(
            "{} already runs weavon. Nothing changed.\n",
            link.display()
        )),
        "{}",
        second.stdout
    );

    let unlinked = run(&work, &["setup", "--unlink"], on_path);
    assert_eq!(unlinked.code, 0, "{}", unlinked.stderr);
    assert!(std::fs::symlink_metadata(&link).is_err());
    let again = run(&work, &["setup", "--unlink"], on_path);
    assert_eq!(again.code, 0, "{}", again.stderr);
    assert!(
        again.stdout.starts_with(&format!(
            "{} has no pandoc link. Nothing changed.\n",
            tools.display()
        )),
        "{}",
        again.stdout
    );
    untouched("after --unlink");
}

#[cfg(unix)]
#[test]
fn setup_unlink_makes_no_folder() {
    use std::os::unix::fs::PermissionsExt;
    let work = Work::new("setup-unlink-folder");
    let tools = work.path("tools");
    std::fs::create_dir_all(&tools).expect("the folder is made");
    std::os::unix::fs::symlink(WEAVON, tools.join("weavon")).expect("the link is made");
    let set_mode = |mode| {
        std::fs::set_permissions(&tools, std::fs::Permissions::from_mode(mode))
            .expect("the mode is set");
    };
    set_mode(0o555);
    let probe = tools.join(".probe");
    let writable = std::fs::write(&probe, "").is_ok();
    let unlinked = run(&work, &["setup", "--unlink"], |command| {
        command.env("PATH", &tools);
    });
    set_mode(0o755);
    if writable {
        return;
    }
    assert_eq!(unlinked.code, 0, "{}", unlinked.stderr);
    let user_bin = work.path(".home").join(".local").join("bin");
    assert!(
        unlinked.stdout.starts_with(&format!(
            "{} has no pandoc link. Nothing changed.\n",
            user_bin.display()
        )),
        "{}",
        unlinked.stdout
    );
    assert!(std::fs::symlink_metadata(&user_bin).is_err());
}

#[cfg(unix)]
#[test]
fn setup_pandoc_trusts_no_relative_path_entry_and_no_copy_of_weavon() {
    use std::os::unix::fs::PermissionsExt;
    let work = Work::new("setup-untrusted");
    let untrusted = work.path("untrusted");
    let copies = work.path("copies");
    let tools = work.path("tools");
    let out = work.path("out");
    for dir in [&untrusted, &copies, &tools, &out] {
        std::fs::create_dir_all(dir).expect("the folder is made");
    }
    for dir in [&untrusted, &copies] {
        let copy = dir.join("weavon");
        std::fs::hard_link(WEAVON, &copy)
            .or_else(|_| std::fs::copy(WEAVON, &copy).map(|_| ()))
            .expect("the copy is made");
    }
    std::os::unix::fs::symlink(WEAVON, tools.join("weavon")).expect("the link is made");
    let other = untrusted.join("pandoc");
    let script = tool_path::sh_script("echo pandoc 3.13\n").into_bytes();
    std::fs::write(&other, &script).expect("the file is written");
    std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o755))
        .expect("the mode is set");

    let relative_first = format!(".:{}", tools.display());
    let made = run(&work, &["setup", "pandoc"], |command| {
        command.current_dir(&untrusted).env("PATH", &relative_first);
    });
    assert_eq!(made.code, 0, "{}", made.stderr);
    assert_eq!(
        std::fs::read_link(tools.join("pandoc")).expect("pandoc is a link"),
        Path::new("weavon")
    );
    assert_eq!(std::fs::read(&other).expect("the file is read"), script);
    assert!(std::fs::symlink_metadata(untrusted.join("pandoc.weavon-saved")).is_err());

    let copy_first = std::env::join_paths([&copies, &tools]).expect("a PATH");
    let out_dir = out.to_string_lossy().into_owned();
    let linked = run(&work, &["setup", "pandoc", "--dir", &out_dir], |command| {
        command.env("PATH", &copy_first);
    });
    assert_eq!(linked.code, 0, "{}", linked.stderr);
    let target = std::fs::read_link(out.join("pandoc")).expect("pandoc is a link");
    assert_eq!(
        std::fs::canonicalize(&target).expect("the target exists"),
        std::fs::canonicalize(WEAVON).expect("weavon exists"),
        "{}",
        target.display()
    );
}

#[test]
fn setup_rejects_conflicting_options() {
    let work = Work::new("setup-options");
    for (args, message) in [
        (
            &["setup", "--as-pandoc", "--unlink"][..],
            "weavon setup: use only one of pandoc, --fonts, --as-pandoc, or --unlink.",
        ),
        (
            &["setup", "pandoc", "--fonts", "cjk"][..],
            "weavon setup: use only one of pandoc, --fonts, --as-pandoc, or --unlink.",
        ),
        (
            &["setup", "--undo"][..],
            "weavon setup: --undo works only with pandoc. Run 'weavon setup pandoc --undo'.",
        ),
        (
            &["setup", "pandoc", "--force"][..],
            "weavon setup: --force works only with --as-pandoc or --fonts.",
        ),
        (
            &["setup", "--dir", "x"][..],
            "weavon setup: --dir works only with pandoc or --fonts.",
        ),
        (
            &["setup", "pandocs"][..],
            "weavon setup: unexpected argument 'pandocs'.",
        ),
    ] {
        let result = run(&work, args, |_| {});
        assert_eq!(result.code, 6, "{args:?}");
        assert!(result.stderr.starts_with(message), "{}", result.stderr);
    }
    let help = run(&work, &["setup", "-h"], |_| {});
    assert_eq!(help.code, 0);
    assert!(help.stdout.starts_with(
        "Usage: weavon setup [pandoc [--undo] | --fonts PACK] [--from DIR] [--dir DIR] [--force]\n"
    ));
}

#[test]
fn llm_markdown_standalone_uses_default_template_and_preserves_empty_template() {
    let work = Work::new("llm-template");
    let html = work.path("page.html");
    std::fs::write(
        &html,
        "<!doctype html><html><head><title>Page</title></head><body><h1>Heading</h1><p>Hello world.</p></body></html>\n",
    )
    .expect("html input is written");
    let empty = work.path("empty.md");
    std::fs::write(&empty, "").expect("empty template is written");

    let standalone = run(
        &work,
        &["-f", "html", "-t", "llm-markdown", "-s", "page.html"],
        |_| {},
    );
    assert_eq!(standalone.code, 0, "{}", standalone.stderr);
    assert_eq!(
        standalone.stdout.replace("\r\n", "\n"),
        "---\ntitle: Page\n---\n\n# Heading\n\nHello world.\n"
    );

    let explicit_empty = run(
        &work,
        &[
            "-f",
            "html",
            "-t",
            "llm-markdown",
            "--template",
            "empty.md",
            "page.html",
        ],
        |_| {},
    );
    assert_eq!(explicit_empty.code, 0, "{}", explicit_empty.stderr);
    assert_eq!(explicit_empty.stdout, "");

    let ssg_standalone = run(
        &work,
        &["-f", "html", "-t", "docusaurus-mdx", "-s", "page.html"],
        |_| {},
    );
    assert_eq!(ssg_standalone.code, 0, "{}", ssg_standalone.stderr);
    assert_eq!(
        ssg_standalone.stdout.replace("\r\n", "\n"),
        "---\ntitle: Page\n---\n\n# Heading\n\nHello world.\n"
    );

    let ssg_empty = run(
        &work,
        &[
            "-f",
            "html",
            "-t",
            "docusaurus-mdx",
            "--template",
            "empty.md",
            "page.html",
        ],
        |_| {},
    );
    assert_eq!(ssg_empty.code, 0, "{}", ssg_empty.stderr);
    assert_eq!(ssg_empty.stdout, "");
}

#[test]
fn version_fast_path_matches_worker_path_for_weavon_and_pandoc() {
    let work = Work::new("version-fast-path");
    let weavon_long = run(&work, &["--version"], |_| {});
    let weavon_short = run(&work, &["-v"], |_| {});
    let weavon_worker = run(&work, &["--compat=native", "--version"], |_| {});
    let weavon_compat_env = run(&work, &["--version"], |cmd| {
        cmd.env("WEAVON_COMPAT", "pandoc-3.14");
    });
    let weavon_compat_bad = run(&work, &["--version"], |cmd| {
        cmd.env("WEAVON_COMPAT", "not-a-mode");
    });
    // `weavon.yaml` must not alter `--version` output (nor be required).
    std::fs::write(work.path("weavon.yaml"), "data-dir: /custom/data\n").expect("write config");
    let weavon_with_config = run(&work, &["--version"], |_| {});
    assert_eq!(weavon_long.code, 0, "{}", weavon_long.stderr);
    assert_eq!(weavon_short.code, 0, "{}", weavon_short.stderr);
    assert_eq!(weavon_worker.code, 0, "{}", weavon_worker.stderr);
    assert_eq!(weavon_compat_env.code, 0, "{}", weavon_compat_env.stderr);
    assert_eq!(weavon_with_config.code, 0, "{}", weavon_with_config.stderr);
    assert_eq!(weavon_long.stdout, weavon_short.stdout);
    assert_eq!(weavon_long.stdout, weavon_worker.stdout);
    assert_eq!(weavon_long.stdout, weavon_compat_env.stdout);
    assert_eq!(weavon_long.stdout, weavon_with_config.stdout);
    assert!(weavon_long.stdout.starts_with("weavon "));
    assert_eq!(weavon_compat_bad.code, 6);
    assert!(
        weavon_compat_bad
            .stderr
            .contains("Unknown WEAVON_COMPAT value 'not-a-mode'")
    );

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let pandoc_long = run(&work, &["--version"], |cmd| {
            cmd.arg0("pandoc");
        });
        let pandoc_short = run(&work, &["-v"], |cmd| {
            cmd.arg0("pandoc");
        });
        let pandoc_worker = run(&work, &["--compat=pandoc-3.14", "--version"], |cmd| {
            cmd.arg0("pandoc");
        });
        assert_eq!(pandoc_long.code, 0, "{}", pandoc_long.stderr);
        assert_eq!(pandoc_short.code, 0, "{}", pandoc_short.stderr);
        assert_eq!(pandoc_worker.code, 0, "{}", pandoc_worker.stderr);
        assert_eq!(pandoc_long.stdout, pandoc_short.stdout);
        assert_eq!(pandoc_long.stdout, pandoc_worker.stdout);
        assert!(pandoc_long.stdout.starts_with("pandoc 3.14\n"));
        // Native `weavon --version` has a single version header line (no duplicate Weavon line);
        // everything from `Features:` onward matches `pandoc --version`.
        fn after_features(s: &str) -> Option<&str> {
            s.find("Features:").map(|idx| &s[idx..])
        }
        assert_eq!(
            after_features(&weavon_long.stdout),
            after_features(&pandoc_long.stdout),
        );
        assert!(
            !weavon_long.stdout.contains("\nWeavon "),
            "native --version should not repeat version on two lines: {}",
            weavon_long.stdout
        );
    }
}

#[test]
fn native_cli_ux_overhaul_preserves_pandoc_compat() {
    let work = Work::new("cli-ux-overhaul");
    std::fs::write(work.path("notes.md"), "# Hello\n\nBody.\n").unwrap();

    // 1. Native PDF defaults to embedded without needing `--pdf-engine=embedded`.
    let pdf = run(&work, &["notes.md", "-o", "notes.pdf"], |_| {});
    assert_eq!(pdf.code, 0, "{}", pdf.stderr);
    assert!(
        std::fs::read(work.path("notes.pdf"))
            .unwrap()
            .starts_with(b"%PDF-")
    );

    // Invalid `--pdf-engine` lists `embedded` first in native mode, omitted in compat mode.
    let bad_native = run(
        &work,
        &["notes.md", "-o", "bad.pdf", "--pdf-engine=bogus"],
        |_| {},
    );
    assert_eq!(bad_native.code, 6);
    assert!(
        bad_native
            .stderr
            .starts_with("Argument of --pdf-engine must be one of\n\tembedded\n"),
        "{}",
        bad_native.stderr
    );
    let bad_compat = run(
        &work,
        &[
            "--compat=pandoc-3.14",
            "notes.md",
            "-o",
            "bad.pdf",
            "--pdf-engine=bogus",
        ],
        |_| {},
    );
    assert_eq!(bad_compat.code, 6);
    assert!(
        !bad_compat.stderr.contains("embedded"),
        "{}",
        bad_compat.stderr
    );

    // 2. `weavon help [SUBCOMMAND]` and `weavon convert` work in native mode.
    let help_diff = run(&work, &["help", "diff"], |_| {});
    assert_eq!(help_diff.code, 0, "{}", help_diff.stderr);
    assert!(help_diff.stdout.starts_with("Usage: weavon diff"));

    let conv = run(&work, &["convert", "notes.md", "-t", "html"], |_| {});
    assert_eq!(conv.code, 0, "{}", conv.stderr);
    assert!(conv.stdout.contains("<h1 id=\"hello\">Hello</h1>"));

    // 3. Typo'd subcommand suggests the right subcommand without spurious format-guess warnings.
    let typo = run(&work, &["diffx", "notes.md"], |_| {});
    assert_eq!(typo.code, 6);
    assert!(
        typo.stderr.contains("error: no file or command 'diffx'")
            && typo.stderr.contains("did you mean 'weavon diff'?"),
        "{}",
        typo.stderr
    );
    assert!(
        !typo.stderr.contains("Could not deduce format"),
        "{}",
        typo.stderr
    );

    // 4. Clean missing-file errors in native mode & subcommands, exact Haskell error in compat mode.
    let missing_native = run(&work, &["notez.md"], |_| {});
    assert_eq!(missing_native.code, 1);
    assert!(
        missing_native
            .stderr
            .contains("error: cannot read notez.md: no such file")
            && missing_native.stderr.contains("did you mean 'notes.md'?"),
        "{}",
        missing_native.stderr
    );
    assert!(!missing_native.stderr.contains("withBinaryFile"));

    let missing_lint = run(&work, &["lint", "missing.md"], |_| {});
    assert_eq!(missing_lint.code, 1);
    assert!(
        missing_lint
            .stderr
            .contains("error: cannot read missing.md: no such file")
            && !missing_lint.stderr.contains("withBinaryFile"),
        "{}",
        missing_lint.stderr
    );

    let missing_compat = run(&work, &["--compat=pandoc-3.14", "missing.md"], |_| {});
    assert_eq!(missing_compat.code, 1);
    assert!(
        missing_compat
            .stderr
            .contains("missing.md: withBinaryFile: does not exist (No such file or directory)"),
        "{}",
        missing_compat.stderr
    );

    // 5. `weavon build notes.md` defaults `--output-dir` to `dist`.
    let build_default = run(&work, &["build", "notes.md"], |_| {});
    assert_eq!(build_default.code, 0, "{}", build_default.stderr);
    assert!(work.path("dist/notes.html").is_file());

    // 6. Native standalone HTML emits `weavon <ver>` generator; compat keeps `pandoc <!-- fact:pandoc_version_num -->3.14<!-- /fact -->`.
    let native_html = run(&work, &["-s", "notes.md"], |_| {});
    assert_eq!(native_html.code, 0, "{}", native_html.stderr);
    assert!(
        native_html.stdout.contains(&format!(
            "<meta name=\"generator\" content=\"weavon {}\" />",
            weavon::WEAVON_VERSION
        )),
        "{}",
        native_html.stdout
    );
    let compat_html = run(&work, &["--compat=pandoc-3.14", "-s", "notes.md"], |_| {});
    assert_eq!(compat_html.code, 0, "{}", compat_html.stderr);
    assert!(
        compat_html
            .stdout
            .contains("<meta name=\"generator\" content=\"pandoc 3.14\" />"),
        "{}",
        compat_html.stdout
    );

    // 7. `lint` sorts findings by line/col order.
    std::fs::write(
        work.path("lint_order.md"),
        "# Top\n\n![](missing.png)\n\n### Skipped\n",
    )
    .unwrap();
    let lint_out = run(
        &work,
        &["lint", "--diagnostics=json", "lint_order.md"],
        |_| {},
    );
    let findings: Vec<serde_json::Value> = serde_json::from_str(&lint_out.stdout).unwrap();
    let lines: Vec<u64> = findings
        .iter()
        .filter_map(|f| f["location"]["start_line"].as_u64())
        .collect();
    let mut sorted_lines = lines.clone();
    sorted_lines.sort_unstable();
    assert_eq!(
        lines, sorted_lines,
        "findings out of line order: {findings:?}"
    );

    // 8. `--print-config` tags implicit compat as `# default` and explicit `--compat` as `# command line`,
    // and displays project config path relative to cwd.
    std::fs::write(work.path("weavon.yaml"), "to: html\n").unwrap();
    let pc_default = run(&work, &["--print-config"], |_| {});
    assert_eq!(pc_default.code, 0, "{}", pc_default.stderr);
    assert!(
        pc_default.stdout.contains("compat: native  # default"),
        "{}",
        pc_default.stdout
    );
    assert!(
        pc_default.stdout.contains("# project file: weavon.yaml\n"),
        "{}",
        pc_default.stdout
    );
    let pc_explicit = run(&work, &["--compat=native", "--print-config"], |_| {});
    assert!(
        pc_explicit
            .stdout
            .contains("compat: native  # command line"),
        "{}",
        pc_explicit.stdout
    );

    // 9. `setup --help` references <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->, and standardized subcommand help pages include Options & -h, --help.
    let setup_help = run(&work, &["setup", "--help"], |_| {});
    assert!(setup_help.stdout.contains("Pandoc 3.14 mode"));
    assert!(!setup_help.stdout.contains("Pandoc 3.13"));
    for cmd in ["extract", "redact", "git-setup", "server"] {
        let h = run(&work, &[cmd, "--help"], |_| {});
        assert_eq!(h.code, 0, "{cmd}: {}", h.stderr);
        assert!(h.stdout.contains("Options:"), "{cmd}: {}", h.stdout);
        assert!(h.stdout.contains("-h, --help"), "{cmd}: {}", h.stdout);
    }
}

#[test]
fn ux_recheck_fixes_prevent_output_nesting_and_book_cli_edge_cases() {
    let work = Work::new("ux-recheck");

    // 1. `weavon build .` must never re-convert its own output across default `dist` and custom `--output-dir`.
    std::fs::write(work.path("notes.md"), "# Field Notes\n\nHello.\n").unwrap();
    let r1 = run(&work, &["build", "."], |_| {});
    assert_eq!(r1.code, 0, "{}", r1.stderr);
    assert!(r1.stderr.contains("Converted 1/1 files"), "{}", r1.stderr);
    assert!(work.path("dist/notes.html").is_file());

    let r2 = run(&work, &["build", ".", "--output-dir", "site"], |_| {});
    assert_eq!(r2.code, 0, "{}", r2.stderr);
    assert!(r2.stderr.contains("Converted 1/1 files"), "{}", r2.stderr);
    assert!(work.path("site/notes.html").is_file());
    assert!(!work.path("site/dist").exists(), "dist/ leaked into site/");

    let r3 = run(&work, &["build", "."], |_| {});
    assert_eq!(r3.code, 0, "{}", r3.stderr);
    assert!(r3.stderr.contains("Converted 1/1 files"), "{}", r3.stderr);
    assert!(!work.path("dist/site").exists(), "site/ leaked into dist/");

    // 2. `--` suppresses subcommand typo hint and reports missing file cleanly.
    let dash_file = run(&work, &["--", "diffx"], |_| {});
    assert_eq!(dash_file.code, 1, "{}", dash_file.stderr);
    assert!(
        dash_file.stderr.contains("cannot read diffx"),
        "{}",
        dash_file.stderr
    );
    assert!(
        !dash_file.stderr.contains("did you mean 'weavon diff'"),
        "{}",
        dash_file.stderr
    );

    // 3. `weavon help --help` and `weavon help convert` work directly.
    let help_flag = run(&work, &["help", "--help"], |_| {});
    assert_eq!(help_flag.code, 0, "{}", help_flag.stderr);
    assert!(
        help_flag.stdout.contains("Usage: weavon help"),
        "{}",
        help_flag.stdout
    );

    let help_conv = run(&work, &["help", "convert"], |_| {});
    assert_eq!(help_conv.code, 0, "{}", help_conv.stderr);
    assert!(
        help_conv.stdout.contains("--pdf-engine"),
        "{}",
        help_conv.stdout
    );

    // 4. Book `--toc=false`, extra positional rejection, and subdirectory `pdf-css` resolution.
    let book_dir = work.path("book");
    let sub_dir = book_dir.join("sub");
    std::fs::create_dir_all(&sub_dir).unwrap();
    std::fs::write(
        book_dir.join("weavon.yaml"),
        "title: Book\nchapters:\n  - ch1.md\ntoc: true\nmetadata:\n  pdf-css: skin.css\ntargets:\n  - html\n  - pdf\n",
    )
    .unwrap();
    std::fs::write(book_dir.join("ch1.md"), "# Chapter One\n\nBody.\n").unwrap();
    std::fs::write(book_dir.join("skin.css"), "@page { size: a5; }\n").unwrap();

    let trust = run(&work, &["trust", "book/weavon.yaml"], |_| {});
    assert_eq!(trust.code, 0, "{}", trust.stderr);
    let in_book = |command: &mut Command| {
        command.current_dir(&book_dir);
    };

    // Extra positional argument with chapters configured must fail instead of being silently ignored.
    let extra_pos = run(&work, &["build", "--target", "html", "missing.md"], in_book);
    assert_ne!(extra_pos.code, 0);
    let extra_err = &extra_pos.stderr;
    assert!(
        extra_err.contains("unexpected input 'missing.md'"),
        "{extra_err}"
    );

    // `--toc=false` disables TOC in book mode.
    let no_toc = run(
        &work,
        &["build", "--target", "html", "--toc=false"],
        in_book,
    );
    assert_eq!(no_toc.code, 0, "{}", no_toc.stderr);
    let html = std::fs::read_to_string(book_dir.join("dist/index.html")).unwrap();
    assert!(
        !html.contains("id=\"TOC\""),
        "TOC should be disabled: {html}"
    );

    // Running from a subdirectory resolves `metadata.pdf-css: skin.css` relative to project root (A5: ~419.53 x 595.28 pt).
    let sub_pdf = run(&work, &["build", "--target", "pdf"], |command| {
        command.current_dir(&sub_dir);
    });
    assert_eq!(sub_pdf.code, 0, "{}", sub_pdf.stderr);
    let pdf_bytes = std::fs::read(book_dir.join("dist/ch1.pdf")).unwrap();
    let pdf_text = String::from_utf8_lossy(&pdf_bytes);
    assert!(
        pdf_text.contains("/MediaBox [0 0 419.") || pdf_text.contains("/MediaBox [0 0 420"),
        "expected A5 MediaBox from skin.css when run from subdirectory, stderr: {}",
        sub_pdf.stderr
    );
}

#[cfg(unix)]
#[test]
fn inspect_and_doctor_show_a_config_path_with_no_control_character() {
    let work = Work::new("control-path");
    let project = work.path("p\u{1b}[1m\u{9b}\u{7f}\r");
    std::fs::create_dir_all(&project).expect("the project folder is made");
    std::fs::write(project.join("weavon.yaml"), "to: html\n").expect("the config is written");
    std::fs::write(project.join("doc.md"), "x\n").expect("the document is written");
    for args in [&["inspect", "doc.md"][..], &["doctor"][..]] {
        let result = run(&work, args, |command| {
            command.current_dir(&project);
        });
        assert_eq!(result.code, 0, "{args:?}: {}", result.stderr);
        assert!(
            result.stdout.contains("\u{241b}[1m"),
            "{args:?}: {}",
            result.stdout
        );
        assert!(
            !result.stdout.chars().any(|c| c.is_control() && c != '\n'),
            "{args:?}: {:?}",
            result.stdout
        );
    }
}

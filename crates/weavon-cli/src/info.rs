//! The information commands: `--help`, `--version`, the lists and the
//! printing of the default files.

use weavon::ast::SortCold as _;
use weavon::{CompatMode, FormatId, Result, format_extensions};

use crate::cli::{HIGHLIGHT_STYLES, InfoCommand, Shell};
use crate::subsystem;

fn highlight_languages_text() -> &'static str {
    crate::cold_text::get(crate::cold_text::INFO_HIGHLIGHT_LANGUAGES)
}

/// Returns the input format names of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
pub fn input_formats() -> std::iter::Rev<std::str::Lines<'static>> {
    crate::cold_text::get(crate::cold_text::INFO_INPUT_FORMATS)
        .lines()
        .rev()
}

/// Returns the output format names of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
pub fn output_formats() -> std::iter::Rev<std::str::Lines<'static>> {
    crate::cold_text::get(crate::cold_text::INFO_OUTPUT_FORMATS)
        .lines()
        .rev()
}

fn extension_order_pos(name: &str) -> Option<usize> {
    crate::cold_text::get(crate::cold_text::INFO_EXTENSION_ORDER)
        .lines()
        .position(|item| item == name)
}

const COPYRIGHT: &str = "Copyright (C) 2026 The Weavon contributors.\n\
This is free software; licensed under MIT OR Apache-2.0. There is no\n\
warranty, not even for merchantability or fitness for a particular purpose.\n";

/// Appends the first two lines of `--version` without formatting overhead.
///
/// The first line names Pandoc when the program name is `pandoc`, so that
/// tools that check the version keep working. The second line names Weavon.
fn push_version_head(buf: &mut String, program: &str) {
    if program == "pandoc" {
        buf.push_str("pandoc ");
        buf.push_str(weavon::PANDOC_VERSION);
        buf.push_str("\nWeavon ");
        buf.push_str(weavon::WEAVON_VERSION);
        buf.push_str(" (compatible with Pandoc ");
        buf.push_str(weavon::PANDOC_VERSION);
        buf.push_str(")\n");
    } else {
        buf.push_str("weavon ");
        buf.push_str(weavon::WEAVON_VERSION);
        buf.push_str(" (compatible with Pandoc ");
        buf.push_str(weavon::PANDOC_VERSION);
        buf.push_str(")\n");
    }
}

/// Returns the text of `--version` or `-v` as a separate argument.
pub fn version_text(program: &str, user_data_dir: &str) -> String {
    let data_dirs = crate::pandoc_data_dirs_raw();
    version_text_with_data_dirs(program, user_data_dir, data_dirs.as_deref())
}

/// Returns the text of `--version` with an explicit `PANDOC_DATA_DIRS` value.
pub fn version_text_with_data_dirs(
    program: &str,
    user_data_dir: &str,
    pandoc_data_dirs: Option<&str>,
) -> String {
    let mut text = String::with_capacity(
        256 + user_data_dir.len() + pandoc_data_dirs.map_or(0, |v| v.len() + 20),
    );
    push_version_head(&mut text, program);
    text.push_str("Features: ");
    text.push_str(SERVER_FEATURE);
    text.push(' ');
    text.push_str(LUA_FEATURE);
    text.push_str("\nUser data directory: ");
    text.push_str(user_data_dir);
    text.push('\n');
    if let Some(dirs) = pandoc_data_dirs {
        text.push_str("PANDOC_DATA_DIRS: ");
        text.push_str(dirs);
        text.push('\n');
    }
    text.push_str(COPYRIGHT);
    text
}

const SERVER_FEATURE: &str = if cfg!(feature = "server") {
    "+server"
} else {
    "-server"
};

const LUA_FEATURE: &str = if cfg!(feature = "lua") {
    "+lua"
} else {
    "-lua"
};

/// Returns the text of a version option that the parser finds, for example `-sv`.
pub fn short_version_text(program: &str, user_data_dir: &str) -> String {
    let data_dirs = crate::pandoc_data_dirs_raw();
    short_version_text_with_data_dirs(program, user_data_dir, data_dirs.as_deref())
}

/// Returns the short version text with an explicit `PANDOC_DATA_DIRS` value.
pub fn short_version_text_with_data_dirs(
    program: &str,
    user_data_dir: &str,
    pandoc_data_dirs: Option<&str>,
) -> String {
    let mut text = String::with_capacity(
        240 + user_data_dir.len() + pandoc_data_dirs.map_or(0, |v| v.len() + 20),
    );
    push_version_head(&mut text, program);
    text.push_str("User data directory: ");
    text.push_str(user_data_dir);
    text.push('\n');
    if let Some(dirs) = pandoc_data_dirs {
        text.push_str("PANDOC_DATA_DIRS: ");
        text.push_str(dirs);
        text.push('\n');
    }
    text.push_str(COPYRIGHT);
    text
}

fn lines<'a>(items: impl IntoIterator<Item = &'a str>) -> String {
    let mut iter = items.into_iter();
    lines_dyn(&mut iter)
}

#[inline(never)]
fn lines_dyn(items: &mut dyn Iterator<Item = &str>) -> String {
    let mut text = String::new();
    for item in items {
        text.push_str(item);
        text.push('\n');
    }
    text
}

/// Returns the lines of two lists of names, sorted.
fn sorted_lines<'a>(first: impl IntoIterator<Item = &'a str>, second: &[&'a str]) -> String {
    let mut iter = first.into_iter();
    sorted_lines_dyn(&mut iter, second)
}

#[inline(never)]
fn sorted_lines_dyn<'a>(first: &mut dyn Iterator<Item = &'a str>, second: &[&'a str]) -> String {
    let mut names: Vec<&str> = first.chain(second.iter().copied()).collect();
    names.sort_cold();
    names.dedup();
    lines(names)
}

/// Returns the lines of the native extensions of a format, each off by
/// default (`-x_include`).
fn native_extensions(format: &str) -> String {
    let pandoc = weavon::supported_extensions(format);
    let mut text = String::new();
    for extension in weavon::supported_extensions_for_mode(format, CompatMode::Native).iter() {
        if !pandoc.contains(extension) {
            text.push('-');
            text.push_str(extension.name());
            text.push('\n');
        }
    }
    text
}

/// Sorts extension names in the order of the extension type of Pandoc.
pub fn sort_extensions(names: &mut [&str]) {
    names.sort_cold_by_key(|name| extension_order_pos(name));
}

/// Returns the output of `--list-extensions` for a format.
pub fn list_extensions(format: &str) -> Result<String> {
    // PDF output goes through another writer, so Pandoc has no extensions for `pdf`.
    let (default, supported) = (format != FormatId::Pdf)
        .then(|| format_extensions(format))
        .flatten()
        .ok_or_else(|| {
            crate::opt_err_fmt(format_args!(
                "{format} is not a recognized reader or writer format"
            ))
        })?;
    let mut text = String::new();
    for name in crate::cold_text::get(crate::cold_text::INFO_EXTENSION_ORDER).lines() {
        if let Some(ext) = weavon::Extension::from_name(name)
            && supported.contains(ext)
        {
            text.push(if default.contains(ext) { '+' } else { '-' });
            text.push_str(name);
            text.push('\n');
        }
    }
    Ok(text)
}

/// Returns the name of the default template of an output format.
pub(crate) fn template_name(format: &str) -> String {
    let name = match FormatId::from_name(format) {
        Some(FormatId::Html) => "html5",
        Some(FormatId::Epub) => "epub3",
        Some(FormatId::Docx) => "openxml",
        Some(FormatId::Odt | FormatId::Fodt) => "opendocument",
        Some(FormatId::Docbook) => "docbook5",
        Some(FormatId::Jats) => "jats_archiving",
        Some(FormatId::Gfm | FormatId::Commonmark | FormatId::CommonmarkX) => "commonmark",
        Some(
            FormatId::MarkdownStrict
            | FormatId::MarkdownPhpextra
            | FormatId::MarkdownGithub
            | FormatId::MarkdownMmd,
        ) => "markdown",
        Some(FormatId::Asciidoctor | FormatId::AsciidocLegacy) => "asciidoc",
        Some(FormatId::Beamer) => "beamer",
        Some(
            FormatId::BbcodeFluxbb
            | FormatId::BbcodeHubzilla
            | FormatId::BbcodePhpbb
            | FormatId::BbcodeSteam
            | FormatId::BbcodeXenforo,
        ) => "bbcode",
        _ => format,
    };
    if name.is_empty() {
        return "templates/default".to_owned();
    }
    weavon_data::concat2("templates/default.", name)
}

/// Returns a shell completion script for the options of the option table.
///
/// Weavon writes its own scripts. The scripts of Pandoc are GPL text.
pub fn completion_script(shell: Shell) -> String {
    match shell {
        Shell::Bash | Shell::Zsh => {
            let mut longs = String::new();
            let mut shorts = String::new();
            for def in crate::opts::OPTIONS {
                for name in def.long_names() {
                    weavon_data::push2(&mut longs, " --", name);
                }
                for c in def.short().chars() {
                    shorts.push_str(" -");
                    shorts.push(c);
                }
            }
            let template = if matches!(shell, Shell::Bash) {
                crate::cold_text::INFO_COMPLETION_BASH
            } else {
                crate::cold_text::INFO_COMPLETION_ZSH
            };
            crate::cold_text::get(template)
                .replace("__SHORTS__", shorts.trim_start())
                .replace("__LONGS__", longs.trim_start())
        }
        Shell::Fish => {
            let mut text = String::from(
                "# Fish completion for pandoc. Generated by Weavon from its option table.\n",
            );
            for def in crate::opts::OPTIONS {
                text.push_str("complete -c pandoc");
                for c in def.short().chars() {
                    text.push_str(" -s ");
                    text.push(c);
                }
                for name in def.long_names() {
                    weavon_data::push2(&mut text, " -l ", name);
                }
                if matches!(def.arg(), crate::opts::Arg::Required(_)) {
                    text.push_str(" -r");
                }
                text.push('\n');
            }
            text
        }
    }
}

fn push_cmd_line(text: &mut String, name: &str, summary: &str) {
    weavon_data::push2(text, "    ", name);
    for _ in name.len()..13 {
        text.push(' ');
    }
    weavon_data::push2(text, summary, "\n");
}

fn push_grouped_commands(text: &mut String) {
    commands(&mut |heading, name, summary| {
        text.push_str(heading);
        push_cmd_line(text, name, summary);
    });
}

pub(crate) fn commands(visit: &mut dyn FnMut(&str, &str, &str)) {
    use crate::subcommands::Subcommand as S;
    visit(
        "  Convert:\n",
        "convert",
        "Convert files or stdin (explicit alias for default action)",
    );
    let search: &[S] = if cfg!(feature = "index") {
        &[S::Index, S::Grep, S::Read]
    } else {
        &[]
    };
    let groups: &[(&str, &[S])] = &[
        ("", &[S::Build, S::Watch, S::Preview, S::Merge]),
        (
            "  Check and compare:\n",
            &[
                S::Lint,
                S::Fmt,
                S::Diff,
                S::Audit,
                S::Inspect,
                S::Pdf,
                S::Edit,
            ],
        ),
        (
            "  AI and retrieval:\n",
            &[S::Extract, S::Chunk, S::Redact, S::Mcp],
        ),
        (
            "  Project and setup:\n",
            &[
                S::Init,
                S::Trust,
                S::Doctor,
                S::Setup,
                S::Completions,
                S::GitSetup,
            ],
        ),
        ("  Search:\n", search),
        ("  Servers:\n", &[S::Lsp]),
    ];
    for &(heading, items) in groups {
        let mut title = heading;
        for &command in items.iter().filter(|command| !command.hidden()) {
            visit(title, command.name(), command.summary());
            title = "";
        }
    }
    if cfg!(feature = "server") {
        let (name, summary) = crate::subcommands::SERVER;
        visit("", name, summary);
    }
}

pub(crate) fn native_help() -> String {
    let mut text = String::from(crate::cold_text::local(
        crate::cold_text::LOCAL_NATIVE_HELP_START,
    ));
    push_grouped_commands(&mut text);
    text.push_str(crate::cold_text::local(
        crate::cold_text::LOCAL_NATIVE_HELP_FOOTER,
    ));
    text
}

/// Returns `weavon --help-all`: quick start, grouped commands, all native
/// options with descriptions, and the full Pandoc option table.
pub(crate) fn native_help_all() -> String {
    let mut text = String::from(crate::cold_text::local(
        crate::cold_text::LOCAL_NATIVE_HELP_START,
    ));
    push_grouped_commands(&mut text);
    text.push_str(crate::cold_text::local(
        crate::cold_text::LOCAL_NATIVE_OPTIONS_HELP,
    ));
    let pandoc = crate::opts::help_text();
    text.push_str(pandoc.split_once('\n').map_or("", |(_, options)| options));
    text
}

/// Runs an information command and returns the bytes for standard output.
///
/// Compat mode gives the text of Pandoc 3.14 byte for byte. Native mode
/// adds the subcommands and the native options to `--help`, the native
/// formats to the format lists, and the native extensions to
/// `--list-extensions`.
pub fn run(
    command: &InfoCommand,
    program: &str,
    user_data_dir: &str,
    mode: CompatMode,
) -> Result<Vec<u8>> {
    let native = mode.is_native();
    let text = match command {
        InfoCommand::Help if native => native_help(),
        InfoCommand::Help => crate::opts::help_text(),
        InfoCommand::HelpAll => native_help_all(),
        InfoCommand::Version => {
            short_version_text(if native { "weavon" } else { program }, user_data_dir)
        }
        InfoCommand::ListInputFormats if native => {
            sorted_lines(input_formats(), weavon::formats::native_reader_names())
        }
        InfoCommand::ListInputFormats => lines(input_formats()),
        InfoCommand::ListOutputFormats if native => {
            sorted_lines(output_formats(), weavon::formats::native_writer_names())
        }
        InfoCommand::ListOutputFormats => lines(output_formats()),
        InfoCommand::ListExtensions(format) => {
            let format = format.as_deref().unwrap_or("markdown");
            let mut text = list_extensions(format)?;
            if native {
                text.push_str(&native_extensions(format));
            }
            text
        }
        InfoCommand::ListHighlightLanguages => highlight_languages_text().to_owned(),
        InfoCommand::ListHighlightStyles => lines(HIGHLIGHT_STYLES),
        InfoCommand::Completion(shell) => completion_script(*shell),
        InfoCommand::PrintDefaultTemplate(format) => {
            let format = if native {
                crate::template::default_template_format(format)
            } else {
                format.as_str()
            };
            return subsystem::default_data_file(&template_name(format));
        }
        InfoCommand::PrintDefaultDataFile(name) => return subsystem::default_data_file(name),
        InfoCommand::PrintHighlightStyle(style) => {
            return crate::convert::print_highlight_style(style, |path| {
                weavon::read_real_file_limited(path, weavon_highlight::MAX_THEME_BYTES)
            });
        }
    };
    Ok(text.into_bytes())
}

/// Converts LF newlines to CRLF when `windows` is true, leaving existing CRLF
/// sequences intact. Matches Pandoc 3.14 Windows stdout behavior for text info
/// commands (`--version`, `--help`, `-D`, `--list-*`, and text default data
/// files), which emit CRLF on Windows regardless of `--eol`.
pub(crate) fn apply_native_eol(bytes: Vec<u8>, windows: bool) -> Vec<u8> {
    if !windows || !bytes.contains(&b'\n') {
        return bytes;
    }
    let extra = bytes.iter().filter(|&&b| b == b'\n').count();
    let mut out = Vec::with_capacity(bytes.len() + extra);
    let mut prev = 0u8;
    for byte in bytes {
        if byte == b'\n' && prev != b'\r' {
            out.push(b'\r');
        }
        out.push(byte);
        prev = byte;
    }
    out
}

/// Returns whether an info command uses OS-native line endings on stdout.
///
/// Probed against Pandoc 3.14 on Windows: `--version`, `--help`, `-D`,
/// `--list-*`, and text `--print-default-data-file` write CRLF on Windows
/// (ignoring `--eol`), whereas `--print-highlight-style` writes LF bytes.
pub(crate) fn command_uses_native_eol(command: &InfoCommand, bytes: &[u8]) -> bool {
    match command {
        InfoCommand::Help
        | InfoCommand::HelpAll
        | InfoCommand::Version
        | InfoCommand::ListInputFormats
        | InfoCommand::ListOutputFormats
        | InfoCommand::ListExtensions(_)
        | InfoCommand::ListHighlightLanguages
        | InfoCommand::ListHighlightStyles
        | InfoCommand::PrintDefaultTemplate(_) => true,
        InfoCommand::PrintDefaultDataFile(_) => {
            !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok()
        }
        InfoCommand::PrintHighlightStyle(_) | InfoCommand::Completion(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_names_pandoc_first_when_the_program_name_is_pandoc() {
        let text = version_text("pandoc", "/h");
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some("pandoc 3.14"));
        assert!(lines.next().is_some_and(|l| l.starts_with("Weavon ")));
        assert_eq!(
            lines.next().unwrap(),
            format!("Features: {SERVER_FEATURE} {LUA_FEATURE}")
        );
        assert_eq!(lines.next(), Some("User data directory: /h"));
        assert!(version_text("weavon", "/h").starts_with("weavon "));
        assert!(!short_version_text("pandoc", "/h").contains("Features"));
    }

    #[test]
    fn version_names_the_weavon_copyright_holders() {
        for program in ["pandoc", "weavon"] {
            for text in [
                version_text(program, "/h"),
                short_version_text(program, "/h"),
            ] {
                assert!(!text.contains("MacFarlane"));
                assert!(text.ends_with(COPYRIGHT));
                assert!(COPYRIGHT.starts_with("Copyright (C) 2026 The Weavon contributors.\n"));
            }
        }
    }

    #[test]
    fn commands_print_the_lists_of_pandoc() {
        let text = |c: InfoCommand| {
            String::from_utf8(run(&c, "pandoc", "/h", CompatMode::Pandoc3_14).unwrap_or_default())
                .unwrap_or_default()
        };
        assert!(text(InfoCommand::Help).starts_with(
            "pandoc [OPTIONS] [FILES]\n  -f FORMAT, -r FORMAT  --from=FORMAT, --read=FORMAT\n"
        ));
        assert!(text(InfoCommand::ListInputFormats).starts_with("asciidoc\nbiblatex\n"));
        assert!(text(InfoCommand::ListOutputFormats).starts_with("ansi\nasciidoc\n"));
        assert!(text(InfoCommand::ListHighlightLanguages).starts_with("abc\nabnf\n"));
        assert_eq!(text(InfoCommand::ListHighlightStyles).lines().count(), 8);
        let bash = text(InfoCommand::Completion(Shell::Bash));
        assert!(
            bash.contains(" --from --read ")
                && bash.ends_with("complete -o default -F _pandoc pandoc\n")
        );
        assert!(text(InfoCommand::Completion(Shell::Zsh)).starts_with("#compdef pandoc\n"));
        let fish = text(InfoCommand::Completion(Shell::Fish));
        assert!(fish.contains("complete -c pandoc -s f -s r -l from -l read -r\n"));
        assert_eq!(fish.lines().count(), 110);
        assert!(
            text(InfoCommand::ListExtensions(None))
                .starts_with("-abbreviations\n-alerts\n+all_symbols_escapable\n")
        );
        assert!(text(InfoCommand::Version).contains("User data directory: /h\n"));
        assert!(
            text(InfoCommand::PrintDefaultTemplate("plain".to_owned()))
                .starts_with("$if(titleblock)$")
        );
        assert!(
            run(
                &InfoCommand::PrintDefaultTemplate("json".to_owned()),
                "pandoc",
                "/h",
                CompatMode::Pandoc3_14
            )
            .is_err()
        );
        assert!(text(InfoCommand::PrintHighlightStyle("kate".to_owned())).starts_with("{"));
        assert!(
            run(
                &InfoCommand::PrintHighlightStyle("a.theme".to_owned()),
                "pandoc",
                "/h",
                CompatMode::Pandoc3_14
            )
            .is_err()
        );
        assert!(list_extensions("pdf").is_err());
    }

    #[test]
    fn native_mode_adds_subcommands_formats_and_extensions() {
        let text = |c: InfoCommand, mode: CompatMode| {
            String::from_utf8(run(&c, "weavon", "/h", mode).unwrap_or_default()).unwrap_or_default()
        };
        let compat = text(InfoCommand::Help, CompatMode::Pandoc3_14);
        let native = text(InfoCommand::Help, CompatMode::Native);
        let native_all = text(InfoCommand::HelpAll, CompatMode::Native);
        assert_eq!(compat, crate::opts::help_text());
        assert!(native.starts_with("Weavon converts documents"), "{native}");
        let search_group_lines = if cfg!(feature = "index") { 4 } else { 0 };
        assert!(
            native.lines().count()
                <= 46 + search_group_lines + usize::from(cfg!(feature = "office-edit")),
            "concise native --help should stay compact, got {} lines:\n{native}",
            native.lines().count()
        );
        let (_, pandoc_options) = compat.split_once('\n').unwrap_or_default();
        assert!(native_all.ends_with(pandoc_options));
        assert!(native.find("Quick start:") < native.find("Commands:"));
        assert!(!native.contains("pandoc [OPTIONS]"));
        assert!(!native_all.contains("pandoc [OPTIONS]"));
        assert!(native.contains("weavon --help-all"));
        assert!(native.contains("weavon help COMMAND"));
        // No duplicate `--pdf-engine=embedded` in native options block.
        assert!(!native_all.contains("--pdf-engine=embedded"));
        for word in [
            "Commands:",
            "    completions  Print a shell completion script",
            "    build        Convert many files or multi-target books in parallel",
            "    watch ",
            "    mcp          Run the Model Context Protocol (MCP) server",
            "    lsp          Run the Language Server Protocol (LSP) server",
            "    preview      Start a live preview server with hot reload",
            "    extract      Extract documents or URLs to Markdown, JSON or chunks",
            "    redact       Redact PII, secrets and metadata deterministically",
            "    git-setup    Configure Git textconv diffs for Office and PDF files",
            "    merge        Generate documents in parallel from a template and dataset",
        ] {
            assert!(native.contains(word), "{word}");
            assert!(!compat.contains(word), "{word}");
        }
        for word in [
            "--preserve-yaml-types",
            "--resolve-citations",
            "--citations-lockfile",
            "--diagram-cache",
            "--pdf-preset",
            "--pdf-standard",
            "--pdf-fallback",
            "--docx-live-fields",
            "--math-svg",
            "--filter-api",
        ] {
            assert!(native_all.contains(word), "{word}");
            assert!(!compat.contains(word), "{word}");
        }
        let inputs = text(InfoCommand::ListInputFormats, CompatMode::Native);
        assert!(inputs.lines().any(|line| line == "obsidian"));
        assert_eq!(
            text(InfoCommand::ListInputFormats, CompatMode::Pandoc3_14),
            lines(input_formats())
        );
        let outputs = text(InfoCommand::ListOutputFormats, CompatMode::Native);
        assert!(outputs.lines().any(|line| line == "llm-markdown"));
        assert_eq!(
            text(InfoCommand::ListOutputFormats, CompatMode::Pandoc3_14),
            lines(output_formats())
        );
        let compat = text(InfoCommand::ListExtensions(None), CompatMode::Pandoc3_14);
        let native = text(InfoCommand::ListExtensions(None), CompatMode::Native);
        assert!(native.starts_with(&compat));
        assert!(native.lines().any(|line| line == "-x_include"), "{native}");
        assert!(native.lines().any(|line| line == "-x_charts"), "{native}");
        assert!(!compat.lines().any(|line| line[1..].starts_with("x_")));
    }

    #[test]
    fn extension_lists_mark_the_default_extensions() {
        let text = list_extensions("json").unwrap_or_default();
        assert_eq!(text, "-east_asian_line_breaks\n");
        assert!(list_extensions("markdown+smart").is_err());
        assert_eq!(template_name("html"), "templates/default.html5");
        assert_eq!(template_name("json"), "templates/default.json");
    }

    #[test]
    fn highlight_languages_and_extension_order_match_pre_pack_fingerprints() {
        let hl = highlight_languages_text();
        assert_eq!(hl.lines().count(), 194);
        let mut fp: u64 = 0xcbf2_9ce4_8422_2325;
        for lang in hl.lines() {
            for byte in lang.bytes().chain([0xFF]) {
                fp = (fp ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        assert_eq!(fp, 0xc01e_7ec8_9366_7429);
        assert!(hl.ends_with('\n'));
        let mut efp: u64 = 0xcbf2_9ce4_8422_2325;
        let ext_text = crate::cold_text::get(crate::cold_text::INFO_EXTENSION_ORDER);
        for name in ext_text.lines() {
            for byte in name.bytes().chain([0xFF]) {
                efp = (efp ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        assert_eq!(efp, 0x1035_43e6_79ce_b4a9);

        let hash_lines = |iter: std::iter::Rev<std::str::Lines<'static>>| {
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for item in iter {
                for byte in item.bytes().chain([0xFF]) {
                    h = (h ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
                }
            }
            h
        };
        assert_eq!(input_formats().count(), 52);
        assert_eq!(hash_lines(input_formats()), 0x993a_dcb9_dc7a_fe42);
        assert_eq!(output_formats().count(), 77);
        assert_eq!(hash_lines(output_formats()), 0xc997_6759_cc72_97ae);
    }

    #[test]
    fn info_native_eol_matches_pandoc_windows_rules() {
        assert_eq!(apply_native_eol(b"a\nb\n".to_vec(), false), b"a\nb\n");
        assert_eq!(apply_native_eol(b"a\nb\n".to_vec(), true), b"a\r\nb\r\n");
        assert_eq!(apply_native_eol(b"a\r\nb\n".to_vec(), true), b"a\r\nb\r\n");
        for cmd in [
            InfoCommand::Help,
            InfoCommand::Version,
            InfoCommand::ListInputFormats,
            InfoCommand::ListOutputFormats,
            InfoCommand::ListExtensions(None),
            InfoCommand::ListHighlightLanguages,
            InfoCommand::ListHighlightStyles,
            InfoCommand::PrintDefaultTemplate("html".to_owned()),
        ] {
            assert!(command_uses_native_eol(&cmd, b"line\n"), "{cmd:?}");
        }
        assert!(command_uses_native_eol(
            &InfoCommand::PrintDefaultDataFile("templates/default.html5".to_owned()),
            b"<html>\n</html>\n"
        ));
        assert!(!command_uses_native_eol(
            &InfoCommand::PrintDefaultDataFile("reference.docx".to_owned()),
            b"PK\x03\x04\x00\n"
        ));
        assert!(!command_uses_native_eol(
            &InfoCommand::PrintHighlightStyle("kate".to_owned()),
            b"{\n}\n"
        ));
        assert!(!command_uses_native_eol(
            &InfoCommand::Completion(Shell::Bash),
            b"#!/bin/sh\n"
        ));
    }
}

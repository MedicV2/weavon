//! The native subcommands (ADR 34 items 5 to 9).
//!
//! Only native mode dispatches them. In compat mode, a word such as `lint`
//! is an input file name, as in <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.

mod args;
mod assets;
mod audit;
pub mod batch;
pub(crate) mod check;
mod chunk;
mod completions;
mod diff;
mod doctor;
mod document;
#[cfg(feature = "office-edit")]
mod edit;
#[cfg(not(feature = "office-edit"))]
mod edit {
    pub(super) const SUMMARY: &str = "Edit Office files in office-edit builds";
    pub(super) const USAGE: &str = "Usage: weavon edit OPERATION FILE [--FIELD VALUE]...\nBuild with the office-edit feature to edit DOCX, XLSX and PPTX files.\n";

    pub(super) fn run(_: &[String]) -> weavon::Result<i32> {
        Err(weavon::Error::Option(USAGE.into()))
    }
}
mod extract;
mod fmt;
mod font_archive;
mod git_setup;
mod index;
mod init;
mod inspect;
mod lint;
mod lsp;
mod mcp;
mod merge;
pub(crate) mod output_record;
mod pdf;
mod preview;
pub mod redact;
mod setup;
mod trust;
mod watch;

use weavon::Result;

#[cfg(all(unix, any(feature = "office-edit", feature = "pdf-edit")))]
fn copy_access_mode(input: &std::path::Path, staged: &std::path::Path) -> std::io::Result<()> {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let metadata = fs::symlink_metadata(input)?;
    if !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "The input is not a regular file.",
        ));
    }
    let mode = metadata.permissions().mode() & 0o777;
    fs::set_permissions(staged, fs::Permissions::from_mode(mode))
}

/// A native subcommand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subcommand {
    /// `weavon init`: a starter `weavon.yaml`.
    Init,
    /// `weavon build`: a parallel batch conversion.
    Build,
    /// `weavon watch`: a conversion again after each change of a dependency.
    Watch,
    /// `weavon chunk`: JSON Lines chunks for retrieval.
    Chunk,
    /// `weavon diff`: a semantic diff of two documents.
    Diff,
    /// `weavon lint`: document checks.
    Lint,
    /// `weavon fmt`: the Markdown formatter.
    Fmt,
    /// `weavon inspect`: the format, the extensions and the tree of a document.
    Inspect,
    /// `weavon doctor`: the environment checks.
    Doctor,
    /// `weavon setup`: the drop-in `pandoc` link.
    Setup,
    /// `weavon completions`: the shell completion scripts.
    Completions,
    /// `weavon mcp`: Model Context Protocol server (stdio and Streamable HTTP).
    Mcp,
    /// `weavon lsp`: Language Server Protocol server over stdio.
    Lsp,
    /// `weavon preview`: live browser preview with hot reload.
    Preview,
    /// `weavon extract`: extract documents and URLs into Markdown, JSON or chunks.
    Extract,
    /// `weavon redact`: deterministic PII, secret and metadata redaction.
    Redact,
    /// `weavon git-setup`: configure Git textconv diffs for binary documents.
    GitSetup,
    /// `weavon merge`: data-driven batch document generation and mail merge.
    Merge,
    /// `weavon audit`: the conversion loss and fidelity report.
    Audit,
    /// `weavon check`: the lint, audit, font, PDF and injection checks.
    Check,
    /// `weavon trust`: the trust record of a `weavon.yaml` file.
    Trust,
    /// `weavon pdf` inspects files and edits them with the `pdf-edit` feature.
    Pdf,
    /// `weavon index`: the search index of a folder.
    Index,
    /// `weavon grep`: a search of a folder or of its index.
    Grep,
    /// `weavon read`: a document or one part of it in a token limit.
    Read,
    /// `weavon edit` edits DOCX, XLSX and PPTX files with the `office-edit` feature.
    Edit,
}

/// The `server` command. The program dispatches it before the other
/// subcommands, so it is not a [`Subcommand`].
pub(crate) const SERVER: (&str, &str) = ("server", "Run the HTTP conversion server");

impl Subcommand {
    /// Each subcommand.
    pub const ALL: [Subcommand; 26] = [
        Subcommand::Init,
        Subcommand::Build,
        Subcommand::Watch,
        Subcommand::Chunk,
        Subcommand::Diff,
        Subcommand::Lint,
        Subcommand::Fmt,
        Subcommand::Inspect,
        Subcommand::Doctor,
        Subcommand::Setup,
        Subcommand::Completions,
        Subcommand::Mcp,
        Subcommand::Lsp,
        Subcommand::Preview,
        Subcommand::Extract,
        Subcommand::Redact,
        Subcommand::GitSetup,
        Subcommand::Merge,
        Subcommand::Audit,
        Subcommand::Check,
        Subcommand::Trust,
        Subcommand::Pdf,
        Subcommand::Index,
        Subcommand::Grep,
        Subcommand::Read,
        Subcommand::Edit,
    ];

    pub(crate) fn hidden(self) -> bool {
        self == Self::Edit && !cfg!(feature = "office-edit")
    }

    /// Returns the word of the subcommand.
    pub fn name(self) -> &'static str {
        match self {
            Subcommand::Init => "init",
            Subcommand::Setup => "setup",
            Subcommand::Chunk => "chunk",
            Subcommand::Diff => "diff",
            Subcommand::Lint => "lint",
            Subcommand::Fmt => "fmt",
            Subcommand::Inspect => "inspect",
            Subcommand::Doctor => "doctor",
            Subcommand::Build => "build",
            Subcommand::Watch => "watch",
            Subcommand::Completions => "completions",
            Subcommand::Mcp => "mcp",
            Subcommand::Lsp => "lsp",
            Subcommand::Preview => "preview",
            Subcommand::Extract => "extract",
            Subcommand::Redact => "redact",
            Subcommand::GitSetup => "git-setup",
            Subcommand::Merge => "merge",
            Subcommand::Audit => "audit",
            Subcommand::Check => "check",
            Subcommand::Trust => "trust",
            Subcommand::Pdf => "pdf",
            Subcommand::Index => "index",
            Subcommand::Grep => "grep",
            Subcommand::Read => "read",
            Subcommand::Edit => "edit",
        }
    }

    /// Returns the one-line summary of the subcommand for `--help` and the
    /// completion scripts.
    pub fn summary(self) -> &'static str {
        match self {
            Self::Pdf => return pdf::SUMMARY,
            Self::Edit => return edit::SUMMARY,
            _ => {}
        }
        if let Some(summary) = index::summary(self) {
            return summary;
        }
        crate::cold_text::get(crate::cold_text::SUBCOMMAND_SUMMARIES)
            .lines()
            .nth(self as usize)
            .unwrap_or_default()
    }

    /// Returns the subcommand for a word.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|command| command.name() == name)
    }

    /// Returns the subcommand of a hidden old name (ADR 0001 rule 5) and the
    /// option that the old name puts before its arguments.
    pub fn from_alias(name: &str) -> Option<(Self, &'static str)> {
        (name == "scan").then_some((Subcommand::Check, "--checks=injection"))
    }

    pub(crate) fn usage(self) -> &'static str {
        use crate::cold_text as ct;
        match self {
            Subcommand::Build => ct::local(ct::LOCAL_USAGE_BATCH),
            Subcommand::Merge => ct::local(ct::LOCAL_USAGE_MERGE),
            Subcommand::Diff => ct::local(ct::LOCAL_USAGE_DIFF),
            Subcommand::Init => ct::get(ct::USAGE_INIT),
            Subcommand::Setup => ct::get(ct::USAGE_SETUP),
            Subcommand::Chunk => ct::get(ct::USAGE_CHUNK),
            Subcommand::Lint => ct::get(ct::USAGE_LINT),
            Subcommand::Fmt => ct::get(ct::USAGE_FMT),
            Subcommand::Inspect => ct::get(ct::USAGE_INSPECT),
            Subcommand::Doctor => ct::get(ct::USAGE_DOCTOR),
            Subcommand::Watch => ct::get(ct::USAGE_WATCH),
            Subcommand::Completions => ct::get(ct::USAGE_COMPLETIONS),
            Subcommand::Mcp => ct::get(ct::USAGE_MCP),
            Subcommand::Lsp => ct::get(ct::USAGE_LSP),
            Subcommand::Preview => ct::get(ct::USAGE_PREVIEW),
            Subcommand::Extract => ct::get(ct::USAGE_EXTRACT),
            Subcommand::Redact => ct::get(ct::USAGE_REDACT),
            Subcommand::GitSetup => ct::get(ct::USAGE_GIT_SETUP),
            Subcommand::Audit => ct::get(ct::USAGE_AUDIT),
            Subcommand::Check => ct::local(ct::LOCAL_USAGE_CHECK),
            Subcommand::Trust => ct::local(ct::LOCAL_USAGE_TRUST),
            Subcommand::Pdf => pdf::USAGE,
            Subcommand::Index => index::usage(index::Job::Index),
            Subcommand::Grep => index::usage(index::Job::Grep),
            Subcommand::Read => index::usage(index::Job::Read),
            Subcommand::Edit => edit::USAGE,
        }
    }
}

/// Runs a subcommand with the arguments after its word and returns the
/// exit code.
///
/// # Errors
///
/// A bad option gives [`weavon::Error::Option`]. A read, conversion or
/// write error stops the subcommand.
pub fn run(command: Subcommand, arguments: &[String]) -> Result<i32> {
    run_with_mode(command, arguments, crate::JsonMode::Off)
}

pub(crate) fn run_with_mode(
    command: Subcommand,
    arguments: &[String],
    json: crate::JsonMode,
) -> Result<i32> {
    let job = index::option_job(command, arguments);
    let help = arguments
        .iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "-h" || arg == "--help");
    if help {
        let usage = job.map_or_else(|| command.usage(), index::usage);
        crate::write_stdout(usage.as_bytes())?;
        return Ok(0);
    }
    if let Some(job) = job {
        return index::run(job, arguments);
    }
    match command {
        Subcommand::Init => init::run(arguments),
        Subcommand::Setup => setup::run(arguments),
        Subcommand::Chunk => chunk::run(arguments),
        Subcommand::Diff => diff::run(arguments),
        Subcommand::Lint => lint::run(arguments),
        Subcommand::Fmt => fmt::run(arguments),
        Subcommand::Inspect => inspect::run(arguments),
        Subcommand::Doctor => doctor::run(arguments),
        Subcommand::Build => batch::run(arguments, json),
        Subcommand::Watch => watch::run(arguments),
        Subcommand::Completions => completions::run(arguments),
        Subcommand::Mcp => mcp::run(arguments),
        Subcommand::Lsp => lsp::run(arguments),
        Subcommand::Preview => preview::run(arguments),
        Subcommand::Extract => extract::run(arguments, json),
        Subcommand::Redact => redact::run(arguments),
        Subcommand::GitSetup => git_setup::run(arguments),
        Subcommand::Merge => merge::run(arguments, json),
        Subcommand::Audit => audit::run(arguments),
        Subcommand::Check => check::run(arguments),
        Subcommand::Trust => trust::run(arguments),
        Subcommand::Pdf => pdf::run(arguments),
        Subcommand::Index => index::run(index::Job::Index, arguments),
        Subcommand::Grep => index::run(index::Job::Grep, arguments),
        Subcommand::Read => index::run(index::Job::Read, arguments),
        Subcommand::Edit => edit::run(arguments),
    }
}

#[cfg(all(test, unix, any(feature = "office-edit", feature = "pdf-edit")))]
#[test]
fn access_mode_rejects_a_symbolic_link_to_a_regular_file() -> std::io::Result<()> {
    use std::fs;
    use std::os::unix::fs::symlink;

    let file = std::env::temp_dir().join(format!("weavon-mode-{}", std::process::id()));
    let link = file.with_extension("link");
    fs::File::create_new(&file)?;
    symlink(&file, &link)?;
    let result = copy_access_mode(&link, &file);
    fs::remove_file(link)?;
    fs::remove_file(file)?;
    assert!(result.is_err());
    Ok(())
}

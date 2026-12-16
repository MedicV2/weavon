//! Re-exports CLI cold static texts from `weavon_data::cold` and local BWT-packed
//! CLI help/template/preview texts decoded lazily via `weavon::decompress_bwt`.

use std::sync::OnceLock;

pub(crate) use weavon_data::cold::get;
pub(crate) const BATCH_BOOK_HTML: usize = weavon_data::cold::CLI_BATCH_BOOK_HTML;
pub(crate) const COMPLETIONS_BASH: usize = weavon_data::cold::CLI_COMPLETIONS_BASH;
pub(crate) const COMPLETIONS_PS1: usize = weavon_data::cold::CLI_COMPLETIONS_PS1;
pub(crate) const COMPLETIONS_ZSH: usize = weavon_data::cold::CLI_COMPLETIONS_ZSH;
pub(crate) const GIT_SETUP_CHECK: usize = weavon_data::cold::CLI_GIT_SETUP_CHECK;
pub(crate) const INFO_COMPLETION_BASH: usize = weavon_data::cold::CLI_INFO_COMPLETION_BASH;
pub(crate) const INFO_COMPLETION_ZSH: usize = weavon_data::cold::CLI_INFO_COMPLETION_ZSH;
pub(crate) const INFO_EXTENSION_ORDER: usize = weavon_data::cold::CLI_INFO_EXTENSION_ORDER;
pub(crate) const INFO_HIGHLIGHT_LANGUAGES: usize = weavon_data::cold::CLI_INFO_HIGHLIGHT_LANGUAGES;
pub(crate) const INFO_INPUT_FORMATS: usize = weavon_data::cold::CLI_INFO_INPUT_FORMATS;
pub(crate) const INFO_OUTPUT_FORMATS: usize = weavon_data::cold::CLI_INFO_OUTPUT_FORMATS;
#[cfg(feature = "server")]
pub(crate) const LIB_NATIVE_SERVER_HELP: usize = weavon_data::cold::CLI_LIB_NATIVE_SERVER_HELP;
pub(crate) const SUBCOMMAND_SUMMARIES: usize = weavon_data::cold::CLI_SUBCOMMAND_SUMMARIES;
pub(crate) const USAGE_AUDIT: usize = weavon_data::cold::CLI_USAGE_AUDIT;
pub(crate) const USAGE_CHUNK: usize = weavon_data::cold::CLI_USAGE_CHUNK;
pub(crate) const USAGE_COMPLETIONS: usize = weavon_data::cold::CLI_USAGE_COMPLETIONS;
pub(crate) const USAGE_DOCTOR: usize = weavon_data::cold::CLI_USAGE_DOCTOR;
pub(crate) const USAGE_EXTRACT: usize = weavon_data::cold::CLI_USAGE_EXTRACT;
pub(crate) const USAGE_FMT: usize = weavon_data::cold::CLI_USAGE_FMT;
pub(crate) const USAGE_GIT_SETUP: usize = weavon_data::cold::CLI_USAGE_GIT_SETUP;
pub(crate) const USAGE_INIT: usize = weavon_data::cold::CLI_USAGE_INIT;
pub(crate) const USAGE_INSPECT: usize = weavon_data::cold::CLI_USAGE_INSPECT;
pub(crate) const USAGE_LINT: usize = weavon_data::cold::CLI_USAGE_LINT;
pub(crate) const USAGE_LSP: usize = weavon_data::cold::CLI_USAGE_LSP;
pub(crate) const USAGE_MCP: usize = weavon_data::cold::CLI_USAGE_MCP;
pub(crate) const USAGE_PREVIEW: usize = weavon_data::cold::CLI_USAGE_PREVIEW;
pub(crate) const USAGE_REDACT: usize = weavon_data::cold::CLI_USAGE_REDACT;
pub(crate) const USAGE_SETUP: usize = weavon_data::cold::CLI_USAGE_SETUP;
pub(crate) const USAGE_WATCH: usize = weavon_data::cold::CLI_USAGE_WATCH;

pub(crate) const LOCAL_USAGE_BATCH: usize = 0;
pub(crate) const LOCAL_USAGE_MERGE: usize = 1;
pub(crate) const LOCAL_USAGE_DIFF: usize = 2;
pub(crate) const LOCAL_NATIVE_HELP_START: usize = 3;
pub(crate) const LOCAL_NATIVE_HELP_FOOTER: usize = 4;
pub(crate) const LOCAL_NATIVE_OPTIONS_HELP: usize = 5;
#[cfg(feature = "server")]
pub(crate) const LOCAL_PREVIEW_CSS: usize = 6;
#[cfg(feature = "server")]
pub(crate) const LOCAL_PREVIEW_SHELL: usize = 7;
#[cfg(feature = "server")]
pub(crate) const LOCAL_PREVIEW_SCRIPT: usize = 8;
pub(crate) const LOCAL_INIT_STARTER: usize = 9;
pub(crate) const LOCAL_INIT_PAPER: usize = 10;
pub(crate) const LOCAL_INIT_RESUME: usize = 11;
pub(crate) const LOCAL_INIT_BOOK: usize = 12;
pub(crate) const LOCAL_INIT_SLIDES: usize = 13;
pub(crate) const LOCAL_INIT_INVOICE: usize = 14;
pub(crate) const LOCAL_INIT_REPORT: usize = 15;
pub(crate) const LOCAL_USAGE_CHECK: usize = 16;
pub(crate) const LOCAL_USAGE_TRUST: usize = 17;
pub(crate) const LOCAL_CONVERT_HELP: usize = 18;

static LOCAL_BLOB: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cli_cold.bwt"));

#[inline(never)]
pub(crate) fn local(index: usize) -> &'static str {
    static TEXT: OnceLock<String> = OnceLock::new();
    let all = TEXT.get_or_init(|| {
        weavon::decompress_bwt(LOCAL_BLOB)
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .unwrap_or_default()
    });
    all.split('\u{c}').nth(index).unwrap_or_default()
}

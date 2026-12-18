//! `weavon chunk`: JSON Lines chunks for retrieval (ADR 34 item 6).

use weavon::Result;
use weavon::rag::{ChunkOptions, chunk_document, chunks_to_jsonl};
use weavon::revision::Sha256Digest;

use super::args::{Arg, Args};
use super::document::{
    LoadOptions, is_stdin, load_bytes, native_context, note_diagnostics, read_bytes, write_output,
};

const KNOWN: &str = "from max-tokens overlap main-content clean base-url output envelope help";

#[inline(never)]
pub(super) fn run(arguments: &[String]) -> Result<i32> {
    let mut args = Args::new("chunk", KNOWN, arguments);
    let mut load_options = LoadOptions::default();
    let mut chunk_options = ChunkOptions::default();
    let mut input = None;
    let mut output = None;
    let mut overlap_given = false;
    let mut envelope = false;
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Option(name, value) => weavon::ast::match_name! { name.as_str(),
                "-f" | "--from" => load_options.from = Some(args.value(&name, value)?),
                "--max-tokens" => chunk_options.max_tokens = args.number(&name, value)?,
                "--overlap" => {
                    chunk_options.overlap_tokens = args.number(&name, value)?;
                    overlap_given = true;
                },
                "--main-content" => {
                    args.flag(&name, value)?;
                    load_options.main_content = true;
                },
                "--clean" => {
                    args.flag(&name, value)?;
                    load_options.clean = true;
                },
                "--base-url" => load_options.base_url = Some(args.value(&name, value)?),
                "--envelope" => {
                    args.flag(&name, value)?;
                    envelope = true;
                },
                "-o" | "--output" => output = Some(args.value(&name, value)?),
                _ => return Err(args.unknown(&name)),
            },
            Arg::Positional(path) if input.is_none() => input = Some(path),
            Arg::Positional(path) => return Err(args.extra(&path)),
        }
    }
    if chunk_options.max_tokens == 0 {
        return Err(crate::opt_err(
            "weavon chunk: --max-tokens must be 1 or more.",
        ));
    }
    // The default overlap (64) is at most half of a smaller chunk, so only
    // an explicit --overlap must be less than --max-tokens.
    if overlap_given && chunk_options.overlap_tokens >= chunk_options.max_tokens {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon chunk: --overlap ({}) must be less than --max-tokens ({}).",
            chunk_options.overlap_tokens, chunk_options.max_tokens
        )));
    }
    let mut context = native_context();
    let input = input.filter(|path| !is_stdin(Some(path)));
    let bytes = read_bytes(input.as_deref(), &mut context)?;
    let input_digest = envelope.then(|| Sha256Digest::of(&bytes));
    let loaded = load_bytes(
        &bytes,
        input.as_deref().unwrap_or_default(),
        &load_options,
        &mut context,
    )?;
    drop(bytes);
    note_diagnostics(&context);
    let chunks = chunk_document(&loaded.doc, &chunk_options, &mut context)?;
    let mut jsonl = chunks_to_jsonl(&chunks);
    if let Some(digest) = input_digest {
        jsonl = crate::envelope::wrap(&jsonl, digest, input.as_deref())?;
    }
    write_output(output.as_deref(), jsonl.as_bytes())?;
    Ok(0)
}

use std::path::Path;

use weavon::Result;
use weavon::ast::json::JsonWriter;
use weavon::locator::{Locator, Part};
use weavon_index::{
    BlockKind, BudgetedRead, DocumentText, IndexConfig, IndexError, Interrupt, OmissionKind, Query,
    QueryMode, SearchHit, UpdateStats, address, read_within,
};

use super::super::args::{Arg, Args};
use super::super::document::{native_context, note, read_bytes, write_output};
use super::Job;
use super::corpus::{Folder, current_index, document_text, index_error, store};

const INDEX_USAGE: &str = "Usage: weavon index [DIR] [OPTIONS]

Builds or updates the search index of the folder DIR in DIR/.weavon/index.
DIR is the current folder by default. A new run reads again only the files
that changed. weavon grep --index searches this index.

Options:
      --rebuild         Read each file again and write a new index.
      --json            Print the summary as a JSON object.
  -h, --help            Show this text.
";

const GREP_USAGE: &str = "Usage: weavon grep QUERY [DIR] [OPTIONS]

Finds the documents in the folder DIR that hold each word of QUERY, best
first. DIR is the current folder by default. Each line gives the address of
the best block, for example docs/terms.md#b4, a tab and the text around the
words. Letter case never counts. The exit code is 1 when no document
matches.

Options:
      --index           Search the index of weavon index DIR, and do not
                        read the files again.
      --kind KIND       Find the words only in title, heading or body
                        blocks.
      --any             Find the documents that hold one word or more.
      --limit N         The largest number of documents (20).
      --json            Print a JSON object.
  -i, --ignore-case     Ignore letter case (always on).
  -h, --help            Show this text.
";

const READ_USAGE: &str = "Usage: weavon read INPUT[#PART] [OPTIONS]

Prints the text of a document, or of one part of it. PART is bM for block
M, pN for page N of a PDF file, or pN/bM. weavon grep prints these
addresses.

With --max-tokens, a long text keeps its headings, the first sentence of
each paragraph and the first and last rows of each table. Each part that
is left out gives the address that reads it, for example
[3 blocks omitted -> read notes.md#b7].

Options:
      --max-tokens N    The largest token estimate of the text.
      --json            Print a JSON object with each part left out.
  -h, --help            Show this text.
";

const VAULT_USAGE: &str = "Usage: weavon build DIR --to vault [OPTIONS]

Writes an offline search page for the documents in the folder DIR. Open
index.html in a browser. The page needs no server and no network.

Options:
      --output-dir DIR  The folder of the vault (vault). A new vault
                        replaces an old vault in this folder.
      --title TEXT      The title of the search page (Search).
  -h, --help            Show this text.
";

const CITATIONS_USAGE: &str = "Usage: weavon inspect DIR --citations [OPTIONS]

Prints the citation graph of the documents in the folder DIR. The graph
tells which document cites which, by DOI, arXiv identifier or title, and
where. It also gives the cross-references in each document. Each path is
relative to DIR.

Options:
  -t, --to FORMAT       json, or dot for Graphviz (json).
  -o, --output FILE     Write to FILE instead of standard output.
  -h, --help            Show this text.
";

const SCHEMA_USAGE: &str = "Usage: weavon extract INPUT --schema SCHEMA [OPTIONS]

Finds the fields of the JSON Schema in the file SCHEMA in a document, and
prints a JSON object. data holds each value found, and evidence gives the
address and the text of each value. missing_required lists each required
field with no value, and conflicts lists each field with two different
values. A field that the document does not give has no value.

Options:
      --schema SCHEMA   The JSON Schema of the fields.
  -o, --output FILE     Write to FILE instead of standard output.
  -h, --help            Show this text.
";

const DEFAULT_HITS: usize = 20;

pub(super) fn usage(job: Job) -> &'static str {
    match job {
        Job::Index => INDEX_USAGE,
        Job::Grep => GREP_USAGE,
        Job::Read => READ_USAGE,
        Job::Vault => VAULT_USAGE,
        Job::Citations => CITATIONS_USAGE,
        Job::Schema => SCHEMA_USAGE,
    }
}

pub(super) fn existing_folder(command: &str, dir: Option<String>) -> Result<String> {
    let dir = dir.unwrap_or_else(|| ".".to_owned());
    if Path::new(&dir).is_dir() {
        Ok(dir)
    } else {
        Err(crate::opt_err_fmt(format_args!(
            "weavon {command}: {dir} is not a folder."
        )))
    }
}

pub(super) fn in_folder(dir: &str, path: &str) -> String {
    match dir.trim_end_matches(['/', '\\']) {
        "." => path.to_owned(),
        "" => weavon_data::concat2("/", path),
        dir => weavon_data::concat3(dir, "/", path),
    }
}

pub(super) fn note_failed(command: &str, dir: &str, failed: &[(String, String)]) {
    for (path, cause) in failed {
        note(&format!(
            "weavon {command}: {} gave no text. {cause}",
            in_folder(dir, path)
        ));
    }
}

fn json_line(write: impl FnOnce(&mut JsonWriter)) -> String {
    let mut w = JsonWriter::new();
    w.object(write);
    let mut text = w.into_string();
    text.push('\n');
    text
}

pub(super) fn index(arguments: &[String]) -> Result<i32> {
    let mut args = Args::new("index", "rebuild json help", arguments);
    let (mut dir, mut rebuild, mut json) = (None, false, false);
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Positional(path) if dir.is_none() => dir = Some(path),
            Arg::Positional(path) => return Err(args.extra(&path)),
            Arg::Option(name, value) => {
                let flag = match name.as_str() {
                    "--rebuild" => &mut rebuild,
                    "--json" => &mut json,
                    _ => return Err(args.unknown(&name)),
                };
                args.flag(&name, value)?;
                *flag = true;
            }
        }
    }
    let dir = existing_folder("index", dir)?;
    let root = Path::new(&dir);
    let (store, config, none) = (store(root), IndexConfig::default(), Interrupt::none());
    let mut folder = Folder::new(root);
    let mut stats = if rebuild {
        store.rebuild(&mut folder, &config, &none)
    } else {
        store.update(&mut folder, &config, &none)
    };
    if let Err(error) = &stats
        && unreadable_index(error)
    {
        note(&format!(
            "weavon index: the index in {} is not valid, so weavon index builds it again. {error}",
            in_folder(&dir, ".weavon/index")
        ));
        folder = Folder::new(root);
        stats = store.rebuild(&mut folder, &config, &none);
    }
    let stats = stats.map_err(index_error)?;
    note_failed("index", &dir, &folder.failed);
    let report = if json {
        index_json(&dir, &stats, &folder.failed)
    } else {
        index_text(&dir, &stats, folder.failed.len())
    };
    write_output(None, report.as_bytes())?;
    Ok(0)
}

fn unreadable_index(error: &IndexError) -> bool {
    matches!(
        error,
        IndexError::NotAnIndex
            | IndexError::UnsupportedVersion(_)
            | IndexError::UnsupportedFlags(_)
            | IndexError::ChecksumMismatch
            | IndexError::Corrupt { .. }
            | IndexError::SegmenterMismatch { .. }
            | IndexError::TokenLimitMismatch { .. }
    )
}

fn documents(stats: &UpdateStats) -> u32 {
    stats.added + stats.updated + stats.unchanged
}

fn index_text(dir: &str, stats: &UpdateStats, failed: usize) -> String {
    let mut text = format!(
        "The index of {dir} has {} documents. {} added, {} changed, {} removed, {} unchanged.\n",
        documents(stats),
        stats.added,
        stats.updated,
        stats.removed,
        stats.unchanged
    );
    if failed > 0 {
        text.push_str(&weavon::ast::join_text!(failed, " files gave no text.\n"));
    }
    text
}

fn index_json(dir: &str, stats: &UpdateStats, failed: &[(String, String)]) -> String {
    json_line(|w| {
        w.field_str("schema", "weavon.index")
            .field_str("schema_version", "1.0")
            .field_str("folder", dir)
            .field_str("index", &in_folder(dir, ".weavon/index"))
            .field_u64("documents", u64::from(documents(stats)))
            .field_u64("added", u64::from(stats.added))
            .field_u64("changed", u64::from(stats.updated))
            .field_u64("removed", u64::from(stats.removed))
            .field_u64("unchanged", u64::from(stats.unchanged))
            .field("failed", |w| {
                w.array(|w| {
                    for (path, cause) in failed {
                        w.item(|w| {
                            w.object(|w| {
                                w.field_str("path", &in_folder(dir, path))
                                    .field_str("error", cause);
                            });
                        });
                    }
                });
            });
    })
}

struct GrepOptions {
    query: String,
    dir: Option<String>,
    stored: bool,
    kind: Option<BlockKind>,
    mode: QueryMode,
    limit: usize,
    json: bool,
}

fn grep_options(arguments: &[String]) -> Result<GrepOptions> {
    let mut args = Args::new(
        "grep",
        "index kind any limit json ignore-case help",
        arguments,
    );
    let mut options = GrepOptions {
        query: String::new(),
        dir: None,
        stored: false,
        kind: None,
        mode: QueryMode::All,
        limit: DEFAULT_HITS,
        json: false,
    };
    let mut query = None;
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Positional(words) if query.is_none() => query = Some(words),
            Arg::Positional(path) if options.dir.is_none() => options.dir = Some(path),
            Arg::Positional(path) => return Err(args.extra(&path)),
            Arg::Option(name, value) => weavon::ast::match_name! { name.as_str(),
                "--kind" => options.kind = Some(block_kind(&args.value(&name, value)?)?),
                "--limit" => options.limit = args.number(&name, value)?,
                "--index" => {
                    args.flag(&name, value)?;
                    options.stored = true;
                },
                "--any" => {
                    args.flag(&name, value)?;
                    options.mode = QueryMode::Any;
                },
                "--json" => {
                    args.flag(&name, value)?;
                    options.json = true;
                },
                "-i" | "--ignore-case" => args.flag(&name, value)?,
                _ => return Err(args.unknown(&name)),
            },
        }
    }
    options.query = query
        .filter(|query| !query.trim().is_empty())
        .ok_or_else(|| crate::opt_err("weavon grep: give the words to find."))?;
    Ok(options)
}

fn block_kind(name: &str) -> Result<BlockKind> {
    weavon::ast::match_name! { name,
        "title" => Ok(BlockKind::Title),
        "heading" => Ok(BlockKind::Heading),
        "body" => Ok(BlockKind::Body),
        _ => Err(crate::opt_err_fmt(format_args!(
            "weavon grep: --kind takes title, heading or body, not '{name}'."
        ))),
    }
}

fn kind_name(kind: BlockKind) -> &'static str {
    match kind {
        BlockKind::Title => "title",
        BlockKind::Heading => "heading",
        BlockKind::Body => "body",
    }
}

pub(super) fn grep(arguments: &[String]) -> Result<i32> {
    let options = grep_options(arguments)?;
    let dir = existing_folder("grep", options.dir.clone())?;
    let root = Path::new(&dir);
    let (config, none) = (IndexConfig::default(), Interrupt::none());
    let index = if options.stored {
        store(root)
            .load(&config, &none)
            .map_err(index_error)?
            .ok_or_else(|| {
                crate::opt_err_fmt(format_args!(
                    "weavon grep: {dir} has no index. Run weavon index {dir} first."
                ))
            })?
    } else {
        let (index, folder) = current_index(root, &config)?;
        note_failed("grep", &dir, &folder.failed);
        index
    };
    let query = Query {
        mode: options.mode,
        limit: options.limit,
        kind: options.kind,
        ..Query::new(&options.query)
    };
    let hits = index.search(&query, &none).map_err(index_error)?;
    let report = if options.json {
        grep_json(&dir, &options.query, &hits)
    } else {
        grep_text(&dir, &hits)
    };
    write_output(None, report.as_bytes())?;
    Ok(i32::from(hits.is_empty()))
}

fn hit_address(dir: &str, hit: &SearchHit<'_>) -> String {
    let path = in_folder(dir, hit.path);
    match hit.locator {
        Some(part) => address(&path, part),
        None => path,
    }
}

fn grep_text(dir: &str, hits: &[SearchHit<'_>]) -> String {
    let mut text = String::new();
    for hit in hits {
        text.push_str(&hit_address(dir, hit));
        text.push('\t');
        for (n, word) in hit.snippet.split_whitespace().enumerate() {
            if n > 0 {
                text.push(' ');
            }
            text.push_str(word);
        }
        text.push('\n');
    }
    text
}

/// Returns a score with 4 decimals, so that the JSON shows no digits of the
/// `f32` to `f64` conversion.
fn score(hit: &SearchHit<'_>) -> f64 {
    (f64::from(hit.score) * 1e4).round() / 1e4
}

fn grep_json(dir: &str, query: &str, hits: &[SearchHit<'_>]) -> String {
    json_line(|w| {
        w.field_str("schema", "weavon.grep")
            .field_str("schema_version", "1.0")
            .field_str("query", query)
            .field("hits", |w| {
                w.array(|w| {
                    for hit in hits {
                        w.item(|w| {
                            w.object(|w| {
                                w.field_str("address", &hit_address(dir, hit))
                                    .field_str("path", &in_folder(dir, hit.path));
                                if let Some(part) = hit.locator {
                                    w.field_str("part", part);
                                }
                                w.field_str("kind", kind_name(hit.kind))
                                    .field_f64("score", score(hit))
                                    .field_bool("phrase", hit.phrase)
                                    .field_str("text", &hit.snippet);
                            });
                        });
                    }
                });
            });
    })
}

pub(super) fn read(arguments: &[String]) -> Result<i32> {
    let mut args = Args::new("read", "max-tokens json help", arguments);
    let (mut input, mut max_tokens, mut json) = (None, None, false);
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Positional(path) if input.is_none() => input = Some(path),
            Arg::Positional(path) => return Err(args.extra(&path)),
            Arg::Option(name, value) => match name.as_str() {
                "--max-tokens" => max_tokens = Some(args.number(&name, value)?),
                "--json" => {
                    args.flag(&name, value)?;
                    json = true;
                }
                _ => return Err(args.unknown(&name)),
            },
        }
    }
    let input = input.ok_or_else(|| crate::opt_err("weavon read: give a file to read."))?;
    let (path, part) = if input.contains('#') {
        let locator: Locator = input.parse().map_err(|error| {
            crate::opt_err_fmt(format_args!(
                "weavon read: {input} is not a valid address. {error}"
            ))
        })?;
        (locator.path().to_owned(), Some(locator.part().clone()))
    } else {
        (input.clone(), None)
    };
    let bytes = read_bytes(Some(&path), &mut native_context())?;
    let mut text = document_text(&path, &bytes)?;
    if let Some(part) = &part {
        text = select(&path, text, part)?;
    } else if text
        .blocks
        .first()
        .is_some_and(|first| first.text == text.title)
    {
        text.title.clear();
    }
    let read = read_within(
        &path,
        &text,
        max_tokens.unwrap_or(usize::MAX),
        &weavon::rag::upper_token_estimate,
        &Interrupt::none(),
    )
    .map_err(index_error)?;
    if let Some(max_tokens) = max_tokens
        && read.text.is_empty()
        && !read.is_complete()
    {
        note(&weavon::ast::join_text!(
            "weavon read: ",
            max_tokens,
            " tokens hold no part of ",
            input,
            ". Give a larger --max-tokens."
        ));
    }
    let report = if json {
        read_json(&input, max_tokens, &read)
    } else if read.text.is_empty() || read.text.ends_with('\n') {
        read.text
    } else {
        read.text + "\n"
    };
    write_output(None, report.as_bytes())?;
    Ok(0)
}

fn select(path: &str, text: DocumentText, part: &Part) -> Result<DocumentText> {
    let named = part.to_string();
    let wanted = |locator: &str| match part {
        Part::Page { .. } => locator
            .strip_prefix(named.as_str())
            .is_some_and(|rest| rest.starts_with('/')),
        _ => locator == named,
    };
    let range = match (text.blocks.first(), text.blocks.last()) {
        (Some(first), Some(last)) => weavon::ast::join_text!(
            "Its parts are ",
            first.locator.as_str(),
            " to ",
            last.locator.as_str(),
            "."
        ),
        _ => "It has no text.".to_owned(),
    };
    if !matches!(
        part,
        Part::Page { .. } | Part::Block { .. } | Part::DocBlock { .. }
    ) {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon read: an address part is bM, pN or pN/bM, not {named}. {range}"
        )));
    }
    let blocks: Vec<_> = text
        .blocks
        .into_iter()
        .filter(|block| wanted(block.locator.as_str()))
        .collect();
    if blocks.is_empty() {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon read: {path} has no part {named} with text. {range}"
        )));
    }
    Ok(DocumentText {
        format: text.format,
        title: String::new(),
        blocks,
    })
}

fn omission_name(kind: OmissionKind) -> &'static str {
    match kind {
        OmissionKind::Title => "title",
        OmissionKind::Blocks => "blocks",
        OmissionKind::Rest => "rest",
        OmissionKind::Rows => "rows",
    }
}

fn read_json(input: &str, max_tokens: Option<usize>, read: &BudgetedRead) -> String {
    json_line(|w| {
        w.field_str("schema", "weavon.read")
            .field_str("schema_version", "1.0")
            .field_str("address", input)
            .field_str("text", &read.text)
            .field_usize("tokens", read.tokens);
        if let Some(max_tokens) = max_tokens {
            w.field_usize("max_tokens", max_tokens);
        }
        w.field_bool("complete", read.is_complete())
            .field("omitted", |w| {
                w.array(|w| {
                    for omission in &read.omissions {
                        w.item(|w| {
                            w.object(|w| {
                                w.field_str("kind", omission_name(omission.kind))
                                    .field_usize("count", omission.count)
                                    .field_str("address", &omission.retry);
                            });
                        });
                    }
                });
            });
    })
}

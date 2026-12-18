//! Fetches the record of a persistent identifier from its resolver.

use weavon_ast::json::{JsonKind, parse_value};
use weavon_core::shared::IntoText;
use weavon_core::shared::percent_encode;
use weavon_core::{Context, Error, FetchRequest, Result};

use super::{
    LockEntry, MAX_FETCH_BYTES, MAX_JSON_DEPTH, collapse_space, csl_year, first_year, scalar_text,
};

/// Returns the URL that gives the record of a persistent identifier. The
/// DOI suffix is one encoded path part and the arXiv identifier is one
/// encoded query value, so neither can change the path of the request.
pub(super) fn fetch_url(scheme: &str, id: &str) -> String {
    weavon_ast::match_name! { scheme,
        "doi" => {
            let (prefix, suffix) = id.split_once('/').unwrap_or((id, ""));
            let mut url = String::from("https://api.crossref.org/works/");
            percent_encode(prefix, b"-._~", &mut url);
            url.push('/');
            percent_encode(suffix, b"-._~:;()", &mut url);
            url
        },
        "arxiv" => {
            let mut url = String::from("https://export.arxiv.org/api/query?id_list=");
            percent_encode(id, b"-._~", &mut url);
            url
        },
        "pmid" => format!(
            "https://api.ncbi.nlm.nih.gov/lit/ctxp/v1/pubmed/?format=csl&id={}",
            id
        ),
        _ => format!("https://openlibrary.org/isbn/{}.json", id),
    }
}

/// Returns the largest reply that the resolver reads: 8 MiB or less when
/// the limits of the context are smaller.
fn fetch_limit(context: &Context) -> usize {
    MAX_FETCH_BYTES.min(usize::try_from(context.limits.max_resource_size).unwrap_or(usize::MAX))
}

/// The longest time for one request of the resolver.
const FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Fetches a URL and returns its body, or a message for a reply over
/// [`fetch_limit`] or a status that is not 2xx.
///
/// The request goes through [`weavon_core::Host::fetch`], so a host that
/// checks URLs, for example [`weavon_core::PolicyHost`], checks each redirect.
fn fetch_body(url: &str, accept: &str, context: &mut Context) -> Result<Vec<u8>> {
    let tf = weavon_core::shared::text_from;
    let headers = [(tf("Accept"), tf(accept))];
    let limit = fetch_limit(context);
    let request = FetchRequest {
        max_bytes: u64::try_from(limit).unwrap_or(u64::MAX),
        timeout: Some(FETCH_TIMEOUT),
        ..FetchRequest::new(url, &headers)
    };
    let response = context.host().fetch(&request)?;
    if !response.is_success() {
        return Err(Error::Http {
            url: tf(url),
            message: weavon_core::shared::text_owned(weavon_ast::join_text!(
                "the server gives the HTTP status ",
                response.status
            )),
        });
    }
    if response.body.len() > limit {
        return Err(Error::Parse(weavon_core::shared::text_owned(
            weavon_ast::join_text!(url, ": the reply has more than ", limit, " bytes"),
        )));
    }
    Ok(response.body)
}

/// Fetches the record of one key and returns its entry.
pub(super) fn fetch_entry(
    key: &str,
    scheme: &str,
    id: &str,
    context: &mut Context,
) -> Result<LockEntry> {
    let url = fetch_url(scheme, id);
    let body = fetch_body(&url, accept(scheme), context)?;
    let text = String::from_utf8_lossy(&body);
    let invalid =
        |message: &str| Error::Parse(weavon_ast::join_text!(url, ": ", message).into_text());
    let mut entry = weavon_ast::match_name! { scheme,
        "doi" => {
            let tape = parse_value(&text, MAX_JSON_DEPTH).map_err(|e| invalid(&e.to_string()))?;
            let root = tape.root();
            let message = root.lookup("message").unwrap_or(root);
            let mut entry = LockEntry::from_csl(key, message);
            entry.entry_type = crossref_type(&entry.entry_type).to_owned();
            if entry.year.is_none() {
                entry.year = [
                    "published-print",
                    "published-online",
                    "published",
                    "created",
                ]
                .iter()
                .find_map(|field| message.lookup(field).and_then(|date| csl_year(&date)));
            }
            entry
        },
        "arxiv" => {
            parse_arxiv(key, &text).ok_or_else(|| invalid("the reply has no arXiv entry"))?
        },
        "pmid" => {
            let tape = parse_value(&text, MAX_JSON_DEPTH).map_err(|e| invalid(&e.to_string()))?;
            let root = tape.root();
            let record = if root.kind() == JsonKind::Array {
                root.items()
                    .next()
                    .ok_or_else(|| invalid("the reply is empty"))?
            } else {
                root
            };
            LockEntry::from_csl(key, record)
        },
        _ => parse_open_library(key, &text, context).map_err(|message| invalid(&message))?,
    };
    if entry.title.is_empty() {
        return Err(invalid("the record has no title"));
    }
    entry.id = key.to_owned();
    weavon_ast::match_name! { scheme,
        "doi" => entry.doi = Some(id.to_owned()),
        "arxiv" => entry.arxiv = Some(id.to_owned()),
        "pmid" => entry.pmid = Some(id.to_owned()),
        _ => entry.isbn = Some(id.to_owned()),
    }
    Ok(entry)
}

/// Returns the `Accept` header of a request. For a DOI, the resolver asks
/// for CSL JSON first; the Crossref reply with a `message` object also works.
fn accept(scheme: &str) -> &'static str {
    match scheme {
        "doi" => "application/vnd.citationstyles.csl+json, application/json;q=0.9",
        "arxiv" => "application/atom+xml",
        _ => "application/json",
    }
}

/// Maps a Crossref work type to a CSL type.
fn crossref_type(kind: &str) -> &str {
    weavon_ast::match_name! { kind,
        "journal-article" => "article-journal",
        "book-chapter" | "book-section" | "book-part" => "chapter",
        "proceedings-article" => "paper-conference",
        "book" | "monograph" | "edited-book" | "reference-book" => "book",
        "posted-content" => "article",
        "dissertation" => "thesis",
        "report" => "report",
        "dataset" => "dataset",
        "article-journal" | "chapter" | "paper-conference" | "thesis" | "article" => kind,
        _ => "article",
    }
}

/// Reads the first `<entry>` of an arXiv Atom feed.
pub(super) fn parse_arxiv(key: &str, xml: &str) -> Option<LockEntry> {
    let entry = element(xml, "entry")?;
    let title = collapse_space(&xml_text(element(entry, "title")?));
    if title.is_empty() || title == "Error" {
        return None;
    }
    let mut authors = Vec::new();
    let mut rest = entry;
    while let Some((_, block)) = rest.split_once("<author") {
        // `<author>` must not match `<author-info>`.
        if !block.starts_with(|c: char| c == '>' || c.is_ascii_whitespace()) {
            rest = block;
            continue;
        }
        let Some((inner, tail)) = block.split_once("</author>") else {
            break;
        };
        if let Some(name) = element(inner, "name") {
            let name = collapse_space(&xml_text(name));
            let (given, family) = match name.rsplit_once(' ') {
                Some((given, family)) => (given.to_owned(), family.to_owned()),
                None => (String::new(), name.clone()),
            };
            if !family.is_empty() {
                authors.push((family, given));
            }
        }
        rest = tail;
    }
    Some(LockEntry {
        id: key.to_owned(),
        entry_type: "article".to_owned(),
        title,
        authors,
        year: element(entry, "published").and_then(first_year),
        container_title: element(entry, "arxiv:journal_ref")
            .map(|text| collapse_space(&xml_text(text))),
        doi: element(entry, "arxiv:doi").map(|text| collapse_space(&xml_text(text)).to_lowercase()),
        ..LockEntry::default()
    })
}

/// Returns the content of the first element with the name, or `None`.
fn element<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let open = weavon_ast::join_text!("<", name);
    let mut rest = xml;
    loop {
        let (_, after) = rest.split_once(&open)?;
        // `<entry>` must not match `<entry-x>`.
        if after.starts_with(['>', ' ', '\n', '\t', '\r', '/']) {
            let (tag_attrs, content) = after.split_once('>')?;
            if tag_attrs.ends_with('/') {
                return Some("");
            }
            let close = weavon_ast::join_text!("</", name, ">");
            let (inner, _) = content.split_once(&close)?;
            return Some(inner);
        }
        rest = after;
    }
}

/// Decodes the XML entities of text and removes CDATA markers.
pub(super) fn xml_text(text: &str) -> String {
    let text = text.replace("<![CDATA[", "").replace("]]>", "");
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        // An entity is at most 10 bytes, so the scan for `;` stops there
        // and a long run of `&` takes linear time.
        let window = after
            .as_bytes()
            .get(..after.len().min(12))
            .unwrap_or_default();
        let decoded = window
            .iter()
            .position(|&b| b == b';')
            .filter(|end| *end <= 10)
            .and_then(|end| {
                let name = after.get(..end)?;
                let c = weavon_ast::match_name! { name,
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ => name
                        .strip_prefix("#x")
                        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                        .or_else(|| name.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                        .and_then(char::from_u32),
                }?;
                Some((c, end))
            });
        match decoded {
            Some((c, end)) => {
                out.push(c);
                rest = after.get(end + 1..).unwrap_or("");
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The largest number of author records that the resolver fetches for one
/// Open Library edition.
const MAX_AUTHOR_LOOKUPS: usize = 100;

/// Reads an Open Library edition. The authors are links, so the resolver
/// fetches the name of each author. An edition with more authors than
/// [`MAX_AUTHOR_LOOKUPS`] gives an error.
pub(super) fn parse_open_library(
    key: &str,
    text: &str,
    context: &mut Context,
) -> std::result::Result<LockEntry, String> {
    let tape = parse_value(text, MAX_JSON_DEPTH).map_err(|error| error.to_string())?;
    let root = tape.root();
    let get = |name: &str| root.lookup(name).and_then(|v| scalar_text(&v));
    let mut title = get("title").unwrap_or_default();
    if let Some(subtitle) = get("subtitle") {
        title = weavon_ast::join_text!(title, ": ", subtitle);
    }
    let mut author_keys: Vec<String> = Vec::new();
    if let Some(list) = root.lookup("authors") {
        for author in list.items() {
            if let Some(key) = author.lookup("key").and_then(|v| scalar_text(&v))
                && let Some(name) = key.strip_prefix("/authors/")
                && !name.is_empty()
                && name.len() <= 32
                && name.bytes().all(|b| b.is_ascii_alphanumeric())
                && !author_keys.contains(&key)
            {
                if author_keys.len() == MAX_AUTHOR_LOOKUPS {
                    return Err(weavon_ast::join_text!(
                        "the record has more than ",
                        MAX_AUTHOR_LOOKUPS,
                        " authors, and the resolver fetches at most ",
                        MAX_AUTHOR_LOOKUPS
                    ));
                }
                author_keys.push(key);
            }
        }
    }
    let year = get("publish_date").and_then(|date| first_year(&date));
    let mut authors = Vec::new();
    for author_key in author_keys {
        context
            .check_deadline()
            .map_err(|error| error.to_string())?;
        let url = format!("https://openlibrary.org{}.json", author_key);
        let body =
            fetch_body(&url, "application/json", context).map_err(|error| error.to_string())?;
        let body = String::from_utf8_lossy(&body);
        let tape = parse_value(&body, MAX_JSON_DEPTH).map_err(|error| error.to_string())?;
        if let Some(name) = tape.root().lookup("name").and_then(|v| scalar_text(&v)) {
            let (given, family) = match name.rsplit_once(' ') {
                Some((given, family)) => (given.to_owned(), family.to_owned()),
                None => (String::new(), name),
            };
            authors.push((family, given));
        }
    }
    Ok(LockEntry {
        id: key.to_owned(),
        entry_type: "book".to_owned(),
        title,
        authors,
        year,
        ..LockEntry::default()
    })
}

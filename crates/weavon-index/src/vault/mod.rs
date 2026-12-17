//! A search vault: static HTML, JavaScript and JSON files that search a
//! corpus in a browser with no server and no network.

use std::collections::{BTreeMap, BTreeSet};

use weavon_ast::json::JsonWriter;

use crate::analyze::{CharClass, char_class};
use crate::document::{BlockKind, DocumentText};
use crate::error::IndexError;
use crate::fold::fold;
use crate::index::CorpusIndex;
use crate::limits::Interrupt;

const SCRIPT: &str = include_str!("vault.js");
const STYLE: &str = "body{font:16px/1.5 system-ui,sans-serif;margin:0;color:#1d1d1f;background:#fff}\
main{max-width:46rem;margin:0 auto;padding:2rem 1rem}\
h1{font-size:1.5rem;margin:0 0 1rem}\
form{display:flex;gap:.5rem}\
input{flex:1;font:inherit;padding:.5rem .75rem;border:1px solid #8a8a8e;border-radius:.375rem}\
button{font:inherit;padding:.5rem 1rem;border:0;border-radius:.375rem;background:#1d1d1f;color:#fff}\
.hidden{position:absolute;width:1px;height:1px;overflow:hidden;clip-path:inset(50%)}\
ol{padding:0;list-style:none}li{margin:0 0 1.25rem}\
a{color:#0b57d0}.path{color:#5f6368;font-size:.875rem;margin:0}\
p{white-space:pre-wrap;overflow-wrap:anywhere}\
section{padding:.25rem .5rem;border-radius:.375rem}section:target{background:#fff3b0}\
@media (prefers-color-scheme:dark){body{background:#151516;color:#f2f2f7}a{color:#8ab4f8}\
input{background:#1f1f21;color:inherit}button{background:#f2f2f7;color:#151516}\
.path{color:#a1a1a6}section:target{background:#4a3f00}}";
const PAGE_POLICY: &str = "default-src 'none'; style-src 'unsafe-inline'";
const SEARCH_POLICY: &str =
    "default-src 'none'; script-src 'self' file:; style-src 'unsafe-inline'";
const MAX_TOKEN_BYTES: usize = 64;
const MAX_BLOCKS_PER_POSTING: usize = 8;
const LEAD_CHARS: usize = 200;
const FNV_OFFSET_BASIS: u32 = 0x811C_9DC5;
const FNV_PRIME: u32 = 0x0100_0193;

/// The settings of [`Vault::build`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultOptions {
    /// The title of the search page.
    pub title: String,
    /// The number of terms in each shard of the inverted index. The browser
    /// loads only the shards of the query terms.
    pub terms_per_shard: usize,
}

impl Default for VaultOptions {
    fn default() -> Self {
        VaultOptions {
            title: "Search".to_owned(),
            terms_per_shard: 2048,
        }
    }
}

/// One file of a vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultFile {
    /// The path in the vault folder, with `/` between its parts.
    pub path: String,
    /// The content.
    pub bytes: Vec<u8>,
}

/// The files of an offline search vault of a corpus.
///
/// - `index.html` is the search page. It reads the query from its form or
///   from `?q=` in its address.
/// - `vault.js` folds and splits the query as the vault does, finds the
///   shard of each term with the FNV-1a hash, and ranks the documents that
///   hold each term by TF-IDF.
/// - `data/meta.js` lists the documents, and the folding and the character
///   class of each character of the corpus that is not ASCII, so the
///   script splits a query of corpus text as the builder does.
/// - `data/s/NNNN.js` are the shards of the inverted index.
/// - `docs/NNNNN.html` are the document pages, with an anchor `kN` for
///   block `N`, and no script.
///
/// No file loads anything from the network. Each text of the corpus is
/// escaped for HTML in the pages, and in the data files `<`, `>`, `&`,
/// U+2028 and U+2029 are escaped too. The script writes text to the page
/// with `textContent` only.
///
/// ```
/// use weavon_index::{IndexBuilder, IndexConfig, Interrupt, Vault, VaultOptions};
///
/// let index = IndexBuilder::new(IndexConfig::default()).build(&Interrupt::none())?;
/// let vault = Vault::build(&index, &VaultOptions::default(), &Interrupt::none())?;
/// let paths: Vec<&str> = vault.files.iter().map(|file| file.path.as_str()).collect();
/// assert_eq!(paths, ["index.html", "vault.js", "data/meta.js", "data/s/0000.js"]);
/// # Ok::<(), weavon_index::IndexError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vault {
    /// The files, in a fixed order.
    pub files: Vec<VaultFile>,
}

struct Posting {
    count: u32,
    blocks: Vec<u32>,
}

impl Vault {
    /// Builds the vault of the documents of `index`.
    ///
    /// # Errors
    ///
    /// [`IndexError::Cancelled`] or [`IndexError::Timeout`] from `interrupt`.
    pub fn build(
        index: &CorpusIndex,
        options: &VaultOptions,
        interrupt: &Interrupt,
    ) -> Result<Self, IndexError> {
        let mut postings: BTreeMap<String, BTreeMap<u32, Posting>> = BTreeMap::new();
        let mut raw_chars = BTreeSet::new();
        let mut folded_chars = BTreeSet::new();
        let mut files = Vec::new();
        let mut documents = Vec::new();
        for (number, info) in (0u32..).zip(index.documents()) {
            interrupt.check()?;
            let text = info.text();
            let parts = std::iter::once(text.title.as_str())
                .chain(text.blocks.iter().map(|block| block.text.as_str()));
            for (block, part) in (0u32..).zip(parts) {
                raw_chars.extend(part.chars().filter(|c| !c.is_ascii()));
                let folded = fold(part);
                folded_chars.extend(folded.chars().filter(|c| !c.is_ascii()));
                for term in terms(&folded) {
                    let posting =
                        postings
                            .entry(term)
                            .or_default()
                            .entry(number)
                            .or_insert(Posting {
                                count: 0,
                                blocks: Vec::new(),
                            });
                    posting.count = posting.count.saturating_add(1);
                    if posting.blocks.last() != Some(&block)
                        && posting.blocks.len() < MAX_BLOCKS_PER_POSTING
                    {
                        posting.blocks.push(block);
                    }
                }
            }
            files.push(VaultFile {
                path: page_path(number),
                bytes: page(&options.title, info.path(), &text).into_bytes(),
            });
            documents.push((info.path().to_owned(), text.title.clone(), lead(&text)));
        }
        let shard_count = postings
            .len()
            .div_ceil(options.terms_per_shard.max(1))
            .max(1);
        let mut shards: Vec<Vec<(&String, &BTreeMap<u32, Posting>)>> =
            vec![Vec::new(); shard_count];
        for (term, documents) in &postings {
            shards[shard_of(term, shard_count)].push((term, documents));
        }
        let mut out = vec![
            VaultFile {
                path: "index.html".to_owned(),
                bytes: search_page(&options.title).into_bytes(),
            },
            VaultFile {
                path: "vault.js".to_owned(),
                bytes: SCRIPT.as_bytes().to_vec(),
            },
            VaultFile {
                path: "data/meta.js".to_owned(),
                bytes: meta(shard_count, &documents, &raw_chars, &folded_chars).into_bytes(),
            },
        ];
        for (number, terms) in shards.iter().enumerate() {
            interrupt.check()?;
            out.push(VaultFile {
                path: format!("data/s/{number:04}.js"),
                bytes: shard(number, terms).into_bytes(),
            });
        }
        out.extend(files);
        Ok(Vault { files: out })
    }
}

fn terms(folded: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut run: Vec<char> = Vec::new();
    let flush_word = |word: &mut String, out: &mut Vec<String>| {
        if !word.is_empty() && word.len() <= MAX_TOKEN_BYTES {
            out.push(std::mem::take(word));
        }
        word.clear();
    };
    let flush_run = |run: &mut Vec<char>, out: &mut Vec<String>| {
        out.extend(run.iter().map(char::to_string));
        out.extend(run.windows(2).map(|pair| pair.iter().collect::<String>()));
        run.clear();
    };
    for c in folded.chars() {
        match char_class(c) {
            CharClass::Word => {
                flush_run(&mut run, &mut out);
                word.push(c);
            }
            CharClass::Mark => {
                if !word.is_empty() {
                    word.push(c);
                }
            }
            CharClass::Cjk => {
                flush_word(&mut word, &mut out);
                run.push(c);
            }
            CharClass::Gap => {
                flush_word(&mut word, &mut out);
                flush_run(&mut run, &mut out);
            }
        }
    }
    flush_word(&mut word, &mut out);
    flush_run(&mut run, &mut out);
    out
}

fn shard_of(term: &str, shard_count: usize) -> usize {
    let mut hash = FNV_OFFSET_BASIS;
    for &byte in term.as_bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash as usize % shard_count
}

fn page_path(number: u32) -> String {
    format!("docs/{:05}.html", number + 1)
}

fn lead(text: &DocumentText) -> String {
    let body = text
        .blocks
        .iter()
        .find(|block| block.kind == BlockKind::Body)
        .map_or("", |block| block.text.as_str());
    body.chars().take(LEAD_CHARS).collect()
}

fn html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Makes JSON safe to place in a script file or in HTML. These characters
/// can only be in strings, so their escapes keep the same value.
fn harden(json: &str) -> String {
    json.replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

fn head(title: &str, policy: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"{policy}\">\n\
         <meta name=\"referrer\" content=\"no-referrer\">\n\
         <title>{}</title>\n<style>{STYLE}</style>\n</head>\n",
        html(title)
    )
}

fn search_page(title: &str) -> String {
    let mut out = head(title, SEARCH_POLICY);
    out.push_str(&format!(
        "<body>\n<main>\n<h1>{}</h1>\n\
         <form id=\"search\" role=\"search\" action=\"index.html\">\
         <label class=\"hidden\" for=\"q\">Search</label>\
         <input id=\"q\" name=\"q\" type=\"search\" autocomplete=\"off\" autofocus>\
         <button>Search</button></form>\n\
         <p id=\"status\" aria-live=\"polite\"></p>\n<ol id=\"results\"></ol>\n</main>\n\
         <script src=\"data/meta.js\"></script>\n<script src=\"vault.js\"></script>\n\
         </body>\n</html>\n",
        html(title)
    ));
    out
}

fn page(vault_title: &str, path: &str, text: &DocumentText) -> String {
    let title = if text.title.is_empty() {
        path
    } else {
        &text.title
    };
    let mut out = head(title, PAGE_POLICY);
    out.push_str(&format!(
        "<body>\n<main>\n<p><a href=\"../index.html\">{}</a></p>\n\
         <section id=\"k0\"><h1>{}</h1><p class=\"path\">{}</p></section>\n",
        html(vault_title),
        html(title),
        html(path)
    ));
    for (number, block) in (1u32..).zip(&text.blocks) {
        let tag = if block.kind == BlockKind::Heading {
            "h2"
        } else {
            "p"
        };
        out.push_str(&format!(
            "<section id=\"k{number}\"><{tag}>{}</{tag}></section>\n",
            html(&block.text)
        ));
    }
    out.push_str("</main>\n</body>\n</html>\n");
    out
}

fn meta(
    shard_count: usize,
    documents: &[(String, String, String)],
    raw_chars: &BTreeSet<char>,
    folded_chars: &BTreeSet<char>,
) -> String {
    let mut out = JsonWriter::new();
    out.object(|out| {
        out.field_u64("version", 1);
        out.field_usize("shards", shard_count);
        out.field_usize("maxTokenBytes", MAX_TOKEN_BYTES);
        out.field("fold", |out| {
            out.object(|out| {
                for &c in raw_chars {
                    let key = c.to_string();
                    out.field_str(&key, &fold(&key));
                }
            });
        });
        out.field("classes", |out| {
            out.object(|out| {
                for &c in folded_chars {
                    let class = match char_class(c) {
                        CharClass::Word => "w",
                        CharClass::Mark => "m",
                        CharClass::Cjk => "c",
                        CharClass::Gap => "g",
                    };
                    out.field_str(&c.to_string(), class);
                }
            });
        });
        out.field("docs", |out| {
            out.array(|out| {
                for (number, (path, title, lead)) in (0u32..).zip(documents) {
                    out.item(|out| {
                        out.object(|out| {
                            out.field_str("path", path);
                            out.field_str("title", title);
                            out.field_str("page", &page_path(number));
                            out.field_str("lead", lead);
                        });
                    });
                }
            });
        });
    });
    format!("window.WEAVON_VAULT_META = {};\n", harden(out.as_str()))
}

fn shard(number: usize, terms: &[(&String, &BTreeMap<u32, Posting>)]) -> String {
    let mut out = JsonWriter::new();
    out.object(|out| {
        for (term, documents) in terms {
            out.field(term, |out| {
                out.array(|out| {
                    for (document, posting) in *documents {
                        out.item(|out| {
                            out.array(|out| {
                                out.item(|out| {
                                    out.u64(u64::from(*document));
                                });
                                out.item(|out| {
                                    out.u64(u64::from(posting.count));
                                });
                                out.item(|out| {
                                    out.array(|out| {
                                        for block in &posting.blocks {
                                            out.item(|out| {
                                                out.u64(u64::from(*block));
                                            });
                                        }
                                    });
                                });
                            });
                        });
                    }
                });
            });
        }
    });
    format!("WEAVON_VAULT_SHARD({number}, {});\n", harden(out.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_split_words_and_cjk_runs() {
        assert_eq!(
            terms("payment terms, net-30"),
            ["payment", "terms", "net", "30"]
        );
        assert_eq!(
            terms("合同期限"),
            ["合", "同", "期", "限", "合同", "同期", "期限"]
        );
        assert_eq!(terms("e\u{301}te"), ["e\u{301}te"]);
        assert!(terms(&"a".repeat(65)).is_empty());
    }

    #[test]
    fn shards_use_fnv_1a() {
        assert_eq!(shard_of("", 1 << 31), FNV_OFFSET_BASIS as usize % (1 << 31));
        assert_eq!(shard_of("a", usize::MAX), 0xE40C_292C);
    }

    #[test]
    fn escapes_cover_html_and_script_text() {
        assert_eq!(
            html("<a href='x'>&\"</a>"),
            "&lt;a href=&#39;x&#39;&gt;&amp;&quot;&lt;/a&gt;"
        );
        assert_eq!(
            harden("\"</script>\u{2028}&\""),
            "\"\\u003c/script\\u003e\\u2028\\u0026\""
        );
    }
}

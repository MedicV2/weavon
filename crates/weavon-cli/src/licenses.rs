//! `weavon help licenses`, from the rows of `licenses.tsv` that `build.rs` packs.

use weavon::ast::json::JsonWriter;
use weavon::shared::IntoText;
use weavon::{Error, Result};
use weavon_data::fonts::{FONT_PACKS, OFFICE_GROUP, OFFICE_PACK_LICENSE};

static TABLE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/licenses.bwt"));
const WEAVON_LICENSE: &str = "MIT OR Apache-2.0";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const USAGE: &str = "Usage: weavon help licenses [--json]";

struct Entry<'a> {
    name: &'a str,
    version: &'a str,
    license: &'a str,
}

struct Report<'a> {
    crates: Vec<Entry<'a>>,
    works: Vec<Entry<'a>>,
    packs: Vec<Entry<'a>>,
    texts: String,
}

pub(crate) fn run(arguments: &[String]) -> Result<i32> {
    let json = match arguments {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => return Err(Error::Option(USAGE.into_text())),
    };
    let table = weavon::decompress_bwt(TABLE)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(|| Error::ShouldNeverHappen("the licence table does not decode".into_text()))?;
    let report = report(&table, texts_place());
    let out = if json {
        json_text(&report)
    } else {
        plain_text(&report)
    };
    crate::write_stdout_text(&out)?;
    Ok(0)
}

fn report(table: &str, texts: String) -> Report<'_> {
    let mut crates = Vec::new();
    let mut works = Vec::new();
    for line in table.lines() {
        let mut fields = line.split('\t');
        let (Some(kind), Some(name), Some(version), Some(license)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let entry = Entry {
            name,
            version,
            license,
        };
        match kind {
            "crate" => crates.push(entry),
            "work" => works.push(entry),
            _ => {}
        }
    }
    let packs = FONT_PACKS
        .iter()
        .map(|pack| (pack.id, pack.license))
        .chain([(OFFICE_GROUP, OFFICE_PACK_LICENSE)])
        .map(|(name, license)| Entry {
            name,
            version: "",
            license,
        })
        .collect();
    Report {
        crates,
        works,
        packs,
        texts,
    }
}

fn texts_place() -> String {
    let local = std::env::current_exe().ok().and_then(|exe| {
        let bin = exe.parent()?;
        let doc = bin.parent().map(|prefix| prefix.join("share/doc/weavon"));
        [Some(bin.to_path_buf()), doc]
            .into_iter()
            .flatten()
            .find(|dir| dir.join("THIRD_PARTY_NOTICES.md").is_file())
    });
    match local {
        Some(dir) => dir.display().to_string(),
        None => format!("https://github.com/weavon/weavon/blob/v{VERSION}/THIRD_PARTY_NOTICES.md"),
    }
}

fn label(entry: &Entry<'_>) -> String {
    if entry.version.is_empty() {
        entry.name.to_owned()
    } else {
        weavon::ast::join_text!(entry.name, " ", entry.version)
    }
}

fn plain_text(report: &Report<'_>) -> String {
    let sections = [
        ("Crates", &report.crates),
        ("Works", &report.works),
        ("Font packs (weavon setup --fonts)", &report.packs),
    ];
    let width = sections
        .iter()
        .flat_map(|(_, entries)| entries.iter())
        .map(|entry| label(entry).len())
        .max()
        .unwrap_or(0);
    let mut out = weavon::ast::join_text!("Weavon ", VERSION, "  ", WEAVON_LICENSE, "\n");
    for (title, entries) in sections {
        out.push_str(&weavon::ast::join_text!("\n", title, "\n"));
        for entry in entries.iter() {
            out.push_str(&format!("  {:width$}  {}\n", label(entry), entry.license));
        }
    }
    out.push_str(&weavon::ast::join_text!(
        "\nLicence texts: ",
        report.texts,
        "\n"
    ));
    out
}

fn json_text(report: &Report<'_>) -> String {
    let list = |writer: &mut JsonWriter, entries: &[Entry<'_>]| {
        writer.array(|writer| {
            for entry in entries {
                writer.item(|writer| {
                    writer.object(|writer| {
                        writer.field_str("name", entry.name);
                        if !entry.version.is_empty() {
                            writer.field_str("version", entry.version);
                        }
                        writer.field_str("license", entry.license);
                    });
                });
            }
        });
    };
    let mut writer = JsonWriter::pretty(2);
    writer.object(|writer| {
        writer.field_str("name", "weavon");
        writer.field_str("version", VERSION);
        writer.field_str("license", WEAVON_LICENSE);
        writer.field("crates", |writer| list(writer, &report.crates));
        writer.field("works", |writer| list(writer, &report.works));
        writer.field("packs", |writer| list(writer, &report.packs));
        writer.field_str("texts", &report.texts);
    });
    let mut out = writer.into_string();
    out.push('\n');
    out
}

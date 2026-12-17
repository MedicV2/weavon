//! Writes the vault of the 1,000-document test corpus and its 100 queries
//! with their expected documents, for `tools/check_vault.mjs`.
//!
//! ```sh
//! cargo run -p weavon-index --example write_vault -- OUT_DIR
//! node crates/weavon-index/tools/check_vault.mjs OUT_DIR
//! ```

#[path = "../tests/common/mod.rs"]
mod common;

use std::path::Path;

use weavon_ast::json::JsonWriter;
use weavon_index::{IndexConfig, Interrupt, Vault, VaultOptions};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = std::env::args().nth(1).ok_or("give the output folder")?;
    let out = Path::new(&out);
    let texts = common::vault_corpus();
    let pairs: Vec<(&str, &str)> = texts
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let index = common::build_index(&IndexConfig::default(), &pairs);
    let options = VaultOptions {
        terms_per_shard: 512,
        ..VaultOptions::default()
    };
    let vault = Vault::build(&index, &options, &Interrupt::none())?;
    for file in &vault.files {
        let path = out.join(&file.path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, &file.bytes)?;
    }
    let mut queries = JsonWriter::new();
    queries.array(|queries| {
        for (query, paths) in common::vault_queries(&texts, 100, 0x0005_EA4C) {
            queries.item(|queries| {
                queries.object(|queries| {
                    queries.field_str("query", &query);
                    queries.field("paths", |queries| {
                        queries.array(|queries| {
                            for path in &paths {
                                queries.item_str(path);
                            }
                        });
                    });
                });
            });
        }
    });
    std::fs::write(out.join("queries.json"), queries.into_string())?;
    println!("wrote {} files to {}", vault.files.len() + 1, out.display());
    Ok(())
}

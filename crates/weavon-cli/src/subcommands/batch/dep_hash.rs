//! The dependency hash that tells if the output of a book or a batch is current.

use super::*;
use weavon::shared::IntoText;

fn hash_dep_path(builder: CacheKeyBuilder, label: &str, path: &str) -> CacheKeyBuilder {
    let builder = builder.field_str(label, path);
    match hash_file_content(Path::new(path)) {
        Some(digest) => builder.field_str(&weavon_data::concat2(label, "_sha256"), &digest),
        None => builder.field_str(&weavon_data::concat2(label, "_sha256"), "<missing>"),
    }
}

pub(super) fn build_dep_hash_for_book(
    config: &ResolvedConfig,
    project_dir: &str,
    targets: &[TargetConfig],
    trusted: bool,
    cli: &BookCli,
) -> String {
    let mut builder = CacheKeyBuilder::new("book-deps")
        .field_bool("trusted", trusted)
        .field_str("profile", cli.profile.as_deref().unwrap_or(""))
        .field_str("from", config.from.as_ref().map_or("", |f| f.as_str()))
        .field_str("title", config.title.as_deref().unwrap_or(""))
        .field_bool("number_sections", config.number_sections.unwrap_or(false))
        .field_bool("toc", config.toc.unwrap_or(false))
        .field_bool("citeproc", config.citeproc.unwrap_or(false));
    if let Some(cfg) = &config.config_path {
        builder = hash_dep_path(builder, "config", cfg);
    }
    let toml_path = join(project_dir, "weavon.toml");
    if Path::new(&toml_path).is_file() {
        builder = hash_dep_path(builder, "weavon_toml", &toml_path);
    }
    for author in &config.author {
        builder = builder.field_str("author", author);
    }
    for (k, v) in &config.metadata {
        builder = builder.field_str("meta_k", k).field_str("meta_v", v);
        if k == "pdf-css" && !v.contains('{') && v.trim().to_ascii_lowercase().ends_with(".css") {
            builder = hash_dep_path(builder, "meta_pdf_css", v.trim());
        }
    }
    for (k, v) in &config.variables {
        builder = builder.field_str("var_k", k).field_str("var_v", v);
        if k == "pdf-css" && !v.contains('{') && v.trim().to_ascii_lowercase().ends_with(".css") {
            builder = hash_dep_path(builder, "var_pdf_css", v.trim());
        }
    }
    for bib in &config.bibliography {
        builder = hash_dep_path(builder, "bib", bib);
    }
    if let Some(csl) = &config.csl {
        builder = hash_dep_path(builder, "csl", csl);
    }
    if let Some(tpl) = &config.template {
        builder = hash_dep_path(builder, "template", tpl);
    }
    if let Some(ref_doc) = &config.reference_doc {
        builder = hash_dep_path(builder, "reference_doc", ref_doc);
    }
    for css in &config.css {
        builder = if css.contains('{') {
            builder.field_str("inline_css", css)
        } else {
            hash_dep_path(builder, "css", css)
        };
    }
    for syntax_def in &config.syntax_definitions {
        builder = hash_dep_path(builder, "syntax_def", syntax_def);
    }
    for target in targets {
        builder = builder.field_str("target_fmt", &target.format);
        if let Some(tpl) = &target.template {
            builder = hash_dep_path(builder, "target_template", tpl);
        }
        if let Some(ref_doc) = &target.reference_doc {
            builder = hash_dep_path(builder, "target_reference_doc", ref_doc);
        }
        for css in &target.css {
            builder = if css.contains('{') {
                builder.field_str("target_inline_css", css)
            } else {
                hash_dep_path(builder, "target_css", css)
            };
        }
        for syntax_def in &target.syntax_definitions {
            builder = hash_dep_path(builder, "target_syntax_def", syntax_def);
        }
    }
    builder.finish()
}

pub(super) fn build_dep_hash_for_batch(settings: &Settings) -> String {
    let mut builder = CacheKeyBuilder::new("batch-deps")
        .field_bool("standalone", settings.standalone)
        .field_bool("number_sections", settings.number_sections)
        .field_bool("toc", settings.toc)
        .field_str("profile", settings.native.profile.as_deref().unwrap_or(""))
        .field_str(
            "base_url",
            settings.native.base_url.as_deref().unwrap_or(""),
        )
        .field_bool("clean", settings.native.clean);
    if let Some(cfg) = &settings.native.config {
        builder = hash_dep_path(builder, "config", cfg);
    } else if !settings.native.no_config {
        for candidate in ["weavon.yaml", ".weavon.yaml", "weavon.toml"] {
            if Path::new(candidate).is_file() {
                builder = hash_dep_path(builder, "discovered_config", candidate);
            }
        }
    }
    for bib in &settings.bibliography {
        builder = hash_dep_path(builder, "bib", bib);
    }
    if let Some(csl) = &settings.csl {
        builder = hash_dep_path(builder, "csl", csl);
    }
    if let Some(tpl) = &settings.template {
        builder = hash_dep_path(builder, "template", tpl);
    }
    if let Some(ref_doc) = &settings.reference_doc {
        builder = hash_dep_path(builder, "reference_doc", ref_doc);
    }
    for css in &settings.css {
        builder = hash_dep_path(builder, "css", css);
    }
    for syntax_def in &settings.syntax_definitions {
        builder = hash_dep_path(builder, "syntax_def", syntax_def);
    }
    for meta_file in &settings.metadata_files {
        builder = hash_dep_path(builder, "metadata_file", meta_file);
    }
    for path in settings
        .include_in_header
        .iter()
        .chain(&settings.include_before_body)
        .chain(&settings.include_after_body)
    {
        builder = hash_dep_path(builder, "include_fragment", path);
    }
    for (k, v) in &settings.metadata {
        builder = hash_meta_value(builder.field_str("meta_k", k), v);
    }
    for (k, v) in &settings.variables {
        builder = hash_var_value(builder.field_str("var_k", k), v);
    }
    builder.finish()
}

fn hash_meta_value(builder: CacheKeyBuilder, v: &MetaValue) -> CacheKeyBuilder {
    let mut map = BTreeMap::new();
    map.insert("_".into_text(), v.clone());
    builder.field_str(
        "meta_v",
        &weavon::ast::json::to_json(&Pandoc {
            meta: weavon::ast::Meta(map),
            blocks: Vec::new(),
        }),
    )
}

fn hash_var_value(builder: CacheKeyBuilder, v: &crate::settings::VarValue) -> CacheKeyBuilder {
    match v {
        crate::settings::VarValue::Text(t) => builder.field_str("var_t", t),
        crate::settings::VarValue::Json(j) => hash_var_json(builder, j),
    }
}

fn hash_var_json(mut builder: CacheKeyBuilder, v: &crate::settings::VarJson) -> CacheKeyBuilder {
    use crate::settings::VarJson;
    match v {
        VarJson::Null => builder.field_str("vj", "null"),
        VarJson::Bool(b) => builder.field_bool("vb", *b),
        VarJson::Number(n) => builder.field_str("vn", n),
        VarJson::String(s) => builder.field_str("vs", s),
        VarJson::Array(items) => {
            builder = builder.field_u64("va", items.len() as u64);
            for item in items {
                builder = hash_var_json(builder, item);
            }
            builder
        }
        VarJson::Object(entries) => {
            builder = builder.field_u64("vo", entries.len() as u64);
            for (k, item) in entries {
                builder = hash_var_json(builder.field_str("vk", k), item);
            }
            builder
        }
    }
}

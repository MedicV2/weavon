use weavon::citeproc::filter::{Hooks, process_citations};
use weavon::formats;
use weavon_ast::{MetaValue, Pandoc};
use weavon_core::shared::IntoText as _;
use weavon_core::{Context, Error, PureHost, ReaderOptions, Result, Sources};

use crate::convert::find_resource;

const DATA_DIR: &str = "/.weavon-server-csl";

pub(crate) fn seed(host: &mut PureHost) {
    let default_style = crate::cold_text::get(crate::cold_text::CSL_DEFAULT_STYLE).as_bytes();
    let english = crate::cold_text::get(crate::cold_text::CSL_ENGLISH).as_bytes();
    for (path, data) in [
        ("default.csl", default_style),
        ("csl/locales/locales-en-US.xml", english),
    ] {
        let internal_path: weavon::ast::Text = weavon_ast::join_text!(DATA_DIR, "/", path).into();
        let bytes = host
            .files
            .get(path)
            .cloned()
            .unwrap_or_else(|| data.to_vec());
        host.files.entry(internal_path).or_insert(bytes);
    }
    let prefix = "csl/locales/";
    let locales: Vec<_> = host
        .files
        .range(weavon::ast::Text::new(prefix)..)
        .take_while(|(path, _)| path.starts_with(prefix))
        .map(|(path, bytes)| {
            (
                weavon::ast::Text::from(weavon_ast::join_text!(DATA_DIR, "/", path)),
                bytes.clone(),
            )
        })
        .collect();
    for (path, bytes) in locales {
        host.files.entry(path).or_insert(bytes);
    }
}

pub(crate) fn apply(
    doc: &mut Pandoc,
    reader_options: &ReaderOptions,
    context: &mut Context,
) -> Result<()> {
    let mut yaml = |context: &mut Context, text: &str, _: &str| {
        let reader = formats::text_reader("markdown")
            .ok_or_else(|| Error::UnknownReader("markdown".into_text()))?;
        let mut options = reader_options.clone();
        options.extensions = weavon_core::default_extensions("markdown");
        options.standalone = true;
        let yaml = text.trim();
        let body = yaml.strip_prefix("---\n").unwrap_or(yaml);
        let last_line = body.lines().next_back();
        let source = if matches!(last_line, Some("---" | "...")) {
            weavon_data::concat3("---\n", body, "\n")
        } else {
            weavon_data::concat3("---\n", body, "\n---\n")
        };
        let mut doc = reader.read(&Sources::from_text(source), &options, context)?;
        Ok(match doc.meta.0.remove("references") {
            Some(MetaValue::MetaList(items)) => items,
            _ => Vec::new(),
        })
    };

    let directory = context.state.user_data_dir.replace(DATA_DIR.into_text());
    let result = process_citations(
        context,
        doc,
        Hooks {
            find_resource: &mut find_resource,
            yaml_references: &mut yaml,
            bib_references: Some(&mut weavon::bibliography_references),
        },
    );
    context.state.user_data_dir = directory;
    result
}

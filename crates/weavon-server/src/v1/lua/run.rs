use weavon::crossref::{CrossrefOptions, chapters_from_meta, resolve_crossrefs};
use weavon::diagrams::{DiagramOptions, DiagramOutput, expand_diagrams};
use weavon::formats::{self, writer_with_mode};
use weavon::include::{IncludeOptions, expand_includes};
use weavon::pipeline::PipelineOptions;
use weavon_ast::{Pandoc, drop_deep};
use weavon_core::shared::IntoText as _;
use weavon_core::{
    CompatMode, Context, Error, Extension, FormatId, Output, Reader, Source, Sources, sniff_format,
};
use weavon_lua::{
    AST_BYTE_LIMIT_MESSAGE, AST_NODE_LIMIT_MESSAGE, FilterEnvironment, INSTRUCTION_LIMIT_MESSAGE,
    LuaFilter, PATTERN_LIMIT_MESSAGE, RuntimeLimits,
};

use crate::routes::Scope;
use crate::v1::{Failure, clean_or_resolve, read_body};

pub(in crate::v1) fn apply(
    document: &mut Pandoc,
    source: &str,
    format: &str,
    context: &mut Context,
    scope: &Scope,
) -> Result<(), Failure> {
    let fail = |error| Failure::from_error(error, scope);
    context.check_deadline().map_err(fail)?;
    let filter = LuaFilter {
        path: "server-filter",
        source: source.as_bytes(),
    };
    let mut environment = FilterEnvironment::sandboxed(format);
    environment.limits = RuntimeLimits {
        max_instructions: Some(scope.limits.max_lua_instructions),
        max_memory: Some(scope.limits.max_lua_memory_bytes),
    };
    let result = weavon_lua::apply_filter(document, &filter, &environment, context);
    context.check_deadline().map_err(fail)?;
    result.map_err(|error| {
        let message = match error {
            Error::Filter { message, .. } if message.contains(INSTRUCTION_LIMIT_MESSAGE) => {
                "The Lua filter reached the instruction limit."
            }
            Error::Filter { message, .. } if message.contains("not enough memory") => {
                "The Lua filter reached the memory limit."
            }
            Error::Filter { message, .. }
                if message.contains(AST_NODE_LIMIT_MESSAGE)
                    || message.contains(AST_BYTE_LIMIT_MESSAGE) =>
            {
                "The Lua filter exceeded the document tree limit."
            }
            Error::Filter { message, .. } if message.contains(PATTERN_LIMIT_MESSAGE) => {
                "The Lua filter exceeded the string pattern limit."
            }
            _ => "The Lua filter failed.",
        };
        Failure::bad(message)
    })
}

/// Runs the native pipeline for a request that has a filter.
pub(in crate::v1) fn convert(
    bytes: &[u8],
    options: &PipelineOptions,
    source: &str,
    context: &mut Context,
    scope: &Scope,
) -> Result<(Output, String), Failure> {
    let mode = CompatMode::Native;
    let fail = |error| Failure::from_error(error, scope);
    let input = options
        .from
        .as_deref()
        .unwrap_or_else(|| sniff_format(bytes).format);
    let from = formats::format_spec_with_mode(input, mode);
    let to = formats::format_spec_with_mode(&options.to, mode);
    let mut reader_options = options.reader_options.clone();
    reader_options.extensions = from.extensions_with_mode(mode).map_err(fail)?;
    reader_options.native_features = true;
    let mut writer_options = options.writer_options.clone();
    writer_options.extensions = to.extensions_with_mode(mode).map_err(fail)?;
    writer_options.native_features = true;
    context.set_preserve_office_shadow(
        matches!(
            FormatId::from_name(from.name.as_str()),
            Some(FormatId::Docx | FormatId::Pptx)
        ) && from.name == to.name,
    );
    context.check_deadline().map_err(fail)?;
    let extensions = reader_options.extensions;
    // Apply cross-references after includes and diagrams have expanded.
    let input_without_crossref;
    let read_format = if extensions.contains(Extension::XCrossref) {
        input_without_crossref = weavon_data::concat2(input, "-x_crossref");
        &input_without_crossref
    } else {
        input
    };
    let read = read_body(
        bytes,
        Some(read_format),
        options.main_content,
        context,
        scope,
    )?;
    let mut document = read.document;
    // These readers use the standalone option. The shared reader uses defaults.
    if reader_options.standalone
        && matches!(
            FormatId::from_name(from.name.as_str()),
            Some(FormatId::Rst | FormatId::T2t)
        )
        && let (Some(text), Some(Reader::Text(reader))) =
            (read.text, formats::reader_with_mode(&from.name, mode))
    {
        drop_deep(document);
        let sources = Sources(vec![Source {
            name: "input".into_text(),
            text: text.into(),
        }]);
        document = reader
            .read(&sources, &reader_options, context)
            .map_err(fail)?;
    }
    let result = (|| {
        if extensions.contains(Extension::XInclude) {
            let include = IncludeOptions {
                reader_options,
                ..IncludeOptions::default()
            };
            expand_includes(&mut document, &include, context).map_err(fail)?;
        }
        if extensions.contains(Extension::XDiagrams)
            && let Some(output) = DiagramOutput::for_writer(&to.name)
        {
            let diagrams = DiagramOptions {
                output,
                ..DiagramOptions::default()
            };
            expand_diagrams(&mut document, &diagrams, context).map_err(fail)?;
        }
        if extensions.contains(Extension::XCrossref) {
            let crossref = CrossrefOptions {
                chapters: chapters_from_meta(&document.meta),
                number_sections: writer_options.number_sections,
            };
            resolve_crossrefs(&mut document, &crossref, context).map_err(fail)?;
        }
        apply(&mut document, source, &to.name, context, scope)?;
        clean_or_resolve(
            &mut document,
            options.clean || to.name == FormatId::LlmMarkdown,
            options.base_url.as_deref(),
        );
        context.check_deadline().map_err(fail)?;
        let writer = writer_with_mode(&to.name, mode)
            .ok_or_else(|| fail(Error::UnknownWriter(to.name.clone())))?;
        let output = writer
            .write(&document, &writer_options, context)
            .map_err(fail)?;
        Ok((output, from.name.into_string()))
    })();
    drop_deep(document);
    result
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use weavon_core::CancelToken;

    use super::*;
    use crate::http::Deadline;
    use crate::{ServerConfig, ServerLimits, v1};

    #[test]
    fn a_lua_filter_honors_the_request_deadline_and_cancel_token() {
        let config = ServerConfig::default().with_compat(CompatMode::Native);
        for (timeout, cancelled) in [
            (Duration::from_millis(1), false),
            (Duration::from_secs(10), true),
        ] {
            let scope = Scope {
                limits: ServerLimits::default(),
                deadline: Deadline::new(timeout),
                cancel: CancelToken::new(),
                config: &config,
            };
            if cancelled {
                scope.cancel.cancel();
            }
            let mut context = v1::context(&scope, CompatMode::Native);
            let mut doc = Pandoc::default();
            let error =
                apply(&mut doc, "while true do end", "html", &mut context, &scope).unwrap_err();
            assert_eq!(error.status, 504);
        }
    }
}

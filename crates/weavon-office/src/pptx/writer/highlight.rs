use std::borrow::Cow;
use weavon_core::shared::IntoText as _;

use crate::CrateResult as Result;
use weavon_core::{Error, HighlightMethod, WriterOptions};
use weavon_highlight::{Registry, Style};

pub(super) struct Highlight {
    pub registry: Cow<'static, Registry>,
    pub theme: Style,
}

impl Highlight {
    pub(super) fn new(options: &WriterOptions, name: &str) -> Result<Self> {
        let decode = |bytes| {
            std::str::from_utf8(bytes).map_err(|error| {
                Error::App(weavon_core::shared::text_owned(
                    weavon_highlight::utf8_message(bytes, &error),
                ))
            })
        };
        let theme = if let Some(file) = &options.highlight_theme {
            Style::from_json(decode(&file.bytes)?).map_err(|e| Error::App(e.into_text()))?
        } else {
            Style::builtin(name).ok_or_else(|| {
                crate::app_err_fmt(format_args!("Unknown highlight style {name}."))
            })?
        };
        let mut registry = Cow::Borrowed(Registry::embedded());
        if !options.syntax_definitions.is_empty() {
            registry
                .to_mut()
                .add_definitions(
                    options
                        .syntax_definitions
                        .iter()
                        .map(|file| (file.path.as_str(), file.bytes.as_ref())),
                )
                .map_err(|e| Error::App(e.into_text()))?;
        }
        Ok(Self { registry, theme })
    }
}

pub(super) fn style_name(options: &WriterOptions) -> Option<&str> {
    match &options.highlight_method {
        HighlightMethod::None | HighlightMethod::Idiomatic => None,
        HighlightMethod::Style(name) => Some(name),
        HighlightMethod::Default => options.highlight_style.as_deref(),
    }
}

use super::*;
use weavon_core::shared::IntoText;

pub(in super::super) fn babel_language(name: &str, native: bool) -> Option<&'static str> {
    match name {
        "french" => Some("fr"),
        "german" => Some("de-DE-1901"),
        "ngerman" => Some("de-DE"),
        "swissgerman" => Some("de-CH-1901"),
        "nswissgerman" => Some("de-CH"),
        "italian" => Some("it"),
        "english" => Some("en"),
        "spanish" => Some("es"),
        _ if !native => None,
        "persian" | "farsi" => Some("fa"),
        "urdu" => Some("ur"),
        "bengali" => Some("bn"),
        "tamil" => Some("ta"),
        "marathi" => Some("mr"),
        "sanskrit" => Some("sa"),
        "malayalam" => Some("ml"),
        "telugu" => Some("te"),
        "kannada" => Some("kn"),
        "gujarati" => Some("gu"),
        "punjabi" => Some("pa"),
        "armenian" => Some("hy"),
        "georgian" => Some("ka"),
        "amharic" => Some("am"),
        "khmer" => Some("km"),
        "lao" => Some("lo"),
        "tibetan" => Some("bo"),
        "syriac" => Some("syr"),
        "coptic" => Some("cop"),
        "malay" => Some("ms"),
        "irish" => Some("ga"),
        "welsh" => Some("cy"),
        "esperanto" => Some("eo"),
        "estonian" => Some("et"),
        "icelandic" => Some("is"),
        "latvian" => Some("lv"),
        "lithuanian" => Some("lt"),
        "macedonian" => Some("mk"),
        "albanian" => Some("sq"),
        "belarusian" => Some("be"),
        _ => weavon_data::terms::babel_language_tag(name),
    }
}

#[inline]
pub(super) fn language_command(name: &str, native: bool) -> Option<&'static str> {
    let rest = name.strip_prefix("text")?;
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    match rest {
        "german" => Some("de"),
        language => babel_language(language, native),
    }
}

pub(in super::super) fn language_attr(language: &str) -> Attr {
    Attr::new("", vec![], vec![("lang".into_text(), language.into_text())])
}

pub(in super::super) fn dir_attr(dir: &str) -> Attr {
    Attr::new("", vec![], vec![("dir".into_text(), dir.into_text())])
}

impl<'a, 'c> Cold<'_, 'a, 'c> {
    pub(in super::super) fn caption_language(&mut self) -> R<()> {
        self.skip_options()?;
        let language = self.argument_text()?;
        let p = &mut *self.0;
        translations::switch(p.context, &mut p.translation_tables, &language);
        Ok(())
    }
}

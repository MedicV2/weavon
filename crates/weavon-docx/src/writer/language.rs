use weavon_ast::slicing::SliceExt as _;

pub(super) struct DefaultLanguage {
    pub(super) script: Script,
    pub(super) tag: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Script {
    Latin,
    EastAsian,
    Bidi,
}

impl Script {
    pub(super) fn attribute(self) -> &'static str {
        match self {
            Script::Latin => "val",
            Script::EastAsian => "eastAsia",
            Script::Bidi => "bidi",
        }
    }
}

/// Pandoc keeps the subtags of `lang` up to the first subtag that does
/// not parse. The function gives `None` for a tag with an inner space or with no
/// language subtag.
pub(super) fn default_language(lang: &str) -> Option<DefaultLanguage> {
    let lang = lang.trim();
    if lang.chars().any(char::is_whitespace) {
        return None;
    }
    let mut tokens = lang.split(['-', '_']).peekable();
    let first = tokens.next().filter(|token| alpha(token, 2, 8))?;
    let mut language = first.to_ascii_lowercase();
    let mut take = |accept: &dyn Fn(&str) -> bool| tokens.next_if(|token| accept(token));
    let mut extended = 0;
    while first.len() <= 3 && extended < 3 {
        let Some(token) = take(&|token| alpha(token, 3, 3)) else {
            break;
        };
        language.push('-');
        language.push_str(&token.to_ascii_lowercase());
        extended += 1;
    }
    let mut tag = language.clone();
    if let Some(script) = take(&|token| alpha(token, 4, 4)) {
        let (head, tail) = script.split_at(1);
        push(
            &mut tag,
            &(head.to_ascii_uppercase() + &tail.to_ascii_lowercase()),
        );
    }
    if let Some(region) = take(&|token| {
        alpha(token, 2, 2) || (token.len() == 3 && token.bytes().all(|b| b.is_ascii_digit()))
    }) {
        push(&mut tag, &region.to_ascii_uppercase());
    }
    while let Some(variant) = take(&|token| {
        alphanum(token, 5, 8) || (alphanum(token, 4, 4) && token.as_bytes().at(0).is_ascii_digit())
    }) {
        push(&mut tag, &variant.to_ascii_lowercase());
    }
    while let Some(singleton) =
        take(&|token| alphanum(token, 1, 1) && !token.eq_ignore_ascii_case("x"))
    {
        push(&mut tag, &singleton.to_ascii_lowercase());
        while let Some(subtag) = take(&|token| alphanum(token, 2, 8)) {
            push(&mut tag, &subtag.to_ascii_lowercase());
        }
    }
    if take(&|token| token.eq_ignore_ascii_case("x")).is_some() {
        push(&mut tag, "x");
        while let Some(subtag) = take(&|token| alphanum(token, 1, 8)) {
            push(&mut tag, &subtag.to_ascii_lowercase());
        }
    }
    let script = weavon_ast::match_name! { language.as_str(),
        "ar" | "he" => Script::Bidi,
        "ja" | "ko" | "zh" => Script::EastAsian,
        _ => Script::Latin,
    };
    Some(DefaultLanguage { script, tag })
}

fn push(tag: &mut String, subtag: &str) {
    tag.push('-');
    tag.push_str(subtag);
}

fn alpha(token: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_alphabetic())
}

fn alphanum(token: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_alphanumeric())
}

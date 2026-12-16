use std::ops::Range;
use std::sync::Arc;

use weavon_ast::ucd::general_category;

use crate::limits::IndexConfig;
use crate::segment::{CjkSegmenter, SegmentMode, SegmenterId, is_cjk};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CharClass {
    Word,
    Cjk,
    Mark,
    Gap,
}

pub(crate) fn char_class(c: char) -> CharClass {
    if c.is_ascii() {
        return if c.is_ascii_alphanumeric() {
            CharClass::Word
        } else {
            CharClass::Gap
        };
    }
    if is_cjk(c) {
        return CharClass::Cjk;
    }
    let category = general_category(c);
    if category.is_mark() {
        CharClass::Mark
    } else if category.is_letter() || category.is_number() {
        CharClass::Word
    } else {
        CharClass::Gap
    }
}

#[derive(Clone)]
pub(crate) struct Analyzer {
    segmenter: Arc<dyn CjkSegmenter>,
    max_token_bytes: usize,
}

impl Analyzer {
    pub(crate) fn new(config: &IndexConfig) -> Self {
        Analyzer {
            segmenter: Arc::clone(&config.segmenter),
            max_token_bytes: config.limits.max_token_bytes as usize,
        }
    }

    pub(crate) fn segmenter_id(&self) -> SegmenterId {
        self.segmenter.id()
    }

    pub(crate) fn tokens(
        &self,
        folded: &str,
        mode: SegmentMode,
        token: &mut dyn FnMut(&str, Range<usize>),
    ) {
        let mut run: Option<(usize, bool)> = None;
        for (offset, c) in folded.char_indices() {
            let class = char_class(c);
            let continues = match (run, class) {
                (Some(_), CharClass::Mark) => true,
                (Some((_, cjk)), CharClass::Cjk) => cjk,
                (Some((_, cjk)), CharClass::Word) => !cjk,
                _ => false,
            };
            if continues {
                continue;
            }
            if let Some((start, cjk)) = run.take() {
                self.run(folded, start..offset, cjk, mode, token);
            }
            run = match class {
                CharClass::Gap => None,
                CharClass::Cjk => Some((offset, true)),
                CharClass::Word | CharClass::Mark => Some((offset, false)),
            };
        }
        if let Some((start, cjk)) = run {
            self.run(folded, start..folded.len(), cjk, mode, token);
        }
    }

    fn run(
        &self,
        folded: &str,
        range: Range<usize>,
        cjk: bool,
        mode: SegmentMode,
        token: &mut dyn FnMut(&str, Range<usize>),
    ) {
        if !cjk {
            if range.len() <= self.max_token_bytes {
                token(&folded[range.clone()], range);
            }
            return;
        }
        let base = range.start;
        let max = self.max_token_bytes;
        self.segmenter.segment(&folded[range], mode, &mut |part| {
            let span = base + part.start..base + part.end;
            match folded.get(span.clone()) {
                Some(text) if !text.is_empty() && text.len() <= max => token(text, span),
                Some(_) if mode == SegmentMode::Query => pairs_or_chars(folded, span, max, token),
                _ => {}
            }
        });
    }
}

fn pairs_or_chars(
    folded: &str,
    span: Range<usize>,
    max: usize,
    token: &mut dyn FnMut(&str, Range<usize>),
) {
    let bounds: Vec<usize> = folded[span.clone()]
        .char_indices()
        .map(|(offset, _)| span.start + offset)
        .chain([span.end])
        .collect();
    let width = if bounds.windows(3).all(|pair| pair[2] - pair[0] <= max) {
        2
    } else {
        1
    };
    for part in bounds.windows(width + 1) {
        let part = part[0]..part[width];
        if part.len() <= max {
            token(&folded[part.clone()], part);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fold::fold;

    fn tokens(text: &str, mode: SegmentMode) -> Vec<String> {
        let analyzer = Analyzer::new(&IndexConfig::default());
        let folded = fold(text);
        let mut out = Vec::new();
        analyzer.tokens(&folded, mode, &mut |token, _| out.push(token.to_owned()));
        out
    }

    #[test]
    fn latin_words_split_at_gaps_and_cjk_runs_split_by_script() {
        assert_eq!(
            tokens(
                "The Buyer's iPhone手机, Section 4.2(a) – naïve",
                SegmentMode::Query
            ),
            [
                "the", "buyer", "s", "iphone", "手机", "section", "4", "2", "a", "naïve"
            ]
        );
        assert_eq!(tokens("नमस्ते दुनिया", SegmentMode::Query), ["नमस्ते", "दुनिया"]);
        assert_eq!(tokens("東京", SegmentMode::Index), ["東", "京", "東京"]);
    }

    #[test]
    fn tokens_longer_than_the_limit_are_dropped() {
        let long = "x".repeat(65);
        assert_eq!(
            tokens(&format!("a {long} b"), SegmentMode::Index),
            ["a", "b"]
        );
    }
}

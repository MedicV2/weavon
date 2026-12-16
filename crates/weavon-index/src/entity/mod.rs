mod amount;
mod date;
mod terms;
mod xref;

use std::ops::Range;

use weavon_core::shared::FastHashSet;

use crate::error::IndexError;
use crate::fold::fold;
use crate::limits::{Interrupt, check_limit};

const ENTITIES_PER_CHECK: usize = 1024;

/// The kind of a contract entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntityKind {
    /// A quoted term that a definition introduces, as in `"Term" means`,
    /// `(the "Term")` or `hereinafter "Term"`. The key is the folded term.
    DefinedTerm,
    /// A party named before its role in a clause with `between` or `among`,
    /// as in `between Acme Inc., a Delaware corporation ("Buyer")`. The key
    /// is the folded name.
    Party,
    /// A date in ISO form or written in the US or UK style. The key is
    /// `YYYY-MM-DD`.
    Date,
    /// A sum of money with a currency sign or an ISO 4217 code and an
    /// optional `thousand`, `million`, `billion` or `trillion`. The key is
    /// the lowercase code, a space, and the exact decimal value, as in
    /// `usd 4500000`.
    Amount,
    /// A mention of a section, clause, article, exhibit, schedule, appendix
    /// or annex. It is a reference such as `under Section 4.2` or `§ 4.2`,
    /// or a heading such as `Article III`. The words exhibit, schedule and
    /// annex count only with a capital letter.
    /// The key is the lowercase singular word, a space, and the lowercase
    /// identifier, with Roman article numbers as Arabic numbers, as in
    /// `article 3` or `section 4.2(a)`.
    CrossReference,
}

impl EntityKind {
    /// Each kind, in the order of the index.
    pub const ALL: [EntityKind; 5] = [
        EntityKind::DefinedTerm,
        EntityKind::Party,
        EntityKind::Date,
        EntityKind::Amount,
        EntityKind::CrossReference,
    ];

    /// Returns the name of the kind, for example `defined-term`.
    pub fn name(self) -> &'static str {
        match self {
            EntityKind::DefinedTerm => "defined-term",
            EntityKind::Party => "party",
            EntityKind::Date => "date",
            EntityKind::Amount => "amount",
            EntityKind::CrossReference => "cross-reference",
        }
    }

    pub(crate) fn code(self) -> u8 {
        self as u8
    }

    pub(crate) fn from_code(code: u8) -> Option<Self> {
        EntityKind::ALL.get(usize::from(code)).copied()
    }
}

/// An entity that [`extract_entities`] found in a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entity {
    /// The kind.
    pub kind: EntityKind,
    /// The normalized key.
    pub key: String,
    /// The text as the document writes it.
    pub raw: String,
    /// The byte range of the raw text in the block.
    pub span: Range<usize>,
}

/// Finds the defined terms, parties, dates, amounts and cross-references
/// of the text of one block, in the order of their start.
///
/// ```
/// use weavon_index::{EntityKind, extract_entities};
///
/// let found = extract_entities(r#"The fee is $1,250,000.00 under Section 4.2 ("Fee")."#);
/// let keys: Vec<_> = found.iter().map(|entity| (entity.kind, entity.key.as_str())).collect();
/// assert_eq!(
///     keys,
///     [
///         (EntityKind::Amount, "usd 1250000"),
///         (EntityKind::CrossReference, "section 4.2"),
///         (EntityKind::DefinedTerm, "fee"),
///     ]
/// );
/// ```
pub fn extract_entities(text: &str) -> Vec<Entity> {
    extract(text, 0, u64::MAX, &Interrupt::none()).unwrap_or_default()
}

pub(crate) fn extract(
    text: &str,
    entities_before: u64,
    max_entities: u64,
    interrupt: &Interrupt,
) -> Result<Vec<Entity>, IndexError> {
    type Pass = fn(&Scan<'_>, &mut Found<'_>) -> Result<(), IndexError>;
    let scan = Scan::new(text);
    let mut found = Found {
        entities: Vec::new(),
        seen: FastHashSet::default(),
        entities_before,
        max_entities,
        interrupt,
    };
    for pass in [
        terms::defined_terms_and_parties as Pass,
        date::dates,
        amount::amounts,
        xref::cross_references,
    ] {
        interrupt.check()?;
        pass(&scan, &mut found)?;
    }
    let mut entities = found.entities;
    entities.sort_by_key(|entity| (entity.span.start, entity.kind, entity.span.end));
    Ok(entities)
}

pub(super) struct Found<'a> {
    entities: Vec<Entity>,
    seen: FastHashSet<(EntityKind, usize, usize)>,
    entities_before: u64,
    max_entities: u64,
    interrupt: &'a Interrupt,
}

impl Found<'_> {
    fn push(&mut self, entity: Entity) -> Result<(), IndexError> {
        if !self
            .seen
            .insert((entity.kind, entity.span.start, entity.span.end))
        {
            return Ok(());
        }
        let count = self.entities_before + self.entities.len() as u64 + 1;
        check_limit("max_entities", count, self.max_entities)?;
        if self.entities.len().is_multiple_of(ENTITIES_PER_CHECK) {
            self.interrupt.check()?;
        }
        self.entities.push(entity);
        Ok(())
    }
}

pub(crate) fn key_text(raw: &str) -> String {
    fold(raw).split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) struct Scan<'a> {
    text: &'a str,
    lower: String,
}

impl<'a> Scan<'a> {
    fn new(text: &'a str) -> Self {
        Scan {
            text,
            lower: text.to_ascii_lowercase(),
        }
    }

    fn words(&self, word: &'static str) -> impl Iterator<Item = usize> + '_ {
        self.lower
            .match_indices(word)
            .map(|(start, _)| start)
            .filter(move |&start| {
                self.boundary_before(start) && self.boundary_after(start + word.len())
            })
    }

    fn boundary_before(&self, at: usize) -> bool {
        self.text[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric())
    }

    fn boundary_after(&self, at: usize) -> bool {
        self.text[at..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric())
    }

    fn entity(&self, kind: EntityKind, key: String, span: Range<usize>) -> Entity {
        Entity {
            kind,
            key,
            raw: self.text[span.clone()].to_owned(),
            span,
        }
    }
}

fn digits_end(text: &str, at: usize) -> usize {
    at + text[at..].bytes().take_while(u8::is_ascii_digit).count()
}

fn spaces_end(text: &str, at: usize) -> usize {
    at + text[at..]
        .chars()
        .take_while(|&c| is_space(c))
        .map(char::len_utf8)
        .sum::<usize>()
}

fn is_space(c: char) -> bool {
    c == '\t' || (c.is_whitespace() && !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}'))
}

fn floor_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn ceil_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at += 1;
    }
    at
}

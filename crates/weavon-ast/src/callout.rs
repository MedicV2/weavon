//! A typed view of a callout block.
//!
//! A callout is a normal Pandoc `Div`, so the Pandoc JSON form and Lua
//! filters see a normal node. The canonical form has the class `callout` and
//! these key-value pairs:
//!
//! - `kind`: the callout kind in lowercase, for example `warning`.
//! - `title`: the title text (optional).
//! - `collapse`: `open` or `closed` (optional).
//!
//! ```
//! use weavon_ast::callout::{Callout, CalloutKind};
//! use weavon_ast::{Attr, Block};
//!
//! let div = Block::div(
//!     Attr::new("", vec!["callout".into()], vec![("kind".into(), "tip".into())]),
//!     vec![],
//! );
//! let callout = Callout::from_block(&div).unwrap();
//! assert_eq!(callout.kind, CalloutKind::Tip);
//! assert_eq!(callout.into_block(), div);
//! ```

use crate::{Attr, Block, Text};

/// The class of a callout `Div`.
pub const CALLOUT_CLASS: &str = "callout";

/// The kind of a callout.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CalloutKind {
    /// `note`.
    Note,
    /// `tip`, alias `hint`.
    Tip,
    /// `important`.
    Important,
    /// `warning`, alias `attention`.
    Warning,
    /// `caution`.
    Caution,
    /// `info`.
    Info,
    /// `abstract`, aliases `summary` and `tldr`.
    Abstract,
    /// `todo`.
    Todo,
    /// `success`, aliases `check` and `done`.
    Success,
    /// `question`, aliases `help` and `faq`.
    Question,
    /// `failure`, aliases `fail` and `missing`.
    Failure,
    /// `danger`, alias `error`.
    Danger,
    /// `bug`.
    Bug,
    /// `example`.
    Example,
    /// `quote`, alias `cite`.
    Quote,
    /// A kind with no standard name. The text is in lowercase.
    Custom(Text),
}

impl CalloutKind {
    /// Reads a kind name. Letter case and surrounding spaces have no effect.
    pub fn parse(name: &str) -> Self {
        let name = name.trim().to_lowercase();
        crate::match_name! { name.as_str(),
            "note" => CalloutKind::Note,
            "tip" | "hint" => CalloutKind::Tip,
            "important" => CalloutKind::Important,
            "warning" | "attention" => CalloutKind::Warning,
            "caution" => CalloutKind::Caution,
            "info" => CalloutKind::Info,
            "abstract" | "summary" | "tldr" => CalloutKind::Abstract,
            "todo" => CalloutKind::Todo,
            "success" | "check" | "done" => CalloutKind::Success,
            "question" | "help" | "faq" => CalloutKind::Question,
            "failure" | "fail" | "missing" => CalloutKind::Failure,
            "danger" | "error" => CalloutKind::Danger,
            "bug" => CalloutKind::Bug,
            "example" => CalloutKind::Example,
            "quote" | "cite" => CalloutKind::Quote,
            _ => CalloutKind::Custom(Text::new(&name)),
        }
    }

    /// Returns the default title: the canonical name with a capital first
    /// letter, for example `Warning` for [`CalloutKind::Warning`].
    pub fn title(&self) -> String {
        let mut chars = self.as_str().chars();
        chars.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(chars).collect()
        })
    }

    /// Returns the canonical lowercase name.
    pub fn as_str(&self) -> &str {
        match self {
            CalloutKind::Note => "note",
            CalloutKind::Tip => "tip",
            CalloutKind::Important => "important",
            CalloutKind::Warning => "warning",
            CalloutKind::Caution => "caution",
            CalloutKind::Info => "info",
            CalloutKind::Abstract => "abstract",
            CalloutKind::Todo => "todo",
            CalloutKind::Success => "success",
            CalloutKind::Question => "question",
            CalloutKind::Failure => "failure",
            CalloutKind::Danger => "danger",
            CalloutKind::Bug => "bug",
            CalloutKind::Example => "example",
            CalloutKind::Quote => "quote",
            CalloutKind::Custom(name) => name,
        }
    }
}

/// The fold state of a callout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CalloutCollapse {
    /// The callout cannot fold. The `Div` has no `collapse` pair.
    #[default]
    None,
    /// The callout can fold and starts open (`collapse="open"`).
    Open,
    /// The callout can fold and starts closed (`collapse="closed"`).
    Closed,
}

impl CalloutCollapse {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "open" => Some(CalloutCollapse::Open),
            "closed" => Some(CalloutCollapse::Closed),
            _ => None,
        }
    }

    fn as_str(self) -> Option<&'static str> {
        match self {
            CalloutCollapse::None => None,
            CalloutCollapse::Open => Some("open"),
            CalloutCollapse::Closed => Some("closed"),
        }
    }
}

/// A callout: a `Div` with the class `callout` and a `kind` pair.
#[derive(Debug, Clone, PartialEq)]
pub struct Callout {
    /// The identifier of the `Div`.
    pub id: Text,
    /// The classes of the `Div` other than `callout`, in order.
    pub extra_classes: Vec<Text>,
    /// The key-value pairs of the `Div` other than the callout pairs, in order.
    pub extra_attrs: Vec<(Text, Text)>,
    /// The callout kind.
    pub kind: CalloutKind,
    /// The title text.
    pub title: Option<Text>,
    /// The fold state.
    pub collapse: CalloutCollapse,
    /// The content.
    pub body: Vec<Block>,
}

impl Callout {
    /// Makes a callout with no title, no fold and no extra attributes.
    pub fn new(kind: CalloutKind, body: Vec<Block>) -> Self {
        Callout {
            id: Text::default(),
            extra_classes: Vec::new(),
            extra_attrs: Vec::new(),
            kind,
            title: None,
            collapse: CalloutCollapse::None,
            body,
        }
    }

    /// Reads a callout from a block.
    ///
    /// Returns `None` when `block` is not a `Div` with the class `callout`
    /// and a `kind` pair that is not empty.
    pub fn from_block(block: &Block) -> Option<Self> {
        let Block::Div(b) = block else {
            return None;
        };
        let (attr, body) = &**b;
        let mut callout = Self::from_attr(attr)?;
        callout.body = body.clone();
        Some(callout)
    }

    /// Reads a callout from a block, and returns the block unchanged when it
    /// is not a callout.
    pub fn try_from_block(block: Block) -> Result<Self, Block> {
        let Block::Div(b) = block else {
            return Err(block);
        };
        match Self::from_attr(&b.0) {
            Some(mut callout) => {
                callout.body = b.1;
                Ok(callout)
            }
            None => Err(Block::Div(b)),
        }
    }

    /// Writes the callout as a canonical `Div`.
    ///
    /// The classes are `callout` and then the extra classes. The pairs are
    /// `kind`, `title` and `collapse`, and then the extra pairs.
    pub fn into_block(self) -> Block {
        let mut classes = Vec::with_capacity(self.extra_classes.len() + 1);
        classes.push(CALLOUT_CLASS.into());
        classes.extend(self.extra_classes);
        let mut attributes = Vec::with_capacity(self.extra_attrs.len() + 3);
        attributes.push(("kind".into(), self.kind.as_str().into()));
        if let Some(title) = self.title {
            attributes.push(("title".into(), title));
        }
        if let Some(collapse) = self.collapse.as_str() {
            attributes.push(("collapse".into(), collapse.into()));
        }
        attributes.extend(self.extra_attrs);
        Block::div(Attr::new(self.id, classes, attributes), self.body)
    }

    /// Reads all parts except the body. The first `kind`, `title` and
    /// `collapse` pairs are callout pairs. A `collapse` value other than
    /// `open` or `closed` stays an extra pair.
    fn from_attr(attr: &Attr) -> Option<Self> {
        if !attr.has_class(CALLOUT_CLASS) {
            return None;
        }
        let kind = attr.get("kind").filter(|kind| !kind.trim().is_empty())?;
        let mut callout = Callout::new(CalloutKind::parse(kind), Vec::new());
        callout.id = attr.id.clone();
        let mut seen_class = false;
        for class in &attr.classes {
            if class == CALLOUT_CLASS && !seen_class {
                seen_class = true;
            } else {
                callout.extra_classes.push(class.clone());
            }
        }
        let (mut seen_kind, mut seen_title, mut seen_collapse) = (false, false, false);
        for (key, value) in &attr.attributes {
            match key.as_str() {
                "kind" if !seen_kind => seen_kind = true,
                "title" if !seen_title => {
                    seen_title = true;
                    callout.title = Some(value.clone());
                }
                "collapse" if !seen_collapse && CalloutCollapse::parse(value).is_some() => {
                    seen_collapse = true;
                    callout.collapse = CalloutCollapse::parse(value)?;
                }
                _ => callout.extra_attrs.push((key.clone(), value.clone())),
            }
        }
        Some(callout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Inline;

    fn body() -> Vec<Block> {
        vec![Block::Para(vec![Inline::Str("Text".into())])]
    }

    fn div(classes: &[&str], pairs: &[(&str, &str)]) -> Block {
        Block::div(
            Attr::new(
                "c1",
                classes.iter().map(|c| Text::new(c)).collect(),
                pairs
                    .iter()
                    .map(|(k, v)| (Text::new(k), Text::new(v)))
                    .collect(),
            ),
            body(),
        )
    }

    #[test]
    fn a_canonical_div_round_trips_without_loss() {
        let block = div(
            &["callout", "wide"],
            &[
                ("kind", "warning"),
                ("title", "Be careful"),
                ("collapse", "closed"),
                ("data-x", "1"),
            ],
        );
        let callout = Callout::from_block(&block).unwrap();
        assert_eq!(callout.id, "c1");
        assert_eq!(callout.kind, CalloutKind::Warning);
        assert_eq!(callout.title.as_deref(), Some("Be careful"));
        assert_eq!(callout.collapse, CalloutCollapse::Closed);
        assert_eq!(callout.extra_classes, ["wide"]);
        assert_eq!(callout.extra_attrs, [("data-x".into(), "1".into())]);
        assert_eq!(callout.body, body());
        assert_eq!(callout.clone().into_block(), block);
        assert_eq!(Callout::try_from_block(block.clone()), Ok(callout));
    }

    #[test]
    fn a_callout_round_trips_through_a_block() {
        let callout = Callout {
            id: "x".into(),
            extra_classes: vec!["a".into(), "callout".into()],
            extra_attrs: vec![("kind".into(), "second".into()), ("k".into(), "v".into())],
            kind: CalloutKind::Custom("recipe".into()),
            title: Some(Text::default()),
            collapse: CalloutCollapse::Open,
            body: body(),
        };
        let block = callout.clone().into_block();
        assert_eq!(Callout::from_block(&block), Some(callout));
    }

    #[test]
    fn a_non_canonical_order_becomes_canonical() {
        let block = div(
            &["wide", "callout"],
            &[("data-x", "1"), ("collapse", "open"), ("kind", "Note")],
        );
        let canonical = div(
            &["callout", "wide"],
            &[("kind", "note"), ("collapse", "open"), ("data-x", "1")],
        );
        assert_eq!(Callout::from_block(&block).unwrap().into_block(), canonical);
    }

    #[test]
    fn an_unknown_collapse_value_stays_an_extra_pair() {
        let block = div(&["callout"], &[("kind", "tip"), ("collapse", "maybe")]);
        let callout = Callout::from_block(&block).unwrap();
        assert_eq!(callout.collapse, CalloutCollapse::None);
        assert_eq!(callout.extra_attrs, [("collapse".into(), "maybe".into())]);
        assert_eq!(callout.into_block(), block);
    }

    #[test]
    fn other_blocks_are_not_callouts() {
        for block in [
            div(&["note"], &[("kind", "note")]),
            div(&["callout"], &[]),
            div(&["callout"], &[("kind", " ")]),
            Block::Para(vec![]),
        ] {
            assert_eq!(Callout::from_block(&block), None);
            assert_eq!(Callout::try_from_block(block.clone()), Err(block));
        }
    }

    #[test]
    fn kinds_parse_aliases_and_custom_names() {
        let cases = [
            ("tldr", CalloutKind::Abstract),
            ("summary", CalloutKind::Abstract),
            ("hint", CalloutKind::Tip),
            ("check", CalloutKind::Success),
            ("done", CalloutKind::Success),
            ("help", CalloutKind::Question),
            ("faq", CalloutKind::Question),
            ("fail", CalloutKind::Failure),
            ("missing", CalloutKind::Failure),
            ("error", CalloutKind::Danger),
            ("cite", CalloutKind::Quote),
            ("attention", CalloutKind::Warning),
            (" WARNING ", CalloutKind::Warning),
            ("Recipe", CalloutKind::Custom("recipe".into())),
        ];
        for (name, kind) in cases {
            assert_eq!(CalloutKind::parse(name), kind, "{name}");
        }
        for name in [
            "note",
            "tip",
            "important",
            "warning",
            "caution",
            "info",
            "abstract",
            "todo",
            "success",
            "question",
            "failure",
            "danger",
            "bug",
            "example",
            "quote",
        ] {
            assert_eq!(CalloutKind::parse(name).as_str(), name);
        }
    }
}

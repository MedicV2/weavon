use std::borrow::Cow;
use weavon_ast::slicing::SliceExt as _;

use weavon_layout::{Doc, literal, remove_final_newline};

use super::{Pipe, RenderBudget, apply_pipe, rendered_text, resolve};
use crate::{Context, Val};

/// A view of a value: what a lookup, a pipe or a loop source gives.
///
/// The render step copies no list and no map of the context. A view
/// refers into the context, to a range of a list, to a map with one value
/// replaced (the `addToContext` rule of a loop), or to a value with text
/// pipes that apply only to the text that is rendered.
#[derive(Clone)]
pub(super) enum Found<'a> {
    Ref(&'a Val),
    /// A value that the render step made: a number, or one text after a
    /// text pipe. It is never a list or a map.
    Made(Val),
    /// A range of a list, or the list of `pairs`.
    Seq(Box<Seq<'a>>),
    /// A map with the value at the path `rest` replaced by `item`.
    Over {
        base: Box<Found<'a>>,
        rest: &'a [String],
        item: Box<Found<'a>>,
    },
    /// One item of `pairs`: a map with `key` and `value`.
    Pair(Cow<'a, str>, Box<Found<'a>>),
    /// A text, a list or a map with text pipes that apply to each text in
    /// it when the text is rendered.
    Mapped(Box<Found<'a>>, Vec<&'a Pipe>),
}

/// The items `start..end` of a source, maybe in the reverse order.
#[derive(Clone)]
pub(super) struct Seq<'a> {
    source: Source<'a>,
    start: usize,
    end: usize,
    rev: bool,
}

#[derive(Clone)]
enum Source<'a> {
    Items(&'a [Val]),
    /// The `pairs` of a list or of a map view.
    Pairs(Found<'a>),
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Simple,
    List,
    Map,
    Bool(bool),
    Null,
}

fn val_kind(val: &Val) -> Kind {
    match val {
        Val::Simple(_) => Kind::Simple,
        Val::List(_) => Kind::List,
        Val::Map(_) => Kind::Map,
        Val::Bool(b) => Kind::Bool(*b),
        Val::Null => Kind::Null,
    }
}

impl<'a> Seq<'a> {
    fn len(&self) -> usize {
        self.end - self.start
    }

    fn get(&self, i: usize) -> Found<'a> {
        let index = if self.rev {
            self.end - 1 - i
        } else {
            self.start + i
        };
        self.source.item(index)
    }

    /// All items in order, in one pass over the source.
    fn items(&self) -> Vec<Found<'a>> {
        let mut out = match &self.source {
            Source::Items(xs) => xs.at(self.start..self.end).iter().map(Found::Ref).collect(),
            Source::Pairs(base) => match base.kind() {
                Kind::List => base
                    .list_items()
                    .into_iter()
                    .enumerate()
                    .skip(self.start)
                    .take(self.len())
                    .map(|(i, v)| Found::Pair(Cow::Owned((i + 1).to_string()), Box::new(v)))
                    .collect(),
                _ => base
                    .entries()
                    .into_iter()
                    .enumerate()
                    .filter(|(i, _)| (self.start..self.end).contains(i))
                    .map(|(_, (k, v))| Found::Pair(k, Box::new(v)))
                    .collect::<Vec<_>>(),
            },
        };
        if self.rev {
            out.reverse();
        }
        out
    }
}

impl<'a> Source<'a> {
    fn len(&self) -> usize {
        match self {
            Source::Items(xs) => xs.len(),
            Source::Pairs(base) => base.len(),
        }
    }

    fn item(&self, index: usize) -> Found<'a> {
        match self {
            Source::Items(xs) => xs.get(index).map_or(Found::Made(Val::Null), Found::Ref),
            Source::Pairs(base) => {
                if base.kind() == Kind::List {
                    let key = Cow::Owned((index + 1).to_string());
                    Found::Pair(key, Box::new(base.list_item(index)))
                } else {
                    match base.entry(index) {
                        Some((k, v)) => Found::Pair(k, Box::new(v)),
                        None => Found::Made(Val::Null),
                    }
                }
            }
        }
    }
}

impl<'a> Found<'a> {
    pub(super) fn kind(&self) -> Kind {
        match self {
            Found::Ref(v) => val_kind(v),
            Found::Made(v) => val_kind(v),
            Found::Seq(_) => Kind::List,
            Found::Over { .. } | Found::Pair(..) => Kind::Map,
            Found::Mapped(inner, _) => inner.kind(),
        }
    }

    /// The `length` of a list or a map view, or of a text.
    pub(super) fn len(&self) -> usize {
        match self {
            Found::Ref(v) => val_length(v),
            Found::Made(v) => val_length(v),
            Found::Seq(seq) => seq.len(),
            Found::Over { base, .. } => base.len(),
            Found::Pair(..) => 2,
            Found::Mapped(inner, _) if inner.kind() == Kind::Simple => self
                .simple_doc()
                .map_or(0, |d| rendered_text(&d).chars().count()),
            Found::Mapped(inner, _) => inner.len(),
        }
    }

    /// The item `i` of a list view.
    fn list_item(&self, i: usize) -> Found<'a> {
        match self {
            Found::Ref(Val::List(xs)) => xs.get(i).map_or(Found::Made(Val::Null), Found::Ref),
            Found::Seq(seq) => seq.get(i),
            Found::Mapped(inner, pipes) => {
                Found::Mapped(Box::new(inner.list_item(i)), pipes.clone())
            }
            _ => Found::Made(Val::Null),
        }
    }

    /// All items of a list view, in one pass.
    pub(super) fn list_items(&self) -> Vec<Found<'a>> {
        match self {
            Found::Ref(Val::List(xs)) => xs.iter().map(Found::Ref).collect(),
            Found::Seq(seq) => seq.items(),
            Found::Mapped(inner, pipes) => inner
                .list_items()
                .into_iter()
                .map(|x| Found::Mapped(Box::new(x), pipes.clone()))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The entries of a map view, in key order, in one pass.
    fn entries(&self) -> Vec<(Cow<'a, str>, Found<'a>)> {
        match self {
            Found::Ref(Val::Map(Context(m))) => m
                .iter()
                .inspect(|_| visit())
                .map(|(k, v)| (Cow::Borrowed(k.as_str()), Found::Ref(v)))
                .collect(),
            Found::Over { base, rest, item } => base
                .entries()
                .into_iter()
                .map(|(k, v)| {
                    let v = overlay_field(&k, v, rest, item);
                    (k, v)
                })
                .collect(),
            Found::Pair(k, v) => vec![
                (
                    Cow::Borrowed("key"),
                    Found::Made(Val::Simple(literal(k.to_string()))),
                ),
                (Cow::Borrowed("value"), (**v).clone()),
            ],
            Found::Mapped(inner, pipes) => inner
                .entries()
                .into_iter()
                .map(|(k, v)| (k, Found::Mapped(Box::new(v), pipes.clone())))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The entry `i` of a map view. The walk starts at the nearer end.
    fn entry(&self, i: usize) -> Option<(Cow<'a, str>, Found<'a>)> {
        match self {
            Found::Ref(Val::Map(Context(m))) => {
                let found = if i <= m.len() / 2 {
                    m.iter().inspect(|_| visit()).nth(i)
                } else {
                    m.iter()
                        .rev()
                        .inspect(|_| visit())
                        .nth(m.len().checked_sub(i + 1)?)
                };
                found.map(|(k, v)| (Cow::Borrowed(k.as_str()), Found::Ref(v)))
            }
            Found::Over { base, rest, item } => {
                let (k, v) = base.entry(i)?;
                let v = overlay_field(&k, v, rest, item);
                Some((k, v))
            }
            Found::Mapped(inner, pipes) => {
                let (k, v) = inner.entry(i)?;
                Some((k, Found::Mapped(Box::new(v), pipes.clone())))
            }
            other => other.entries().into_iter().nth(i),
        }
    }

    /// The field `key` of a map view. `None` means that it is absent.
    fn field(self, key: &str) -> Option<Found<'a>> {
        match self {
            Found::Ref(Val::Map(Context(m))) => m.get(key).map(Found::Ref),
            Found::Over { base, rest, item } => {
                let value = base.field(key)?;
                Some(overlay_field(key, value, rest, &item))
            }
            Found::Pair(k, v) => match key {
                "key" => Some(Found::Made(Val::Simple(literal(k.into_owned())))),
                "value" => Some(*v),
                _ => None,
            },
            Found::Mapped(inner, pipes) => Some(Found::Mapped(Box::new(inner.field(key)?), pipes)),
            _ => None,
        }
    }

    /// Follows the keys `parts`. `None` means that a key is absent.
    pub(super) fn walk(self, parts: &[String]) -> Option<Found<'a>> {
        let mut current = self;
        for part in parts {
            current = current.field(part)?;
        }
        Some(current)
    }

    /// The text of a text view, with its text pipes applied.
    fn simple_doc(&self) -> Option<Doc> {
        match self {
            Found::Ref(Val::Simple(d)) | Found::Made(Val::Simple(d)) => Some(d.clone()),
            Found::Mapped(inner, pipes) => {
                let mut val = Val::Simple(inner.simple_doc()?);
                for pipe in pipes {
                    val = apply_pipe(pipe, val);
                }
                match val {
                    Val::Simple(d) => Some(d),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// A list view as a range, or `None` for a value that is not a list.
    fn as_seq(&self) -> Option<Seq<'a>> {
        match self {
            Found::Ref(Val::List(xs)) => Some(Seq {
                source: Source::Items(xs),
                start: 0,
                end: xs.len(),
                rev: false,
            }),
            Found::Seq(seq) => Some((**seq).clone()),
            _ => None,
        }
    }

    /// Applies one pipe. Only a text and a number are made new.
    pub(super) fn pipe(self, pipe: &'a Pipe) -> Found<'a> {
        #[cfg(test)]
        crate::steps::step();
        let kind = self.kind();
        match pipe {
            Pipe::Length => Found::Made(Val::Simple(literal(self.len().to_string()))),
            Pipe::First | Pipe::Last | Pipe::Rest | Pipe::AllButLast | Pipe::Reverse
                if kind == Kind::List =>
            {
                if let Found::Mapped(inner, pipes) = self {
                    return Found::Mapped(Box::new(inner.pipe(pipe)), pipes);
                }
                let Some(mut seq) = self.as_seq() else {
                    return self;
                };
                let len = seq.len();
                match pipe {
                    Pipe::First if len > 0 => seq.get(0),
                    Pipe::Last if len > 0 => seq.get(len - 1),
                    Pipe::Rest if len > 0 => {
                        if seq.rev {
                            seq.end -= 1;
                        } else {
                            seq.start += 1;
                        }
                        Found::Seq(Box::new(seq))
                    }
                    Pipe::AllButLast if len > 0 => {
                        if seq.rev {
                            seq.start += 1;
                        } else {
                            seq.end -= 1;
                        }
                        Found::Seq(Box::new(seq))
                    }
                    Pipe::Reverse => {
                        seq.rev = !seq.rev;
                        Found::Seq(Box::new(seq))
                    }
                    _ => Found::Seq(Box::new(seq)),
                }
            }
            Pipe::Pairs if kind == Kind::List || kind == Kind::Map => {
                let source = Source::Pairs(self);
                let end = source.len();
                Found::Seq(Box::new(Seq {
                    source,
                    start: 0,
                    end,
                    rev: false,
                }))
            }
            Pipe::Uppercase
            | Pipe::Lowercase
            | Pipe::Chomp
            | Pipe::Alpha
            | Pipe::Roman
            | Pipe::NoWrap
                if matches!(kind, Kind::List | Kind::Map | Kind::Simple) =>
            {
                match self {
                    Found::Mapped(inner, mut pipes) => {
                        pipes.push(pipe);
                        Found::Mapped(inner, pipes)
                    }
                    other => Found::Mapped(Box::new(other), vec![pipe]),
                }
            }
            Pipe::First | Pipe::Last | Pipe::Rest | Pipe::AllButLast | Pipe::Pairs => self,
            Pipe::Reverse if kind != Kind::Simple => self,
            _ if kind == Kind::Simple
                || (kind == Kind::Null && matches!(pipe, Pipe::Block(..))) =>
            {
                let val = match self.simple_doc() {
                    Some(d) => Val::Simple(d),
                    None => Val::Null,
                };
                Found::Made(apply_pipe(pipe, val))
            }
            _ => self,
        }
    }

    /// Whether the value is true, as `resolveVariable'` decides it. A list
    /// stops at its first true item. No text is made, except for a text
    /// view with text pipes, which `chomp` or a block can make empty.
    pub(super) fn truth(&self) -> bool {
        match self.kind() {
            Kind::Map => true,
            Kind::Bool(b) => b,
            Kind::Null => false,
            Kind::Simple => match self {
                Found::Mapped(inner, pipes)
                    if pipes.iter().all(|p| {
                        matches!(
                            p,
                            Pipe::Uppercase | Pipe::Lowercase | Pipe::NoWrap | Pipe::Alpha
                        )
                    }) =>
                {
                    inner.truth()
                }
                Found::Mapped(..) => self.simple_doc().is_some_and(|d| !d.is_empty()),
                Found::Ref(Val::Simple(d)) | Found::Made(Val::Simple(d)) => !d.is_empty(),
                _ => false,
            },
            Kind::List => match self {
                Found::Ref(Val::List(xs)) => xs.iter().any(val_truth),
                _ => {
                    let n = self.len();
                    (0..n).any(|i| self.list_item(i).truth())
                }
            },
        }
    }

    /// The documents that an interpolation of the value renders.
    pub(super) fn render(&self, docs: &mut Vec<Doc>, budget: &mut RenderBudget) -> Option<()> {
        match self {
            Found::Ref(value) => return resolve(value, docs, budget),
            Found::Made(value) => return resolve(value, docs, budget),
            _ => {}
        }
        budget.charge(std::mem::size_of::<Doc>())?;
        match self.kind() {
            Kind::Map | Kind::Bool(true) => docs.push(literal("true")),
            Kind::Bool(false) => docs.push(literal("false")),
            Kind::Null => {}
            Kind::Simple => {
                if let Some(d) = self.simple_doc().filter(|d| !d.is_empty()) {
                    budget.charge_doc(&d)?;
                    docs.push(remove_final_newline(d));
                }
            }
            Kind::List => {
                for item in self.list_items() {
                    item.render(docs, budget)?;
                }
            }
        }
        Some(())
    }
}

/// Counts one visited map entry in test builds (standing order 21a).
fn visit() {
    #[cfg(test)]
    crate::steps::step();
}

/// The field `key` of a map, with the overlay of a loop item applied.
fn overlay_field<'a>(
    key: &str,
    value: Found<'a>,
    rest: &'a [String],
    item: &Found<'a>,
) -> Found<'a> {
    match rest.split_first() {
        Some((first, deeper)) if first == key => {
            if deeper.is_empty() {
                item.clone()
            } else if value.kind() == Kind::Map {
                Found::Over {
                    base: Box::new(value),
                    rest: deeper,
                    item: Box::new(item.clone()),
                }
            } else {
                value
            }
        }
        _ => value,
    }
}

fn val_truth(val: &Val) -> bool {
    match val {
        Val::List(xs) => xs.iter().any(val_truth),
        Val::Simple(d) => !d.is_empty(),
        Val::Map(_) => true,
        Val::Bool(b) => *b,
        Val::Null => false,
    }
}

fn val_length(val: &Val) -> usize {
    match val {
        Val::Simple(d) => rendered_text(d).chars().count(),
        Val::Map(m) => m.0.len(),
        Val::List(xs) => xs.len(),
        Val::Bool(_) | Val::Null => 0,
    }
}

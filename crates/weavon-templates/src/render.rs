//! The compiled form of a template, the pipes and the renderer
//! (`Text.DocTemplates.Internal`).

use weavon_ast::slicing::EditExt as _;
use weavon_layout::{
    Doc, cblock, chomp, lblock, literal, nest, nowrap, rblock, remove_final_newline, vfill,
};

use std::sync::Arc;

use crate::{Context, Val};

mod value;

use value::{Found, Kind};

/// A pipe that changes a value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Pipe {
    Pairs,
    Uppercase,
    Lowercase,
    Length,
    Reverse,
    First,
    Last,
    Rest,
    AllButLast,
    Chomp,
    Alpha,
    Roman,
    NoWrap,
    Block(Align, usize, String, String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Align {
    Left,
    Center,
    Right,
}

/// A variable with its parts (`foo.bar`) and its pipes.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Variable {
    pub(crate) parts: Vec<String>,
    pub(crate) pipes: Vec<Pipe>,
}

impl Variable {
    fn estimated_size(&self) -> usize {
        let parts = self.parts.iter().fold(0usize, |bytes, part| {
            bytes
                .saturating_add(std::mem::size_of::<String>())
                .saturating_add(part.capacity())
        });
        parts.saturating_add(pipe_bytes(&self.pipes))
    }
}

fn pipe_bytes(pipes: &[Pipe]) -> usize {
    pipes.iter().fold(0usize, |bytes, pipe| {
        let bytes = bytes.saturating_add(std::mem::size_of::<Pipe>());
        match pipe {
            Pipe::Block(_, _, left, right) => bytes
                .saturating_add(left.capacity())
                .saturating_add(right.capacity()),
            _ => bytes,
        }
    })
}

/// A variable with two templates: the branches of a conditional, or the
/// body and the separator of a loop.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Branch {
    pub(crate) var: Variable,
    pub(crate) first: Node,
    pub(crate) second: Node,
}

/// A node of a compiled template. The large variants are boxed, so that a
/// node is small on the stack of the parser.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) enum Node {
    Interpolate(Box<Variable>),
    Conditional(Box<Branch>),
    Iterate(Box<Branch>),
    Nested(Box<Node>),
    Partial(Vec<Pipe>, Arc<Node>),
    Literal(Doc),
    /// Two or more nodes, none of them empty or a concatenation.
    Concat(Vec<Node>),
    #[default]
    Empty,
}

impl Node {
    pub(crate) fn estimated_size(&self) -> usize {
        let mut partials = Vec::new();
        let mut pending = vec![self];
        let mut total = 0usize;
        while let Some(node) = pending.pop() {
            total = total.saturating_add(std::mem::size_of::<Self>());
            let bytes = match node {
                Node::Interpolate(var) => var.estimated_size(),
                Node::Conditional(branch) | Node::Iterate(branch) => {
                    pending.extend([&branch.first, &branch.second]);
                    branch.var.estimated_size()
                }
                Node::Nested(inner) => {
                    pending.push(inner);
                    0
                }
                Node::Partial(pipes, inner) => {
                    let ptr = Arc::as_ptr(inner);
                    if !partials.contains(&ptr) {
                        partials.push(ptr);
                        pending.push(inner);
                    }
                    pipe_bytes(pipes)
                }
                Node::Concat(nodes) => {
                    pending.extend(nodes);
                    0
                }
                Node::Literal(doc) => doc.estimated_size(),
                Node::Empty => 0,
            };
            total = total.saturating_add(bytes);
        }
        total
    }

    /// Whether the node puts a value of `name` that is not empty in its
    /// output once and as it is, so that the rest of the output does not
    /// depend on the value.
    pub(crate) fn holds_value_once(&self, name: &str) -> bool {
        let mut seen = false;
        let mut pending = vec![(self, false)];
        while let Some((node, enclosed)) = pending.pop() {
            match node {
                Node::Interpolate(var) if var.parts.first().is_some_and(|part| part == name) => {
                    if seen || enclosed || var.parts.len() > 1 || !var.pipes.is_empty() {
                        return false;
                    }
                    seen = true;
                }
                Node::Conditional(branch) => {
                    pending.extend([(&branch.second, enclosed), (&branch.first, enclosed)]);
                }
                Node::Iterate(branch) => {
                    if branch.var.parts.first().is_some_and(|part| part == name) {
                        return false;
                    }
                    pending.extend([(&branch.second, true), (&branch.first, true)]);
                }
                Node::Nested(inner) => {
                    if seen {
                        return false;
                    }
                    pending.push((inner, enclosed));
                }
                Node::Partial(pipes, inner) => {
                    pending.push((inner, enclosed || !pipes.is_empty()));
                }
                Node::Concat(nodes) => {
                    pending.extend(nodes.iter().rev().map(|node| (node, enclosed)));
                }
                Node::Interpolate(_) | Node::Literal(_) | Node::Empty => {}
            }
        }
        seen
    }

    /// In a loop over `name`, `it` is the value too.
    pub(crate) fn pipes_value(&self, name: &str) -> bool {
        let mut visited = Vec::new();
        let mut pending = vec![(self, false, false)];
        while let Some((node, piped, it_is_value)) = pending.pop() {
            let is_value = |var: &Variable| {
                var.parts
                    .first()
                    .is_some_and(|part| part == name || (it_is_value && part == "it"))
            };
            let uses_pipe = |var: &Variable| is_value(var) && (piped || !var.pipes.is_empty());
            match node {
                Node::Interpolate(var) => {
                    if uses_pipe(var) {
                        return true;
                    }
                }
                Node::Conditional(branch) => {
                    if uses_pipe(&branch.var) {
                        return true;
                    }
                    pending.push((&branch.first, piped, it_is_value));
                    pending.push((&branch.second, piped, it_is_value));
                }
                Node::Iterate(branch) => {
                    if uses_pipe(&branch.var) {
                        return true;
                    }
                    pending.push((&branch.first, piped, is_value(&branch.var)));
                    pending.push((&branch.second, piped, it_is_value));
                }
                Node::Nested(inner) => pending.push((inner, piped, it_is_value)),
                Node::Partial(pipes, inner) => {
                    let key = (Arc::as_ptr(inner), piped || !pipes.is_empty(), it_is_value);
                    if !visited.contains(&key) {
                        visited.push(key);
                        pending.push((inner, key.1, it_is_value));
                    }
                }
                Node::Concat(nodes) => {
                    pending.extend(nodes.iter().map(|node| (node, piped, it_is_value)));
                }
                Node::Literal(_) | Node::Empty => {}
            }
        }
        false
    }

    pub(crate) fn interpolate(var: Variable) -> Node {
        Node::Interpolate(Box::new(var))
    }

    pub(crate) fn conditional(var: Variable, then: Node, other: Node) -> Node {
        Node::Conditional(Box::new(Branch {
            var,
            first: then,
            second: other,
        }))
    }

    pub(crate) fn iterate(var: Variable, body: Node, sep: Node) -> Node {
        Node::Iterate(Box::new(Branch {
            var,
            first: body,
            second: sep,
        }))
    }

    /// The `<>` of `Template`.
    pub(crate) fn append(self, other: Node) -> Node {
        match (self, other) {
            (Node::Empty, x) | (x, Node::Empty) => x,
            (Node::Concat(mut a), Node::Concat(b)) => {
                a.extend(b);
                Node::Concat(a)
            }
            (Node::Concat(mut a), x) => {
                a.push(x);
                Node::Concat(a)
            }
            (x, Node::Concat(b)) => {
                let mut items = vec![x];
                items.extend(b);
                Node::Concat(items)
            }
            (x, y) => Node::Concat(vec![x, y]),
        }
    }

    pub(crate) fn concat(nodes: impl IntoIterator<Item = Node>) -> Node {
        nodes.into_iter().fold(Node::Empty, Node::append)
    }
}

fn rendered_text(doc: &Doc) -> String {
    doc.render(None)
}

fn map_doc(val: Val, f: &dyn Fn(Doc) -> Doc) -> Val {
    match val {
        Val::Simple(d) => Val::Simple(f(d)),
        Val::Map(Context(m)) => {
            let mut out = std::collections::BTreeMap::new();
            for (k, v) in m {
                out.insert(k, map_doc(v, f));
            }
            Val::Map(Context(out))
        }
        Val::List(xs) => Val::List(xs.into_iter().map(|v| map_doc(v, f)).collect()),
        other => other,
    }
}

/// `T.decimal` for `Int`: ASCII digits only, with 64-bit wrapping.
fn decimal(text: &str) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(text.bytes().fold(0i64, |acc, b| {
        acc.wrapping_mul(10).wrapping_add(i64::from(b - b'0'))
    }))
}

fn to_roman(mut x: i64) -> Option<String> {
    const TABLE: [(i64, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    if !(0..4000).contains(&x) {
        return None;
    }
    let mut out = String::new();
    for (value, text) in TABLE {
        while x >= value {
            out.push_str(text);
            x -= value;
        }
    }
    Some(out)
}

fn to_pair(key: String, value: Val) -> Val {
    let mut m = Context::default();
    m.0.insert("key".to_owned(), Val::Simple(literal(key)));
    m.0.insert("value".to_owned(), value);
    Val::Map(m)
}

fn apply_pipe(pipe: &Pipe, val: Val) -> Val {
    match pipe {
        Pipe::Length => {
            let len = match &val {
                Val::Simple(d) => rendered_text(d).chars().count(),
                Val::Map(m) => m.0.len(),
                Val::List(xs) => xs.len(),
                Val::Bool(_) | Val::Null => 0,
            };
            Val::Simple(literal(len.to_string()))
        }
        Pipe::Uppercase => map_doc(val, &|d| {
            d.map_text(&|s| s.chars().flat_map(char::to_uppercase).collect())
        }),
        Pipe::Lowercase => map_doc(val, &|d| {
            d.map_text(&|s| s.chars().flat_map(char::to_lowercase).collect())
        }),
        Pipe::Pairs => match val {
            Val::Map(Context(m)) => Val::List(m.into_iter().map(|(k, v)| to_pair(k, v)).collect()),
            Val::List(xs) => Val::List(
                xs.into_iter()
                    .enumerate()
                    .map(|(i, v)| to_pair((i + 1).to_string(), v))
                    .collect(),
            ),
            other => other,
        },
        Pipe::First => match val {
            Val::List(mut xs) if !xs.is_empty() => xs.swap_remove(0),
            other => other,
        },
        Pipe::Last => match val {
            Val::List(mut xs) if !xs.is_empty() => xs.pop().unwrap_or_default(),
            other => other,
        },
        Pipe::Rest => match val {
            Val::List(mut xs) if !xs.is_empty() => {
                xs.remove_at(0);
                Val::List(xs)
            }
            other => other,
        },
        Pipe::AllButLast => match val {
            Val::List(mut xs) if !xs.is_empty() => {
                xs.pop();
                Val::List(xs)
            }
            other => other,
        },
        Pipe::Reverse => match val {
            Val::List(mut xs) => {
                xs.reverse();
                Val::List(xs)
            }
            Val::Simple(d) => {
                Val::Simple(literal(rendered_text(&d).chars().rev().collect::<String>()))
            }
            other => other,
        },
        Pipe::Chomp => map_doc(val, &chomp),
        Pipe::Alpha => map_doc(val, &|d| match decimal(&rendered_text(&d)) {
            Some(y) if y > 0 => {
                let offset = u8::try_from((y - 1) % 26).unwrap_or(0);
                literal(char::from(b'a' + offset).to_string())
            }
            _ => d,
        }),
        Pipe::Roman => map_doc(
            val,
            &|d| match decimal(&rendered_text(&d)).and_then(to_roman) {
                Some(r) => literal(r),
                None => d,
            },
        ),
        Pipe::NoWrap => map_doc(val, &nowrap),
        Pipe::Block(align, width, left, right) => {
            let val = match val {
                Val::Null => Val::Simple(Doc::default()),
                other => other,
            };
            match val {
                Val::Simple(d) => {
                    let border = |s: &str| {
                        if s.is_empty() {
                            Doc::default()
                        } else {
                            vfill(s)
                        }
                    };
                    let block = match align {
                        Align::Left => lblock(*width, d),
                        Align::Center => cblock(*width, d),
                        Align::Right => rblock(*width, d),
                    };
                    Val::Simple(border(left) + block + border(right))
                }
                other => other,
            }
        }
    }
}

fn apply_pipes(pipes: &[Pipe], val: Val) -> Val {
    pipes.iter().fold(val, |v, p| apply_pipe(p, v))
}

/// The variables that a template sees. A loop adds a scope with the
/// current item instead of a changed copy of the context, as
/// `withVariable` makes it: the item is `it`, and it replaces the value at
/// the loop variable when that path exists.
enum Scope<'a> {
    Root(&'a Context),
    Loop {
        parent: &'a Scope<'a>,
        item: Found<'a>,
        path: &'a [String],
        /// Whether `addToContext` replaces the value at `path`.
        replaces: bool,
    },
}

impl<'a> Scope<'a> {
    fn new_loop(parent: &'a Scope<'a>, item: Found<'a>, path: &'a [String]) -> Scope<'a> {
        let replaces = path.split_first().is_some_and(|(first, rest)| {
            let found = if first == "it" {
                Some(item.clone())
            } else {
                parent.get(&path[..1])
            };
            found.is_some_and(|f| f.walk(rest).is_some())
        });
        Scope::Loop {
            parent,
            item,
            path,
            replaces,
        }
    }

    /// The value at `parts` in this scope, or `None` when a key is absent.
    fn get(&self, parts: &[String]) -> Option<Found<'a>> {
        #[cfg(test)]
        crate::steps::step();
        match self {
            Scope::Root(ctx) => {
                let (first, rest) = parts.split_first()?;
                Found::Ref(ctx.0.get(first)?).walk(rest)
            }
            Scope::Loop {
                parent,
                item,
                path,
                replaces,
            } => {
                if *replaces {
                    if let Some(rest) = parts.strip_prefix(*path) {
                        return item.clone().walk(rest);
                    }
                    if let Some(rest) = path.strip_prefix(parts) {
                        let base = self.get_with_it(parent, item, parts)?;
                        return Some(Found::Over {
                            base: Box::new(base),
                            rest,
                            item: Box::new(item.clone()),
                        });
                    }
                }
                self.get_with_it(parent, item, parts)
            }
        }
    }

    /// The lookup in the parent scope with `it` bound to the item.
    fn get_with_it(
        &self,
        parent: &Scope<'a>,
        item: &Found<'a>,
        parts: &[String],
    ) -> Option<Found<'a>> {
        match parts.split_first() {
            Some((first, rest)) if first == "it" => item.clone().walk(rest),
            _ => parent.get(parts),
        }
    }
}

fn lookup<'a>(var: &'a Variable, scope: &Scope<'a>) -> Found<'a> {
    let found = scope.get(&var.parts).unwrap_or(Found::Made(Val::Null));
    var.pipes.iter().fold(found, Found::pipe)
}

/// `resolveVariable'` for a value of the context.
fn resolve(val: &Val, docs: &mut Vec<Doc>, budget: &mut RenderBudget) -> Option<()> {
    budget.charge(std::mem::size_of::<Doc>())?;
    match val {
        Val::List(xs) => {
            for x in xs {
                resolve(x, docs, budget)?;
            }
        }
        Val::Simple(d) if d.is_empty() => {}
        Val::Simple(d) => {
            budget.charge_doc(d)?;
            docs.push(remove_final_newline(d.clone()));
        }
        Val::Map(_) | Val::Bool(true) => docs.push(literal("true")),
        Val::Bool(false) => docs.push(literal("false")),
        Val::Null => {}
    }
    Some(())
}

pub(crate) fn render(node: &Node, ctx: &Context) -> Doc {
    render_with_budget(node, ctx, None, &mut || false).unwrap_or_default()
}

pub(crate) fn render_with_budget(
    node: &Node,
    ctx: &Context,
    remaining: Option<usize>,
    stop: &mut dyn FnMut() -> bool,
) -> Option<Doc> {
    let mut budget = RenderBudget {
        remaining,
        stop,
        steps: 0,
    };
    render_node(node, &Scope::Root(ctx), &mut 0, &mut budget)
}

pub(crate) fn passed(deadline: Option<std::time::Instant>) -> impl FnMut() -> bool {
    move || deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline)
}

struct RenderBudget<'a> {
    remaining: Option<usize>,
    stop: &'a mut dyn FnMut() -> bool,
    steps: usize,
}

impl RenderBudget<'_> {
    fn charge(&mut self, bytes: usize) -> Option<()> {
        if self.steps.is_multiple_of(256) && (self.stop)() {
            return None;
        }
        self.steps = self.steps.wrapping_add(1);
        if let Some(remaining) = &mut self.remaining {
            *remaining = remaining.checked_sub(bytes)?;
        }
        Some(())
    }

    fn charge_doc(&mut self, doc: &Doc) -> Option<()> {
        if self.remaining.is_some() {
            self.charge(doc.estimated_size())?;
        }
        Some(())
    }
}

fn update_column(doc: Doc, column: &mut usize) -> Doc {
    *column = doc.update_column(*column);
    doc
}

fn render_node<'a>(
    node: &'a Node,
    scope: &Scope<'a>,
    column: &mut usize,
    budget: &mut RenderBudget,
) -> Option<Doc> {
    #[cfg(test)]
    crate::steps::step();
    budget.charge(std::mem::size_of::<Node>())?;
    Some(match node {
        Node::Literal(d) => {
            budget.charge_doc(d)?;
            update_column(d.clone(), column)
        }
        Node::Interpolate(var) => {
            let mut docs = Vec::new();
            lookup(var, scope).render(&mut docs, budget)?;
            update_column(docs.into_iter().sum(), column)
        }
        Node::Conditional(branch) => {
            let node = if lookup(&branch.var, scope).truth() {
                &branch.first
            } else {
                &branch.second
            };
            render_node(node, scope, column, budget)?
        }
        Node::Iterate(branch) => render_loop(branch, scope, column, budget)?,
        Node::Nested(inner) => render_nested(inner, scope, column, budget)?,
        Node::Partial(pipes, inner) => {
            let doc = render_node(inner, scope, column, budget)?;
            if pipes.is_empty() {
                doc
            } else {
                match apply_pipes(pipes, Val::Simple(doc)) {
                    Val::Simple(d) => {
                        budget.charge_doc(&d)?;
                        d
                    }
                    _ => Doc::default(),
                }
            }
        }
        Node::Concat(items) => {
            let mut doc = Doc::default();
            for node in items {
                doc += render_node(node, scope, column, budget)?;
            }
            doc
        }
        Node::Empty => Doc::default(),
    })
}

fn render_nested<'a>(
    mut node: &'a Node,
    scope: &Scope<'a>,
    column: &mut usize,
    budget: &mut RenderBudget,
) -> Option<Doc> {
    let mut open = Vec::new();
    let (n, mut doc) = loop {
        let n = *column;
        let (head, next) = match node {
            Node::Nested(next) => (None, next),
            Node::Concat(items) => match items.split_last() {
                Some((Node::Nested(next), start)) => {
                    #[cfg(test)]
                    crate::steps::step();
                    budget.charge(std::mem::size_of::<Node>())?;
                    let mut head = Doc::default();
                    for node in start {
                        head += render_node(node, scope, column, budget)?;
                    }
                    (Some(head), next)
                }
                _ => break (n, render_node(node, scope, column, budget)?),
            },
            _ => break (n, render_node(node, scope, column, budget)?),
        };
        #[cfg(test)]
        crate::steps::step();
        budget.charge(std::mem::size_of::<Node>())?;
        open.push((n, head));
        node = next;
    };
    doc = nest_at(n, doc, budget)?;
    while let Some((n, head)) = open.pop() {
        let template = match head {
            Some(mut head) => {
                head += doc;
                head
            }
            None => doc,
        };
        doc = nest_at(n, template, budget)?;
    }
    Some(doc)
}

fn nest_at(n: usize, doc: Doc, budget: &mut RenderBudget) -> Option<Doc> {
    if !doc.is_empty() {
        budget.charge(n)?;
    }
    Some(nest(n, doc))
}

fn render_loop<'a>(
    branch: &'a Branch,
    scope: &Scope<'a>,
    column: &mut usize,
    budget: &mut RenderBudget,
) -> Option<Doc> {
    let value = lookup(&branch.var, scope);
    let mut docs = Vec::new();
    if value.kind() == Kind::List {
        budget.charge(value.len().saturating_mul(std::mem::size_of::<Found<'_>>()))?;
        for item in value.list_items() {
            let inner = Scope::new_loop(scope, item, &branch.var.parts);
            docs.push(render_node(&branch.first, &inner, column, budget)?);
        }
    } else if value.kind() != Kind::Null {
        let inner = Scope::new_loop(scope, value, &branch.var.parts);
        docs.push(render_node(&branch.first, &inner, column, budget)?);
    }
    let sep = render_node(&branch.second, scope, column, budget)?;
    let mut out = Doc::default();
    for (i, d) in docs.into_iter().enumerate() {
        if i > 0 {
            budget.charge_doc(&sep)?;
            out += sep.clone();
        }
        out += d;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roman_numerals() {
        assert_eq!(to_roman(1994).as_deref(), Some("mcmxciv"));
        assert_eq!(to_roman(3999).as_deref(), Some("mmmcmxcix"));
        assert_eq!(to_roman(4000), None);
        assert_eq!(to_roman(0).as_deref(), Some(""));
        assert_eq!(to_roman(-1), None);
    }

    #[test]
    fn decimal_wraps_like_int() {
        assert_eq!(decimal("12"), Some(12));
        assert_eq!(decimal(""), None);
        assert_eq!(decimal("1a"), None);
        assert_eq!(decimal("+1"), None);
        assert_eq!(decimal("18446744073709551617"), Some(1));
    }

    #[test]
    fn concat_drops_empty() {
        let a = Node::Literal(literal("a"));
        assert_eq!(Node::Empty.append(a.clone()), a);
        assert_eq!(Node::concat([Node::Empty, Node::Empty]), Node::Empty);
        let c = Node::concat([a.clone(), a.clone(), a.clone()]);
        assert_eq!(c, Node::Concat(vec![a.clone(), a.clone(), a]));
    }
}

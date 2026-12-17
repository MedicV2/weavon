//! The Pandoc template language for Weavon.
//!
//! This crate is a port of the Haskell library `doctemplates` 0.11.1, which
//! <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> uses for standalone output. [`Template::compile`] parses a
//! template, and [`Template::render`] fills it with the values of a
//! [`Context`]. The result is a [`Doc`], which the writer renders at its
//! line width.

#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

use std::collections::BTreeMap;
use std::fmt;

use weavon_ast::{Block, Inline, Meta, MetaValue};
use weavon_layout::{Doc, literal};

mod categories;
mod parsec;
mod parser;
mod render;

/// A value that a template can use.
#[derive(Debug, PartialEq, Default)]
pub enum Val {
    /// Text, which can contain layout information.
    Simple(Doc),
    /// A list of values.
    List(Vec<Val>),
    /// A map from a name to a value.
    Map(Context),
    /// A Boolean value.
    Bool(bool),
    /// No value.
    #[default]
    Null,
}

/// Counts the work of the renderer in test builds, so that a test can
/// compare the work for two input sizes without a clock.
#[cfg(test)]
pub(crate) mod steps {
    use std::cell::Cell;

    thread_local! {
        static STEPS: Cell<usize> = const { Cell::new(0) };
    }

    pub(crate) fn step() {
        STEPS.with(|s| s.set(s.get() + 1));
    }

    /// Runs `f` and returns the number of steps that it took.
    pub(crate) fn count(f: impl FnOnce()) -> usize {
        let before = STEPS.with(Cell::get);
        f();
        STEPS.with(Cell::get) - before
    }
}

impl Clone for Val {
    fn clone(&self) -> Val {
        #[cfg(test)]
        steps::step();
        match self {
            Val::Simple(d) => Val::Simple(d.clone()),
            Val::List(xs) => Val::List(xs.clone()),
            Val::Map(m) => Val::Map(m.clone()),
            Val::Bool(b) => Val::Bool(*b),
            Val::Null => Val::Null,
        }
    }
}

impl Val {
    /// Makes a text value from literal text, as Pandoc does for a `-V`
    /// value.
    pub fn text(text: impl Into<String>) -> Val {
        Val::Simple(literal(text.into()))
    }

    /// Converts a metadata value. `blocks` and `inlines` are the writer
    /// functions for block and inline content. A `MetaString` goes through
    /// `inlines`, split into words as the Pandoc builder `text` does.
    pub fn from_meta_value(
        value: &MetaValue,
        blocks: &mut dyn FnMut(&[Block]) -> Doc,
        inlines: &mut dyn FnMut(&[Inline]) -> Doc,
    ) -> Val {
        match value {
            MetaValue::MetaMap(map) => {
                let mut out = BTreeMap::new();
                for (k, v) in map {
                    out.insert(k.to_string(), Val::from_meta_value(v, blocks, inlines));
                }
                Val::Map(Context(out))
            }
            MetaValue::MetaList(items) => Val::List(
                items
                    .iter()
                    .map(|v| Val::from_meta_value(v, blocks, inlines))
                    .collect(),
            ),
            MetaValue::MetaBool(b) => Val::Bool(*b),
            MetaValue::MetaString(s) => Val::Simple(inlines(&text_inlines(s))),
            MetaValue::MetaInlines(xs) => Val::Simple(inlines(xs)),
            MetaValue::MetaBlocks(xs) => Val::Simple(blocks(xs)),
        }
    }
}

/// The Pandoc builder function `text`: runs of spaces become `Space`, or
/// `SoftBreak` when the run has a line break, and other runs become `Str`.
fn text_inlines(s: &str) -> Vec<Inline> {
    let is_space = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r');
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(first) = rest.chars().next() {
        let spacy = is_space(first);
        let end = rest
            .find(|c: char| is_space(c) != spacy)
            .unwrap_or(rest.len());
        let (run, tail) = rest.split_at(end);
        out.push(if !spacy {
            Inline::Str(run.into())
        } else if run.contains(['\n', '\r']) {
            Inline::SoftBreak
        } else {
            Inline::Space
        });
        rest = tail;
    }
    out
}

impl From<&str> for Val {
    fn from(text: &str) -> Val {
        Val::text(text)
    }
}

impl From<bool> for Val {
    fn from(b: bool) -> Val {
        Val::Bool(b)
    }
}

impl From<Doc> for Val {
    fn from(doc: Doc) -> Val {
        Val::Simple(doc)
    }
}

/// The variables that a template can use.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Context(pub BTreeMap<String, Val>);

impl Context {
    /// Makes an empty context.
    pub fn new() -> Context {
        Context::default()
    }

    /// Sets a variable and returns the value that it replaces.
    pub fn insert(&mut self, name: impl Into<String>, value: impl Into<Val>) -> Option<Val> {
        self.insert_inner(name.into(), value.into())
    }

    #[inline(never)]
    fn insert_inner(&mut self, name: String, value: Val) -> Option<Val> {
        self.0.insert(name, value)
    }

    /// Returns the value of a variable.
    pub fn get(&self, name: &str) -> Option<&Val> {
        self.0.get(name)
    }

    /// Converts document metadata, as Pandoc's `metaToContext` does
    /// before the writer adds its own variables.
    pub fn from_meta(
        meta: &Meta,
        blocks: &mut dyn FnMut(&[Block]) -> Doc,
        inlines: &mut dyn FnMut(&[Inline]) -> Doc,
    ) -> Context {
        let mut out = BTreeMap::new();
        for (k, v) in &meta.0 {
            out.insert(k.to_string(), Val::from_meta_value(v, blocks, inlines));
        }
        Context(out)
    }
}

/// The reason that a template does not compile.
#[derive(Debug, Clone, PartialEq)]
pub enum CompileError<E> {
    /// A syntax error. The text is the text of `doctemplates`, for example
    /// `"t.tpl" (line 1, column 6):` and the Parsec messages. Pandoc
    /// prints it as `Error compiling template 'TEXT'` and exits with code 5.
    Syntax(String),
    /// The loader returned an error for a partial.
    Partial(E),
    /// The directives are nested more deeply than `max_depth`.
    TooDeep,
}

impl<E: fmt::Display> fmt::Display for CompileError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CompileError::Syntax(text) => f.write_str(text),
            CompileError::Partial(e) => e.fmt(f),
            CompileError::TooDeep => f.write_str("the template is nested too deeply"),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> std::error::Error for CompileError<E> {}

/// A compiled template.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Template(std::sync::Arc<CompiledTemplate>);

#[derive(Debug, PartialEq, Default)]
struct CompiledTemplate {
    source: String,
    node: render::Node,
}

impl Template {
    /// Returns the template source text.
    pub fn source(&self) -> &str {
        &self.0.source
    }

    /// Compiles a template.
    ///
    /// `path` is the template path. It is the name in error messages, and
    /// it gives the directory and the default extension of a partial:
    /// `$name()$` in `dir/t.html` asks `load` for `dir/name.html`. `load`
    /// returns the text of a partial; the caller decides where partials
    /// come from.
    ///
    /// Pandoc removes each carriage return (CR) and a byte order mark from
    /// the text of a template file and of each partial file. The caller
    /// does the same for `source` and in `load`. The crate removes one
    /// final newline of a partial.
    ///
    /// `max_depth` limits the nesting of directives (`if`, `elseif`, `for`
    /// and partials). A deeper template gives
    /// [`CompileError::TooDeep`]. Compilation needs about 10 KB of stack for
    /// each level in a debug build, so the depth 128 runs on a thread with
    /// a 2 MB stack. Rendering, cloning and dropping need less.
    ///
    /// A `$^$` takes the rest of the template, so a `$^$` on each line nests
    /// one template in the next. These templates use no more stack, and at
    /// most 1000 of them can be open at one time.
    pub fn compile<E>(
        path: &str,
        source: &str,
        max_depth: usize,
        load: &mut dyn FnMut(&str) -> Result<String, E>,
    ) -> Result<Template, CompileError<E>> {
        let mut load_error = None;
        let result = parser::compile(path, source, max_depth, &mut |name| match load(name) {
            Ok(source) => Some(source),
            Err(error) => {
                load_error = Some(error);
                None
            }
        });
        match result {
            Ok(node) => Ok(Template(std::sync::Arc::new(CompiledTemplate {
                source: source.to_owned(),
                node,
            }))),
            Err(parser::Error::Syntax(text)) => Err(CompileError::Syntax(text)),
            Err(parser::Error::Load) => {
                Err(load_error.map_or(CompileError::TooDeep, CompileError::Partial))
            }
            Err(parser::Error::TooDeep) => Err(CompileError::TooDeep),
        }
    }

    /// Renders the template with the values of a context.
    pub fn render(&self, context: &Context) -> Doc {
        render::render(&self.0.node, context)
    }

    /// Renders with limits on intermediate documents and the final text.
    pub fn render_limited(
        &self,
        context: &Context,
        work_bytes: usize,
        output_bytes: usize,
    ) -> Option<String> {
        self.render_limited_width(context, None, work_bytes, output_bytes, None)
    }

    /// Renders with a line width, byte limits and an optional deadline.
    pub fn render_limited_width(
        &self,
        context: &Context,
        width: Option<usize>,
        work_bytes: usize,
        output_bytes: usize,
        deadline: Option<std::time::Instant>,
    ) -> Option<String> {
        self.render_doc_limited(context, work_bytes, deadline)?
            .render_limited_until(width, output_bytes, deadline)
    }

    /// Evaluates the template within a byte limit and an optional deadline.
    pub fn render_doc_limited(
        &self,
        context: &Context,
        work_bytes: usize,
        deadline: Option<std::time::Instant>,
    ) -> Option<Doc> {
        self.render_doc_until(context, work_bytes, render::passed(deadline))
    }

    /// Evaluates the template within a byte limit. Returns `None` when
    /// `stop` returns `true`. The renderer calls `stop` before the first
    /// step and then after each 256 steps.
    pub fn render_doc_until(
        &self,
        context: &Context,
        work_bytes: usize,
        mut stop: impl FnMut() -> bool,
    ) -> Option<Doc> {
        render::render_with_budget(&self.0.node, context, Some(work_bytes), &mut stop)
    }

    /// Evaluates the template around the value of `name`, which the caller
    /// lays out later in parts. Returns the documents before and after the
    /// value. Returns `None` when `context` holds `name`, or when the
    /// template puts the value through a pipe, with an indent, or in more
    /// than one place. The caller's value must not be empty, because a
    /// condition on `name` is true here.
    pub fn render_around(
        &self,
        context: &mut Context,
        name: &str,
        work_bytes: usize,
        deadline: Option<std::time::Instant>,
    ) -> Option<(Doc, Doc)> {
        self.render_around_until(context, name, work_bytes, render::passed(deadline))
    }

    /// Evaluates the template around the value of `name`, as
    /// [`Template::render_around`] does. Returns `None` when `stop` returns
    /// `true`, as [`Template::render_doc_until`] does.
    pub fn render_around_until(
        &self,
        context: &mut Context,
        name: &str,
        work_bytes: usize,
        mut stop: impl FnMut() -> bool,
    ) -> Option<(Doc, Doc)> {
        self.around(context, name, work_bytes, &mut stop)
    }

    fn around(
        &self,
        context: &mut Context,
        name: &str,
        work_bytes: usize,
        stop: &mut dyn FnMut() -> bool,
    ) -> Option<(Doc, Doc)> {
        const MARK: &str = "\u{F8FF}weavon-template-value\u{F8FF}";
        const WIDE_MARK: &str = "\u{F8FF}weavon-template-value\u{F8FF}-wide";
        if context.get(name).is_some() || self.0.node.pipes_value(name) {
            return None;
        }
        let mut around = |mark: &'static str| {
            context.insert(name, Val::Simple(Doc::placeholder(mark)));
            let doc = render::render_with_budget(&self.0.node, context, Some(work_bytes), stop);
            context.0.remove(name);
            doc
        };
        let (before, after) = around(MARK)?.split_at_placeholder()?;
        if self.0.node.holds_value_once(name) {
            return (!after.holds_placeholder()).then_some((before, after));
        }
        let (wide_before, wide_after) = around(WIDE_MARK)?.split_at_placeholder()?;
        (before == wide_before && after == wide_after).then_some((before, after))
    }

    /// Estimates retained bytes for this compiled template.
    pub fn estimated_size(&self) -> usize {
        self.0
            .source
            .capacity()
            .saturating_add(self.0.node.estimated_size())
    }
}

#[cfg(test)]
mod tests;

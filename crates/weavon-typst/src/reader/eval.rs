mod builtins;
mod expressions;
mod markup;

pub(super) use expressions::decode_string;
use weavon_ast::slicing::SliceExt as _;

use std::ops::Deref;
use std::rc::Rc;

use super::lower::{Flow, finish};
use super::parser;
use super::parser::{Expr, Kind, Mark};
use super::*;

#[derive(Clone)]
pub(super) struct VecMap<V>(Vec<(Rc<str>, V)>);

impl<V> Default for VecMap<V> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<V> VecMap<V> {
    pub(super) fn new() -> Self {
        Self(Vec::new())
    }

    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn get(&self, key: &str) -> Option<&V> {
        self.0
            .iter()
            .find(|(k, _)| k.as_ref() == key)
            .map(|(_, v)| v)
    }

    pub(super) fn insert(&mut self, key: Rc<str>, val: V) -> Option<V> {
        if let Some((_, existing)) = self.0.iter_mut().find(|(k, _)| *k == key) {
            Some(std::mem::replace(existing, val))
        } else {
            self.0.push((key, val));
            None
        }
    }

    pub(super) fn remove(&mut self, key: &str) -> Option<V> {
        let pos = self.0.iter().position(|(k, _)| k.as_ref() == key)?;
        Some(self.0.swap_remove(pos).1)
    }

    pub(super) fn contains_key(&self, key: &str) -> bool {
        self.0.iter().any(|(k, _)| k.as_ref() == key)
    }

    pub(super) fn values(&self) -> impl Iterator<Item = &V> {
        self.0.iter().map(|(_, v)| v)
    }

    pub(super) fn into_values(self) -> impl Iterator<Item = V> {
        self.0.into_iter().map(|(_, v)| v)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&Rc<str>, &V)> {
        self.0.iter().map(|(k, v)| (k, v))
    }

    pub(super) fn entry_or_default(&mut self, key: Rc<str>) -> &mut V
    where
        V: Default,
    {
        if let Some(pos) = self.0.iter().position(|(k, _)| *k == key) {
            &mut self.0[pos].1
        } else {
            self.0.push((key, V::default()));
            let last = self.0.len() - 1;
            &mut self.0[last].1
        }
    }
}

impl<V, const N: usize> From<[(Rc<str>, V); N]> for VecMap<V> {
    fn from(arr: [(Rc<str>, V); N]) -> Self {
        let mut map = Self(Vec::with_capacity(N));
        for (k, v) in arr {
            map.insert(k, v);
        }
        map
    }
}

impl<V> Extend<(Rc<str>, V)> for VecMap<V> {
    fn extend<T: IntoIterator<Item = (Rc<str>, V)>>(&mut self, iter: T) {
        for (k, v) in iter {
            self.insert(k, v);
        }
    }
}

impl<V> IntoIterator for VecMap<V> {
    type Item = (Rc<str>, V);
    type IntoIter = std::vec::IntoIter<(Rc<str>, V)>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a, V> IntoIterator for &'a VecMap<V> {
    type Item = (&'a Rc<str>, &'a V);
    type IntoIter = std::iter::Map<
        std::slice::Iter<'a, (Rc<str>, V)>,
        fn(&'a (Rc<str>, V)) -> (&'a Rc<str>, &'a V),
    >;

    fn into_iter(self) -> Self::IntoIter {
        fn pair<V>(item: &(Rc<str>, V)) -> (&Rc<str>, &V) {
            (&item.0, &item.1)
        }
        self.0.iter().map(pair)
    }
}

pub(super) type Scope<'a> = VecMap<Value<'a>>;
type Args<'a> = (Vec<Value<'a>>, Scope<'a>);
type EvalResult<'a, T> = std::result::Result<T, Interrupt<'a>>;

enum Interrupt<'a> {
    Error(crate::BoxError),
    ControlEmpty(Control, usize),
    ControlEmptyContent(Control, usize),
    ControlValue(Box<(Control, Value<'a>, usize)>),
    ReturnValue(Box<(Value<'a>, usize)>),
}

impl<'a> Interrupt<'a> {
    #[inline]
    fn control(control: Control, value: Value<'a>, pos: usize) -> Self {
        match value {
            Value::None => Self::ControlEmpty(control, pos),
            Value::Content(flow) if flow.is_empty() => Self::ControlEmptyContent(control, pos),
            value => Self::control_value(control, value, pos),
        }
    }

    #[cold]
    #[inline(never)]
    fn control_value(control: Control, value: Value<'a>, pos: usize) -> Self {
        Self::ControlValue(Box::new((control, value, pos)))
    }

    #[cold]
    #[inline(never)]
    fn return_value(value: Value<'a>, pos: usize) -> Self {
        Self::ReturnValue(Box::new((value, pos)))
    }

    fn into_control(self) -> std::result::Result<(Control, Value<'a>, usize), Self> {
        match self {
            Self::ControlEmpty(control, pos) => Ok((control, Value::None, pos)),
            Self::ControlEmptyContent(control, pos) => {
                Ok((control, Value::Content(Rc::new(Flow::default())), pos))
            }
            Self::ControlValue(boxed) => Ok(*boxed),
            other => Err(other),
        }
    }
}

impl From<Error> for Interrupt<'_> {
    #[cold]
    #[inline(never)]
    fn from(error: Error) -> Self {
        Self::Error(crate::BoxError::from(error))
    }
}

impl From<crate::BoxError> for Interrupt<'_> {
    #[cold]
    #[inline(never)]
    fn from(error: crate::BoxError) -> Self {
        Self::Error(error)
    }
}

#[derive(Clone, Copy)]
enum Control {
    Break,
    Continue,
    Return,
}

#[derive(Clone, Default)]
struct Bindings<'a> {
    // Each level stores up to twice as many writes as the previous level.
    // A snapshot shares the maps. A write merges only the occupied low levels.
    levels: Vec<Option<Rc<Scope<'a>>>>,
}

impl<'a> Bindings<'a> {
    fn get(&self, name: &str) -> Option<&Value<'a>> {
        self.levels.iter().flatten().find_map(|map| map.get(name))
    }

    fn insert(&mut self, name: &str, value: Value<'a>, fuel: &mut usize) -> Option<()> {
        let merge_cost = self
            .levels
            .iter()
            .map_while(Option::as_ref)
            .map(|map| map.len())
            .sum();
        *fuel = fuel.checked_sub(merge_cost)?;
        let mut pending = Scope::new();
        pending.insert(Rc::from(name), value);
        for level in &mut self.levels {
            let Some(older) = level.take() else {
                *level = Some(Rc::new(pending));
                return Some(());
            };
            let mut older = Rc::unwrap_or_clone(older);
            older.extend(pending);
            pending = older;
        }
        self.levels.push(Some(Rc::new(pending)));
        Some(())
    }
}

pub(super) struct Measured<T> {
    data: T,
    depth: usize,
}

impl<T> Deref for Measured<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.data
    }
}

pub(super) struct Dictionary<'a> {
    items: Scope<'a>,
    order: Vec<Rc<str>>,
}

impl<'a> Deref for Dictionary<'a> {
    type Target = Scope<'a>;

    fn deref(&self) -> &Self::Target {
        &self.items
    }
}

#[derive(Clone)]
pub(super) enum Value<'a> {
    None,
    Bool(bool),
    Number(f64, &'a str),
    Float(f64),
    Text(Rc<str>),
    Label(Rc<str>),
    Array(Rc<Measured<Vec<Value<'a>>>>),
    Dict(Rc<Measured<Dictionary<'a>>>),
    Content(Rc<Flow>),
    Builtin(String),
    Function(Rc<Function<'a>>),
    Element(Rc<Measured<Element<'a>>>),
}

pub(super) struct Element<'a> {
    pub name: String,
    pub origin: usize,
    pub pos: Vec<Value<'a>>,
    pub named: Scope<'a>,
}

pub(super) struct Function<'a> {
    params: &'a Expr<'a>,
    body: &'a Expr<'a>,
    scope: Vec<Bindings<'a>>,
    name: Option<&'a str>,
}

impl Drop for Function<'_> {
    fn drop(&mut self) {
        // A later closure can hold each earlier closure through its snapshot.
        // Release unique references in a loop to keep that chain off the stack.
        let mut scopes = std::mem::take(&mut self.scope);
        let mut values = Vec::new();
        loop {
            if let Some(scope) = scopes.pop() {
                for map in scope
                    .levels
                    .into_iter()
                    .flatten()
                    .filter_map(Rc::into_inner)
                {
                    values.extend(map.into_values());
                }
            } else if let Some(value) = values.pop() {
                match value {
                    Value::Function(function) => {
                        if let Some(mut function) = Rc::into_inner(function) {
                            scopes.append(&mut function.scope);
                        }
                    }
                    Value::Array(items) => {
                        if let Some(items) = Rc::into_inner(items) {
                            values.extend(items.data);
                        }
                    }
                    Value::Dict(items) => {
                        if let Some(items) = Rc::into_inner(items) {
                            values.extend(items.data.items.into_values());
                        }
                    }
                    Value::Element(element) => {
                        if let Some(element) = Rc::into_inner(element) {
                            values.extend(element.data.pos);
                            values.extend(element.data.named.into_values());
                        }
                    }
                    _ => {}
                }
            } else {
                break;
            }
        }
    }
}

#[derive(Clone)]
enum Selector {
    Text(Rc<str>),
    Element(Rc<str>),
}

#[derive(Clone)]
struct Rule<'a> {
    selector: Selector,
    transform: Value<'a>,
}

struct Budget {
    active: Vec<String>,
    fuel: usize,
    expansion: usize,
}

pub(super) struct Evaluator<'a, 'c> {
    source: &'a str,
    pub(super) path: &'a str,
    budget: &'c mut Budget,
    options: &'c ReaderOptions,
    pub context: &'c mut Context,
    pub meta: Meta,
    pub settings: Rc<VecMap<Rc<Scope<'a>>>>,
    scopes: Vec<Bindings<'a>>,
    rules: Vec<Rule<'a>>,
    max_depth: usize,
}

struct EvaluationScope<'e, 'a, 'c> {
    evaluator: &'e mut Evaluator<'a, 'c>,
    settings: Rc<VecMap<Rc<Scope<'a>>>>,
    rule_count: usize,
    scope_count: usize,
}

impl Drop for EvaluationScope<'_, '_, '_> {
    fn drop(&mut self) {
        std::mem::swap(&mut self.evaluator.settings, &mut self.settings);
        self.evaluator.rules.truncate(self.rule_count);
        self.evaluator.scopes.truncate(self.scope_count);
    }
}

pub(super) fn evaluate<'a>(
    source: &'a str,
    path: &'a str,
    marks: &'a [Mark<'a>],
    depth: usize,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let mut budget = Budget {
        active: vec![path.to_owned()],
        fuel: 1_000_000,
        expansion: (16 * 1024 * 1024).max(source.len().saturating_mul(16)),
    };
    let (flow, meta) = evaluate_file(source, path, marks, depth, options, context, &mut budget)?;
    Ok(Pandoc {
        meta,
        blocks: finish(flow),
    })
}

fn evaluate_file<'a>(
    source: &'a str,
    path: &'a str,
    marks: &'a [Mark<'a>],
    depth: usize,
    options: &ReaderOptions,
    context: &mut Context,
    budget: &mut Budget,
) -> Result<(Flow, Meta)> {
    let mut eval = Evaluator {
        source,
        path,
        budget,
        options,
        context,
        meta: Meta::default(),
        settings: Rc::default(),
        scopes: vec![Bindings::default()],
        rules: Vec::new(),
        max_depth: depth,
    };
    let flow = eval
        .markup(marks, depth)
        .map_err(|interrupt| match interrupt {
            Interrupt::Error(error) => error,
            Interrupt::ControlEmpty(_, pos) | Interrupt::ControlEmptyContent(_, pos) => {
                crate::BoxError::from(eval.fail(pos, "Unexpected Typst control statement."))
            }
            Interrupt::ControlValue(boxed) => {
                crate::BoxError::from(eval.fail(boxed.2, "Unexpected Typst control statement."))
            }
            Interrupt::ReturnValue(boxed) => {
                crate::BoxError::from(eval.fail(boxed.1, "Unexpected Typst control statement."))
            }
        })?;
    if flow.depth() > depth {
        return Err(crate::BoxError::from(limit_error(0, source)));
    }
    Ok((flow, eval.meta))
}

impl<'a> Value<'a> {
    fn text(&self) -> String {
        match self {
            Self::Bool(b) => b.to_string(),
            Self::Number(n, unit) => weavon_ast::join_text!(n, unit),
            Self::Float(n) if *n == f64::INFINITY => "Infinity".into(),
            Self::Float(n) if *n == f64::NEG_INFINITY => "-Infinity".into(),
            Self::Float(n) => format!("{n:?}"),
            Self::Text(text) => text.to_string(),
            Self::Label(id) => id.to_string(),
            Self::Content(flow) => {
                (weavon_core::shared::stringify_blocks(&finish((**flow).clone()))).into_string()
            }
            Self::Builtin(name) => name.clone(),
            _ => String::new(),
        }
    }

    fn depth(&self) -> usize {
        match self {
            Self::Array(items) => items.depth,
            Self::Dict(items) => items.depth,
            Self::Element(element) => element.depth,
            Self::Content(flow) => flow.depth().max(1),
            _ => 1,
        }
    }

    fn array(data: Vec<Self>) -> Self {
        let depth = child_depth(data.iter());
        Self::Array(Rc::new(Measured { data, depth }))
    }

    fn dict(items: Scope<'a>, order: Vec<Rc<str>>) -> Self {
        let depth = child_depth(items.values());
        Self::Dict(Rc::new(Measured {
            data: Dictionary { items, order },
            depth,
        }))
    }

    fn element(name: &str, origin: usize, pos: Vec<Self>, named: Scope<'a>) -> Self {
        let depth = child_depth(pos.iter().chain(named.values()));
        let data = Element {
            name: name.into(),
            origin,
            pos,
            named,
        };
        Self::Element(Rc::new(Measured { data, depth }))
    }

    pub(super) fn number(&self) -> Option<f64> {
        self.numeric().map(|(number, _, _)| number)
    }

    fn numeric(&self) -> Option<(f64, &'a str, bool)> {
        match self {
            Self::Number(number, unit) => Some((*number, unit, false)),
            Self::Float(number) => Some((*number, "", true)),
            _ => None,
        }
    }

    fn truth(&self) -> bool {
        matches!(self, Self::Bool(true))
    }

    fn weight(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Array(items) => items.len().saturating_mul(32),
            Self::Dict(items) => items.len().saturating_mul(64),
            Self::Content(content) => content.weight(),
            Self::Label(id) => id.len(),
            Self::Builtin(name) => name.len(),
            _ => 32,
        }
    }
}

fn child_depth<'v, 'a: 'v>(values: impl Iterator<Item = &'v Value<'a>>) -> usize {
    1 + values.map(Value::depth).max().unwrap_or(0)
}

impl<'a> Evaluator<'a, '_> {
    fn new_content(&mut self, flow: Flow, pos: usize) -> Result<Value<'a>> {
        if flow.depth() > self.max_depth {
            return Err(crate::BoxError::from(limit_error(pos, self.source)));
        }
        Ok(Value::Content(Rc::new(flow)))
    }

    pub(super) fn text(&mut self, value: &Value<'a>, pos: usize) -> Result<String> {
        let weight = value.weight();
        self.work(weight.div_ceil(64), pos)?;
        if matches!(
            value,
            Value::Content(_) | Value::Text(_) | Value::Label(_) | Value::Builtin(_)
        ) {
            self.spend(weight, pos)?;
        }
        Ok(value.text())
    }

    pub(super) fn work(&mut self, cost: usize, pos: usize) -> Result<()> {
        self.budget.fuel = self
            .budget
            .fuel
            .checked_sub(cost)
            .ok_or_else(|| limit_error(pos, self.source))?;
        Ok(())
    }

    fn rule(
        &mut self,
        pos: usize,
        cost: usize,
        matches: impl Fn(&Rule<'a>) -> bool,
    ) -> Result<Option<Rule<'a>>> {
        for index in (0..self.rules.len()).rev() {
            self.work(cost, pos)?;
            if matches(self.rules.at(index)) {
                return Ok(Some(self.rules.at(index).clone()));
            }
        }
        Ok(None)
    }

    pub(super) fn fail(&self, pos: usize, message: &str) -> Error {
        parser::with_source_name(parser::error(self.source, pos, message), self.path)
    }

    fn step(&mut self, pos: usize, depth: usize) -> Result<()> {
        if self.budget.fuel == 0 || depth == 0 {
            return Err(crate::BoxError::from(limit_error(pos, self.source)));
        }
        self.budget.fuel -= 1;
        Ok(())
    }

    pub(super) fn spend(&mut self, value: usize, pos: usize) -> Result<()> {
        self.budget.expansion = self
            .budget
            .expansion
            .checked_sub(value)
            .ok_or_else(|| limit_error(pos, self.source))?;
        Ok(())
    }

    fn lookup(&mut self, name: &str, pos: usize) -> Result<Option<Value<'a>>> {
        for index in (0..self.scopes.len()).rev() {
            let cost = 1 + self.scopes.at(index).levels.len() / 4 + name.len() / 64;
            self.work(cost, pos)?;
            if let Some(value) = self.scopes.at(index).get(name) {
                return Ok(Some(value.clone()));
            }
        }
        Ok(None)
    }

    fn define(&mut self, name: &str, value: Value<'a>, pos: usize) -> Result<()> {
        self.work(name.len().div_ceil(64), pos)?;
        if let Some(scope) = self.scopes.last_mut() {
            scope
                .insert(name, value, &mut self.budget.fuel)
                .ok_or_else(|| limit_error(pos, self.source))?;
        }
        Ok(())
    }

    fn eval(&mut self, expr: &'a Expr<'a>, depth: usize) -> EvalResult<'a, Value<'a>> {
        let pos = expr.pos;
        self.step(pos, depth)?;
        let value = match &expr.kind {
            Kind::Call(callee, args) => self.eval_call(callee, args, depth, pos),
            Kind::Content(marks) => self.eval_content(marks, depth, pos),
            Kind::Binary(left, operators) => self.chain(left, operators, depth, pos),
            Kind::If(condition, then, otherwise) => {
                self.eval_if(condition, then, otherwise.as_deref(), depth)
            }
            Kind::Block(exprs) => self.eval_block(exprs, depth, pos),
            Kind::While(cond, body) => self.eval_while(cond, body, depth, pos),
            Kind::For(pattern, items, body) => self.eval_for(pattern, items, body, depth, pos),
            kind => self.eval_expression(kind, depth, pos),
        }?;
        if value.depth() > self.max_depth {
            return Err(limit_error(pos, self.source).into());
        }
        Ok(value)
    }

    fn set(&mut self, name: String, named: Scope<'a>, pos: usize) -> Result<()> {
        let shared = Rc::strong_count(&self.settings) > 1;
        if shared {
            self.work(self.settings.len(), pos)?;
        }
        if let Some(settings) = self.settings.get(name.as_str())
            && (shared || Rc::strong_count(settings) > 1)
        {
            self.work(settings.len(), pos)?;
        }
        let settings = Rc::make_mut(&mut self.settings).entry_or_default(name.into());
        Rc::make_mut(settings).extend(named);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupt_is_compact_and_unboxed_for_continue_and_break() {
        assert!(std::mem::size_of::<Interrupt<'_>>() <= 2 * std::mem::size_of::<usize>());
        assert_eq!(
            std::mem::size_of::<EvalResult<'_, Value<'_>>>(),
            std::mem::size_of::<Value<'_>>()
        );
        assert!(matches!(
            Interrupt::control(Control::Continue, Value::None, 1),
            Interrupt::ControlEmpty(Control::Continue, 1)
        ));
        assert!(matches!(
            Interrupt::control(Control::Break, Value::None, 2),
            Interrupt::ControlEmpty(Control::Break, 2)
        ));
        assert!(matches!(
            Interrupt::control(Control::Return, Value::None, 3),
            Interrupt::ControlEmpty(Control::Return, 3)
        ));
        let empty = Value::Content(Rc::new(Flow::default()));
        assert!(matches!(
            Interrupt::control(Control::Continue, empty.clone(), 4),
            Interrupt::ControlEmptyContent(Control::Continue, 4)
        ));
        assert!(matches!(
            Interrupt::control(Control::Break, empty.clone(), 5),
            Interrupt::ControlEmptyContent(Control::Break, 5)
        ));
        assert!(matches!(
            Interrupt::control(Control::Return, empty, 6),
            Interrupt::ControlEmptyContent(Control::Return, 6)
        ));
    }

    #[test]
    fn loop_continue_break_and_return_evaluate_correctly() {
        let source = r#"#let f() = {
  let hits = 0
  for i in range(2000) {
    if i < 1995 { continue }
    hits = hits + 1
    if i == 1997 { break }
  }
  return str(hits)
}
#let g() = {
  for i in range(1) { []; [#continue;] }
  for i in range(1) { []; [#break;] }
  for i in range(1) { []; [#return;] }
}
#f()#g()
"#;
        let mut context = Context::pure();
        let doc = crate::reader::read(
            &weavon_core::Sources::from_text(source),
            &ReaderOptions::default(),
            &mut context,
        )
        .unwrap();
        assert_eq!(
            weavon_core::shared::stringify_blocks(&doc.blocks).trim(),
            "3"
        );
    }
}

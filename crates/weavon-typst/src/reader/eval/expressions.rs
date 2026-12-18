use std::rc::Rc;

use super::super::lower::{Flow, Item};
use super::super::parser::{Arg, Expr, Kind};
use super::super::{Block, Result, limit_error, parser};
use super::builtins::builtin;
use super::{
    Args, Bindings, Control, EvalResult, EvaluationScope, Evaluator, Function, Interrupt, Rule,
    Scope, Selector, Value, evaluate_file,
};

impl<'a> Evaluator<'a, '_> {
    pub(super) fn eval_expression(
        &mut self,
        kind: &'a Kind<'a>,
        depth: usize,
        pos: usize,
    ) -> EvalResult<'a, Value<'a>> {
        Ok(match kind {
            Kind::Literal(text) => self.literal(text, pos)?,
            Kind::Name(name) => {
                if let Some(value) = self.lookup(name, pos)? {
                    value
                } else {
                    match *name {
                        "none" => Value::None,
                        "true" => Value::Bool(true),
                        "false" => Value::Bool(false),
                        _ if builtin(name) => Value::Builtin((*name).into()),
                        _ => {
                            return Err(self
                                .fail(
                                    pos,
                                    &weavon_data::wrap_debug_str("Identifier ", name, " not found"),
                                )
                                .into());
                        }
                    }
                }
            }
            Kind::Field(base, fields) => self.fields(base, fields, depth, pos)?,
            Kind::Args(args) => {
                let mut order = Vec::new();
                let (values, named) = self.args(args, depth, Some(&mut order))?;
                if named.is_empty() {
                    Value::array(values)
                } else {
                    Value::dict(named, order)
                }
            }
            Kind::Raw(lang, code, block) => {
                let raw = self.raw(lang, code, *block, pos)?;
                self.new_content(Flow::from([raw]), pos)?
            }
            Kind::Math(source) => {
                let equation = self.equation(source, depth, pos)?;
                self.new_content(Flow::from([equation]), pos)?
            }
            Kind::Let(binding, value) => self.eval_let(binding, value.as_deref(), depth)?,
            Kind::Closure(params, body) => Value::Function(Rc::new(Function {
                params,
                body,
                scope: self.scopes.clone(),
                name: None,
            })),
            Kind::Unary(op, target) => {
                let value = self.eval(target, depth)?;
                match (*op, value) {
                    ("not", value) => Value::Bool(!value.truth()),
                    ("-", Value::Number(n, unit)) => Value::Number(-n, unit),
                    ("-", Value::Float(n)) => Value::Float(-n),
                    (_, value) => value,
                }
            }
            Kind::Break => {
                return Err(Interrupt::ControlEmpty(Control::Break, pos));
            }
            Kind::Continue => {
                return Err(Interrupt::ControlEmpty(Control::Continue, pos));
            }
            Kind::Return(expr) => {
                return Err(if let Some(expr) = expr {
                    Interrupt::return_value(self.eval(expr, depth)?, pos)
                } else {
                    Interrupt::ControlEmpty(Control::Return, pos)
                });
            }
            Kind::Set(rule, condition) => self.eval_set(rule, condition.as_deref(), depth, pos)?,
            Kind::Show(Some(selector), transform) => {
                let value = self.eval(selector, depth)?;
                let selector = match &value {
                    Value::Builtin(name) => {
                        self.text(&value, pos)?;
                        (!name.is_empty()).then(|| Selector::Element(Rc::from(name.as_str())))
                    }
                    Value::Text(_) => {
                        let text = self.text(&value, pos)?;
                        (!text.is_empty()).then(|| Selector::Text(text.into()))
                    }
                    _ => None,
                };
                let transform = self.eval(transform, depth)?;
                if let Some(selector) = selector
                    && !matches!(transform, Value::None)
                {
                    self.rules.push(Rule {
                        selector,
                        transform,
                    });
                }
                Value::None
            }
            Kind::Show(None, _)
            | Kind::Call(..)
            | Kind::Content(_)
            | Kind::Binary(..)
            | Kind::If(..)
            | Kind::Block(_)
            | Kind::While(..)
            | Kind::For(..) => Value::None,
            Kind::Include(path) => {
                let path = self.eval(path, depth)?;
                let path = self.text(&path, pos)?;
                let flow = self.include(&path, depth, pos)?;
                self.new_content(flow, pos)?
            }
            Kind::Import(path, names) => {
                let path = self.eval(path, depth)?;
                let path = self.text(&path, pos)?;
                self.include(&path, depth, pos)?;
                if !names.is_empty() {
                    return Err(self
                        .fail(pos, "Typst import bindings are not supported.")
                        .into());
                }
                Value::None
            }
        })
    }

    pub(super) fn eval_if(
        &mut self,
        condition: &'a Expr<'a>,
        then: &'a Expr<'a>,
        otherwise: Option<&'a Expr<'a>>,
        depth: usize,
    ) -> EvalResult<'a, Value<'a>> {
        if self.eval(condition, depth)?.truth() {
            self.eval(then, depth)
        } else if let Some(otherwise) = otherwise {
            self.eval(otherwise, depth)
        } else {
            Ok(Value::None)
        }
    }

    pub(super) fn eval_while(
        &mut self,
        cond: &'a Expr<'a>,
        body: &'a Expr<'a>,
        depth: usize,
        pos: usize,
    ) -> EvalResult<'a, Value<'a>> {
        let mut out = Flow::new();
        while self.eval(cond, depth)?.truth() {
            self.step(pos, depth)?;
            if !self.loop_body(body, &mut out, depth, pos)? {
                break;
            }
        }
        self.new_content(out, pos).map_err(Interrupt::from)
    }

    fn eval_set(
        &mut self,
        rule: &'a Expr<'a>,
        condition: Option<&'a Expr<'a>>,
        depth: usize,
        pos: usize,
    ) -> EvalResult<'a, Value<'a>> {
        if condition.map_or(Ok(true), |condition| {
            self.eval(condition, depth).map(|v| v.truth())
        })? && let Kind::Call(callee, args) = &rule.kind
        {
            let value = self.eval(callee, depth)?;
            let name = self.text(&value, pos)?;
            let (_, named) = self.args(args, depth, None)?;
            if name == "document" {
                self.document(&named, depth, pos)?;
            } else {
                self.set(name, named, pos)?;
            }
        }
        Ok(Value::None)
    }

    pub(super) fn eval_for(
        &mut self,
        pattern: &'a Expr<'a>,
        items: &'a Expr<'a>,
        body: &'a Expr<'a>,
        depth: usize,
        pos: usize,
    ) -> EvalResult<'a, Value<'a>> {
        let items = self.eval(items, depth)?;
        let values: Box<dyn Iterator<Item = Value<'a>>> = match &items {
            Value::Array(values) => Box::new(values.iter().cloned()),
            Value::Text(text) => Box::new(text.chars().map(|c| {
                let mut bytes = [0; 4];
                Value::Text(Rc::from(&*c.encode_utf8(&mut bytes)))
            })),
            Value::Dict(dict) => Box::new(dict.order.iter().filter_map(|key| {
                Some(Value::array(vec![
                    Value::Text(key.clone()),
                    dict.get(key)?.clone(),
                ]))
            })),
            _ => {
                return Err(self
                    .fail(pos, "For expression requires an Array or Dictionary")
                    .into());
            }
        };
        self.scopes.push(Bindings::default());
        let mut out = Flow::new();
        let result = (|| {
            for value in values {
                self.step(pos, depth)?;
                self.bind(pattern, value)?;
                if !self.loop_body(body, &mut out, depth, pos)? {
                    break;
                }
            }
            self.new_content(out, pos).map_err(Interrupt::from)
        })();
        self.scopes.pop();
        result
    }

    pub(super) fn scoped<T>(&mut self, evaluate: impl FnOnce(&mut Self) -> T) -> T {
        let scope = EvaluationScope {
            settings: self.settings.clone(),
            rule_count: self.rules.len(),
            scope_count: self.scopes.len(),
            evaluator: self,
        };
        scope.evaluator.scopes.push(Bindings::default());
        evaluate(scope.evaluator)
    }

    pub(super) fn eval_block(
        &mut self,
        exprs: &'a [Expr<'a>],
        depth: usize,
        pos: usize,
    ) -> EvalResult<'a, Value<'a>> {
        self.scoped(|eval| eval.sequence(exprs, depth, pos))
    }

    fn eval_let(
        &mut self,
        binding: &'a Expr<'a>,
        value: Option<&'a Expr<'a>>,
        depth: usize,
    ) -> EvalResult<'a, Value<'a>> {
        if let Kind::Call(callee, _) = &binding.kind
            && let Kind::Name(name) = callee.kind
            && let Some(body) = value
        {
            let function = Function {
                params: binding,
                body,
                scope: self.scopes.clone(),
                name: Some(name),
            };
            let value = Value::Function(Rc::new(function));
            self.define(name, value, binding.pos)?;
        } else {
            let value = value
                .as_ref()
                .map_or(Ok(Value::None), |value| self.eval(value, depth))?;
            self.bind(binding, value)?;
        }
        Ok(Value::None)
    }

    pub(super) fn eval_call(
        &mut self,
        callee: &'a Expr<'a>,
        args: &'a [Arg<'a>],
        depth: usize,
        pos: usize,
    ) -> EvalResult<'a, Value<'a>> {
        let (values, named) = self.args(args, depth, None)?;
        if let Kind::Field(base, fields) = &callee.kind
            && let Some((key, fields)) = fields.split_last()
        {
            let base = self.fields(base, fields, depth, pos)?;
            if let Value::Builtin(module) = base {
                self.call_builtin(
                    &weavon_data::concat3(&module, ".", key),
                    values,
                    named,
                    depth,
                    pos,
                )
            } else {
                self.method(base, key, values, named, depth, pos)
            }
        } else {
            let function = self.eval(callee, depth)?;
            self.call(function, values, named, depth, pos)
        }
    }

    fn literal(&mut self, text: &'a str, pos: usize) -> EvalResult<'a, Value<'a>> {
        if text.starts_with('"') {
            self.spend(text.len(), pos)?;
            self.work(text.len() / 64, pos)?;
            return Ok(Value::Text(decode_string(text).into()));
        }
        if let Some(id) = text.strip_prefix('<').and_then(|s| s.strip_suffix('>')) {
            return Ok(Value::Label(Rc::from(id)));
        }
        for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
            if let Some(text) = text.strip_prefix(prefix) {
                let end = text
                    .find(|c: char| !c.is_digit(radix))
                    .unwrap_or(text.len());
                let number = u64::from_str_radix(weavon_core::shared::str_to(text, end), radix)
                    .map_err(|_| self.fail(pos, "Invalid Typst integer."))?;
                return Ok(Value::Number(
                    number as f64,
                    weavon_core::shared::str_from(text, end),
                ));
            }
        }
        let end = text
            .find(|c: char| c.is_ascii_alphabetic() || c == '%')
            .unwrap_or(text.len());
        let number = weavon_core::shared::str_to(text, end).parse().unwrap_or(0.);
        if end == text.len() && text.contains('.') {
            Ok(Value::Float(number))
        } else {
            Ok(Value::Number(
                number,
                weavon_core::shared::str_from(text, end),
            ))
        }
    }

    fn fields(
        &mut self,
        base: &'a Expr<'a>,
        fields: &[&str],
        depth: usize,
        pos: usize,
    ) -> EvalResult<'a, Value<'a>> {
        let mut value = self.eval(base, depth)?;
        for &key in fields {
            self.step(pos, depth)?;
            value = match value {
                Value::Dict(dict) => dict.get(key).cloned().ok_or_else(|| {
                    self.fail(
                        pos,
                        &weavon_data::wrap_debug_str("Field ", key, " not found"),
                    )
                })?,
                Value::Builtin(module) if module == "sys" && key == "inputs" => {
                    self.work(self.options.typst_inputs.len(), pos)?;
                    let mut items = Scope::new();
                    let mut order = Vec::with_capacity(self.options.typst_inputs.len());
                    for (key, value) in &self.options.typst_inputs {
                        let k: Rc<str> = Rc::from(key.as_str());
                        items.insert(Rc::clone(&k), Value::Text(Rc::from(value.as_str())));
                        order.push(k);
                    }
                    Value::dict(items, order)
                }
                Value::Builtin(name) => {
                    let len = name.len().saturating_add(key.len()).saturating_add(1);
                    self.spend(len, pos)?;
                    Value::Builtin(weavon_data::concat3(&name, ".", key))
                }
                Value::Content(content) if key == "body" => match content.as_slice() {
                    [Item::Block(Block::Header(b))] => {
                        let (_, _, xs) = &**b;
                        self.spend(content.weight(), pos)?;
                        let flow = xs.iter().cloned().map(Item::Inline).collect();
                        self.new_content(flow, pos)?
                    }
                    _ => Value::Content(content),
                },
                _ if matches!(key, "height" | "width") => Value::Number(0., "pt"),
                _ => {
                    return Err(self
                        .fail(
                            pos,
                            &weavon_data::wrap_debug_str("Field ", key, " not found"),
                        )
                        .into());
                }
            };
        }
        Ok(value)
    }

    pub(super) fn chain(
        &mut self,
        left: &'a Expr<'a>,
        operators: &'a [(&'a str, Expr<'a>)],
        depth: usize,
        pos: usize,
    ) -> EvalResult<'a, Value<'a>> {
        if let [("=", right)] = operators {
            let value = self.eval(right, depth)?;
            self.assign(left, value)?;
            return Ok(Value::None);
        }
        let mut value = self.eval(left, depth)?;
        for (op, right) in operators {
            self.step(pos, depth)?;
            if *op == "and" && !value.truth() || *op == "or" && value.truth() {
                continue;
            }
            let rhs = self.eval(right, depth)?;
            if let Some(op) = op
                .strip_suffix('=')
                .filter(|op| weavon_ast::is_name!(*op, "+" | "-" | "*" | "/"))
            {
                let assigned = self.binary(op, value, rhs, depth, pos)?;
                self.assign(left, assigned)?;
                value = Value::None;
            } else {
                value = self.binary(op, value, rhs, depth, pos)?;
            }
        }
        Ok(value)
    }

    pub(super) fn join(
        &mut self,
        a: Value<'a>,
        b: Value<'a>,
        depth: usize,
        pos: usize,
    ) -> EvalResult<'a, Value<'a>> {
        match (&a, &b) {
            (Value::None, _) => Ok(b),
            (_, Value::None) => Ok(a),
            _ => self.binary("+", a, b, depth, pos),
        }
    }

    fn sequence(
        &mut self,
        exprs: &'a [Expr<'a>],
        depth: usize,
        pos: usize,
    ) -> EvalResult<'a, Value<'a>> {
        let mut result = Value::None;
        for expr in exprs {
            match self.eval(expr, depth) {
                Ok(next) => result = self.join(result, next, depth, pos)?,
                Err(interrupt) => match interrupt {
                    Interrupt::ControlEmpty(control, at) if matches!(result, Value::None) => {
                        return Err(Interrupt::ControlEmpty(control, at));
                    }
                    Interrupt::ControlEmptyContent(control, at)
                        if matches!(result, Value::None) =>
                    {
                        return Err(Interrupt::ControlEmptyContent(control, at));
                    }
                    Interrupt::ControlEmpty(control, at)
                    | Interrupt::ControlEmptyContent(control, at)
                        if matches!(&result, Value::Content(flow) if flow.is_empty()) =>
                    {
                        return Err(Interrupt::ControlEmptyContent(control, at));
                    }
                    other => match other.into_control() {
                        Ok((control, value, at)) => {
                            let value = self.join(result, value, depth, pos)?;
                            return Err(Interrupt::control(control, value, at));
                        }
                        Err(other) => return Err(other),
                    },
                },
            }
        }
        Ok(result)
    }

    fn loop_body(
        &mut self,
        body: &'a Expr<'a>,
        out: &mut Flow,
        depth: usize,
        pos: usize,
    ) -> EvalResult<'a, bool> {
        let (value, keep_going) = match self.eval(body, depth) {
            Ok(value) => (value, true),
            Err(interrupt) => match interrupt {
                Interrupt::ControlEmpty(Control::Continue, _)
                | Interrupt::ControlEmptyContent(Control::Continue, _) => return Ok(true),
                Interrupt::ControlEmpty(Control::Break, _)
                | Interrupt::ControlEmptyContent(Control::Break, _) => return Ok(false),
                Interrupt::ControlEmpty(Control::Return, at)
                | Interrupt::ControlEmptyContent(Control::Return, at)
                    if out.is_empty() =>
                {
                    return Err(Interrupt::ControlEmptyContent(Control::Return, at));
                }
                other => match other.into_control() {
                    Ok((Control::Continue, value, _)) => (value, true),
                    Ok((Control::Break, value, _)) => (value, false),
                    Ok((Control::Return, value, at)) => {
                        out.append(self.content(value, depth, pos)?);
                        if out.is_empty() {
                            return Err(Interrupt::ControlEmptyContent(Control::Return, at));
                        }
                        let value = self.new_content(std::mem::take(out), pos)?;
                        return Err(Interrupt::control(Control::Return, value, at));
                    }
                    Err(other) => return Err(other),
                },
            },
        };
        out.append(self.content(value, depth, pos)?);
        Ok(keep_going)
    }

    fn include(&mut self, path: &str, depth: usize, pos: usize) -> Result<Flow> {
        if depth == 0
            || self.budget.active.len() >= 12
            || path.starts_with('@')
            || path.split('/').any(|part| part == "..")
            || path.starts_with('/')
        {
            return Err(crate::BoxError::from(self.fail(
                pos,
                "The Typst include path is outside the permitted scope.",
            )));
        }
        let path = if let Some((directory, _)) = self.path.rsplit_once('/') {
            weavon_data::concat3(directory, "/", path)
        } else {
            path.to_owned()
        };
        if self.budget.active.contains(&path) {
            return Err(crate::BoxError::from(
                self.fail(pos, "The Typst include is recursive."),
            ));
        }
        if self.context.host().is_sandboxed() {
            return Err(crate::BoxError::from(weavon_core::Error::ResourceNotFound(
                weavon_core::shared::text_owned(path),
            )));
        }
        let max = usize::try_from(self.context.limits.max_input_size)
            .unwrap_or(usize::MAX)
            .min(self.budget.expansion);
        let bytes = self
            .context
            .read_file_limited(&path, max)
            .map_err(|err| self.fail(pos, &err.to_string()))?;
        self.spend(bytes.len(), pos)?;
        let source = std::str::from_utf8(&bytes).map_err(|err| self.fail(pos, &err.to_string()))?;
        let marks = parser::parse(source, &path, depth)?;
        self.budget.active.push(path.clone());
        let result = evaluate_file(
            source,
            &path,
            &marks,
            depth,
            self.options,
            self.context,
            self.budget,
        );
        self.budget.active.pop();
        let (flow, _) = result?;
        self.spend(flow.weight(), pos)?;
        Ok(flow)
    }

    fn args(
        &mut self,
        args: &'a [Arg<'a>],
        depth: usize,
        mut order: Option<&mut Vec<Rc<str>>>,
    ) -> EvalResult<'a, Args<'a>> {
        let mut values = Vec::new();
        let mut named = Scope::new();
        for arg in args {
            let value = self.eval(&arg.expr, depth)?;
            if let Some(key) = arg.name {
                if let Some(order) = order.as_mut()
                    && !named.contains_key(key)
                {
                    order.push(key.into());
                }
                named.insert(key.into(), value);
            } else if arg.spread {
                self.spend(value.weight(), arg.expr.pos)?;
                match value {
                    Value::Array(items) => values.extend(items.iter().cloned()),
                    Value::Dict(items) => {
                        if let Some(order) = order.as_mut() {
                            order.extend(
                                items
                                    .order
                                    .iter()
                                    .filter(|key| !named.contains_key(key))
                                    .cloned(),
                            );
                        }
                        named.extend(
                            items
                                .iter()
                                .map(|(key, value)| (key.clone(), value.clone())),
                        );
                    }
                    _ => {
                        return Err(self
                            .fail(arg.expr.pos, "Expected an array or dictionary to spread.")
                            .into());
                    }
                }
            } else {
                values.push(value);
            }
        }
        Ok((values, named))
    }

    fn bind(&mut self, pattern: &'a Expr<'a>, value: Value<'a>) -> Result<()> {
        match &pattern.kind {
            Kind::Name(name) if *name != "_" => self.define(name, value, pattern.pos)?,
            Kind::Args(args) => match value {
                Value::Array(items) => {
                    for (pat, value) in args.iter().zip(items.iter()) {
                        self.bind(&pat.expr, value.clone())?;
                    }
                }
                Value::Dict(items) => {
                    for pat in args {
                        let key = pat.name.or({
                            if let Kind::Name(name) = pat.expr.kind {
                                Some(name)
                            } else {
                                None
                            }
                        });
                        if let Some(value) = key.and_then(|k| items.get(k)) {
                            self.bind(&pat.expr, value.clone())?;
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
        Ok(())
    }

    fn assign(&mut self, pattern: &'a Expr<'a>, value: Value<'a>) -> Result<()> {
        if let Kind::Name(name) = pattern.kind
            && let Some(scope) = self.scopes.iter_mut().rev().find(|s| s.get(name).is_some())
        {
            return (scope
                .insert(name, value, &mut self.budget.fuel)
                .ok_or_else(|| limit_error(pattern.pos, self.source)))
            .map_err(Into::into);
        }
        self.bind(pattern, value)
    }

    pub(super) fn transform(
        &mut self,
        function: Value<'a>,
        value: Value<'a>,
        depth: usize,
        pos: usize,
    ) -> EvalResult<'a, Value<'a>> {
        if matches!(function, Value::Function(_) | Value::Builtin(_)) {
            self.call(function, vec![value], Scope::new(), depth, pos)
        } else {
            Ok(function)
        }
    }

    pub(super) fn call(
        &mut self,
        function: Value<'a>,
        values: Vec<Value<'a>>,
        mut named: Scope<'a>,
        depth: usize,
        pos: usize,
    ) -> EvalResult<'a, Value<'a>> {
        self.step(pos, depth)?;
        match function {
            Value::Builtin(name) => self.call_builtin(&name, values, named, depth - 1, pos),
            Value::Function(function) => {
                let depth = depth - 1;
                let saved = std::mem::replace(&mut self.scopes, function.scope.clone());
                let result = (|| {
                    self.scopes.push(Bindings::default());
                    if let Some(name) = function.name {
                        self.define(name, Value::Function(function.clone()), pos)?;
                    }
                    self.scopes.push(Bindings::default());
                    let mut values = values.into_iter();
                    match &function.params.kind {
                        Kind::Args(args) | Kind::Call(_, args) => {
                            for arg in args {
                                let value = if arg.spread {
                                    Value::array(values.by_ref().collect())
                                } else if let Some(name) = arg.name {
                                    let value = match named.remove(name) {
                                        Some(value) => value,
                                        None => self.eval(&arg.expr, depth)?,
                                    };
                                    self.define(name, value, pos)?;
                                    continue;
                                } else {
                                    values.next().unwrap_or(Value::None)
                                };
                                self.bind(&arg.expr, value)?;
                            }
                        }
                        _ => self.bind(function.params, values.next().unwrap_or(Value::None))?,
                    }
                    self.eval(function.body, depth)
                })();
                self.scopes = saved;
                match result {
                    Ok(value) => Ok(value),
                    Err(Interrupt::ControlEmpty(Control::Return, _)) => Ok(Value::None),
                    Err(Interrupt::ControlEmptyContent(Control::Return, _)) => {
                        Ok(Value::Content(Rc::new(Flow::default())))
                    }
                    Err(Interrupt::ReturnValue(boxed)) => Ok(boxed.0),
                    Err(Interrupt::ControlValue(boxed)) if matches!(boxed.0, Control::Return) => {
                        Ok(boxed.1)
                    }
                    Err(
                        Interrupt::ControlEmpty(_, pos) | Interrupt::ControlEmptyContent(_, pos),
                    ) => Err(self
                        .fail(pos, "Unexpected Typst loop control statement.")
                        .into()),
                    Err(Interrupt::ControlValue(boxed)) => Err(self
                        .fail(boxed.2, "Unexpected Typst loop control statement.")
                        .into()),
                    Err(other) => Err(other),
                }
            }
            _ => Err(self.fail(pos, "Expected a Typst function.").into()),
        }
    }
}

pub(in crate::reader) fn decode_string(text: &str) -> String {
    let mut chars = text
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(text)
        .chars();
    let mut output = String::new();
    while let Some(c) = chars.next() {
        if c != '\\' {
            output.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => output.push('\n'),
            Some('r') => output.push('\r'),
            Some('t') => output.push('\t'),
            Some('u') if chars.as_str().starts_with('{') => {
                chars.next();
                let digits: String = chars.by_ref().take_while(|c| *c != '}').collect();
                if let Some(c) = u32::from_str_radix(&digits, 16)
                    .ok()
                    .and_then(char::from_u32)
                {
                    output.push(c);
                }
            }
            Some(c) => output.push(c),
            None => output.push('\\'),
        }
    }
    output
}

use super::{EvalResult, Evaluator, Scope, Selector, Value};

impl<'a> Evaluator<'a, '_> {
    pub(super) fn binary(
        &mut self,
        op: &str,
        a: Value<'a>,
        b: Value<'a>,
        depth: usize,
        pos: usize,
    ) -> EvalResult<'a, Value<'a>> {
        if let (Some((a, lhs, left_float)), Some((b, rhs, right_float))) =
            (a.numeric(), b.numeric())
        {
            let unit = if lhs.is_empty() { rhs } else { lhs };
            let float = unit.is_empty() && (left_float || right_float);
            let number = |n| {
                if float {
                    Value::Float(n)
                } else {
                    Value::Number(n, unit)
                }
            };
            return Ok(match op {
                "+" => number(a + b),
                "-" => number(a - b),
                "*" => number(a * b),
                "/" if !float && unit.is_empty() && b == 0. => {
                    return Err(self
                        .fail(
                            pos,
                            &weavon_ast::join_text!("Can't / VInteger ", a, " and VInteger ", b),
                        )
                        .into());
                }
                "/" if unit.is_empty() && (a / b).fract() != 0. => Value::Float(a / b),
                "/" => number(a / b),
                "<" => Value::Bool(a < b),
                ">" => Value::Bool(a > b),
                "<=" => Value::Bool(a <= b),
                ">=" => Value::Bool(a >= b),
                "==" => Value::Bool(a == b),
                "!=" => Value::Bool(a != b),
                _ => Value::None,
            });
        }
        Ok(match (op, a, b) {
            ("and" | "or", _, b) => b,
            ("+", Value::Array(a), Value::Array(b)) => {
                self.spend((a.len() + b.len()).saturating_mul(32), pos)?;
                Value::array(a.iter().chain(b.iter()).cloned().collect())
            }
            ("+", Value::Text(a), Value::Text(b)) => {
                self.spend(a.len().saturating_add(b.len()), pos)?;
                Value::Text(weavon_data::concat2(&a, &b).into())
            }
            ("+", Value::Builtin(a), Value::Builtin(b)) => {
                Value::Builtin(weavon_data::concat3(&a, " + ", &b))
            }
            ("+", a, b) => {
                let mut items = self.content(a, depth, pos)?;
                items.append(self.content(b, depth, pos)?);
                self.new_content(items, pos)?
            }
            ("*", Value::Text(text), Value::Number(n, ""))
            | ("*", Value::Number(n, ""), Value::Text(text)) => {
                let n = n.max(0.) as usize;
                self.spend(text.len().saturating_mul(n).max(n), pos)?;
                Value::Text(text.repeat(n).into())
            }
            ("*", Value::Array(items), Value::Number(n, "")) => {
                let n = n.max(0.) as usize;
                self.spend(items.len().max(1).saturating_mul(n).saturating_mul(32), pos)?;
                Value::array((0..n).flat_map(|_| items.iter().cloned()).collect())
            }
            ("==" | "!=", a, b) => {
                Value::Bool((self.text(&a, pos)? == self.text(&b, pos)?) == (op == "=="))
            }
            (op, a, Value::Dict(dict)) if op == "in" || op.starts_with("not") => {
                Value::Bool(dict.contains_key(self.text(&a, pos)?.as_str()) == (op == "in"))
            }
            _ => Value::None,
        })
    }

    pub(super) fn method(
        &mut self,
        value: Value<'a>,
        key: &str,
        args: Vec<Value<'a>>,
        mut named: Scope<'a>,
        depth: usize,
        pos: usize,
    ) -> EvalResult<'a, Value<'a>> {
        let first = args.first().cloned().unwrap_or(Value::None);
        Ok(match (value, key) {
            (Value::Array(items), "len") => Value::Number(items.len() as f64, ""),
            (Value::Dict(items), "len") => Value::Number(items.len() as f64, ""),
            (Value::Text(text), "len") => Value::Number(text.chars().count() as f64, ""),
            (Value::Dict(items), "at") => items
                .get(self.text(&first, pos)?.as_str())
                .cloned()
                .or_else(|| named.remove("default"))
                .unwrap_or(Value::None),
            (Value::Array(items), "at" | "first" | "last") => {
                let index = match key {
                    "first" => 0,
                    "last" => -1,
                    _ => first.number().unwrap_or(0.) as isize,
                };
                let index = if index < 0 {
                    items.len().checked_sub(index.unsigned_abs())
                } else {
                    Some(index as usize)
                };
                index
                    .and_then(|i| items.get(i))
                    .cloned()
                    .or_else(|| named.remove("default"))
                    .unwrap_or(Value::None)
            }
            (Value::Array(items), "map" | "filter") => {
                self.spend(items.len().saturating_mul(32), pos)?;
                let mut result = Vec::new();
                for item in items.iter() {
                    let mapped =
                        self.call(first.clone(), vec![item.clone()], Scope::new(), depth, pos)?;
                    if key == "map" {
                        result.push(mapped);
                    } else if mapped.truth() {
                        result.push(item.clone());
                    }
                }
                Value::array(result)
            }
            (Value::Array(items), "join") => {
                let mut result = Value::None;
                for (index, item) in items.iter().enumerate() {
                    self.step(pos, depth)?;
                    if index == 0 {
                        result = item.clone();
                    } else {
                        if !matches!(first, Value::None) {
                            result = self.binary("+", result, first.clone(), depth, pos)?;
                        }
                        result = self.binary("+", result, item.clone(), depth, pos)?;
                    }
                }
                result
            }
            (Value::Text(text), "trim") => Value::Text(text.trim().into()),
            (Value::Text(text), "split") => {
                let separator = self.text(&first, pos)?;
                let items: Vec<_> = if separator.is_empty() {
                    text.split_whitespace()
                        .map(|s| Value::Text(s.into()))
                        .collect()
                } else {
                    text.split(&separator)
                        .map(|s| Value::Text(s.into()))
                        .collect()
                };
                self.spend(items.len().saturating_mul(32), pos)?;
                Value::array(items)
            }
            _ => {
                return Err(self
                    .fail(
                        pos,
                        &weavon_data::wrap_debug_str("Method ", key, " not found"),
                    )
                    .into());
            }
        })
    }

    pub(super) fn call_builtin(
        &mut self,
        name: &str,
        values: Vec<Value<'a>>,
        named: Scope<'a>,
        depth: usize,
        pos: usize,
    ) -> EvalResult<'a, Value<'a>> {
        let name = name.strip_prefix("std.").unwrap_or(name);
        let first = values.first().cloned().unwrap_or(Value::None);
        Ok(match name {
            "regex" | "json" | "csv" | "yaml" | "toml" | "xml" => {
                return Err(self
                    .fail(
                        pos,
                        &weavon_data::concat3("The Typst function ", name, " is not supported."),
                    )
                    .into());
            }
            "panic" => {
                let message = self.text(&first, pos)?;
                return Err(self.fail(pos, &message).into());
            }
            "assert" if !first.truth() => {
                return Err(self.fail(pos, "Typst assertion failed.").into());
            }
            "assert" => Value::None,
            "str" | "repr" => Value::Text(self.text(&first, pos)?.into()),
            "int" | "float" => {
                let number = match first.number() {
                    Some(number) => number,
                    None => self.text(&first, pos)?.parse().unwrap_or(0.),
                };
                if name == "float" {
                    Value::Float(number)
                } else {
                    Value::Number(number.trunc(), "")
                }
            }
            "range" => self.builtin_range(&values, first, &named, pos)?,
            "calc.min" | "calc.max" => {
                let reduce = if name.ends_with("min") {
                    f64::min
                } else {
                    f64::max
                };
                Value::Number(
                    values
                        .iter()
                        .filter_map(Value::number)
                        .reduce(reduce)
                        .unwrap_or(0.),
                    "",
                )
            }
            "calc.even" | "calc.odd" => Value::Bool(
                (first.number().unwrap_or(0.) as i64 % 2 == 0) == name.ends_with("even"),
            ),
            "datetime" => {
                let number = |key| named.get(key).and_then(Value::number).unwrap_or(0.) as i64;
                let mut out = weavon_data::prefix_i64_padded("", number("year"), 4);
                out.push('-');
                weavon_data::push_i64_padded(&mut out, number("month"), 2);
                out.push('-');
                weavon_data::push_i64_padded(&mut out, number("day"), 2);
                Value::Text(out.into())
            }
            "label" => {
                let text = self.text(&first, pos)?;
                Value::Label(text.into())
            }
            "heading.where" => Value::Builtin(if let Some(level) = named.get("level") {
                weavon_data::concat2("heading:", &(self.text(level, pos)?))
            } else {
                "heading".into()
            }),
            "raw.where" => Value::Builtin("raw".into()),
            _ if name
                .strip_suffix(".where")
                .is_some_and(|element| builtin(element.split('.').next().unwrap_or(""))) =>
            {
                Value::Builtin(name.into())
            }
            "rgb" | "luma" | "cmyk" => Value::Builtin(name.into()),
            "style" => self.transform(first, Value::None, depth, pos)?,
            "measure" => Value::dict(
                [
                    ("width".into(), Value::Number(0., "pt")),
                    ("height".into(), Value::Number(0., "pt")),
                ]
                .into(),
                vec!["width".into(), "height".into()],
            ),
            "h" => self.builtin_h(first, pos)?,
            "v" | "hide" | "outline" | "metadata" | "counter" | "state" | "set" => Value::None,
            "read" => self.builtin_read(first, pos)?,
            "str.trim" => Value::Text(self.text(&first, pos)?.trim().into()),
            "lorem" => {
                let n = first.number().unwrap_or(0.).max(0.) as usize;
                self.spend(n.saturating_mul(16), pos)?;
                const WORDS: &str = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua.";
                Value::Text(
                    WORDS
                        .split_whitespace()
                        .cycle()
                        .take(n)
                        .collect::<Vec<_>>()
                        .join(" ")
                        .into(),
                )
            }
            _ if builtin(name) => {
                let element = Value::element(name, pos, values, named);
                if let Some(rule) = self.rule(pos, 1, |rule| {
                    matches!(&rule.selector, Selector::Element(sel) if sel.as_ref() == name)
                        && matches!(rule.transform, Value::Builtin(_))
                })? {
                    self.transform(rule.transform, element, depth, pos)?
                } else {
                    element
                }
            }
            _ => {
                return Err(self
                    .fail(
                        pos,
                        &weavon_data::wrap_debug_str("Function ", name, " not found"),
                    )
                    .into());
            }
        })
    }

    fn builtin_range(
        &mut self,
        values: &[Value<'a>],
        first: Value<'a>,
        named: &Scope<'a>,
        pos: usize,
    ) -> EvalResult<'a, Value<'a>> {
        let (start, end) = match values {
            [a, b, ..] => (
                a.number().unwrap_or(0.) as i64,
                b.number().unwrap_or(0.) as i64,
            ),
            _ => (0, first.number().unwrap_or(0.) as i64),
        };
        let step = named.get("step").and_then(Value::number).unwrap_or(1.) as i64;
        if step == 0 {
            return Err(self.fail(pos, "Range step cannot be zero.").into());
        }
        let step_size = usize::try_from(step.unsigned_abs()).unwrap_or(usize::MAX);
        let count = usize::try_from(start.abs_diff(end))
            .unwrap_or(usize::MAX)
            .div_ceil(step_size);
        self.spend(count.saturating_mul(32), pos)?;
        let numbers: Box<dyn Iterator<Item = i64>> = if step > 0 {
            Box::new((start..end).step_by(step_size))
        } else {
            Box::new((end.saturating_add(1)..=start).rev().step_by(step_size))
        };
        Ok(Value::array(
            numbers.map(|i| Value::Number(i as f64, "")).collect(),
        ))
    }

    fn builtin_h(&mut self, first: Value<'a>, pos: usize) -> EvalResult<'a, Value<'a>> {
        let (n, unit) = match first {
            Value::Number(n, unit) => (n, unit),
            Value::Builtin(ref word) if word == "auto" => (0., ""),
            _ => (0., ""),
        };
        let em = weavon_ast::match_name! { unit,
            "em" | "fr" => n,
            "pt" => n / 10.,
            _ => 0.,
        };
        Ok(if em == 0. {
            Value::None
        } else {
            let text = match em {
                n if n < 0.25 => "\u{200a}".to_owned(),
                n if n < 0.6 => "\u{2000}".to_owned(),
                n if n < 1. => "\u{2000}\u{a0}".to_owned(),
                n => {
                    let count = n as usize;
                    self.spend(count.saturating_mul(3), pos)?;
                    weavon_data::concat2("\u{200a}", &"\u{2001}".repeat(count))
                }
            };
            Value::Text(text.into())
        })
    }

    fn builtin_read(&mut self, first: Value<'a>, pos: usize) -> EvalResult<'a, Value<'a>> {
        let path = self.text(&first, pos)?;
        if path.starts_with(['/', '@']) || path.split('/').any(|part| part == "..") {
            return Err(self
                .fail(pos, "The Typst read path is outside the permitted scope.")
                .into());
        }
        let path = self.path.rsplit_once('/').map_or(path.clone(), |(dir, _)| {
            weavon_data::concat3(dir, "/", &path)
        });
        if self.context.host().is_sandboxed() {
            return Err(
                weavon_core::Error::ResourceNotFound(weavon_core::shared::text_owned(path)).into(),
            );
        }
        let limit = usize::try_from(self.context.limits.max_input_size)
            .unwrap_or(usize::MAX)
            .min(self.budget.expansion);
        let bytes = self
            .context
            .read_file_limited(&path, limit)
            .map_err(|e| self.fail(pos, &e.to_string()))?;
        self.spend(bytes.len(), pos)?;
        Ok(Value::Text(
            String::from_utf8(bytes)
                .map_err(|err| self.fail(pos, &err.to_string()))?
                .into(),
        ))
    }
}

pub(super) fn builtin(name: &str) -> bool {
    weavon_data::cold::contains_line(weavon_data::cold::TYPST_BUILTINS, name)
}

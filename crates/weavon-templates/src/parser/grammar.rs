use std::sync::Arc;

use weavon_ast::json::show_char;
use weavon_layout::{literal, space};

use super::{
    Acc, Closer, Fatal, MAX_BLOCK_WIDTH, MAX_OPEN_NESTS, MAX_PARTIAL_LOADS, MAX_PARTIAL_NESTING,
    Parser, PartialKey, R, RESERVED, Snapshot, is_space, partial_path, to_breakable,
};
use crate::categories::is_alphanumeric;
use crate::parsec::{PErr, Pos};
use crate::render::{Align, Node, Pipe, Variable};

struct Body {
    acc: Acc,
    items: Vec<Node>,
    last: Option<PErr>,
}

struct Nest {
    outer: Body,
    start: Snapshot,
    piece: Acc,
    acc: Acc,
    old_col: Option<u32>,
    first: Option<Node>,
    rest: Vec<Node>,
    tail: Option<Tail>,
}

struct Tail {
    start: Snapshot,
    acc: Acc,
    blanks: Vec<Node>,
}

enum Step {
    Body(Body),
    Nest(Box<Nest>),
    Done(R<Node>),
}

impl Parser<'_> {
    /// Runs a parser one nesting level deeper.
    /// The depth check comes before the recursive call, so that excess
    /// nesting gives `TooDeep` before it uses more stack.
    pub(super) fn p_template(&mut self) -> R<Node> {
        if self.depth >= self.max_depth {
            return self.fatal_error(Fatal::TooDeep);
        }
        self.depth += 1;
        let reply = self.p_template_body();
        self.depth -= 1;
        reply
    }

    fn p_template_body(&mut self) -> R<Node> {
        let mut stack: Vec<Box<Nest>> = Vec::new();
        let mut step = self.start_template();
        loop {
            step = match step {
                Step::Body(body) => self.piece(body),
                Step::Nest(nest) => {
                    stack.push(nest);
                    self.start_nested_template()
                }
                Step::Done(reply) => match stack.pop() {
                    None => return reply,
                    Some(nest) => {
                        self.open_nests -= 1;
                        self.resume(nest, reply)
                    }
                },
            };
        }
    }

    fn start_template(&mut self) -> Step {
        let mut acc = Acc::new(&self.pos);
        match acc.step(self.p_comments()) {
            Ok(()) => Step::Body(Body {
                acc,
                items: Vec::new(),
                last: None,
            }),
            Err(fail) => Step::Done(Err(fail)),
        }
    }

    fn start_nested_template(&mut self) -> Step {
        self.open_nests += 1;
        if self.open_nests > MAX_OPEN_NESTS {
            return Step::Done(self.fatal_error(Fatal::TooDeep));
        }
        self.start_template()
    }

    fn piece(&mut self, body: Body) -> Step {
        let start = self.save();
        if self.peek() == Some('$') {
            let col = self.pos.column();
            let piece = Acc::new(&self.pos);
            let mut acc = Acc::new(&self.pos);
            match self.p_enclosed(|s| s.char_('^')) {
                Ok((_, consumed, err)) => {
                    acc.absorb(consumed, err);
                    return Step::Nest(Box::new(Nest {
                        outer: body,
                        start,
                        piece,
                        acc,
                        old_col: self.st.nested_col.replace(col),
                        first: None,
                        rest: Vec::new(),
                        tail: None,
                    }));
                }
                Err(_) => self.restore(start.clone()),
            }
        }
        let reply = self.p_piece();
        self.take_piece(body, start, reply)
    }

    fn take_piece(&mut self, mut body: Body, start: Snapshot, reply: R<Node>) -> Step {
        match reply {
            Ok((node, true, err)) => {
                body.items.push(node);
                body.last = Some(err);
                return Step::Body(body);
            }
            Ok((_, false, err)) => body.acc.absorb(!body.items.is_empty(), err),
            Err(fail) if self.catchable(&fail) => {
                let pos = start.pos;
                self.restore(start);
                let err = match body.last {
                    Some(last) => last.merge_bind(fail.1.merge(PErr::unknown(pos))),
                    None => fail.1,
                };
                body.acc.absorb(!body.items.is_empty(), err);
            }
            Err((consumed, err)) => {
                body.acc.absorb(consumed || !body.items.is_empty(), err);
                return Step::Done(Err((body.acc.consumed, body.acc.err)));
            }
        }
        Step::Done(body.acc.ok(Node::concat(body.items)))
    }

    fn resume(&mut self, mut nest: Box<Nest>, done: R<Node>) -> Step {
        match nest.tail.take() {
            None => match nest.acc.step(done) {
                Ok(first) => {
                    nest.first = Some(first);
                    self.next_tail(nest)
                }
                Err(fail) => self.end_nest(nest, Err(fail)),
            },
            Some(Tail {
                start,
                mut acc,
                blanks,
            }) => {
                let reply = match acc.step(done) {
                    Ok(next) => acc.ok(Node::concat(blanks).append(next)),
                    Err(fail) => Err(fail),
                };
                self.end_tail(nest, start, reply)
            }
        }
    }

    fn next_tail(&mut self, mut nest: Box<Nest>) -> Step {
        let start = self.save();
        let mut acc = Acc::new(&self.pos);
        match self.p_blank_lines(&mut acc) {
            Ok(blanks) => {
                nest.tail = Some(Tail { start, acc, blanks });
                Step::Nest(nest)
            }
            Err(fail) => self.end_tail(nest, start, Err(fail)),
        }
    }

    fn p_blank_lines(&mut self, a: &mut Acc) -> Result<Vec<Node>, (bool, PErr)> {
        let first = a.step(self.p_blank_line())?;
        let mut blanks = vec![first];
        loop {
            let start = self.save();
            match self.p_blank_line() {
                Ok((node, consumed, err)) => {
                    blanks.push(node);
                    a.absorb(consumed, err);
                }
                Err(fail) if self.catchable(&fail) => {
                    self.restore(start);
                    a.absorb(blanks.len() > 1, fail.1);
                    return Ok(blanks);
                }
                Err(fail) => return Err(fail),
            }
        }
    }

    fn end_tail(&mut self, mut nest: Box<Nest>, start: Snapshot, reply: R<Node>) -> Step {
        match self.attempt(|_| reply) {
            Ok((node, _, err)) => {
                nest.rest.push(node);
                nest.acc.absorb(true, err);
                self.next_tail(nest)
            }
            Err(fail) if self.catchable(&fail) => {
                self.restore(start);
                nest.acc.absorb(!nest.rest.is_empty(), fail.1);
                self.st.nested_col = nest.old_col;
                let first = nest.first.take().unwrap_or_default();
                let node = first.append(Node::concat(std::mem::take(&mut nest.rest)));
                let reply = std::mem::replace(&mut nest.acc, Acc::new(&self.pos))
                    .ok(Node::Nested(Box::new(node)));
                self.end_nest(nest, reply)
            }
            Err((consumed, err)) => {
                nest.acc.absorb(consumed || !nest.rest.is_empty(), err);
                let reply = Err((nest.acc.consumed, nest.acc.err.clone()));
                self.end_nest(nest, reply)
            }
        }
    }

    fn end_nest(&mut self, nest: Box<Nest>, reply: R<Node>) -> Step {
        let Nest {
            outer,
            start,
            mut piece,
            ..
        } = *nest;
        let reply = match piece.step(reply) {
            Ok(node) => match piece.step(self.p_comments()) {
                Ok(()) => piece.ok(node),
                Err(fail) => Err(fail),
            },
            Err(fail) => Err(fail),
        };
        self.take_piece(outer, start, reply)
    }

    /// `pLit <|> pNewline <|> pDirective <|> pEscape`, then comments.
    fn p_piece(&mut self) -> R<Node> {
        let mut a = Acc::new(&self.pos);
        let node = a.step(self.choice(&[
            Self::p_lit,
            Self::p_newline,
            Self::p_conditional,
            Self::p_for_loop,
            Self::p_reflow_toggle,
            Self::p_nested_opening,
            Self::p_interpolate,
            Self::p_bare_partial,
            Self::p_escape,
        ]))?;
        a.step(self.p_comments())?;
        a.ok(node)
    }

    fn p_comments(&mut self) -> R<()> {
        let mut consumed = false;
        loop {
            let start = self.save();
            match self.p_comment() {
                Ok(((), true, _)) => consumed = true,
                Ok(((), false, err)) => return Ok(((), consumed, err)),
                Err(fail) if self.catchable(&fail) => {
                    self.restore(start);
                    return Ok(((), consumed, fail.1));
                }
                Err((c, err)) => return Err((c || consumed, err)),
            }
        }
    }

    fn p_comment(&mut self) -> R<()> {
        let column = self.pos.column();
        let mut a = Acc::new(&self.pos);
        a.step(self.attempt(|s| s.string("$--")))?;
        a.step(self.skip_chars(|s| s.satisfy(|c| c != '\n')))?;
        if column == 1 {
            a.step(self.p_newline_or_eof())?;
        }
        a.ok(())
    }

    fn p_line_ending(&mut self) -> R<String> {
        self.choice(&[
            |s| s.string("\n"),
            |s| s.choice(&[|s| s.attempt(|s| s.string("\r\n")), |s| s.string("\r")]),
        ])
    }

    fn p_newline_or_eof(&mut self) -> R<()> {
        self.choice(&[|s| s.p_line_ending().map(|(_, c, e)| ((), c, e)), Self::eof])
    }

    fn p_endline(&mut self) -> R<String> {
        self.attempt(|s| {
            let mut a = Acc::new(&s.pos);
            let nls = a.step(s.p_line_ending())?;
            if let Some(col) = s.st.nested_col {
                a.step(s.skip_chars(Self::p_indent_char))?;
                let ok = s.st.inside_directive || s.pos.column() >= col;
                a.step(s.guard(ok))?;
            }
            a.ok(nls)
        })
    }

    fn p_indent_char(&mut self) -> R<char> {
        let mut a = Acc::new(&self.pos);
        a.step(
            self.guard(
                self.st
                    .nested_col
                    .is_some_and(|col| self.pos.column() < col),
            ),
        )?;
        let ch = a.step(self.space_or_tab_char())?;
        a.ok(ch)
    }

    fn p_blank_line(&mut self) -> R<Node> {
        self.attempt(|s| {
            let mut a = Acc::new(&s.pos);
            let nls = a.step(s.p_line_ending())?;
            a.step(s.look_ahead(Self::p_newline_or_eof))?;
            a.ok(Node::Literal(literal(nls)))
        })
    }

    fn p_newline(&mut self) -> R<Node> {
        self.attempt(|s| {
            let mut a = Acc::new(&s.pos);
            let nls = a.step(s.p_endline())?;
            let sps = a.step(s.read_chars(Self::space_or_tab_char, false))?;
            s.st.first_nonspace = s.pos;
            let doc = if s.st.breaking_spaces {
                space()
            } else {
                literal(nls + &sps.into_iter().collect::<String>())
            };
            a.ok(Node::Literal(doc))
        })
    }

    fn p_lit(&mut self) -> R<Node> {
        let mut a = Acc::new(&self.pos);
        let cs =
            a.step(self.read_chars(|s| s.satisfy(|c| c != '$' && c != '\n' && c != '\r'), true))?;
        if cs.iter().all(|&c| c == ' ' || c == '\t') && self.pos.line() == 1 {
            self.st.first_nonspace = self.pos;
        }
        let node = if self.st.breaking_spaces {
            to_breakable(&cs)
        } else {
            Node::Literal(literal(cs.into_iter().collect::<String>()))
        };
        a.ok(node)
    }

    fn p_escape(&mut self) -> R<Node> {
        self.attempt(|s| {
            let mut a = Acc::new(&s.pos);
            a.step(s.string("$$"))?;
            s.pos.retreat_column();
            a.ok(Node::Literal(literal("$")))
        })
    }

    fn p_open(&mut self) -> R<Closer> {
        self.choice(&[
            |s| {
                s.attempt(|s| {
                    let mut a = Acc::new(&s.pos);
                    a.step(s.char_('$'))?;
                    a.step(s.not_followed_by(
                        |s| s.choice(&[|s| s.char_('$'), |s| s.char_('{')]),
                        |c| show_char(*c),
                    ))?;
                    a.ok(Closer::Dollar)
                })
            },
            |s| {
                s.attempt(|s| {
                    let mut a = Acc::new(&s.pos);
                    a.step(s.string("${"))?;
                    a.step(s.not_followed_by(|s| s.char_('}'), |c| show_char(*c)))?;
                    a.ok(Closer::Brace)
                })
            },
        ])
    }

    fn p_close(&mut self, closer: Closer) -> R<()> {
        let reply = match closer {
            Closer::Dollar => self.char_('$'),
            Closer::Brace => self.attempt(|s| s.char_('}')),
        };
        reply.map(|(_, c, e)| ((), c, e))
    }

    fn p_enclosed<T>(&mut self, p: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        self.attempt(|s| {
            let mut a = Acc::new(&s.pos);
            let closer = a.step(s.p_open())?;
            a.step(s.skip_chars(Self::space_or_tab))?;
            let result = a.step(p(s))?;
            a.step(s.skip_chars(Self::space_or_tab))?;
            a.step(s.p_close(closer))?;
            a.ok(result)
        })
    }

    fn p_keyword_var(&mut self, keyword: &str) -> R<Variable> {
        self.p_enclosed(|s| {
            s.attempt(|s| {
                let mut a = Acc::new(&s.pos);
                a.step(s.string(keyword))?;
                a.step(s.char_('('))?;
                let var = a.step(s.p_var())?;
                a.step(s.char_(')'))?;
                a.ok(var)
            })
        })
    }

    fn p_keyword(&mut self, keyword: &str) -> R<String> {
        self.p_enclosed(|s| s.string(keyword))
    }

    fn p_multiline(&mut self) -> R<bool> {
        self.option(false, |s| s.skip_endline().map(|(_, c, e)| (true, c, e)))
    }

    fn p_optional_endline(&mut self, multiline: bool) -> R<()> {
        if multiline {
            self.option((), Self::skip_endline)
        } else {
            self.ret(())
        }
    }

    fn p_conditional(&mut self) -> R<Node> {
        let mut a = Acc::new(&self.pos);
        let var = a.step(self.p_keyword_var("if"))?;
        let old = std::mem::replace(&mut self.st.inside_directive, true);
        let node = self.p_conditional_rest(var);
        self.st.inside_directive = old;
        let node = a.step(node)?;
        a.ok(node)
    }

    fn p_conditional_rest(&mut self, var: Variable) -> R<Node> {
        let mut b = Acc::new(&self.pos);
        let multiline = b.step(self.p_multiline())?;
        let then = b.step(self.p_template())?;
        let other = b.step(self.p_else_part(multiline))?;
        b.step(self.p_keyword("endif"))?;
        b.step(self.p_optional_endline(multiline))?;
        b.ok(Node::conditional(var, then, other))
    }

    /// `option mempty (pElse multiline <|> pElseIf)`, written out so that
    /// the recursion through it needs no closure frames.
    fn p_else_part(&mut self, multiline: bool) -> R<Node> {
        let start = self.save();
        let reply = match self.p_else(multiline) {
            Err(fail) if self.catchable(&fail) => {
                self.restore(start);
                let again = self.save();
                match self.p_else_if() {
                    Ok((v, false, e2)) => Ok((v, false, fail.1.merge(e2))),
                    Err(fail2) if self.catchable(&fail2) => {
                        self.restore(again);
                        Err((false, fail.1.merge(fail2.1)))
                    }
                    other => other,
                }
            }
            other => other,
        };
        self.or_empty(reply)
    }

    /// `option mempty (pEnclosed (string "sep") *> ... *> pTemplate)`.
    fn p_sep_part(&mut self, multiline: bool) -> R<Node> {
        let start = self.save();
        let reply = self.p_sep_body(multiline);
        match reply {
            Err(fail) if self.catchable(&fail) => {
                self.restore(start);
                self.or_empty(Err(fail))
            }
            other => other,
        }
    }

    fn p_sep_body(&mut self, multiline: bool) -> R<Node> {
        let mut c = Acc::new(&self.pos);
        c.step(self.p_keyword("sep"))?;
        c.step(self.p_optional_endline(multiline))?;
        let sep = c.step(self.p_template())?;
        c.ok(sep)
    }

    /// `p <|> return mempty`, after `p` failed and the state is restored.
    fn or_empty(&self, reply: R<Node>) -> R<Node> {
        match reply {
            Err(fail) if self.catchable(&fail) => {
                Ok((Node::Empty, false, fail.1.merge(PErr::unknown(self.pos))))
            }
            other => other,
        }
    }

    fn p_else(&mut self, multiline: bool) -> R<Node> {
        let mut a = Acc::new(&self.pos);
        a.step(self.p_keyword("else"))?;
        a.step(self.p_optional_endline(multiline))?;
        let node = a.step(self.p_template())?;
        a.ok(node)
    }

    fn p_else_if(&mut self) -> R<Node> {
        if self.depth >= self.max_depth {
            return self.fatal_error(Fatal::TooDeep);
        }
        self.depth += 1;
        let reply = self.p_else_if_body();
        self.depth -= 1;
        reply
    }

    fn p_else_if_body(&mut self) -> R<Node> {
        let mut a = Acc::new(&self.pos);
        let var = a.step(self.p_keyword_var("elseif"))?;
        let multiline = a.step(self.p_multiline())?;
        let then = a.step(self.p_template())?;
        let other = a.step(self.p_else_part(multiline))?;
        a.ok(Node::conditional(var, then, other))
    }

    fn skip_endline(&mut self) -> R<()> {
        let mut a = Acc::new(&self.pos);
        a.step(self.p_endline())?;
        let pos = a.step(self.look_ahead(|s| {
            let mut b = Acc::new(&s.pos);
            b.step(s.skip_chars(Self::space_or_tab_char))?;
            b.ok(s.pos)
        }))?;
        self.st.first_nonspace = pos;
        a.ok(())
    }

    fn p_reflow_toggle(&mut self) -> R<Node> {
        let mut a = Acc::new(&self.pos);
        a.step(self.p_enclosed(|s| s.char_('~')))?;
        self.st.breaking_spaces = !self.st.breaking_spaces;
        a.ok(Node::Empty)
    }

    fn p_nested_opening(&mut self) -> R<Node> {
        let (_, consumed, err) = self.p_enclosed(|s| s.char_('^'))?;
        Ok((Node::Empty, consumed, err))
    }

    fn p_for_loop(&mut self) -> R<Node> {
        let mut a = Acc::new(&self.pos);
        let var = a.step(self.p_keyword_var("for"))?;
        let old = std::mem::replace(&mut self.st.inside_directive, true);
        let node = self.p_for_loop_rest(var);
        self.st.inside_directive = old;
        let node = a.step(node)?;
        a.ok(node)
    }

    fn p_for_loop_rest(&mut self, var: Variable) -> R<Node> {
        let mut b = Acc::new(&self.pos);
        let multiline = b.step(self.p_multiline())?;
        let body = b.step(self.p_template())?;
        let sep = b.step(self.p_sep_part(multiline))?;
        b.step(self.p_keyword("endfor"))?;
        b.step(self.p_optional_endline(multiline))?;
        b.ok(Node::iterate(var, body, sep))
    }

    fn p_interpolate(&mut self) -> R<Node> {
        let pos = self.pos;
        let mut a = Acc::new(&self.pos);
        let (closer, var) = a.step(self.attempt(|s| {
            let mut b = Acc::new(&s.pos);
            let closer = b.step(s.p_open())?;
            b.step(s.skip_chars(Self::space_or_tab))?;
            let var = b.step(s.p_var())?;
            b.step(s.not_followed_by(|s| s.char_('('), |c| show_char(*c)))?;
            b.ok((closer, var))
        }))?;
        let start = self.save();
        let partial = self.p_interpolated_partial(&var);
        let node = match partial {
            Err(fail) if self.catchable(&fail) => {
                self.restore(start);
                let sep = self.option(None, |s| s.p_sep().map(|(node, c, e)| (Some(node), c, e)));
                match sep {
                    Ok((Some(sep), c, err)) => {
                        let it = Node::interpolate(Variable {
                            parts: vec!["it".to_owned()],
                            pipes: Vec::new(),
                        });
                        a.step(Ok((Node::iterate(var, it, sep), c, err)))?
                    }
                    Ok((None, c, err)) => {
                        a.step(Ok((Node::interpolate(var), c, fail.1.merge(err))))?
                    }
                    Err(err) => a.step(Err(err))?,
                }
            }
            other => a.step(other)?,
        };
        a.step(self.skip_chars(Self::space_or_tab))?;
        a.step(self.p_close(closer))?;
        let node = a.step(self.handle_nesting(false, &pos, node))?;
        a.ok(node)
    }

    fn p_interpolated_partial(&mut self, var: &Variable) -> R<Node> {
        let mut a = Acc::new(&self.pos);
        a.step(self.char_(':'))?;
        let name = a.step(self.p_partial_name())?;
        let node = a.step(self.p_partial(Some(var.clone()), &name))?;
        a.ok(node)
    }

    fn handle_nesting(&mut self, eat_endline: bool, pos: &Pos, node: Node) -> R<Node> {
        let mut a = Acc::new(&self.pos);
        let begin_line = self.st.first_nonspace == *pos;
        let end_of_line = a.step(self.option(false, |s| {
            s.look_ahead(Self::p_newline_or_eof)
                .map(|(_, c, e)| (true, c, e))
        }))?;
        if eat_endline && begin_line {
            a.step(self.option((), Self::skip_endline))?;
        }
        let nested_col = self.st.nested_col;
        let node = if begin_line && end_of_line {
            match node {
                Node::Nested(_) => node,
                _ if pos.column() == 1 || Some(pos.column()) == nested_col => node,
                _ => Node::Nested(Box::new(node)),
            }
        } else {
            node
        };
        a.ok(node)
    }

    fn p_bare_partial(&mut self) -> R<Node> {
        let pos = self.pos;
        let mut a = Acc::new(&self.pos);
        let (closer, name) = a.step(self.attempt(|s| {
            let mut b = Acc::new(&s.pos);
            let closer = b.step(s.p_open())?;
            b.step(s.skip_chars(Self::space_or_tab))?;
            let name = b.step(s.p_partial_name())?;
            b.ok((closer, name))
        }))?;
        let node = a.step(self.p_partial(None, &name))?;
        a.step(self.skip_chars(Self::space_or_tab))?;
        a.step(self.p_close(closer))?;
        let node = a.step(self.handle_nesting(true, &pos, node))?;
        a.ok(node)
    }

    fn p_partial_name(&mut self) -> R<String> {
        self.attempt(|s| {
            let mut a = Acc::new(&s.pos);
            let name = a.step(s.read_chars(
                |s| {
                    s.choice(&[
                        |s| {
                            let reply = s.satisfy(is_alphanumeric);
                            Self::label(reply, "letter or digit")
                        },
                        |s| s.satisfy(|c| matches!(c, '_' | '-' | '.' | '/' | '\\')),
                    ])
                },
                true,
            ))?;
            a.step(s.string("()"))?;
            a.ok(name.into_iter().collect())
        })
    }

    fn p_partial(&mut self, var: Option<Variable>, name: &str) -> R<Node> {
        let old_state = self.st.clone();
        let mut a = Acc::new(&self.pos);
        let sep = a.step(self.option(Node::Empty, Self::p_sep))?;
        let path = partial_path(&self.st.template_path, name);
        self.partial_loads += 1;
        if self.st.partial_nesting > 0 && self.partial_loads > MAX_PARTIAL_LOADS {
            return self.fatal_error(Fatal::TooDeep);
        }
        let Some(text) = (self.load)(&path) else {
            return self.fatal_error(Fatal::Load);
        };
        let key = PartialKey {
            path,
            text,
            nesting: self.st.partial_nesting,
            depth: self.depth,
            open_nests: self.open_nests,
            breaking_spaces: self.st.breaking_spaces,
            inside_directive: self.st.inside_directive,
        };
        let body = if let Some((_, parsed)) = self.partials.iter().find(|(k, _)| k == &key) {
            a.step(Ok(parsed.clone()))?
        } else {
            a.step(self.p_partial_body(key))?
        };
        self.st = old_state;
        let pipes = a.step(self.p_pipes(true))?;
        let partial = Node::Partial(pipes, body);
        a.ok(match var {
            Some(var) => Node::iterate(var, partial, sep),
            None => partial,
        })
    }

    /// Parses a partial. A cache hit must not hide a nested load.
    fn p_partial_body(&mut self, key: PartialKey) -> R<Arc<Node>> {
        let loads = self.partial_loads;
        let reply = if key.nesting > MAX_PARTIAL_NESTING {
            self.ret(Node::Literal(literal("(loop)")))
        } else {
            let text = key.text.strip_suffix('\n').unwrap_or(&key.text);
            let old_input = std::mem::replace(&mut self.input, text.chars().collect());
            let old_idx = std::mem::replace(&mut self.idx, 0);
            let name_idx = self.intern_name(&key.path);
            let old_pos = std::mem::replace(&mut self.pos, Pos::initial(name_idx));
            self.st.partial_nesting = key.nesting + 1;
            self.st.nested_col = None;
            let reply = self.template_then_eof();
            if let Err(fail) = reply {
                return Err(fail);
            }
            self.st.partial_nesting = key.nesting;
            self.input = old_input;
            self.idx = old_idx;
            self.pos = old_pos;
            reply
        };
        let reply = reply.map(|(node, consumed, error)| (Arc::new(node), consumed, error));
        if self.partial_loads == loads
            && let Ok(parsed) = &reply
        {
            if let Some(slot) = self.partials.iter_mut().find(|(k, _)| k == &key) {
                slot.1 = parsed.clone();
            } else {
                self.partials.push((key, parsed.clone()));
            }
        }
        reply
    }

    fn p_sep(&mut self) -> R<Node> {
        let mut a = Acc::new(&self.pos);
        a.step(self.char_('['))?;
        let text = a.step(self.read_chars(|s| s.satisfy(|c| c != ']'), false))?;
        a.step(self.char_(']'))?;
        a.ok(Node::Literal(literal(text.into_iter().collect::<String>())))
    }

    fn p_var(&mut self) -> R<Variable> {
        let mut a = Acc::new(&self.pos);
        let first =
            a.step(self.choice(&[Self::p_ident_part, |s| s.attempt(|s| s.string("it"))]))?;
        let mut parts = vec![first];
        loop {
            let start = self.save();
            let mut part = Acc::new(&self.pos);
            match part.step(self.char_('.')) {
                Ok(_) => {
                    let reply = self.p_ident_part();
                    match part.step(reply) {
                        Ok(name) => parts.push(name),
                        Err((_, err)) => return Err((true, err)),
                    }
                }
                Err((_, err)) => {
                    self.restore(start);
                    a.absorb(parts.len() > 1, err);
                    break;
                }
            }
        }
        let pipes = a.step(self.p_pipes(false))?;
        a.ok(Variable { parts, pipes })
    }

    fn p_pipes(&mut self, merge_last: bool) -> R<Vec<Pipe>> {
        let mut pipes = Vec::new();
        let mut last: Option<PErr> = None;
        loop {
            let start = self.save();
            match self.p_pipe() {
                Ok((pipe, true, err)) => {
                    pipes.push(pipe);
                    last = Some(err);
                }
                Ok((_, false, err)) => {
                    let consumed = !pipes.is_empty();
                    return Ok((pipes, consumed, err));
                }
                Err(fail) if self.catchable(&fail) => {
                    let pos = start.pos;
                    self.restore(start);
                    let err = match last {
                        Some(last) if merge_last => {
                            last.merge_bind(fail.1.merge(PErr::unknown(pos)))
                        }
                        _ => fail.1,
                    };
                    let consumed = !pipes.is_empty();
                    return Ok((pipes, consumed, err));
                }
                Err((consumed, err)) => return Err((consumed || !pipes.is_empty(), err)),
            }
        }
    }

    fn p_ident_part(&mut self) -> R<String> {
        self.attempt(|s| {
            let mut a = Acc::new(&s.pos);
            let first = a.step(s.letter())?;
            let rest = a.step(s.read_chars(
                |s| s.satisfy(|c| is_alphanumeric(c) || c == '_' || c == '-'),
                false,
            ))?;
            let part: String = std::iter::once(first).chain(rest).collect();
            a.step(s.guard(!RESERVED.contains(&part.as_str())))?;
            a.ok(part)
        })
    }

    fn p_pipe(&mut self) -> R<Pipe> {
        let mut a = Acc::new(&self.pos);
        a.step(self.char_('/'))?;
        let name: String = a
            .step(self.read_chars(Self::letter, true))?
            .into_iter()
            .collect();
        a.step(self.not_followed_by(Self::letter, |c| show_char(*c)))?;
        let pipe = weavon_ast::match_name! { name.as_str(),
            "uppercase" => Pipe::Uppercase,
            "lowercase" => Pipe::Lowercase,
            "pairs" => Pipe::Pairs,
            "length" => Pipe::Length,
            "alpha" => Pipe::Alpha,
            "roman" => Pipe::Roman,
            "reverse" => Pipe::Reverse,
            "first" => Pipe::First,
            "rest" => Pipe::Rest,
            "last" => Pipe::Last,
            "allbutlast" => Pipe::AllButLast,
            "chomp" => Pipe::Chomp,
            "nowrap" => Pipe::NoWrap,
            "left" | "right" | "center" => {
                let align = match name.as_str() {
                    "left" => Align::Left,
                    "right" => Align::Right,
                    _ => Align::Center,
                };
                let width = a.step(self.p_block_width())?;
                a.step(self.skip_chars(Self::p_space))?;
                let left = a.step(self.p_border())?;
                let right = a.step(self.p_border())?;
                Pipe::Block(align, width, left, right)
            },
            _ => {
                a.step(self.fail::<()>(format!("Unknown pipe {name}")))?;
                Pipe::Chomp
            }
        };
        a.ok(pipe)
    }

    fn p_space(&mut self) -> R<char> {
        let reply = self.satisfy(is_space);
        Self::label(reply, "space")
    }

    fn p_block_width(&mut self) -> R<usize> {
        let reply = self.attempt(|s| {
            let mut a = Acc::new(&s.pos);
            a.step(s.read_chars(Self::p_space, true))?;
            let digits = a.step(s.read_chars(
                |s| {
                    let reply = s.satisfy(|c| c.is_ascii_digit());
                    Self::label(reply, "digit")
                },
                true,
            ))?;
            let value = digits.iter().fold(0i64, |acc, d| {
                acc.wrapping_mul(10)
                    .wrapping_add(i64::from(d.to_digit(10).unwrap_or(0)))
            });
            let width = usize::try_from(value).unwrap_or(0).min(MAX_BLOCK_WIDTH);
            a.ok(width)
        });
        Self::label(reply, "integer parameter for pipe")
    }

    /// One optional border of a block pipe, with the spaces after it.
    fn p_border(&mut self) -> R<String> {
        self.option(String::new(), |s| {
            let mut b = Acc::new(&s.pos);
            b.step(s.char_('"'))?;
            let chars = b.step(s.read_chars(
                |s| {
                    s.choice(&[
                        |s| s.satisfy(|c| c != '"' && c != '\\'),
                        |s| {
                            let mut c = Acc::new(&s.pos);
                            c.step(s.char_('\\'))?;
                            let ch = c.step(s.satisfy(|_| true))?;
                            c.ok(ch)
                        },
                    ])
                },
                false,
            ))?;
            b.step(s.char_('"'))?;
            b.step(s.skip_chars(Self::p_space))?;
            b.ok(chars.into_iter().collect::<String>())
        })
    }
}

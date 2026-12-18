use super::{Kind, Parser};
use crate::CrateResult as Result;

impl<'a> Parser<'a> {
    pub(super) fn keyword_expr(&mut self, depth: usize) -> Result<Kind<'a>> {
        let word = self.word();
        Ok(weavon_ast::match_name! { word,
            "" => {
                return Err(crate::BoxError::from(
                    self.fail("Expected a Typst expression."),
                ));
            },
            "let" => return self.let_expr(depth),
            "if" => return self.if_expr(depth),
            "while" => {
                self.whitespace(true)?;
                let condition = self.expr(depth, 0, true)?;
                self.whitespace(true)?;
                Kind::While(Box::new(condition), Box::new(self.branch(depth)?))
            },
            "for" => return self.for_expr(depth),
            "context" => {
                self.whitespace(true)?;
                self.expr(depth, 0, true)?.kind
            },
            "not" => {
                self.whitespace(true)?;
                Kind::Unary(word, Box::new(self.expr(depth, 4, true)?))
            },
            "set" => return self.set_expr(depth),
            "show" => return self.show_expr(depth),
            "include" => {
                self.whitespace(true)?;
                Kind::Include(Box::new(self.expr(depth, 0, true)?))
            },
            "import" => return self.import_expr(depth),
            "break" => Kind::Break,
            "continue" => Kind::Continue,
            "return" => {
                self.whitespace(false)?;
                let expr = if matches!(self.peek(), None | Some(';' | '}' | '\n')) {
                    None
                } else {
                    Some(Box::new(self.expr(depth, 0, true)?))
                };
                Kind::Return(expr)
            },
            _ => Kind::Name(word),
        })
    }

    fn let_expr(&mut self, depth: usize) -> Result<Kind<'a>> {
        self.whitespace(true)?;
        let binding = self.expr(depth, 2, true)?;
        self.whitespace(false)?;
        let value = if self.take("=") {
            self.whitespace(true)?;
            Some(Box::new(self.expr(depth, 0, true)?))
        } else {
            None
        };
        Ok(Kind::Let(Box::new(binding), value))
    }

    fn if_expr(&mut self, depth: usize) -> Result<Kind<'a>> {
        self.whitespace(true)?;
        let condition = self.expr(depth, 0, true)?;
        self.whitespace(true)?;
        let yes = self.branch(depth)?;
        let end = self.pos;
        self.whitespace(true)?;
        let no = if self.keyword("else") {
            self.whitespace(true)?;
            Some(Box::new(if self.tail().starts_with("if ") {
                self.expr(depth, 0, true)?
            } else {
                self.branch(depth)?
            }))
        } else {
            self.pos = end;
            None
        };
        Ok(Kind::If(Box::new(condition), Box::new(yes), no))
    }

    fn for_expr(&mut self, depth: usize) -> Result<Kind<'a>> {
        self.whitespace(true)?;
        let pat = self.expr(depth, 5, true)?;
        self.whitespace(true)?;
        if !self.keyword("in") {
            return Err(crate::BoxError::from(self.fail("Expected in.")));
        }
        self.whitespace(true)?;
        let items = self.expr(depth, 0, true)?;
        self.whitespace(true)?;
        Ok(Kind::For(
            Box::new(pat),
            Box::new(items),
            Box::new(self.branch(depth)?),
        ))
    }

    fn show_expr(&mut self, depth: usize) -> Result<Kind<'a>> {
        self.whitespace(true)?;
        let selector = if self.take(":") {
            None
        } else {
            let selector = self.expr(depth, 0, true)?;
            self.whitespace(true)?;
            self.expect(":")?;
            Some(Box::new(selector))
        };
        self.whitespace(true)?;
        Ok(Kind::Show(selector, Box::new(self.expr(depth, 0, true)?)))
    }

    fn set_expr(&mut self, depth: usize) -> Result<Kind<'a>> {
        self.whitespace(true)?;
        let rule = self.expr(depth, 0, true)?;
        let end = self.pos;
        self.whitespace(false)?;
        let condition = if self.keyword("if") {
            self.whitespace(true)?;
            Some(Box::new(self.expr(depth, 0, true)?))
        } else {
            self.pos = end;
            None
        };
        Ok(Kind::Set(Box::new(rule), condition))
    }

    fn import_expr(&mut self, depth: usize) -> Result<Kind<'a>> {
        self.whitespace(true)?;
        let source = self.expr(depth, 0, true)?;
        self.whitespace(false)?;
        let mut names = Vec::new();
        if self.take(":") {
            self.whitespace(true)?;
            if self.take("*") {
                names.push("*");
            } else {
                loop {
                    let name = self.word();
                    if name.is_empty() {
                        return Err(crate::BoxError::from(self.fail("Expected an import name.")));
                    }
                    names.push(name);
                    self.whitespace(false)?;
                    if !self.take(",") {
                        break;
                    }
                    self.whitespace(true)?;
                }
            }
        }
        Ok(Kind::Import(Box::new(source), names))
    }
}

//! The pretty layout of a [`Value`], as the Haskell library `pretty-show` makes it.
//!
//! `pretty-show` builds a document with the combinators of the Haskell library
//! `pretty` and renders it with a line length and a ribbon length. It uses
//! three combinators: text, horizontal composition and `sep`. A `sep` group
//! goes on one line when the line has space for the group and for the text
//! that follows the group on that line. Otherwise each item of the group
//! starts a new line.

use weavon_ast::Pandoc;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::show_string;

use crate::value::{Builder, TooDeep, Value};

fn measure(value: &Value, table: &mut Vec<usize>) -> usize {
    let slot = table.len();
    table.push(0);
    let width = match value {
        Value::Con(name, args) if args.is_empty() => name.len(),
        Value::Con(name, args) => {
            let widths: usize = args.iter().map(|arg| atom_width(arg, table)).sum();
            name.len() + 1 + widths + args.len() - 1
        }
        Value::Rec(name, fields) => {
            let fields = fields
                .iter()
                .map(|(field, value)| field.len() + 3 + measure(value, table));
            name.len() + 1 + block_width(fields)
        }
        Value::List(items) | Value::Tuple(items) => {
            block_width(items.iter().map(|item| measure(item, table)))
        }
        Value::Str(content) => show_string(content).len(),
        Value::Char(c) => show_string(&c.to_string()).len(),
        Value::Num { negative, digits } => usize::from(*negative) + digits.len(),
    };
    *table.at_mut(slot) = width;
    width
}

fn atom_width(value: &Value, table: &mut Vec<usize>) -> usize {
    measure(value, table) + if value.is_atom() { 0 } else { 2 }
}

fn block_width(items: impl Iterator<Item = usize>) -> usize {
    let (count, sum) = items.fold((0, 0), |(count, sum), width| (count + 1, sum + width));
    if count == 0 { 2 } else { sum + 3 * count + 1 }
}

/// The ribbon length that Pandoc uses: the line length divided by 1.2, rounded
/// half to even as the Haskell function `round` does. The library `pretty`
/// keeps the ribbons per line as a single-precision `Float`, and in single
/// precision some quotients fall just below a half, for example 33 / 1.2.
fn ribbon_length(line_length: usize) -> usize {
    (line_length as f32 / 1.2_f32).round_ties_even() as usize
}

struct Renderer {
    out: String,
    column: usize,
    indent: usize,
    line_length: usize,
    ribbon: usize,
    widths: Vec<usize>,
    next: usize,
}

impl Renderer {
    fn new(line_length: usize) -> Self {
        Renderer {
            out: String::new(),
            column: 0,
            indent: 0,
            line_length,
            ribbon: ribbon_length(line_length),
            widths: Vec::new(),
            next: 0,
        }
    }

    fn fits(&self, width: usize) -> bool {
        let used = self.column - self.indent;
        let limit = self
            .line_length
            .saturating_sub(self.indent)
            .min(self.ribbon);
        used + width <= limit
    }

    fn newline(&mut self, indent: usize) {
        self.out.push('\n');
        self.out.extend(std::iter::repeat_n(' ', indent));
        self.column = indent;
        self.indent = indent;
    }

    fn text(&mut self, content: &str) {
        self.out.push_str(content);
        self.column += content.len();
    }

    fn value(&mut self, value: &Value, following_width: usize) {
        self.widths.clear();
        self.next = 0;
        measure(value, &mut self.widths);
        self.emit(value, following_width);
    }

    fn take(&mut self) -> usize {
        let width = self.widths.copy_at(self.next);
        self.next += 1;
        width
    }

    fn emit(&mut self, value: &Value, following_width: usize) {
        let width = self.widths.copy_at(self.next);
        let group = match value {
            Value::Con(_, args) => !args.is_empty(),
            Value::Rec(..) => true,
            Value::List(items) | Value::Tuple(items) => !items.is_empty(),
            Value::Str(_) | Value::Char(_) | Value::Num { .. } => false,
        };
        if !group || self.fits(width + following_width) {
            self.flat(value);
            self.column += width;
            return;
        }
        self.next += 1;
        match value {
            Value::Con(name, args) => {
                let base = self.column;
                self.text(name);
                self.newline(base + 2);
                let width = width - name.len() - 1;
                if self.fits(width + following_width) {
                    for (index, arg) in args.iter().enumerate() {
                        if index > 0 {
                            self.out.push(' ');
                        }
                        self.flat_atom(arg);
                    }
                    self.column += width;
                    return;
                }
                let base = self.column;
                let last = args.len() - 1;
                for (index, arg) in args.iter().enumerate() {
                    if index > 0 {
                        self.newline(base);
                    }
                    self.atom(arg, if index == last { following_width } else { 0 });
                }
            }
            Value::Rec(name, fields) => {
                let base = self.column;
                self.text(name);
                self.newline(base + 2);
                let width = width - name.len() - 1;
                if fields.is_empty() || self.fits(width + following_width) {
                    self.flat_sequence('{', '}', fields, |renderer, (field, value)| {
                        renderer.flat_field(field, value)
                    });
                    self.column += width;
                } else {
                    self.block('{', '}', fields, |renderer, (field, value)| {
                        renderer.field(field, value)
                    });
                }
            }
            Value::List(items) => {
                self.block('[', ']', items, |renderer, item| renderer.emit(item, 0))
            }
            Value::Tuple(items) => {
                self.block('(', ')', items, |renderer, item| renderer.emit(item, 0))
            }
            Value::Str(_) | Value::Char(_) | Value::Num { .. } => {}
        }
    }

    fn atom(&mut self, value: &Value, following_width: usize) {
        if value.is_atom() {
            self.emit(value, following_width);
        } else {
            self.text("(");
            self.emit(value, following_width + 1);
            self.text(")");
        }
    }

    fn field(&mut self, field: &str, value: &Value) {
        let width = field.len() + 3 + self.widths.copy_at(self.next);
        if self.fits(width) {
            self.flat_field(field, value);
            self.column += width;
            return;
        }
        let base = self.column;
        self.text(field);
        self.text(" =");
        self.newline(base + 2);
        self.emit(value, 0);
    }

    fn block<T>(
        &mut self,
        open: char,
        close: char,
        items: &[T],
        mut item: impl FnMut(&mut Self, &T),
    ) {
        let base = self.column;
        for (index, value) in items.iter().enumerate() {
            if index > 0 {
                self.newline(base);
            }
            self.out.push(if index == 0 { open } else { ',' });
            self.out.push(' ');
            self.column += 2;
            item(self, value);
        }
        self.newline(base);
        self.out.push(close);
        self.column += 1;
    }

    fn flat(&mut self, value: &Value) {
        self.take();
        match value {
            Value::Con(name, args) => {
                self.out.push_str(name);
                for arg in args {
                    self.out.push(' ');
                    self.flat_atom(arg);
                }
            }
            Value::Rec(name, fields) => {
                self.out.push_str(name);
                self.out.push(' ');
                self.flat_sequence('{', '}', fields, |renderer, (field, value)| {
                    renderer.flat_field(field, value)
                });
            }
            Value::List(items) => self.flat_sequence('[', ']', items, Self::flat),
            Value::Tuple(items) => self.flat_sequence('(', ')', items, Self::flat),
            Value::Str(content) => self.out.push_str(&show_string(content)),
            Value::Char(c) => self.out.push_str(&show_string(&c.to_string())),
            Value::Num { negative, digits } => {
                if *negative {
                    self.out.push('-');
                }
                self.out.push_str(digits);
            }
        }
    }

    fn flat_field(&mut self, field: &str, value: &Value) {
        self.out.push_str(field);
        self.out.push_str(" = ");
        self.flat(value);
    }

    fn flat_atom(&mut self, value: &Value) {
        if value.is_atom() {
            self.flat(value);
        } else {
            self.out.push('(');
            self.flat(value);
            self.out.push(')');
        }
    }

    fn flat_sequence<T>(
        &mut self,
        open: char,
        close: char,
        items: &[T],
        mut item: impl FnMut(&mut Self, &T),
    ) {
        self.out.push(open);
        for (index, value) in items.iter().enumerate() {
            if index > 0 {
                self.out.push_str(" ,");
            }
            self.out.push(' ');
            item(self, value);
        }
        if !items.is_empty() {
            self.out.push(' ');
        }
        self.out.push(close);
    }
}

/// Pandoc counts the final newline of standalone output as a character of
/// the last line.
pub(crate) fn render(
    builder: &Builder,
    doc: &Pandoc,
    standalone: bool,
    columns: usize,
) -> Result<String, TooDeep> {
    let following_width = usize::from(standalone);
    let mut renderer = Renderer::new(columns);
    if !blocks_wider_than(builder, doc, columns)? {
        let value = if standalone {
            builder.pandoc(doc)?
        } else {
            builder.blocks(&doc.blocks, 0)?
        };
        renderer.value(&value, following_width);
        return Ok(renderer.out);
    }
    if standalone {
        renderer.text("Pandoc");
        renderer.newline(2);
        renderer.value(&builder.meta(&doc.meta)?, 0);
        renderer.newline(2);
    }
    let base = renderer.column;
    for (index, block) in doc.blocks.iter().enumerate() {
        if index > 0 {
            renderer.newline(base);
        }
        renderer.text(if index == 0 { "[ " } else { ", " });
        renderer.value(&builder.block(block, 0)?, 0);
    }
    renderer.newline(base);
    renderer.text("]");
    Ok(renderer.out)
}

fn blocks_wider_than(builder: &Builder, doc: &Pandoc, columns: usize) -> Result<bool, TooDeep> {
    let mut table = Vec::new();
    let mut width = 1;
    for block in &doc.blocks {
        table.clear();
        width += measure(&builder.block(block, 0)?, &mut table) + 3;
        if width > columns {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ribbon_length_rounds_half_to_even() {
        assert_eq!(ribbon_length(72), 60);
        assert_eq!(ribbon_length(80), 67);
        assert_eq!(ribbon_length(100), 83);
        assert_eq!(ribbon_length(20), 17);
        assert_eq!(ribbon_length(1), 1);
    }

    #[test]
    fn ribbon_length_uses_single_precision() {
        // From `pandoc -f json -t native --columns N`: at 33 a 28-character line breaks.
        assert_eq!(ribbon_length(9), 7);
        assert_eq!(ribbon_length(33), 27);
        assert_eq!(ribbon_length(69), 57);
        assert_eq!(ribbon_length(153), 127);
        assert_eq!(ribbon_length(34), 28);
    }
}

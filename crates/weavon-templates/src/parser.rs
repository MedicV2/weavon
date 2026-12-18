//! The template parser (`Text.DocTemplates.Parser`). It follows the Parsec
//! rules for consumed input, backtracking and error merging, so that an
//! error has the same text as in Pandoc.

use std::rc::Rc;
use std::sync::Arc;
use weavon_ast::slicing::SliceExt as _;

use weavon_layout::{literal, space};

use crate::categories::is_letter;
use crate::parsec::{Msg, PErr, Pos};
use crate::render::Node;
use weavon_ast::json::{show_char, show_string};

mod grammar;

/// A Parsec reply: `Ok((value, consumed, error))` or
/// `Err((consumed, error))`.
type R<T> = Result<(T, bool, PErr), (bool, PErr)>;

/// The largest block width of a pipe. A larger width gives this width.
pub(crate) const MAX_BLOCK_WIDTH: usize = 100_000;

/// The deepest partial nesting before `doctemplates` inserts `(loop)`.
const MAX_PARTIAL_NESTING: usize = 50;

/// The largest total number of partial loads permitted while compiling one
/// template, preventing exponential blowup in branching self-referential partials.
const MAX_PARTIAL_LOADS: usize = 10_000;

const MAX_OPEN_NESTS: usize = 1_000;

const RESERVED: [&str; 8] = [
    "if", "else", "endif", "elseif", "for", "endfor", "sep", "it",
];

/// An error that stops the parse at once.
enum Fatal {
    Load,
    TooDeep,
}

#[derive(Clone)]
struct UserState {
    template_path: Rc<str>,
    partial_nesting: usize,
    breaking_spaces: bool,
    first_nonspace: Pos,
    nested_col: Option<u32>,
    inside_directive: bool,
}

#[derive(Clone)]
struct Snapshot {
    input: Rc<[char]>,
    idx: usize,
    pos: Pos,
    st: UserState,
}

#[derive(Clone, Copy)]
enum Closer {
    Dollar,
    Brace,
}

/// Accumulates the consumed flag and the error of a sequence, as Parsec's
/// bind does.
struct Acc {
    consumed: bool,
    err: PErr,
}

impl Acc {
    fn new(pos: &Pos) -> Acc {
        Acc {
            consumed: false,
            err: PErr::unknown(*pos),
        }
    }

    #[inline(never)]
    fn absorb(&mut self, consumed: bool, err: PErr) {
        let old = std::mem::replace(&mut self.err, PErr::unknown(err.pos));
        self.err = if consumed { err } else { old.merge_bind(err) };
        self.consumed |= consumed;
    }

    #[cold]
    #[inline(never)]
    fn fail(&mut self, consumed: bool, err: PErr) -> (bool, PErr) {
        self.absorb(consumed, err);
        (self.consumed, self.err.clone())
    }

    fn step<T>(&mut self, reply: R<T>) -> Result<T, (bool, PErr)> {
        match reply {
            Ok((value, consumed, err)) => {
                self.absorb(consumed, err);
                Ok(value)
            }
            Err((consumed, err)) => Err(self.fail(consumed, err)),
        }
    }

    fn ok<T>(self, value: T) -> R<T> {
        Ok((value, self.consumed, self.err))
    }
}

/// Haskell `isSpace`.
fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t'..='\r'
            | ' '
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
    )
}

fn is_spacy(c: char) -> bool {
    matches!(c, ' ' | '\n' | '\r' | '\t')
}

/// `toBreakable`: each run of spaces becomes a breakable space.
fn to_breakable(cs: &[char]) -> Node {
    let mut nodes = Vec::new();
    let mut rest = cs;
    while let Some(&first) = rest.first() {
        let spacy = is_spacy(first);
        let end = rest
            .iter()
            .position(|&c| is_spacy(c) != spacy)
            .unwrap_or(rest.len());
        let (run, tail) = rest.split_at(end);
        nodes.push(Node::Literal(if spacy {
            space()
        } else {
            literal(run.iter().collect::<String>())
        }));
        rest = tail;
    }
    Node::concat(nodes)
}

fn take_extension(path: &str) -> &str {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.rfind('.').map_or("", |i| file.at(i..))
}

fn split_file_name(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(i) => (path.at(..=i), path.at(i + 1..)),
        None => ("", path),
    }
}

fn combine_always(dir: &str, file: &str) -> String {
    if dir.is_empty() {
        file.to_owned()
    } else if file.is_empty() || dir.ends_with('/') {
        weavon_ast::join_text!(dir, file)
    } else {
        weavon_ast::join_text!(dir, "/", file)
    }
}

/// The partial path of `doctemplates`: the partial name in the directory
/// of the template, with the extension of the template when the name has
/// none.
pub(crate) fn partial_path(template_path: &str, name: &str) -> String {
    let (dir, file) = split_file_name(template_path);
    if take_extension(name).is_empty() {
        combine_always(dir, &format!("{name}{}", take_extension(file)))
    } else if name.starts_with('/') {
        name.to_owned()
    } else {
        combine_always(dir, name)
    }
}

fn merge_option(first: Option<PErr>, second: PErr) -> PErr {
    match first {
        Some(e) => e.merge(second),
        None => second,
    }
}

struct Parser<'a> {
    input: Rc<[char]>,
    idx: usize,
    pos: Pos,
    st: UserState,
    load: &'a mut dyn FnMut(&str) -> Option<String>,
    fatal: Option<Fatal>,
    depth: usize,
    max_depth: usize,
    open_nests: usize,
    /// Parsed partials that did not load another partial.
    partials: Vec<PartialEntry>,
    partial_loads: usize,
    names: Vec<String>,
}

type PartialEntry = (PartialKey, (Arc<Node>, bool, PErr));

/// The path, text and parser state that determine a partial parse.
#[derive(PartialEq, Eq)]
struct PartialKey {
    path: String,
    text: String,
    nesting: usize,
    depth: usize,
    open_nests: usize,
    breaking_spaces: bool,
    inside_directive: bool,
}

pub(crate) enum Error {
    Syntax(String),
    Load,
    TooDeep,
}

pub(crate) fn compile(
    path: &str,
    source: &str,
    max_depth: usize,
    load: &mut dyn FnMut(&str) -> Option<String>,
) -> Result<Node, Error> {
    let name: Rc<str> = Rc::from(path);
    let pos = Pos::initial(0);
    let mut parser = Parser {
        input: source.chars().collect(),
        idx: 0,
        pos,
        st: UserState {
            template_path: name,
            partial_nesting: 1,
            breaking_spaces: false,
            first_nonspace: pos,
            nested_col: None,
            inside_directive: false,
        },
        load,
        fatal: None,
        depth: 0,
        max_depth,
        open_nests: 0,
        partials: Vec::new(),
        partial_loads: 0,
        names: vec![path.to_owned()],
    };
    let reply = parser.template_then_eof();
    match (reply, parser.fatal.take()) {
        (_, Some(Fatal::Load)) => Err(Error::Load),
        (_, Some(Fatal::TooDeep)) => Err(Error::TooDeep),
        (Ok((node, _, _)), None) => Ok(node),
        (Err((_, err)), None) => Err(Error::Syntax(err.format(&parser.names))),
    }
}

impl Parser<'_> {
    #[inline(never)]
    fn intern_name(&mut self, name: &str) -> u16 {
        if let Some(i) = self.names.iter().position(|n| n == name) {
            return i as u16;
        }
        let idx = self.names.len().min(u16::MAX as usize) as u16;
        if (idx as usize) == self.names.len() {
            self.names.push(name.to_owned());
        }
        idx
    }

    #[inline(never)]
    fn save(&self) -> Snapshot {
        #[cfg(test)]
        crate::steps::step();
        Snapshot {
            input: self.input.clone(),
            idx: self.idx,
            pos: self.pos,
            st: self.st.clone(),
        }
    }

    #[inline(never)]
    fn restore(&mut self, snap: Snapshot) {
        self.input = snap.input;
        self.idx = snap.idx;
        self.pos = snap.pos;
        self.st = snap.st;
    }

    fn peek(&self) -> Option<char> {
        self.input.get(self.idx).copied()
    }

    fn ret<T>(&self, value: T) -> R<T> {
        Ok((value, false, PErr::unknown(self.pos)))
    }

    fn guard(&self, ok: bool) -> R<()> {
        if ok {
            self.ret(())
        } else {
            Err((false, PErr::unknown(self.pos)))
        }
    }

    fn fail<T>(&self, msg: String) -> R<T> {
        Err((false, PErr::new(self.pos, Msg::Message(msg))))
    }

    fn fatal_error<T>(&mut self, fatal: Fatal) -> R<T> {
        self.fatal = Some(fatal);
        Err((true, PErr::unknown(self.pos)))
    }

    fn catchable(&self, reply: &(bool, PErr)) -> bool {
        !reply.0 && self.fatal.is_none()
    }

    fn satisfy(&mut self, f: impl Fn(char) -> bool) -> R<char> {
        #[cfg(test)]
        crate::steps::step();
        match self.peek() {
            Some(c) if f(c) => {
                self.idx += 1;
                self.pos.advance(c);
                Ok((c, true, PErr::unknown(self.pos)))
            }
            Some(c) => Err((
                false,
                PErr::new(self.pos, Msg::SysUnExpect(show_string(&c.to_string()))),
            )),
            None => Err((false, PErr::new(self.pos, Msg::SysUnExpect(String::new())))),
        }
    }

    fn label<T>(reply: R<T>, label: &str) -> R<T> {
        match reply {
            Ok((v, false, e)) if !e.is_unknown() => Ok((v, false, e.set_expect(label))),
            Err((false, e)) => Err((false, e.set_expect(label))),
            other => other,
        }
    }

    fn char_(&mut self, c: char) -> R<char> {
        let reply = self.satisfy(|x| x == c);
        Self::label(reply, &show_string(&c.to_string()))
    }

    fn letter(&mut self) -> R<char> {
        let reply = self.satisfy(is_letter);
        Self::label(reply, "letter")
    }

    /// Parsec `string`: the error is at the start, and a mismatch after the
    /// first character is a consumed error.
    fn string(&mut self, s: &str) -> R<String> {
        #[cfg(test)]
        crate::steps::step();
        let start = self.pos;
        let error = |found: Option<char>| {
            let unexpected = found.map_or(String::new(), |c| show_string(&c.to_string()));
            PErr::new(start, Msg::SysUnExpect(unexpected)).set_expect(&show_string(s))
        };
        for (i, expected) in s.chars().enumerate() {
            match self.peek() {
                Some(c) if c == expected => {
                    self.idx += 1;
                    self.pos.advance(c);
                }
                found => return Err((i > 0, error(found))),
            }
        }
        Ok((s.to_owned(), true, PErr::unknown(self.pos)))
    }

    fn attempt<T>(&mut self, p: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        match p(self) {
            Err((true, e)) if self.fatal.is_none() => Err((false, e)),
            other => other,
        }
    }

    fn option<T>(&mut self, default: T, parse: fn(&mut Self) -> R<T>) -> R<T> {
        let start = self.save();
        match parse(self) {
            Err(fail) if self.catchable(&fail) => {
                self.restore(start);
                Ok((default, false, fail.1.merge(PErr::unknown(self.pos))))
            }
            other => other,
        }
    }

    fn skip_chars(&mut self, parse: fn(&mut Self) -> R<char>) -> R<()> {
        let mut consumed = false;
        loop {
            let start = self.save();
            match parse(self) {
                Ok((_, true, _)) => consumed = true,
                Ok((_, false, err)) => return Ok(((), consumed, err)),
                Err(fail) if self.catchable(&fail) => {
                    self.restore(start);
                    return Ok(((), consumed, fail.1));
                }
                Err((c, err)) => return Err((c || consumed, err)),
            }
        }
    }

    fn read_chars(&mut self, parse: fn(&mut Self) -> R<char>, required: bool) -> R<Vec<char>> {
        let mut chars = Vec::new();
        loop {
            let start = self.save();
            match parse(self) {
                Ok((c, true, _)) => chars.push(c),
                Ok((_, false, err)) => {
                    let consumed = !chars.is_empty();
                    return Ok((chars, consumed, err));
                }
                Err(fail) if self.catchable(&fail) => {
                    self.restore(start);
                    if required && chars.is_empty() {
                        return Err(fail);
                    }
                    let consumed = !chars.is_empty();
                    return Ok((chars, consumed, fail.1));
                }
                Err((c, err)) => return Err((c || !chars.is_empty(), err)),
            }
        }
    }

    /// `<|>` over a list of parsers, in one stack frame.
    fn choice<T>(&mut self, alternatives: &[fn(&mut Self) -> R<T>]) -> R<T> {
        let mut err: Option<PErr> = None;
        for alternative in alternatives {
            let snap = self.save();
            match alternative(self) {
                Err(fail) if self.catchable(&fail) => {
                    self.restore(snap);
                    err = Some(match err {
                        Some(e) => e.merge(fail.1),
                        None => fail.1,
                    });
                }
                Ok((v, false, e2)) => return Ok((v, false, merge_option(err, e2))),
                Err((false, e2)) => return Err((false, merge_option(err, e2))),
                other => return other,
            }
        }
        Err((false, err.unwrap_or_else(|| PErr::unknown(self.pos))))
    }

    fn look_ahead<T>(&mut self, p: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let snap = self.save();
        let value = p(self)?.0;
        let pos = snap.pos;
        self.restore(snap);
        Ok((value, false, PErr::unknown(pos)))
    }

    fn not_followed_by<T>(
        &mut self,
        p: impl FnOnce(&mut Self) -> R<T>,
        show: impl Fn(&T) -> String,
    ) -> R<()> {
        let snap = self.save();
        match p(self) {
            Ok((v, _, _)) => {
                let err = PErr::new(self.pos, Msg::UnExpect(show(&v)));
                self.restore(snap);
                Err((false, err))
            }
            Err(fail) if self.fatal.is_none() => {
                let pos = snap.pos;
                self.restore(snap);
                Ok(((), false, fail.1.merge(PErr::unknown(pos))))
            }
            Err(fail) => Err(fail),
        }
    }

    fn eof(&mut self) -> R<()> {
        let pos = self.pos;
        match self.peek() {
            Some(c) => Err((
                false,
                PErr::new(pos, Msg::UnExpect(show_char(c))).set_expect("end of input"),
            )),
            None => Ok((
                (),
                false,
                PErr::new(pos, Msg::SysUnExpect(String::new())).set_expect("end of input"),
            )),
        }
    }

    fn space_or_tab(&mut self) -> R<char> {
        self.satisfy(|c| c == ' ' || c == '\t')
    }

    fn space_or_tab_char(&mut self) -> R<char> {
        self.choice(&[|s| s.char_(' '), |s| s.char_('\t')])
    }

    fn template_then_eof(&mut self) -> R<Node> {
        let mut a = Acc::new(&self.pos);
        let node = a.step(self.p_template())?;
        a.step(self.eof())?;
        a.ok(node)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_loads_each_time_and_shares_the_parse_for_identical_text() {
        let mut loads = Vec::new();
        let mut load = |path: &str| {
            loads.push(path.to_owned());
            Some("partial".into())
        };
        let Ok(node) = compile("main.txt", "$p()$$p()$", 128, &mut load) else {
            panic!("expected the template to compile");
        };
        assert_eq!(loads, ["p.txt", "p.txt"]);
        let Node::Concat(nodes) = node else {
            panic!("expected two partials");
        };
        let [Node::Partial(_, first), Node::Partial(_, second)] = nodes.as_slice() else {
            panic!("expected two partials");
        };
        assert!(Arc::ptr_eq(first, second));
    }

    #[test]
    fn partial_paths() {
        assert_eq!(partial_path("test/foobar.txt", "bad"), "test/bad.txt");
        assert_eq!(partial_path("", "bad"), "bad");
        assert_eq!(partial_path("dir/x.txt", "a.tex"), "dir/a.tex");
        assert_eq!(partial_path("x.txt", "sub/p"), "sub/p.txt");
        assert_eq!(partial_path("dir/x", "p"), "dir/p");
        assert_eq!(partial_path("dir/x.txt", "/abs.tex"), "/abs.tex");
    }

    #[test]
    fn breakable_runs() {
        let chars: Vec<char> = "a  b ".chars().collect();
        let Node::Concat(items) = to_breakable(&chars) else {
            unreachable!("four runs give a concatenation")
        };
        assert_eq!(items.len(), 4);
        assert_eq!(to_breakable(&[]), Node::Empty);
    }

    #[test]
    fn haskell_spaces() {
        assert!(is_space('\u{b}') && is_space('\u{3000}') && is_space('\u{a0}'));
        assert!(!is_space('\u{85}') && !is_space('\u{2028}') && !is_space('a'));
    }
}

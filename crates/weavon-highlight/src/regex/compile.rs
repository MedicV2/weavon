use super::characters::{
    CC, CategorySet, CharClass, CharPred, LETTER, LL, LT, LU, NOT_PRINT, NUMBER, PUNCTUATION,
    SYMBOL, WORD, bit, category_mask, in_categories, is_space,
};
use super::{Direction, Regex};

const MAX_NESTING: usize = 64;

/// Repetition counts such as `a{1,5000}` expand to deep trees.
pub(super) const MAX_TREE_DEPTH: usize = 512;

pub(super) const MAX_TREE_NODES: usize = 100_000;

/// Repetition counts above this value are not quantifiers (the PCRE2 limit).
const MAX_REPEAT: usize = 65535;

/// Compiles a pattern. With `case_sensitive` false, literals and classes
/// ignore case. With `minimal` true, quantifiers are lazy by default and a
/// `?` suffix makes them greedy (PCRE `UNGREEDY`).
pub(crate) fn compile_expression(
    pattern: &str,
    case_sensitive: bool,
    minimal: bool,
) -> Result<Regex, String> {
    let mut parser = Parser {
        src: pattern,
        pos: 0,
        capture: 0,
        case_sensitive,
        minimal,
        nesting: 0,
    };
    let re = parser.p_alternatives(None)?;
    if parser.pos == pattern.len() {
        Ok(re)
    } else {
        Err(weavon_ast::join_text!(
            "parse error at byte position ",
            parser.pos
        ))
    }
}

/// A hard error (`Err`) stops the compilation. A soft failure (`Ok(None)`)
/// makes the parser try the next alternative, as attoparsec's `<|>` does.
type PResult<T> = Result<Option<T>, String>;

#[derive(Clone, Copy)]
struct Snapshot {
    pos: usize,
    capture: usize,
    case_sensitive: bool,
    minimal: bool,
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    capture: usize,
    case_sensitive: bool,
    minimal: bool,
    nesting: usize,
}

#[derive(Clone, Copy)]
struct Flags {
    on_i: bool,
    on_u: bool,
    off_i: bool,
    off_u: bool,
}

impl Flags {
    fn apply(self, p: &mut Parser<'_>) {
        p.case_sensitive = if self.on_i && !self.off_i {
            false
        } else {
            self.off_i || p.case_sensitive
        };
        p.minimal = if self.on_u && !self.off_u {
            true
        } else {
            !self.off_u && p.minimal
        };
    }
}

#[derive(Clone, Copy)]
enum Wrap {
    Plain,
    Capture(usize),
    Positive(Direction),
    Negative(Direction),
    Subroutine(usize),
    Possessive,
}

impl Wrap {
    fn apply(self, contents: Regex) -> Regex {
        match self {
            Wrap::Plain => contents,
            Wrap::Capture(n) => Regex::MatchCapture(n, Box::new(contents)),
            Wrap::Positive(dir) => Regex::AssertPositive(dir, Box::new(contents)),
            Wrap::Negative(dir) => Regex::AssertNegative(dir, Box::new(contents)),
            Wrap::Subroutine(n) => Regex::Subroutine(n),
            Wrap::Possessive => Regex::Possessive(Box::new(contents)),
        }
    }
}

#[derive(Clone, Copy)]
enum Quant {
    Star,
    Plus,
    Opt,
    AtLeast(usize),
    AtMost(usize),
    Between(usize, usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flavor {
    Greedy,
    Lazy,
    Possessive,
}

pub(super) fn too_large() -> String {
    weavon_ast::join_text!(
        "pattern too large: more than ",
        MAX_TREE_NODES,
        " nodes or deeper than ",
        MAX_TREE_DEPTH,
        " levels"
    )
}

fn parse_number(digits: &str) -> Option<usize> {
    digits.bytes().try_fold(0usize, |n, b| {
        n.checked_mul(10)?
            .checked_add(usize::from(b.checked_sub(b'0')?))
    })
}

/// Saturation makes an overflowing count too large to be a quantifier.
fn parse_count(digits: &str) -> Option<usize> {
    if digits.is_empty() {
        None
    } else {
        Some(parse_number(digits).unwrap_or(usize::MAX))
    }
}

/// Accepts surrogate code points. They compile to predicates that never match.
fn parse_hex_char(digits: &str) -> Option<u32> {
    if digits.is_empty() {
        return None;
    }
    digits.chars().try_fold(0u32, |n, c| {
        let v = n.checked_mul(16)?.checked_add(c.to_digit(16)?)?;
        (v <= 0x10_ffff).then_some(v)
    })
}

fn is_special(c: char) -> bool {
    matches!(
        c,
        '\\' | '?' | '*' | '+' | '[' | '%' | '(' | ')' | '|' | '.' | '$' | '^'
    )
}

fn literal(cp: u32, case_sensitive: bool) -> CharPred {
    if case_sensitive {
        CharPred::Is(cp)
    } else {
        CharPred::IsFold(cp)
    }
}

fn class(class: CharClass) -> Regex {
    Regex::MatchChar(CharPred::Class(class))
}

fn not_class(class: CharClass) -> Regex {
    Regex::MatchChar(CharPred::Not(Box::new(CharPred::Class(class))))
}

fn flatten(re: Regex) -> Vec<Regex> {
    match re {
        Regex::MatchConcat(items) => items,
        other => vec![other],
    }
}

fn append(a: Regex, b: Regex) -> Regex {
    let mut items = flatten(a);
    items.extend(flatten(b));
    Regex::MatchConcat(items)
}

pub(super) fn mconcat(parts: Vec<Regex>) -> Regex {
    if parts.is_empty() {
        return Regex::MatchNull;
    }
    let mut items: Vec<Regex> = parts.into_iter().flat_map(flatten).collect();
    items.push(Regex::MatchNull);
    Regex::MatchConcat(items)
}

fn fold_alts(alts: Vec<Regex>) -> Regex {
    let mut it = alts.into_iter().rev();
    let mut acc = it.next().unwrap_or(Regex::MatchNull);
    for x in it {
        acc = Regex::MatchAlt(Box::new(x), Box::new(acc));
    }
    acc
}

pub(super) fn children(re: &Regex) -> &[Regex] {
    match re {
        Regex::MatchConcat(items) => items,
        Regex::MatchSome(r)
        | Regex::MatchCapture(_, r)
        | Regex::AssertPositive(_, r)
        | Regex::AssertNegative(_, r)
        | Regex::Possessive(r)
        | Regex::Lazy(r) => std::slice::from_ref(r.as_ref()),
        _ => &[],
    }
}

fn measure(re: &Regex) -> (usize, usize) {
    let mut stack = vec![(re, 1usize)];
    let (mut depth, mut size) = (0, 0);
    while let Some((node, d)) = stack.pop() {
        size += 1;
        depth = depth.max(d);
        if let Regex::MatchAlt(a, b) = node {
            stack.push((a, d + 1));
            stack.push((b, d + 1));
        }
        stack.extend(children(node).iter().map(|c| (c, d + 1)));
    }
    (depth, size)
}

fn check_tree(re: &Regex) -> Result<(), String> {
    let (depth, size) = measure(re);
    if depth > MAX_TREE_DEPTH || size > MAX_TREE_NODES {
        Err(too_large())
    } else {
        Ok(())
    }
}

/// Nested optional copies of `r` keep the tree size linear in `n`.
fn at_most(n: usize, r: &Regex, lazy: bool) -> Regex {
    let mut acc = Regex::MatchNull;
    for _ in 0..n {
        let step = Box::new(append(r.clone(), acc));
        let null = Box::new(Regex::MatchNull);
        acc = if lazy {
            Regex::MatchAlt(null, step)
        } else {
            Regex::MatchAlt(step, null)
        };
    }
    acc
}

fn repeat(r: &Regex, n: usize) -> Regex {
    mconcat(vec![r.clone(); n])
}

pub(super) fn some(r: Regex) -> Regex {
    Regex::MatchSome(Box::new(r))
}

pub(super) fn alt(a: Regex, b: Regex) -> Regex {
    Regex::MatchAlt(Box::new(a), Box::new(b))
}

fn star(r: Regex, lazy: bool) -> Regex {
    if lazy {
        alt(Regex::MatchNull, Regex::Lazy(Box::new(some(r))))
    } else {
        alt(some(r), Regex::MatchNull)
    }
}

fn build_quantified(q: Quant, flavor: Flavor, r: Regex) -> Result<Regex, String> {
    let (depth, size) = measure(&r);
    let (copies, nesting) = match q {
        Quant::Star | Quant::Plus | Quant::Opt => (1, 1),
        Quant::AtLeast(n) => (n.saturating_add(1), 1),
        Quant::AtMost(n) => (n, n),
        Quant::Between(m, n) => (n, n - m),
    };
    let est_size = size
        .saturating_add(2)
        .saturating_mul(copies.max(1))
        .saturating_add(4);
    let est_depth = depth
        .saturating_add(nesting.saturating_mul(2))
        .saturating_add(3);
    if est_size > MAX_TREE_NODES || est_depth > MAX_TREE_DEPTH {
        return Err(too_large());
    }
    let lazy = flavor == Flavor::Lazy;
    let built = match q {
        Quant::Star => star(r, lazy),
        Quant::Plus if lazy => Regex::Lazy(Box::new(some(r))),
        Quant::Plus => some(r),
        Quant::Opt if lazy => alt(Regex::MatchNull, r),
        Quant::Opt => alt(r, Regex::MatchNull),
        Quant::AtLeast(n) => append(repeat(&r, n), star(r, lazy)),
        Quant::AtMost(n) | Quant::Between(0, n) => at_most(n, &r, lazy),
        Quant::Between(m, n) => append(repeat(&r, m), at_most(n - m, &r, lazy)),
    };
    Ok(if flavor == Flavor::Possessive {
        Regex::Possessive(Box::new(built))
    } else {
        built
    })
}

impl<'a> Parser<'a> {
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            pos: self.pos,
            capture: self.capture,
            case_sensitive: self.case_sensitive,
            minimal: self.minimal,
        }
    }

    fn restore(&mut self, s: Snapshot) {
        self.pos = s.pos;
        self.capture = s.capture;
        self.case_sensitive = s.case_sensitive;
        self.minimal = s.minimal;
    }

    /// Runs `f`; on a soft failure, restores the position and the state.
    fn attempt<T>(&mut self, f: impl FnOnce(&mut Self) -> PResult<T>) -> PResult<T> {
        let s = self.snapshot();
        let r = f(self)?;
        if r.is_none() {
            self.restore(s);
        }
        Ok(r)
    }

    fn attempt_opt<T>(&mut self, f: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        let s = self.snapshot();
        let r = f(self);
        if r.is_none() {
            self.restore(s);
        }
        r
    }

    fn rest(&self) -> &'a str {
        self.src.get(self.pos..).unwrap_or("")
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn next_char(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += c.len_utf8();
            true
        } else {
            false
        }
    }

    fn eat_str(&mut self, s: &str) -> bool {
        if self.rest().starts_with(s) {
            self.pos += s.len();
            true
        } else {
            false
        }
    }

    fn take_while(&mut self, f: impl Fn(char) -> bool) -> &'a str {
        let rest = self.rest();
        let n = rest.find(|c: char| !f(c)).unwrap_or(rest.len());
        self.pos += n;
        rest.get(..n).unwrap_or("")
    }

    fn digits1(&mut self) -> Option<&'a str> {
        let d = self.take_while(|c| c.is_ascii_digit());
        (!d.is_empty()).then_some(d)
    }

    fn take_chars(&mut self, n: usize) -> Option<&'a str> {
        let rest = self.rest();
        let mut end = 0;
        for _ in 0..n {
            end += rest.get(end..)?.chars().next()?.len_utf8();
        }
        self.pos += end;
        rest.get(..end)
    }

    /// In a branch reset group (`(?|...)`), each branch starts numbering at `reset_to`.
    fn p_alternatives(&mut self, reset_to: Option<usize>) -> Result<Regex, String> {
        let mut alts = vec![self.p_alt_part_or_null()?];
        let mut highest = self.capture;
        while self.eat('|') {
            if alts.len() >= MAX_TREE_DEPTH {
                return Err(too_large());
            }
            if let Some(n) = reset_to {
                self.capture = n;
            }
            alts.push(self.p_alt_part_or_null()?);
            highest = highest.max(self.capture);
        }
        if reset_to.is_some() {
            self.capture = highest;
        }
        let re = fold_alts(alts);
        check_tree(&re)?;
        Ok(re)
    }

    fn p_alt_part_or_null(&mut self) -> Result<Regex, String> {
        Ok(self.attempt(Self::p_alt_part)?.unwrap_or(Regex::MatchNull))
    }

    fn p_alt_part(&mut self) -> PResult<Regex> {
        let mut parts = Vec::new();
        let mut size = 0usize;
        while let Some(part) = self.attempt(Self::p_regex_part)? {
            size = size.saturating_add(measure(&part).1);
            if size > MAX_TREE_NODES {
                return Err(too_large());
            }
            parts.push(part);
        }
        Ok((!parts.is_empty()).then(|| mconcat(parts)))
    }

    fn p_regex_part(&mut self) -> PResult<Regex> {
        let atom = match self.attempt(|p| Ok(p.p_regex_char()))? {
            Some(a) => a,
            None => match self.attempt(Self::p_parenthesized)? {
                Some(a) => a,
                None => return Ok(None),
            },
        };
        self.p_suffix(atom).map(Some)
    }

    fn p_parenthesized(&mut self) -> PResult<Regex> {
        if !self.eat('(') {
            return Ok(None);
        }
        if self.nesting >= MAX_NESTING {
            return Err(weavon_ast::join_text!(
                "pattern nests deeper than ",
                MAX_NESTING,
                " groups"
            ));
        }
        self.nesting += 1;
        let r = self.p_group_body();
        self.nesting -= 1;
        r
    }

    fn p_group_body(&mut self) -> PResult<Regex> {
        if let Some(r) = self.attempt(|p| Ok(p.p_inline_modifiers()))? {
            return Ok(Some(r));
        }
        let reset = self.eat_str("?|");
        let (wrap, flags) = if reset {
            (Wrap::Plain, None)
        } else {
            match self.attempt_opt(|p| {
                if p.eat('?') {
                    p.p_group_modifiers()
                } else {
                    None
                }
            }) {
                Some(x) => x,
                None => {
                    self.capture += 1;
                    (Wrap::Capture(self.capture), None)
                }
            }
        };
        let current = self.capture;
        let (old_case, old_minimal) = (self.case_sensitive, self.minimal);
        if let Some(f) = flags {
            f.apply(self);
        }
        let contents = self.p_alternatives(reset.then_some(current))?;
        if !self.eat(')') {
            return Ok(None);
        }
        self.case_sensitive = old_case;
        self.minimal = old_minimal;
        Ok(Some(wrap.apply(contents)))
    }

    /// `(?i)` without a colon: the flags hold to the end of the enclosing
    /// group, whose closing parenthesis restores them.
    fn p_inline_modifiers(&mut self) -> Option<Regex> {
        if !self.eat('?') {
            return None;
        }
        let flags = self.p_regex_modifier();
        if !self.eat(')') {
            return None;
        }
        flags.apply(self);
        Some(Regex::MatchNull)
    }

    fn p_group_modifiers(&mut self) -> Option<(Wrap, Option<Flags>)> {
        if let Some(f) = self.attempt_opt(|p| {
            let f = p.p_regex_modifier();
            p.eat(':').then_some(f)
        }) {
            return Some((Wrap::Plain, Some(f)));
        }
        if let Some(w) = self.attempt_opt(|p| {
            let dir = if p.eat('<') {
                Direction::Backward
            } else {
                Direction::Forward
            };
            if p.eat('=') {
                Some(Wrap::Positive(dir))
            } else if p.eat('!') {
                Some(Wrap::Negative(dir))
            } else {
                None
            }
        }) {
            return Some((w, None));
        }
        if let Some(n) = self.attempt_opt(|p| p.digits1().and_then(parse_number)) {
            return Some((Wrap::Subroutine(n), None));
        }
        if self.eat('R') {
            return Some((Wrap::Subroutine(0), None));
        }
        if self.eat('>') {
            return Some((Wrap::Possessive, None));
        }
        None
    }

    /// The flags `i` and `U` change the matching; `m` and `s` are accepted
    /// and do nothing, because the input is one line.
    fn p_regex_modifier(&mut self) -> Flags {
        let ons = self.take_while(|c| "imsU".contains(c));
        let offs = if self.eat('-') {
            self.take_while(|c| "imnsxU".contains(c))
        } else {
            ""
        };
        Flags {
            on_i: ons.contains('i'),
            on_u: ons.contains('U'),
            off_i: offs.contains('i'),
            off_u: offs.contains('U'),
        }
    }

    /// A quantifier after an anchor stays unconsumed, which then gives a
    /// parse error, as in PCRE.
    fn p_suffix(&mut self, atom: Regex) -> Result<Regex, String> {
        if matches!(
            atom,
            Regex::AssertBeginning | Regex::AssertEnd | Regex::AssertWordBoundary
        ) {
            return Ok(atom);
        }
        let start = self.snapshot();
        let Some(q) = self.p_quantifier() else {
            self.restore(start);
            return Ok(atom);
        };
        let flavor = if self.eat('+') {
            Flavor::Possessive
        } else if self.eat('?') == self.minimal {
            Flavor::Greedy
        } else {
            Flavor::Lazy
        };
        build_quantified(q, flavor, atom)
    }

    fn p_quantifier(&mut self) -> Option<Quant> {
        match self.next_char()? {
            '*' => Some(Quant::Star),
            '+' => Some(Quant::Plus),
            '?' => Some(Quant::Opt),
            '{' => {
                let min = parse_count(self.take_while(|c| c.is_ascii_digit()));
                let max = if self.eat(',') {
                    parse_count(self.take_while(|c| c.is_ascii_digit()))
                } else {
                    min
                };
                if !self.eat('}') {
                    return None;
                }
                if min.is_some_and(|n| n > MAX_REPEAT) || max.is_some_and(|n| n > MAX_REPEAT) {
                    return None;
                }
                match (min, max) {
                    (None, None) => None,
                    (Some(n), None) => Some(Quant::AtLeast(n)),
                    (None, Some(n)) => Some(Quant::AtMost(n)),
                    (Some(m), Some(n)) if m > n => None,
                    (Some(m), Some(n)) => Some(Quant::Between(m, n)),
                }
            }
            _ => None,
        }
    }

    fn p_regex_char(&mut self) -> Option<Regex> {
        let w = self.next_char()?;
        let cs = self.case_sensitive;
        match w {
            '.' => Some(Regex::MatchAnyChar),
            '%' => Some(
                self.attempt_opt(|p| p.digits1().and_then(parse_number))
                    .map_or(Regex::MatchChar(CharPred::is('%')), Regex::MatchDynamic),
            ),
            '\\' => self.p_regex_escaped_char(cs),
            '$' => Some(Regex::AssertEnd),
            '^' => Some(Regex::AssertBeginning),
            '[' => self.p_char_class(cs),
            // A `{` that starts a valid quantifier has nothing to repeat.
            '{' => match self.attempt_opt(Self::p_quantifier_shape) {
                Some(()) => None,
                None => Some(Regex::MatchChar(CharPred::is('{'))),
            },
            _ if is_special(w) => None,
            _ => Some(Regex::MatchChar(literal(w as u32, cs))),
        }
    }

    /// `{m}`, `{m,}`, `{m,n}` or `{,n}`, after the `{`.
    fn p_quantifier_shape(&mut self) -> Option<()> {
        if self.digits1().is_some() {
            if self.eat(',') {
                self.take_while(|c| c.is_ascii_digit());
            }
        } else if self.eat(',') {
            self.digits1()?;
        } else {
            return None;
        }
        self.eat('}').then_some(())
    }

    fn p_regex_escaped_char(&mut self, cs: bool) -> Option<Regex> {
        let c = self.next_char()?;
        if let Some(r) = self.attempt_opt(|p| p.p_escape_special(c, cs)) {
            return Some(r);
        }
        Some(Regex::MatchChar(literal(self.p_escaped(c)?, cs)))
    }

    fn p_escape_special(&mut self, c: char, cs: bool) -> Option<Regex> {
        match c {
            'b' => Some(Regex::AssertWordBoundary),
            'B' => Some(Regex::AssertNegative(
                Direction::Forward,
                Box::new(Regex::AssertWordBoundary),
            )),
            'G' | 'A' => Some(Regex::AssertBeginning),
            '{' => {
                let digits = self.digits1()?;
                if !self.eat('}') {
                    return None;
                }
                Some(Regex::MatchCaptured(parse_number(digits)?, cs))
            }
            'g' => {
                let digits = self
                    .attempt_opt(|p| {
                        if !p.eat('{') {
                            return None;
                        }
                        let d = p.digits1()?;
                        p.eat('}').then_some(d)
                    })
                    .or_else(|| self.digits1())?;
                Some(Regex::MatchCaptured(parse_number(digits)?, cs))
            }
            'd' => Some(class(CharClass::Digit)),
            'D' => Some(not_class(CharClass::Digit)),
            's' => Some(class(CharClass::Space)),
            'S' => Some(not_class(CharClass::Space)),
            'h' => Some(class(CharClass::HorizSpace)),
            'H' => Some(not_class(CharClass::HorizSpace)),
            'w' => Some(class(CharClass::Categories(CategorySet(WORD)))),
            'W' => Some(not_class(CharClass::Categories(CategorySet(WORD)))),
            'p' => Some(Regex::MatchChar(self.p_unicode_class()?)),
            'P' => Some(Regex::MatchChar(CharPred::Not(Box::new(
                self.p_unicode_class()?,
            )))),
            // `\0` is an octal escape, not a back-reference.
            '1'..='9' => Some(Regex::MatchCaptured(c.to_digit(10)? as usize, cs)),
            _ => None,
        }
    }

    fn p_escaped(&mut self, c: char) -> Option<u32> {
        match c {
            '\\' => Some(0x5c),
            'a' => Some(0x07),
            'b' => Some(0x08),
            'f' => Some(0x0c),
            'n' => Some(0x0a),
            'r' => Some(0x0d),
            't' => Some(0x09),
            'v' => Some(0x0b),
            '0' => Some(self.octal_digits(0)),
            '1'..='7' => Some(self.octal_digits(c.to_digit(8)?)),
            'z' => {
                let digits = self.take_chars(4)?;
                parse_hex_char(digits)
            }
            'x' => {
                let digits = self
                    .attempt_opt(|p| {
                        if !p.eat('{') {
                            return None;
                        }
                        let d = p.take_while(|c| c != '}');
                        p.eat('}').then_some(d)
                    })
                    .or_else(|| self.take_chars(2))?;
                parse_hex_char(digits)
            }
            _ if in_categories(c, PUNCTUATION | SYMBOL) || is_space(c) => Some(c as u32),
            _ => None,
        }
    }

    fn octal_digits(&mut self, init: u32) -> u32 {
        let mut value = init;
        for _ in 0..2 {
            match self.peek().and_then(|c| c.to_digit(8)) {
                Some(d) => {
                    self.pos += 1;
                    value = value * 8 + d;
                }
                None => break,
            }
        }
        value
    }

    fn p_char_class(&mut self, cs: bool) -> Option<Regex> {
        let negated = self.eat('^');
        let mut items = Vec::new();
        // A `]` in first position is a literal, or the start of a range.
        if self.eat(']') {
            let item = self
                .attempt_opt(|p| {
                    if !p.eat('-') {
                        return None;
                    }
                    p.class_char().map(|d| CharPred::Range(']' as u32, d))
                })
                .unwrap_or(CharPred::is(']'));
            items.push(item);
        }
        while let Some(item) = self.class_item() {
            items.push(item);
        }
        if !self.eat(']') {
            return None;
        }
        let set = CharPred::Set { items, fold: !cs };
        Some(Regex::MatchChar(if negated {
            CharPred::Not(Box::new(set))
        } else {
            set
        }))
    }

    fn class_item(&mut self) -> Option<CharPred> {
        if let Some(p) = self.attempt_opt(Self::class_quoted) {
            return Some(p);
        }
        if let Some(p) = self.attempt_opt(Self::class_escape) {
            return Some(p);
        }
        if let Some(p) = self.attempt_opt(Self::class_posix) {
            return Some(p);
        }
        if let Some(p) = self.attempt_opt(Self::class_range) {
            return Some(p);
        }
        if let Some(p) = self.attempt_opt(|p| {
            if !p.eat_str("\\p") {
                return None;
            }
            p.p_unicode_class()
        }) {
            return Some(p);
        }
        self.attempt_opt(|p| {
            if !p.eat_str("\\P") {
                return None;
            }
            p.p_unicode_class().map(|u| CharPred::Not(Box::new(u)))
        })
    }

    fn class_quoted(&mut self) -> Option<CharPred> {
        if !self.eat_str("\\Q") {
            return None;
        }
        let rest = self.rest();
        let end = rest.find("\\E")?;
        let mut chars: Vec<u32> = rest.get(..end)?.chars().map(|c| c as u32).collect();
        weavon_ast::SortCold::sort_cold(chars.as_mut_slice());
        chars.dedup();
        self.pos += end + 2;
        Some(CharPred::AnyOf(chars))
    }

    fn class_escape(&mut self) -> Option<CharPred> {
        if !self.eat('\\') {
            return None;
        }
        let word = CharClass::Categories(CategorySet(WORD));
        let (cls, negated) = match self.next_char()? {
            'd' => (CharClass::Digit, false),
            'D' => (CharClass::Digit, true),
            's' => (CharClass::Space, false),
            'S' => (CharClass::Space, true),
            'h' => (CharClass::HorizSpace, false),
            'H' => (CharClass::HorizSpace, true),
            'w' => (word, false),
            'W' => (word, true),
            _ => return None,
        };
        let p = CharPred::Class(cls);
        Some(if negated {
            CharPred::Not(Box::new(p))
        } else {
            p
        })
    }

    fn class_posix(&mut self) -> Option<CharPred> {
        if !self.eat_str("[:") {
            return None;
        }
        let negated = self.eat('^');
        let cats = |mask| CharClass::Categories(CategorySet(mask));
        let table = [
            ("alnum", cats(LETTER | NUMBER)),
            ("alpha", cats(LETTER)),
            ("ascii", CharClass::Ascii),
            ("blank", CharClass::Blank),
            ("cntrl", cats(bit(CC))),
            ("digit", CharClass::Digit),
            ("graph", CharClass::Graph),
            ("lower", cats(bit(LL))),
            ("upper", cats(bit(LU) | bit(LT))),
            ("print", cats(!NOT_PRINT & 0x3fff_ffff)),
            ("punct", cats(PUNCTUATION)),
            ("space", CharClass::Space),
            ("word", cats(WORD)),
            ("xdigit", CharClass::HexDigit),
        ];
        let cls = table
            .iter()
            .find(|(name, _)| self.eat_str(name))
            .map(|(_, cls)| *cls)?;
        if !self.eat_str(":]") {
            return None;
        }
        let p = CharPred::Class(cls);
        Some(if negated {
            CharPred::Not(Box::new(p))
        } else {
            p
        })
    }

    fn class_range(&mut self) -> Option<CharPred> {
        let c = self.class_char()?;
        Some(
            self.attempt_opt(|p| {
                if !p.eat('-') {
                    return None;
                }
                p.class_char().map(|d| CharPred::Range(c, d))
            })
            .unwrap_or(CharPred::Is(c)),
        )
    }

    fn class_char(&mut self) -> Option<u32> {
        if let Some(d) = self.attempt_opt(|p| {
            if !p.eat('\\') {
                return None;
            }
            let c = p.next_char()?;
            p.p_escaped(c)
        }) {
            return Some(d);
        }
        let c = self.peek()?;
        if c == '\\' || c == ']' {
            return None;
        }
        self.pos += c.len_utf8();
        Some(c as u32)
    }

    /// `{Lu}`, `{^Lu}` or `L`, after `\p`. An unknown name matches nothing.
    fn p_unicode_class(&mut self) -> Option<CharPred> {
        let braced = self.attempt_opt(|p| {
            if !p.eat('{') {
                return None;
            }
            let negated = p.eat('^');
            let name = p.take_while(|c| c != '}');
            p.eat('}').then_some((negated, name))
        });
        let (negated, name) = match braced {
            Some(x) => x,
            None => {
                let start = self.pos;
                let c = self.peek()?;
                if !in_categories(c, LETTER) {
                    return None;
                }
                self.pos += c.len_utf8();
                (false, self.src.get(start..self.pos)?)
            }
        };
        let p = CharPred::Class(CharClass::Categories(CategorySet(category_mask(name))));
        Some(if negated {
            CharPred::Not(Box::new(p))
        } else {
            p
        })
    }
}

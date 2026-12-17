use std::ops::Range;

const MAX_PATTERN_CHARS: usize = 1024;
const MAX_PROGRAM: usize = 4096;
const MAX_REPEAT: u32 = 256;
const MAX_NESTING: usize = 32;
const MAX_FINDS: usize = 4096;

/// A JSON Schema `pattern`: the part of ECMA-262 regular expressions that
/// has no backreference and no lookaround.
#[derive(Debug, Clone)]
pub(super) struct Pattern {
    program: Vec<Inst>,
    unanchored: Vec<Inst>,
}

#[derive(Debug, Clone)]
enum Inst {
    Char(char),
    Any,
    Class(Class),
    Split(usize, usize),
    Jump(usize),
    Start,
    End,
    Boundary(bool),
    Match,
}

#[derive(Debug, Clone)]
struct Class {
    ranges: Vec<(char, char)>,
    negated: bool,
}

impl Class {
    fn holds(&self, c: char) -> bool {
        self.ranges
            .iter()
            .any(|&(low, high)| (low..=high).contains(&c))
            != self.negated
    }
}

#[derive(Debug, Clone)]
enum Node {
    Char(char),
    Any,
    Class(Class),
    Start,
    End,
    Boundary(bool),
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat {
        node: Box<Node>,
        min: u32,
        max: Option<u32>,
    },
}

impl Pattern {
    pub(super) fn parse(source: &str) -> Result<Self, &'static str> {
        if source.chars().count() > MAX_PATTERN_CHARS {
            return Err("the pattern is longer than 1024 characters");
        }
        let chars: Vec<char> = source.chars().collect();
        let mut parser = Parser {
            chars: &chars,
            at: 0,
            depth: 0,
        };
        let node = parser.alternation()?;
        if parser.at != chars.len() {
            return Err("the pattern has an unmatched `)`");
        }
        let unanchored = strip_anchors(node.clone());
        Ok(Pattern {
            program: compile(&node)?,
            unanchored: compile(&unanchored)?,
        })
    }

    /// Returns `true` when `text` holds a match, as ECMA-262 `test` does.
    pub(super) fn is_match(&self, text: &str) -> bool {
        find(&self.program, text, 0).is_some()
    }

    pub(super) fn find_words(&self, text: &str) -> Vec<Range<usize>> {
        let mut found = Vec::new();
        let mut from = 0;
        for _ in 0..MAX_FINDS {
            let Some(range) = find(&self.unanchored, text, from) else {
                break;
            };
            let next = text[range.start..]
                .chars()
                .next()
                .map_or(text.len(), |c| range.start + c.len_utf8());
            let alone = !text[..range.start].ends_with(char::is_alphanumeric)
                && !text[range.end..].starts_with(char::is_alphanumeric);
            if alone && !range.is_empty() && self.is_match(&text[range.clone()]) {
                from = range.end;
                found.push(range);
            } else {
                from = next;
            }
            if from >= text.len() {
                break;
            }
        }
        found
    }
}

fn strip_anchors(node: Node) -> Node {
    match node {
        Node::Concat(mut nodes) => {
            if matches!(nodes.first(), Some(Node::Start)) {
                nodes.remove(0);
            }
            if matches!(nodes.last(), Some(Node::End)) {
                nodes.pop();
            }
            Node::Concat(nodes)
        }
        Node::Start | Node::End => Node::Concat(Vec::new()),
        other => other,
    }
}

struct Parser<'a> {
    chars: &'a [char],
    at: usize,
    depth: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek();
        self.at += usize::from(c.is_some());
        c
    }

    fn alternation(&mut self) -> Result<Node, &'static str> {
        self.depth += 1;
        if self.depth > MAX_NESTING {
            return Err("the pattern nests more than 32 groups");
        }
        let mut branches = vec![self.sequence()?];
        while self.peek() == Some('|') {
            self.at += 1;
            branches.push(self.sequence()?);
        }
        self.depth -= 1;
        Ok(if branches.len() == 1 {
            branches.remove(0)
        } else {
            Node::Alt(branches)
        })
    }

    fn sequence(&mut self) -> Result<Node, &'static str> {
        let mut nodes = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let atom = self.atom()?;
            nodes.push(self.quantified(atom)?);
        }
        Ok(Node::Concat(nodes))
    }

    fn atom(&mut self) -> Result<Node, &'static str> {
        match self.next() {
            Some('(') => {
                if self.peek() == Some('?') {
                    self.at += 1;
                    if self.next() != Some(':') {
                        return Err("the pattern has a lookaround or a named group");
                    }
                }
                let inner = self.alternation()?;
                if self.next() != Some(')') {
                    return Err("the pattern has an unclosed `(`");
                }
                Ok(inner)
            }
            Some('[') => self.class(),
            Some('\\') => self.escape(false),
            Some('.') => Ok(Node::Any),
            Some('^') => Ok(Node::Start),
            Some('$') => Ok(Node::End),
            Some('*' | '+' | '?' | '{') => {
                Err("the pattern has a quantifier with nothing to repeat")
            }
            Some(c) => Ok(Node::Char(c)),
            None => Err("the pattern ends early"),
        }
    }

    fn quantified(&mut self, atom: Node) -> Result<Node, &'static str> {
        let (min, max) = match self.peek() {
            Some('*') => (0, None),
            Some('+') => (1, None),
            Some('?') => (0, Some(1)),
            Some('{') => {
                self.at += 1;
                let min = self.number()?;
                let max = if self.peek() == Some(',') {
                    self.at += 1;
                    if self.peek() == Some('}') {
                        None
                    } else {
                        Some(self.number()?)
                    }
                } else {
                    Some(min)
                };
                if self.peek() != Some('}') || max.is_some_and(|max| max < min) {
                    return Err("the pattern has a quantifier that is not valid");
                }
                (min, max)
            }
            _ => return Ok(atom),
        };
        self.at += 1;
        if self.peek() == Some('?') {
            self.at += 1;
        }
        if matches!(atom, Node::Start | Node::End | Node::Boundary(_)) {
            return Err("the pattern repeats an assertion");
        }
        Ok(Node::Repeat {
            node: Box::new(atom),
            min,
            max,
        })
    }

    fn number(&mut self) -> Result<u32, &'static str> {
        let start = self.at;
        let mut value = 0u32;
        while let Some(digit) = self.peek().and_then(|c| c.to_digit(10)) {
            value = value.saturating_mul(10).saturating_add(digit);
            self.at += 1;
        }
        if self.at == start || value > MAX_REPEAT {
            return Err("the pattern has a repeat count that is not valid or above 256");
        }
        Ok(value)
    }

    fn class(&mut self) -> Result<Node, &'static str> {
        let negated = self.peek() == Some('^');
        self.at += usize::from(negated);
        let mut ranges = Vec::new();
        let mut first = true;
        loop {
            let low = match self.next() {
                None => return Err("the pattern has an unclosed `[`"),
                Some(']') if !first => break,
                Some('\\') => match self.escape(true)? {
                    Node::Char(c) => c,
                    Node::Class(class) if !class.negated => {
                        ranges.extend(class.ranges);
                        first = false;
                        continue;
                    }
                    _ => return Err("the pattern has a negated class inside a class"),
                },
                Some(c) => c,
            };
            first = false;
            let high = if self.peek() == Some('-') && self.chars.get(self.at + 1) != Some(&']') {
                self.at += 1;
                match self.next() {
                    Some('\\') => match self.escape(true)? {
                        Node::Char(c) => c,
                        _ => return Err("the pattern has a class range that is not valid"),
                    },
                    Some(c) => c,
                    None => return Err("the pattern has an unclosed `[`"),
                }
            } else {
                low
            };
            if high < low {
                return Err("the pattern has a class range out of order");
            }
            ranges.push((low, high));
        }
        Ok(Node::Class(Class { ranges, negated }))
    }

    fn escape(&mut self, in_class: bool) -> Result<Node, &'static str> {
        let class = |ranges: &[(char, char)], negated: bool| {
            Node::Class(Class {
                ranges: ranges.to_vec(),
                negated,
            })
        };
        const DIGIT: &[(char, char)] = &[('0', '9')];
        const WORD: &[(char, char)] = &[('0', '9'), ('A', 'Z'), ('_', '_'), ('a', 'z')];
        const SPACE: &[(char, char)] = &[
            ('\t', '\r'),
            (' ', ' '),
            ('\u{A0}', '\u{A0}'),
            ('\u{1680}', '\u{1680}'),
            ('\u{2000}', '\u{200A}'),
            ('\u{2028}', '\u{2029}'),
            ('\u{202F}', '\u{202F}'),
            ('\u{205F}', '\u{205F}'),
            ('\u{3000}', '\u{3000}'),
            ('\u{FEFF}', '\u{FEFF}'),
        ];
        Ok(match self.next() {
            Some('d') => class(DIGIT, false),
            Some('D') => class(DIGIT, true),
            Some('w') => class(WORD, false),
            Some('W') => class(WORD, true),
            Some('s') => class(SPACE, false),
            Some('S') => class(SPACE, true),
            Some('b') if in_class => Node::Char('\u{8}'),
            Some('b') => Node::Boundary(true),
            Some('B') if !in_class => Node::Boundary(false),
            Some('t') => Node::Char('\t'),
            Some('n') => Node::Char('\n'),
            Some('r') => Node::Char('\r'),
            Some('f') => Node::Char('\u{C}'),
            Some('v') => Node::Char('\u{B}'),
            Some('0') => Node::Char('\0'),
            Some('x') => Node::Char(self.hex(2)?),
            Some('u') => Node::Char(self.hex(4)?),
            Some(c) if c.is_ascii_digit() => {
                return Err("the pattern has a backreference");
            }
            Some(c) if !c.is_alphanumeric() => Node::Char(c),
            _ => return Err("the pattern has an escape that is not valid"),
        })
    }

    fn hex(&mut self, digits: usize) -> Result<char, &'static str> {
        let mut value = 0u32;
        for _ in 0..digits {
            let digit = self
                .next()
                .and_then(|c| c.to_digit(16))
                .ok_or("the pattern has a hexadecimal escape that is not valid")?;
            value = value * 16 + digit;
        }
        char::from_u32(value).ok_or("the pattern escapes a surrogate")
    }
}

fn compile(node: &Node) -> Result<Vec<Inst>, &'static str> {
    let mut program = Vec::new();
    emit(node, &mut program)?;
    program.push(Inst::Match);
    Ok(program)
}

fn push(program: &mut Vec<Inst>, inst: Inst) -> Result<usize, &'static str> {
    if program.len() >= MAX_PROGRAM {
        return Err("the pattern is too large");
    }
    program.push(inst);
    Ok(program.len() - 1)
}

fn emit(node: &Node, program: &mut Vec<Inst>) -> Result<(), &'static str> {
    match node {
        Node::Char(c) => push(program, Inst::Char(*c)).map(drop),
        Node::Any => push(program, Inst::Any).map(drop),
        Node::Class(class) => push(program, Inst::Class(class.clone())).map(drop),
        Node::Start => push(program, Inst::Start).map(drop),
        Node::End => push(program, Inst::End).map(drop),
        Node::Boundary(word) => push(program, Inst::Boundary(*word)).map(drop),
        Node::Concat(nodes) => nodes.iter().try_for_each(|node| emit(node, program)),
        Node::Alt(branches) => {
            let mut jumps = Vec::new();
            for (index, branch) in branches.iter().enumerate() {
                if index + 1 < branches.len() {
                    let split = push(program, Inst::Split(0, 0))?;
                    emit(branch, program)?;
                    jumps.push(push(program, Inst::Jump(0))?);
                    program[split] = Inst::Split(split + 1, program.len());
                } else {
                    emit(branch, program)?;
                }
            }
            let end = program.len();
            for jump in jumps {
                program[jump] = Inst::Jump(end);
            }
            Ok(())
        }
        Node::Repeat { node, min, max } => {
            for _ in 0..*min {
                emit(node, program)?;
            }
            match max {
                None => {
                    let split = push(program, Inst::Split(0, 0))?;
                    emit(node, program)?;
                    push(program, Inst::Jump(split))?;
                    program[split] = Inst::Split(split + 1, program.len());
                }
                Some(max) => {
                    let mut splits = Vec::new();
                    for _ in *min..*max {
                        splits.push(push(program, Inst::Split(0, 0))?);
                        emit(node, program)?;
                    }
                    let end = program.len();
                    for split in splits {
                        program[split] = Inst::Split(split + 1, end);
                    }
                }
            }
            Ok(())
        }
    }
}

fn is_word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
}

struct Threads {
    list: Vec<(usize, usize)>,
    seen: Vec<usize>,
}

fn add(
    program: &[Inst],
    threads: &mut Threads,
    generation: usize,
    pc: usize,
    start: usize,
    around: (Option<char>, Option<char>, bool, bool),
) {
    let mut stack = vec![pc];
    while let Some(pc) = stack.pop() {
        if threads.seen[pc] == generation {
            continue;
        }
        threads.seen[pc] = generation;
        let (before, after, first, last) = around;
        match program[pc] {
            Inst::Jump(to) => stack.push(to),
            Inst::Split(a, b) => {
                stack.push(b);
                stack.push(a);
            }
            Inst::Start if first => stack.push(pc + 1),
            Inst::End if last => stack.push(pc + 1),
            Inst::Boundary(word) if (is_word(before) != is_word(after)) == word => {
                stack.push(pc + 1);
            }
            Inst::Start | Inst::End | Inst::Boundary(_) => {}
            _ => threads.list.push((pc, start)),
        }
    }
}

fn find(program: &[Inst], text: &str, from: usize) -> Option<Range<usize>> {
    let mut current = Threads {
        list: Vec::new(),
        seen: vec![usize::MAX; program.len()],
    };
    let mut next = Threads {
        list: Vec::new(),
        seen: vec![usize::MAX; program.len()],
    };
    let mut best: Option<Range<usize>> = None;
    let mut at = from;
    let mut generation = 0;
    let mut before = text[..from].chars().next_back();
    loop {
        let after = text[at..].chars().next();
        let around = (before, after, at == 0, at == text.len());
        if best.is_none() {
            add(program, &mut current, generation, 0, at, around);
        }
        if current.list.is_empty() && (best.is_some() || after.is_none()) {
            break;
        }
        generation += 1;
        for &(pc, start) in &current.list {
            if best.as_ref().is_some_and(|best| start > best.start) {
                continue;
            }
            let advance = match &program[pc] {
                Inst::Match => {
                    if best
                        .as_ref()
                        .is_none_or(|best| start < best.start || at > best.end)
                    {
                        best = Some(start..at);
                    }
                    false
                }
                Inst::Char(c) => after == Some(*c),
                Inst::Any => {
                    after.is_some_and(|c| !matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
                }
                Inst::Class(class) => after.is_some_and(|c| class.holds(c)),
                _ => false,
            };
            if advance && let Some(c) = after {
                let end = at + c.len_utf8();
                let next_after = text[end..].chars().next();
                let around = (Some(c), next_after, false, end == text.len());
                add(program, &mut next, generation, pc + 1, start, around);
            }
        }
        let Some(c) = after else {
            break;
        };
        before = Some(c);
        at += c.len_utf8();
        std::mem::swap(&mut current, &mut next);
        next.list.clear();
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(pattern: &str, text: &str) -> bool {
        Pattern::parse(pattern).unwrap().is_match(text)
    }

    #[test]
    fn patterns_match_as_ecma_regular_expressions_do() {
        assert!(matches("^INV-\\d{4,6}$", "INV-10023"));
        assert!(!matches("^INV-\\d{4,6}$", "INV-100"));
        assert!(!matches("^INV-\\d{4,6}$", "XINV-10023"));
        assert!(matches("\\d+", "abc 12"));
        assert!(matches("^[A-Z]{2}(?:-[0-9]+)?$", "DE-77"));
        assert!(matches("^[A-Z]{2}(?:-[0-9]+)?$", "DE"));
        assert!(!matches("^[A-Z]{2}(?:-[0-9]+)?$", "De-77"));
        assert!(matches("^(cat|dog)s?$", "dogs"));
        assert!(matches("^[^@\\s]+@[^@\\s]+\\.[a-z]+$", "ap@acme.com"));
        assert!(matches("\\bnet\\b", "pay net 30"));
        assert!(!matches("\\bnet\\b", "planet"));
        assert!(matches("^a.c$", "a€c"));
        assert!(matches("^[\\w.-]+$", "a_b.c-d"));
        assert!(matches("^\\u0041\\x42$", "AB"));
    }

    #[test]
    fn unsupported_or_broken_patterns_are_errors() {
        for pattern in [
            "(a", "a)", "[a", "*a", "(?=a)", "(a)\\1", "a{3,2}", "a{999}", "\\q",
        ] {
            assert!(Pattern::parse(pattern).is_err(), "{pattern}");
        }
        let nested = "(".repeat(40) + &")".repeat(40);
        assert!(Pattern::parse(&nested).is_err());
        assert!(Pattern::parse("(a{256}){256}").is_err());
    }

    #[test]
    fn word_matches_drop_the_outer_anchors_and_stay_whole() {
        let pattern = Pattern::parse("^INV-\\d+$").unwrap();
        let text = "Ref INV-2041 and XINV-9 and INV-77b, INV-3.";
        let found: Vec<&str> = pattern
            .find_words(text)
            .into_iter()
            .map(|range| &text[range])
            .collect();
        assert_eq!(found, ["INV-2041", "INV-3"]);
    }

    #[test]
    fn a_long_text_with_a_hard_pattern_stays_linear() {
        let pattern = Pattern::parse("^(a+)+b$").unwrap();
        assert!(!pattern.is_match(&"a".repeat(20_000)));
    }
}

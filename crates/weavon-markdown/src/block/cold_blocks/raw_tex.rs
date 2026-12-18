use super::*;
use weavon_ast::slicing::EditExt as _;
use weavon_core::shared::{IntoText, text_from};

/// The commands that define macros for `latex_macros`.
const DEFINITIONS: &[&str] = &[
    "\\newcommand",
    "\\renewcommand",
    "\\providecommand",
    "\\def",
    "\\gdef",
    "\\edef",
    "\\xdef",
    "\\let",
    "\\DeclareMathOperator",
    "\\newenvironment",
    "\\renewenvironment",
];

/// How the arguments of the last command of a text can continue on the
/// next line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Arguments {
    /// They cannot: the command is not one of the kinds below.
    Closed,
    /// The line break before them is a space, as for `\section`.
    AfterSpace,
    /// The reader of a definition reads the line break itself.
    AfterLineBreak,
}

/// Reads the raw TeX commands that start `first`, with the lines in `rest`
/// after it that can continue them, as `weavon_latex_reader::raw_tex_block`
/// does. Returns the line of the end (0 for `first`, `k` for `rest[k - 1]`),
/// the byte position of the end in the text of that line, and the raw TeX.
///
/// A line that starts with a backslash can hold the next command. A line
/// that starts with `{` or `[` can hold the arguments of a command of a
/// block or of `\parbox`, as the line break between them is a space in TeX
/// (oracle: `\section`, `{</div>}` is one raw block). The arguments of
/// another command stay on its line (oracle: `\foo`, `{a}` gives a raw
/// block and a paragraph). A group that a line does not close continues on
/// the next line (oracle: `\section{`, `</div>}` is one raw block), and a
/// TeX comment before arguments on the next line is a part of the space
/// (oracle: `\section%`, `{</div>}` is one raw block).
///
/// The lines are read only as far as the commands can reach them: a group
/// that no line of the paragraph closes stops the reading, and the reader
/// checks the text each time that the number of lines doubles. So the work
/// for the commands of many lines stays linear in their size.
pub(in super::super) fn raw_tex_commands(
    first: &str,
    rest: &[Ln],
    ends: &mut RawEnds,
) -> Option<(usize, usize, Text)> {
    let may_span_lines = first.starts_with("\\parbox") || first.starts_with("\\makeatletter");
    // The text that the parse reads, where a line break before arguments
    // is a space and a TeX comment that the commands read is spaces, and
    // the text with the line breaks: both have one length.
    let mut parsed = String::from(first);
    let mut joined = String::from(first);
    let mut groups = Groups::default();
    // The last line so far up to its comment, the position of the comment
    // in `parsed`, and how the arguments of its last command can continue
    // when a line of arguments alone kept them open. The state of the other
    // lines is read only before a line that starts with a group.
    let sign = comment_sign(first);
    let mut last = first.get(..sign.unwrap_or(first.len())).unwrap_or(first);
    groups.read(last);
    let mut comment = sign.map(|k| (k, first.len()));
    let mut kept_open = None;
    blank_group_comment(&mut parsed, &groups, &mut comment);
    // The lines that the parse can read before the next check.
    let mut budget = 1;
    for (k, line) in rest.iter().enumerate() {
        let t = line.t();
        let lead = t.trim_start_matches(SPACE);
        let sign = comment_sign(t);
        let content = t.get(..sign.unwrap_or(t.len())).unwrap_or(t);
        let in_group = groups.open();
        // A line of arguments counts when the command before it takes them.
        let args = if !in_group && lead.starts_with(['{', '[']) {
            let open = match kept_open {
                Some(open) => open,
                // A comment after a bare `\parbox` ends it (oracle:
                // `\parbox%`, `{a}{b}` is text).
                None if comment.is_some() && last.trim_end().ends_with("\\parbox") => {
                    Arguments::Closed
                }
                None => arguments_after(last),
            };
            (open != Arguments::Closed).then(|| (open, argument_groups(content)))
        } else {
            None
        };
        if line.is_blank()
            || joined.len() >= MAX_COMMANDS_LENGTH
            || !(in_group || may_span_lines || args.is_some() || lead.starts_with('\\'))
            // A group that no line of the paragraph closes gives no raw
            // block, or no arguments when it is not one of them, without
            // its lines (oracle: `\section`, `{a`, ``, `b` is text).
            || in_group
                && !ends.group_closes(rest, k, groups.depth, MAX_COMMANDS_LENGTH - joined.len())
        {
            break;
        }
        // The comment before arguments is a part of the space before them.
        let space = comment.filter(|_| args.is_some());
        if k == budget {
            if !commands_reach_end(&parsed, space, &groups, in_group || args.is_some()) {
                break;
            }
            budget *= 2;
        }
        crate::step(1);
        if let Some((from, to)) = space {
            blank_bytes(&mut parsed, from, to);
        }
        parsed.push(match args {
            Some((Arguments::AfterSpace, _)) => ' ',
            _ => '\n',
        });
        let line_start = parsed.len();
        parsed.push_str(t);
        joined.push('\n');
        joined.push_str(t);
        groups.read(content);
        comment = sign.map(|k| (line_start + k, line_start + t.len()));
        blank_group_comment(&mut parsed, &groups, &mut comment);
        last = content;
        kept_open = args.and_then(|(open, only)| only.then_some(open));
    }
    crate::step(parsed.len());
    let (end, raw_len) = crate::raw_tex::block_commands(&parsed)?;
    // The raw TeX is a part of the text; it keeps the line breaks.
    let raw = text_from(joined.get(..raw_len)?);
    let before = joined.get(..end)?;
    let line = before.matches('\n').count();
    let col = end - before.rfind('\n').map_or(0, |k| k + 1);
    Some((line, col, raw))
}

/// The longest text of raw TeX commands that `raw_tex_commands` reads.
const MAX_COMMANDS_LENGTH: usize = 64 * 1024;

/// Tells whether the raw TeX commands of `parsed` can reach the next line:
/// they reach the end of the text when its open groups close there and the
/// comment `space` is spaces. The reader looks at no text after the end of
/// commands that end before, so more lines do not change them. Commands
/// that the reader does not take can still take arguments on the next line
/// when `arguments_follow`.
fn commands_reach_end(
    parsed: &str,
    space: Option<(usize, usize)>,
    groups: &Groups,
    arguments_follow: bool,
) -> bool {
    let mut text = String::with_capacity(parsed.len() + groups.open.len());
    text.push_str(parsed);
    if let Some((from, to)) = space {
        blank_bytes(&mut text, from, to);
    }
    text.extend(
        groups
            .open
            .iter()
            .rev()
            .map(|&b| if b == b'{' { '}' } else { ']' }),
    );
    crate::step(text.len());
    match crate::raw_tex::block_commands(&text) {
        Some((end, _)) => {
            end >= text
                .get(..parsed.len())
                .unwrap_or(parsed)
                .trim_end_matches([' ', '\t'])
                .len()
        }
        None => arguments_follow,
    }
}

/// The groups of TeX arguments, `{` and `[`, that are open at the end of a
/// line: the openers minus the closers, as `raw_ends::group_delta` counts
/// them, and the open ones in order.
#[derive(Default)]
struct Groups {
    depth: i64,
    open: Vec<u8>,
}

impl Groups {
    fn open(&self) -> bool {
        self.depth > 0
    }

    /// Reads the groups of `t`, which holds no TeX comment. A backslash
    /// escapes the next character.
    fn read(&mut self, t: &str) {
        let bytes = t.as_bytes();
        crate::step(bytes.len());
        let mut k = 0;
        while let Some(&b) = bytes.get(k) {
            match b {
                b'\\' => k += 1,
                b'{' | b'[' => {
                    self.depth += 1;
                    self.open.push(b);
                }
                b'}' | b']' => {
                    self.depth -= 1;
                    self.open.pop();
                }
                _ => {}
            }
            k += 1;
        }
        if self.depth <= 0 {
            self.open.clear();
        }
    }
}

/// Returns the position of the `%` that starts the TeX comment of `t`: no
/// odd run of backslashes escapes it.
fn comment_sign(t: &str) -> Option<usize> {
    let bytes = t.as_bytes();
    crate::step(bytes.len());
    let mut k = 0;
    while let Some(&b) = bytes.get(k) {
        match b {
            b'\\' => k += 1,
            b'%' => return Some(k),
            _ => {}
        }
        k += 1;
    }
    None
}

/// Makes the bytes `from..to` of `parsed` spaces. They are a TeX comment,
/// so they hold whole characters.
fn blank_bytes(parsed: &mut String, from: usize, to: usize) {
    if parsed.is_char_boundary(from) && parsed.is_char_boundary(to) && from <= to {
        parsed.replace_range(from..to, &" ".repeat(to - from));
    }
}

/// Makes the comment of the last line spaces when it is in a group, as the
/// group reads it. A comment outside of a group stays for the next line.
fn blank_group_comment(parsed: &mut String, groups: &Groups, comment: &mut Option<(usize, usize)>) {
    if groups.open()
        && let Some((from, to)) = comment.take()
    {
        blank_bytes(parsed, from, to);
    }
}

/// Tells how the arguments of the command at the end of `line` can
/// continue on the next line. Only a star, options and argument groups
/// follow the command on the line.
fn arguments_after(line: &str) -> Arguments {
    let mut s = line.trim_end_matches([' ', '\t']);
    crate::step(s.len());
    let mut groups = 0;
    loop {
        let (open, close) = match s.as_bytes().last() {
            Some(b'}') => (b'{', b'}'),
            Some(b']') => (b'[', b']'),
            Some(b'*') => {
                s = s.get(..s.len() - 1).unwrap_or("");
                continue;
            }
            _ => break,
        };
        let mut depth = 0usize;
        let mut start = None;
        for (k, &b) in s.as_bytes().iter().enumerate().rev() {
            if b == close {
                depth += 1;
            } else if b == open {
                depth -= 1;
                if depth == 0 {
                    start = Some(k);
                    break;
                }
            }
        }
        let Some(start) = start else {
            return Arguments::Closed;
        };
        s = s.get(..start).unwrap_or("").trim_end_matches([' ', '\t']);
        groups += 1;
    }
    let name_start = s.trim_end_matches(char::is_alphabetic);
    let name = s.get(name_start.len()..).unwrap_or("");
    if !name_start.ends_with('\\') || name.is_empty() {
        return Arguments::Closed;
    }
    // The macro that a definition defines can be a control word without
    // braces (oracle: `\newcommand\x`, `{y}` is one raw block).
    let definer = name_start
        .strip_suffix('\\')
        .unwrap_or("")
        .trim_end_matches([' ', '\t', '*']);
    let definer_start = definer.trim_end_matches(char::is_alphabetic);
    let definer_name = definer.get(definer_start.len()..).unwrap_or("");
    if definer_start.ends_with('\\')
        && !weavon_ast::is_name!(definer_name, "def" | "gdef" | "edef" | "xdef" | "let")
        && DEFINITIONS.iter().any(|d| d.get(1..) == Some(definer_name))
    {
        Arguments::AfterLineBreak
    } else if name == "parbox"
        || weavon_latex_reader::command_class(name) == weavon_latex_reader::CommandClass::Block
    {
        Arguments::AfterSpace
    } else if groups > 0 && DEFINITIONS.iter().any(|d| d.get(1..) == Some(name)) {
        // The first argument of a definition is on its line (oracle:
        // `\renewcommand`, `{\x}`, `{y}` is text).
        Arguments::AfterLineBreak
    } else {
        Arguments::Closed
    }
}

/// Reads the option and argument groups at the start of `line`, which
/// starts with a group, after spaces. Tells whether the line holds only
/// groups that close on it. A backslash escapes the next character.
fn argument_groups(line: &str) -> bool {
    let bytes = line.as_bytes();
    crate::step(bytes.len());
    let mut k = 0;
    loop {
        while bytes.get(k).is_some_and(|b| matches!(b, b' ' | b'\t')) {
            k += 1;
        }
        let (open, close) = match bytes.get(k) {
            Some(b'{') => (b'{', b'}'),
            Some(b'[') => (b'[', b']'),
            None => return true,
            _ => return false,
        };
        let mut depth = 0usize;
        loop {
            match bytes.get(k) {
                None => return false,
                Some(b'\\') => k += 1,
                Some(&b) if b == open => depth += 1,
                Some(&b) if b == close => {
                    depth -= 1;
                    if depth == 0 {
                        k += 1;
                        break;
                    }
                }
                Some(_) => {}
            }
            k += 1;
        }
    }
}

/// Tells whether the text from byte `i` of `text` starts with raw TeX that
/// Pandoc reads as a block in a paragraph: a command of class `Block` or an
/// environment that is not math, with its end. `ends` gets the last
/// position of each `\end{name}` of `text` at the first environment.
/// `environments` gets the environments of `text` at the first one whose
/// content `checks_nesting` checks.
pub(in super::super) fn tex_block_at<'t>(
    text: &'t str,
    i: usize,
    ends: &mut Option<HashMap<&'t str, usize>>,
    environments: &mut Option<TexText>,
) -> bool {
    use weavon_latex_reader::{CommandClass, RawKind};
    let rest = text.get(i..).unwrap_or("");
    let name_len = rest
        .get(1..)
        .unwrap_or("")
        .find(|c: char| !c.is_alphabetic())
        .unwrap_or(rest.len().saturating_sub(1));
    let name = rest.get(1..1 + name_len).unwrap_or("");
    let window = if name == "begin" {
        let Some(env) = rest
            .strip_prefix("\\begin{")
            .and_then(|r| r.get(..r.find('}')?))
        else {
            return false;
        };
        if MATH_ENVIRONMENTS.contains(&env.trim_end_matches('*')) {
            return false;
        }
        let ends = ends.get_or_insert_with(|| {
            crate::step(text.len());
            let mut ends = HashMap::new();
            for (k, _) in text.match_indices("\\end{") {
                let after = text.get(k + 5..).unwrap_or("");
                if let Some(close) = after.find('}') {
                    ends.insert(after.get(..close).unwrap_or(""), k);
                }
            }
            ends
        });
        let after = rest.get("\\begin{}".len() + env.len()..).unwrap_or("");
        if checks_nesting(env, after)
            && environments
                .get_or_insert_with(|| TexText::new(text))
                .env_end(i, env)
                .is_none()
        {
            return false;
        }
        match ends.get(env) {
            Some(&end) if end > i => rest.get(..end - i + env.len() + 6).unwrap_or(rest),
            _ => return false,
        }
    } else if weavon_latex_reader::command_class(name) == CommandClass::Block {
        let mut window = rest.len().min(1024);
        while !rest.is_char_boundary(window) {
            window -= 1;
        }
        rest.get(..window).unwrap_or("")
    } else {
        return false;
    };
    crate::step(window.len().min(64));
    let raw = if name == "begin" {
        weavon_latex_reader::raw_tex_inline(window)
    } else {
        crate::raw_tex::inline_command(window)
    };
    matches!(
        raw.map(|raw| raw.kind),
        Some(RawKind::Environment { math: false } | RawKind::Command(CommandClass::Block))
    )
}

impl Cold<'_> {
    /// Reads raw TeX at the start of `lines[0]` as a raw block: a macro
    /// definition, an environment that is not math, or commands that
    /// `weavon_latex_reader::raw_tex_block` gives. The text after the raw
    /// TeX on its line is read as blocks.
    pub(in super::super) fn raw_tex_block(
        &mut self,
        lines: &[Ln],
        out: &mut Vec<Block>,
    ) -> Result<Option<usize>> {
        let start = out.len();
        let Some(mut used) = self.raw_tex_unit(lines, out)? else {
            return Ok(None);
        };
        if !lines
            .first()
            .is_some_and(|line| line.t().trim_start_matches(SPACE).starts_with("\\begin{"))
        {
            return Ok(Some(used));
        }
        while out.len() == start + 1 {
            let Some(more) = self.raw_tex_unit(lines.at(used..), out)? else {
                break;
            };
            used += more;
            let [Block::RawBlock(first), Block::RawBlock(second), ..] = out.at_mut(start..) else {
                break;
            };
            first.1.push('\n');
            first.1.push_str(&second.1);
            out.remove_at(start + 1);
        }
        Ok(Some(used))
    }

    fn raw_tex_unit(&mut self, lines: &[Ln], out: &mut Vec<Block>) -> Result<Option<usize>> {
        if !self.ext(Extension::RawTex) {
            return Ok(None);
        }
        let Some(first) = lines.first() else {
            return Ok(None);
        };
        let s = first.t().trim_start_matches(SPACE);
        if !s.starts_with('\\') || first.indent() > 3 {
            return Ok(None);
        }
        if let Some(rest) = s.strip_prefix("\\begin{") {
            return self.raw_tex_environment(lines, rest, out);
        }
        // Commands: this line and the lines after it that start with a
        // backslash, as a command can follow a command on the next line.
        if !s
            .get(1..)
            .is_some_and(|r| r.starts_with(char::is_alphabetic))
        {
            return Ok(None);
        }
        let Some((line, col, raw)) = raw_tex_commands(
            s,
            lines.get(1..).unwrap_or(&[]),
            &mut self.cold_state_mut().raw_ends,
        ) else {
            return Ok(None);
        };
        self.phase2_extra += 1;
        self.keep_graphicspath(&raw, true);
        out.push(Block::raw_block(Format::new("tex"), raw));
        let line_text = if line == 0 {
            s
        } else {
            lines.get(line).map_or("", Ln::t)
        };
        let rest_len = line_text.len().saturating_sub(col);
        Ok(Some(
            self.rest_after(lines, line, rest_len, true, false, out)?,
        ))
    }

    /// Reads an environment that is not math, from `\begin{` to its
    /// `\end`, as a raw block. `rest` is the text after `\begin{`.
    fn raw_tex_environment(
        &mut self,
        lines: &[Ln],
        rest: &str,
        out: &mut Vec<Block>,
    ) -> Result<Option<usize>> {
        let name: Text = rest.chars().take_while(|c| *c != '}').collect();
        if name.is_empty()
            || !rest.get(name.len()..).is_some_and(|r| r.starts_with('}'))
            || MATH_ENVIRONMENTS.contains(&name.trim_end_matches('*'))
        {
            return Ok(None);
        }
        let Some(first) = lines.first() else {
            return Ok(None);
        };
        let open = first.t().len() - first.t().trim_start_matches(SPACE).len();
        let Some((j, close_at)) =
            self.cold_state_mut()
                .raw_ends
                .tex_env_end(lines, lines.len(), (0, open), &name)
        else {
            return Ok(None);
        };
        let line_text = |k: usize| lines.get(k).map_or("", Ln::t);
        let raw = if j == 0 {
            text_from(first.t().get(open..close_at).unwrap_or(""))
        } else {
            let mut raw = text_from(first.t().get(open..).unwrap_or(""));
            for k in 1..j {
                crate::step(1);
                raw.push('\n');
                raw.push_str(line_text(k));
            }
            raw.push('\n');
            raw.push_str(line_text(j).get(..close_at).unwrap_or(""));
            raw
        };
        self.phase2_extra += 1;
        self.keep_graphicspath(&raw, true);
        out.push(Block::raw_block(Format::new("tex"), raw));
        let rest_len = line_text(j).len().saturating_sub(close_at);
        Ok(Some(self.rest_after(lines, j, rest_len, true, false, out)?))
    }

    /// Keeps the raw TeX `raw` when it can add folders to the resource path.
    /// That is a text that holds `\graphicspath` or, with `latex_macros`, a
    /// raw block after such a text, because a macro can expand to the command.
    /// In a raw inline, Pandoc runs no command that a macro expands to.
    pub(crate) fn keep_graphicspath(&mut self, raw: &str, block: bool) {
        if self.counting {
            return;
        }
        let macros = block && self.ext(Extension::LatexMacros);
        let texts = &mut self.cold_state_mut().graphicspath_texts;
        if raw.contains("graphicspath") || (macros && !texts.is_empty()) {
            texts.push(raw.into_text());
        }
    }

    /// Keeps the macro definitions of the raw TeX `raw` for the math that
    /// follows, with `latex_macros`.
    pub(crate) fn define_macros(&mut self, raw: &str) {
        if !self.counting
            && self.ext(Extension::LatexMacros)
            && DEFINITIONS.iter().any(|d| raw.contains(d))
        {
            crate::step(raw.len());
            self.cold_state_mut().macros.define(raw);
        }
    }

    /// Expands the macros of the raw TeX read so far.
    pub(crate) fn expand_math(&mut self, math: &str) -> Text {
        if !self.ext(Extension::LatexMacros) {
            return text_from(math);
        }
        self.cold_state_mut().macros.expand_math(math)
    }

    /// Expands the macros in one raw TeX command.
    pub(crate) fn expand_raw_inline(&mut self, text: &str) -> Text {
        if self.ext(Extension::LatexMacros) {
            self.cold_state_mut().macros.expand_inline(text)
        } else {
            text.into_text()
        }
    }

    /// Expands the macros in one raw TeX block.
    pub(crate) fn expand_raw_block(&mut self, text: &str) -> Text {
        self.cold_state_mut().macros.expand_block(text)
    }
}

use super::*;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::text_from;

/// A `\begin{name}` or an `\end{name}` in a line.
#[derive(Clone, Debug)]
pub(super) struct TexMark {
    /// The index of the line in the indexed slice.
    pub(super) line: usize,
    /// The position of the backslash in the shared text of the line.
    pub(super) at: usize,
    /// The marker is a `\begin`.
    pub(super) begin: bool,
    pub(super) name: Text,
}

/// Where a TeX marker is for one search.
pub(super) enum Place {
    /// After the last line of the search.
    Past,
    /// In a TeX comment, or before the text of its line.
    Hidden,
    /// At this line and byte position of the lines of the search.
    At(Pos),
}

/// The TeX environment markers of a slice of lines, in order, and the
/// positions of the `%` signs that start a TeX comment. A search in a part
/// of the slice uses the index of the slice too, so the searches from the
/// lines that the block parser reads one after the other build one index.
pub(super) struct TexIndex {
    /// The address of the first line of the slice and its number of lines.
    base: usize,
    pub(super) len: usize,
    /// For each line: its shared text, the address of its end and the start
    /// of the text that the index read. The index keeps the texts alive, so
    /// no other line gets the same name.
    names: Vec<(Rc<str>, usize, usize)>,
    pub(super) marks: Vec<TexMark>,
    /// The indices in `marks` of the markers of each name.
    pub(super) by_name: HashMap<Text, Vec<usize>>,
    /// The lines of the `\end` markers of each name, in order.
    pub(super) end_lines: HashMap<Text, Vec<usize>>,
    /// For each line with a comment sign: the positions of these signs in
    /// the shared text of the line, in order.
    comments: HashMap<usize, Vec<usize>>,
    /// For each line, and after the last one: the `group_delta` of the
    /// lines before it, in sum.
    pub(super) group_sums: Vec<i64>,
    /// The same for the bytes of the lines, each with a line break.
    pub(super) byte_sums: Vec<usize>,
    /// For each line, and after the last one: the first blank line at or
    /// after it, or the number of lines.
    pub(super) next_blank: Vec<usize>,
    /// The values `group_sums[k + 1]` for each line `k`.
    pub(super) group_mins: MinTree,
}

/// The lowest values of the ranges of a list of numbers, to find the first
/// number at or below a bound in a range in logarithmic time.
pub(super) struct MinTree {
    size: usize,
    mins: Vec<i64>,
}

impl MinTree {
    fn new(values: &[i64]) -> Self {
        let size = values.len().next_power_of_two();
        let mut mins = vec![i64::MAX; 2 * size];
        for (k, &v) in values.iter().enumerate() {
            if let Some(slot) = mins.get_mut(size + k) {
                *slot = v;
            }
        }
        for k in (1..size).rev() {
            mins[k] = mins[2 * k].min(mins[2 * k + 1]);
        }
        MinTree { size, mins }
    }

    /// Returns the first index in `from..to` whose number is at most
    /// `bound`.
    pub(super) fn first_at_most(&self, from: usize, to: usize, bound: i64) -> Option<usize> {
        self.search(1, 0, self.size, from, to, bound)
    }

    fn search(
        &self,
        node: usize,
        lo: usize,
        hi: usize,
        from: usize,
        to: usize,
        bound: i64,
    ) -> Option<usize> {
        crate::step(1);
        if hi <= from || to <= lo || self.mins.get(node).is_none_or(|&m| m > bound) {
            return None;
        }
        if hi - lo == 1 {
            return Some(lo);
        }
        let mid = lo + (hi - lo) / 2;
        self.search(2 * node, lo, mid, from, to, bound)
            .or_else(|| self.search(2 * node + 1, mid, hi, from, to, bound))
    }
}

/// Returns the openers minus the closers of TeX groups, `{` and `[`, in
/// `t` up to its TeX comment. A backslash escapes the next character.
pub(in super::super) fn group_delta(t: &str) -> i64 {
    let bytes = t.as_bytes();
    crate::step(bytes.len());
    let mut delta = 0;
    let mut k = 0;
    while let Some(&b) = bytes.get(k) {
        match b {
            b'\\' => k += 1,
            b'%' => break,
            b'{' | b'[' => delta += 1,
            b'}' | b']' => delta -= 1,
            _ => {}
        }
        k += 1;
    }
    delta
}

/// Returns the address of the end of the text of `line`.
fn end_address(line: &Ln) -> usize {
    let t = line.t();
    t.as_ptr() as usize + t.len()
}

impl TexIndex {
    pub(super) fn build(lines: &[Ln]) -> Self {
        let mut marks = Vec::new();
        let mut by_name: HashMap<Text, Vec<usize>> = HashMap::new();
        let mut end_lines: HashMap<Text, Vec<usize>> = HashMap::new();
        let mut comments: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut names = Vec::with_capacity(lines.len());
        let mut group_sums = vec![0];
        let mut byte_sums = vec![0];
        for (j, line) in lines.iter().enumerate() {
            let t = line.t();
            crate::step(t.len().max(1));
            let off = line.off.get();
            group_sums.push(group_sums.last().copied().unwrap_or(0) + group_delta(t));
            byte_sums.push(byte_sums.last().copied().unwrap_or(0) + t.len() + 1);
            names.push((Rc::clone(&line.src), end_address(line), off));
            for item in tex_items(t, 0) {
                match item {
                    TexItem::Comment(k) => comments.entry(j).or_default().push(off + k),
                    TexItem::Mark { at, begin, name } => {
                        let name = text_from(name);
                        by_name.entry(name.clone()).or_default().push(marks.len());
                        if !begin {
                            end_lines.entry(name.clone()).or_default().push(j);
                        }
                        marks.push(TexMark {
                            line: j,
                            at: off + at,
                            begin,
                            name,
                        });
                    }
                }
            }
        }
        let mut next_blank = vec![lines.len(); lines.len() + 1];
        for (j, line) in lines.iter().enumerate().rev() {
            *next_blank.at_mut(j) = if line.is_blank() {
                j
            } else {
                next_blank.copy_at(j + 1)
            };
        }
        let group_mins = MinTree::new(group_sums.get(1..).unwrap_or(&[]));
        TexIndex {
            group_sums,
            byte_sums,
            next_blank,
            group_mins,
            base: lines.as_ptr() as usize,
            len: lines.len(),
            names,
            marks,
            by_name,
            end_lines,
            comments,
        }
    }

    /// Returns the index in the slice of the first line of `lines`, when
    /// `lines` is a part of the slice and the index read all of their text.
    pub(super) fn shift_of(&self, lines: &[Ln]) -> Option<usize> {
        let size = std::mem::size_of::<Ln>();
        let gap = (lines.as_ptr() as usize).checked_sub(self.base)?;
        if size == 0 || gap % size != 0 {
            return None;
        }
        let shift = gap / size;
        let last = lines.len().checked_sub(1)?;
        if shift + last >= self.len {
            return None;
        }
        let same = |k: usize| {
            let line = lines.get(k)?;
            let (src, end, off) = self.names.get(shift + k)?;
            (Rc::as_ptr(src).cast::<u8>() as usize == line.src_id()
                && *end == end_address(line)
                && line.off.get() >= *off)
                .then_some(())
        };
        same(0)?;
        same(last)?;
        Some(shift)
    }

    /// Returns the position of the first comment sign of line `line` at or
    /// after the position `from` of its shared text, or `usize::MAX`.
    pub(super) fn comment_after(&self, line: usize, from: usize) -> usize {
        self.comments.get(&line).map_or(usize::MAX, |signs| {
            let k = signs.partition_point(|&p| p < from);
            signs.get(k).copied().unwrap_or(usize::MAX)
        })
    }

    /// Returns the index of the first marker at or after the position `at`
    /// of the shared text of line `line` of the slice.
    pub(super) fn first_mark(&self, line: usize, at: usize) -> usize {
        self.marks.partition_point(|m| (m.line, m.at) < (line, at))
    }

    /// Tells where the marker `m` is for a search in `scoped`, whose first
    /// line is line `shift` of the slice, from the opening marker on line
    /// `open_line` of `scoped`. Only a comment sign in the text of the line
    /// now counts, and on the line of the opening marker only a sign after
    /// it, as the text before it is not TeX.
    pub(super) fn place(
        &self,
        m: &TexMark,
        scoped: &[Ln],
        shift: usize,
        open_line: usize,
        open_comment: usize,
    ) -> Place {
        let Some(line) = m.line.checked_sub(shift).and_then(|l| scoped.get(l)) else {
            return Place::Past;
        };
        let l = m.line - shift;
        let Some(byte) = m.at.checked_sub(line.off.get()) else {
            return Place::Hidden;
        };
        let comment = if l == open_line {
            open_comment
        } else {
            self.comment_after(m.line, line.off.get())
        };
        if m.at >= comment {
            Place::Hidden
        } else {
            Place::At((l, byte))
        }
    }
}

/// The environments whose content Pandoc reads as blocks: a TeX environment
/// in it must end in it, and an `\end` of another environment makes the
/// environment text (oracle: `\begin{center}`, `\begin{quote}`,
/// `\end{center}` is a paragraph). The content of another environment is
/// raw TeX up to its own end (oracle: `\begin{center}`, `\begin{foo}`,
/// `\end{quote}`, `\end{foo}`, `\end{center}` is one raw block).
const CHECKED_ENVIRONMENTS: &[&str] = &[
    "abstract",
    "alltt",
    "center",
    "document",
    "figure",
    "figure*",
    "letter",
    "minipage",
    "obeylines",
    "otherlanguage",
    "proof",
    "quotation",
    "quote",
    "sloppypar",
    "table",
    "verse",
];

/// Tells whether the content of the environment `name`, which starts with
/// `after`, must hold only whole environments. A marker right after the
/// opening marker turns the check off (oracle: `\begin{center}\begin{quote}`,
/// `\end{center}` is one raw block, but not with a space after
/// `\begin{center}`).
pub(crate) fn checks_nesting(name: &str, after: &str) -> bool {
    weavon_ast::is_name!(name, in CHECKED_ENVIRONMENTS)
        && !(after.starts_with("\\begin{") || after.starts_with("\\end{"))
}

/// The TeX environments of a text that is not in lines, such as the text
/// of a paragraph.
pub(crate) struct TexText {
    lines: Vec<Ln>,
    /// The position of each line in the text.
    starts: Vec<usize>,
    ends: RawEnds,
}

impl TexText {
    pub(crate) fn new(text: &str) -> Self {
        let mut starts = Vec::new();
        let mut at = 0;
        let lines = text
            .split('\n')
            .map(|t| {
                starts.push(at);
                at += t.len() + 1;
                Ln::new(t, 0)
            })
            .collect();
        TexText {
            lines,
            starts,
            ends: RawEnds::default(),
        }
    }

    /// Returns the end of the environment `name` whose `\begin` is at byte
    /// `at` of the text: the byte after its `\end{name}`.
    pub(crate) fn env_end(&mut self, at: usize, name: &str) -> Option<usize> {
        let line = self.starts.partition_point(|&s| s <= at).checked_sub(1)?;
        let open = (line, at - self.starts.get(line)?);
        let end = self
            .ends
            .tex_env_end(&self.lines, self.lines.len(), open, name)?;
        Some(self.starts.get(end.0)? + end.1)
    }
}

/// An environment marker or a comment sign in a line of TeX.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum TexItem<'t> {
    /// A `\begin{name}` (`begin`) or an `\end{name}` at byte `at`.
    Mark {
        at: usize,
        begin: bool,
        name: &'t str,
    },
    /// A `%` that starts a comment: no odd run of backslashes escapes it.
    Comment(usize),
}

/// Returns the environment markers and the comment signs of `t` from byte
/// `from`, in order. The text after a comment sign is a part of the
/// comment, but its markers are in the list too, so that a reader that
/// starts after a sign in Markdown text still finds them. A backslash
/// escapes the next character, so `\%` is no comment, but `\\%` is.
pub(in super::super) fn tex_items(t: &str, from: usize) -> impl Iterator<Item = TexItem<'_>> {
    let bytes = t.as_bytes();
    let mut i = from;
    std::iter::from_fn(move || {
        while let Some(&b) = bytes.get(i) {
            match b {
                b'%' => {
                    i += 1;
                    return Some(TexItem::Comment(i - 1));
                }
                b'\\' => {
                    let rest = t.get(i..).unwrap_or("");
                    for (prefix, begin) in [("\\begin{", true), ("\\end{", false)] {
                        let Some(after) = rest.strip_prefix(prefix) else {
                            continue;
                        };
                        let Some(close) = after.find('}') else {
                            continue;
                        };
                        let name = after.get(..close).unwrap_or("");
                        if name.is_empty() || name.contains(['{', '\\']) {
                            continue;
                        }
                        let at = i;
                        i += prefix.len() + close + 1;
                        return Some(TexItem::Mark { at, begin, name });
                    }
                    // A backslash escapes the next byte. The byte after it
                    // is ASCII or the start of a character that holds no
                    // `%` and no backslash.
                    i += 2;
                }
                _ => i += 1,
            }
        }
        None
    })
}

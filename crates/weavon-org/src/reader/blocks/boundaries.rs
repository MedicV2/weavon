use super::{
    block_mark, drawer, dynamic_block, dynamic_end, heading, latex_env, latex_name, lookup_pos,
    note_definition,
};
use crate::reader::lists::marker;
use crate::reader::tables::grid_table_len;
use weavon_ast::slicing::SliceExt as _;

/// The list that is open while `Boundaries::note_end` reads a definition.
struct OpenList {
    indent: usize,
    on_marker_line: bool,
}

pub(in crate::reader) struct Boundaries {
    pub(super) ends: Vec<(usize, usize)>,
    pub(super) drawers: Vec<Option<usize>>,
    pub(super) latex: Vec<(usize, usize)>,
    pub(super) dynamic: Vec<(usize, usize)>,
}

impl Boundaries {
    pub(in crate::reader) fn new(lines: &[&str]) -> Self {
        let mut next_end: Vec<(String, usize)> = Vec::new();
        let mut ends = Vec::new();
        let mut drawers = vec![None; lines.len()];
        let mut end_drawer = None;
        let mut latex = Vec::new();
        let mut latex_ends: Vec<(&str, usize)> = Vec::new();
        let mut dynamic = Vec::new();
        let mut dynamic_close = None;
        for (index, line) in lines.iter().enumerate().rev() {
            let bytes = line.as_bytes();
            let start = bytes
                .iter()
                .position(|&b| b != b' ' && b != b'\t')
                .unwrap_or(bytes.len());
            let trimmed = weavon_core::shared::str_from(line, start).trim();
            let trimmed = note_definition(trimmed).map_or(trimmed, |(_, body)| body.trim());
            if trimmed.is_empty() {
                continue;
            }
            let first = trimmed.as_bytes()[0];
            if first == b'#' {
                if dynamic_end(trimmed) {
                    dynamic_close = Some(index);
                } else if dynamic_block(trimmed).is_some()
                    && let Some(end) = dynamic_close
                {
                    dynamic.push((index, end));
                }
                if let Some((name, _)) = block_mark(trimmed, "#+end_") {
                    let lower = name.to_ascii_lowercase();
                    if let Some((_, existing)) = next_end.iter_mut().find(|(k, _)| *k == lower) {
                        *existing = index;
                    } else {
                        next_end.push((lower, index));
                    }
                } else if let Some((name, args)) = block_mark(trimmed, "#+begin_")
                    && (!name.eq_ignore_ascii_case("export") || !args.is_empty())
                    && let Some(&(_, end)) =
                        next_end.iter().find(|(k, _)| k.eq_ignore_ascii_case(name))
                {
                    ends.push((index, end));
                }
            }
            // A LaTeX block ends with a line whose `\\end{NAME}` has no text after it.
            if trimmed.ends_with('}')
                && let Some(offset) = trimmed.rfind("\\end{")
                && let Some(env) = latex_name(weavon_core::shared::str_from(trimmed, offset + 5))
                && offset + 5 + env.len() + 1 == trimmed.len()
            {
                if let Some((_, existing)) = latex_ends.iter_mut().find(|(k, _)| *k == env) {
                    *existing = index;
                } else {
                    latex_ends.push((env, index));
                }
            }
            if first == b'\\'
                && let Some(env) = latex_env(trimmed)
                && let Some(&(_, end)) = latex_ends.iter().find(|(k, _)| *k == env)
            {
                latex.push((index, end));
            }
            if first == b':'
                && let Some(name) = drawer(trimmed)
            {
                *drawers.at_mut(index) = end_drawer;
                if name.eq_ignore_ascii_case("end") {
                    end_drawer = Some(index);
                }
            }
        }
        ends.reverse();
        latex.reverse();
        dynamic.reverse();
        Self {
            ends,
            drawers,
            latex,
            dynamic,
        }
    }

    pub(in crate::reader) fn block_end(&self, index: usize) -> Option<usize> {
        lookup_pos(&self.ends, index)
    }

    pub(in crate::reader) fn closes_opaque_block(&self, index: usize) -> bool {
        self.ends
            .iter()
            .chain(&self.latex)
            .chain(&self.dynamic)
            .any(|&(_, end)| end == index)
            || self.drawers.contains(&Some(index))
    }

    pub(in crate::reader) fn opaque_end(&self, index: usize) -> Option<usize> {
        self.block_end(index)
            .or(self.drawers.copy_at(index))
            .or_else(|| lookup_pos(&self.latex, index))
            .or_else(|| lookup_pos(&self.dynamic, index))
    }

    pub(in crate::reader) fn headings<'a>(
        &self,
        lines: &'a [&'a str],
    ) -> impl Iterator<Item = (usize, i64, &'a str)> {
        let mut index = 0;
        std::iter::from_fn(move || {
            while let Some(line) = lines.get(index) {
                let position = index;
                index = self.opaque_end(index).unwrap_or(index) + 1;
                if let Some((level, title)) = heading(line) {
                    return Some((position, level, title));
                }
            }
            None
        })
    }

    /// Returns the index after the footnote definition that starts at
    /// `lines[start]`. In Pandoc, two blank lines end a definition, unless a
    /// list or a grid table before them takes them. A list takes all of them,
    /// but only two after an item that is its marker line alone.
    pub(in crate::reader) fn note_end(&self, lines: &[&str], start: usize, fancy: bool) -> usize {
        let blank_lines = |index| {
            let rest = lines.get(index..).unwrap_or_default();
            rest.iter()
                .take_while(|line| line.trim().is_empty())
                .count()
        };
        let marker_line = |indent| OpenList {
            indent,
            on_marker_line: true,
        };
        let body = lines
            .get(start)
            .and_then(|line| note_definition(line))
            .map_or("", |(_, body)| body);
        let mut list: Option<OpenList> = None;
        let mut index = start;
        while let Some(&source) = lines.get(index) {
            let line = if index == start { body } else { source };
            if index > start && (heading(line).is_some() || note_definition(line).is_some()) {
                break;
            }
            let blank = blank_lines(index);
            if blank > 0 {
                if blank > 1 {
                    match &list {
                        None => break,
                        Some(open) if open.on_marker_line && blank > 2 => break,
                        Some(open) if open.on_marker_line => list = None,
                        Some(_) => {}
                    }
                }
                index += blank;
                continue;
            }
            let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
            list = match list {
                Some(open) if indent > open.indent => Some(OpenList {
                    on_marker_line: false,
                    ..open
                }),
                _ => marker(line, fancy).map(|item| marker_line(item.indent)),
            };
            if let Some(count) = grid_table_len(lines.get(index..).unwrap_or_default()) {
                index += count;
                index += blank_lines(index);
                continue;
            }
            if let Some(end) = self
                .block_end(index)
                .or_else(|| lookup_pos(&self.dynamic, index))
            {
                index = end + 1;
                if list.is_none() && blank_lines(index) > 0 {
                    break;
                }
                continue;
            }
            index = self.opaque_end(index).unwrap_or(index) + 1;
        }
        index
    }
}

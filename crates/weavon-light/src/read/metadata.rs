//! The metadata lines at the start of a Txt2tags or a Muse document.

use weavon_ast::MetaValue;
use weavon_ast::slicing::SliceExt as _;

use super::{State, t2t_comment, trim_line};
use crate::Format;

/// A failure of the metadata lines. A syntax error gets its file name and
/// line number from the caller, which knows the sources.
pub(super) enum MetadataError {
    Other(crate::BoxError),
    Syntax {
        line: usize,
        column: usize,
        unexpected: String,
    },
}

impl From<crate::BoxError> for MetadataError {
    fn from(error: crate::BoxError) -> Self {
        Self::Other(error)
    }
}

impl MetadataError {
    /// Writes a syntax error as Pandoc does: the source name, the line and
    /// column in that source, the unexpected character, and the line with a
    /// caret under the column. `column` counts the characters before the
    /// error.
    pub(super) fn into_error(
        self,
        input: &str,
        names: &[(usize, &str)],
        lines: &[&str],
    ) -> crate::BoxError {
        let (line, column, unexpected) = match self {
            Self::Other(error) => return error,
            Self::Syntax {
                line,
                column,
                unexpected,
            } => (line, column + 1, unexpected),
        };
        let text = lines.get(line).copied().unwrap_or("");
        let offset = text.as_ptr() as usize - input.as_ptr() as usize;
        let source = names.partition_point(|&(start, _)| start <= offset);
        let (source_start, name) = source.checked_sub(1).map_or((0, ""), |i| names.copy_at(i));
        let row = 1 + weavon_core::shared::str_to(input, offset)
            .bytes()
            .skip(source_start)
            .filter(|&byte| byte == b'\n')
            .count();
        let name = if name.is_empty() {
            String::new()
        } else {
            weavon_ast::join_text!(weavon_ast::json::show_string(name), " ")
        };
        let message = format!(
            "Error at {name}(line {row}, column {column}):\nunexpected {unexpected}\n{text}\n{:>column$}",
            "^"
        );
        crate::BoxError(Box::new(weavon_core::Error::Parse(
            weavon_core::shared::text_owned(message),
        )))
    }
}

impl State<'_> {
    pub(super) fn metadata(&mut self, lines: &[&str]) -> std::result::Result<usize, MetadataError> {
        let mut start = 0;
        if self.inline.format == Format::T2t && self.inline.options.standalone {
            if lines.first().is_some_and(|line| line.is_empty()) {
                start = 1;
            } else {
                for (name, line) in ["title", "author", "date"].into_iter().zip(lines.iter()) {
                    let inlines = self.inline.parse(line, 0)?;
                    if !inlines.is_empty() {
                        let value = MetaValue::MetaInlines(inlines);
                        self.meta.insert(
                            name,
                            if name == "author" {
                                MetaValue::MetaList(vec![value])
                            } else {
                                value
                            },
                        );
                    }
                    start += 1;
                }
            }
            while let Some(line) = lines.get(start) {
                if let Some((name, value)) = line
                    .strip_prefix("%!")
                    .and_then(|text| text.split_once(':'))
                {
                    self.meta.insert(
                        name.trim(),
                        MetaValue::MetaString(weavon_core::shared::text_from(value.trim())),
                    );
                } else if !line.trim().is_empty() && !t2t_comment(line) {
                    break;
                }
                start += 1;
            }
        } else if self.inline.format == Format::Muse {
            start = self.muse_directives(lines)?;
        }
        Ok(start)
    }

    /// Reads the directives at the start of a Muse document, as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->
    /// does: `#`, a name of letters and `-` (it can be empty), a space or a
    /// tab, and a value that runs to a blank line or to the next `#` line.
    /// Blank lines can come between directives, but not before the first.
    fn muse_directives(&mut self, lines: &[&str]) -> std::result::Result<usize, MetadataError> {
        let mut start = 0;
        while let Some(line) = lines.get(start).filter(|line| line.starts_with('#')) {
            let rest = weavon_core::shared::str_from(line, 1);
            let name_end = rest
                .find(|c: char| !(c.is_alphabetic() || c == '-'))
                .unwrap_or(rest.len());
            let (name, after) = rest.split_at(name_end);
            if !after.starts_with([' ', '\t']) {
                let unexpected = after.chars().next().unwrap_or('\n');
                return Err(MetadataError::Syntax {
                    line: start,
                    column: 1 + name.chars().count(),
                    unexpected: weavon_ast::json::show_char(unexpected),
                });
            }
            let first = after.trim_start_matches([' ', '\t']);
            let mut end = start + 1;
            while lines.get(end).is_some_and(|next| {
                !trim_line(Format::Muse, next).is_empty() && !next.starts_with('#')
            }) {
                end += 1;
            }
            let value = std::iter::once(first)
                .chain(lines.at(start + 1..end).iter().copied())
                .map(|part| trim_line(Format::Muse, part))
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            if value.is_empty() {
                return Err(MetadataError::Syntax {
                    line: start,
                    column: line.chars().count(),
                    unexpected: "()".to_owned(),
                });
            }
            let inlines = self.inline.parse(&value, 0)?;
            self.meta.insert(name, MetaValue::MetaInlines(inlines));
            start = end;
            while lines
                .get(start)
                .is_some_and(|line| trim_line(Format::Muse, line).is_empty())
            {
                start += 1;
            }
        }
        Ok(start)
    }
}

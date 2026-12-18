use crate::CrateResult as Result;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Alignment, Block, ColWidth, MetaValue, Pandoc, Table};
use weavon_core::shared::stringify;
use weavon_layout as layout;
use weavon_layout::literal;
use weavon_templates::Val;

use super::State;
use super::blocks::{indent_text, section_number};
use super::tables::{display_width, pad, relative_width, wrap_cell};
use crate::output_limit;

impl<'a, 'd> State<'a, 'd> {
    pub(super) fn vim_tag(&self, label: &str, id: &str, wrap: bool) -> String {
        if id.is_empty() {
            return label.into();
        }
        let tag = weavon_data::concat4(
            "*",
            if id.starts_with(':') {
                ""
            } else {
                &self.vim_prefix
            },
            id,
            "*",
        );
        let label_width =
            display_width(label).saturating_add(label.bytes().filter(|&b| b == b'\n').count());
        let gap = self
            .columns
            .saturating_add(2)
            .saturating_sub(label_width.saturating_add(display_width(&tag)));
        if gap == 0 && wrap {
            let label =
                layout::hsep(label.split_whitespace().map(literal)).render(Some(self.columns));
            return format!("{:>width$}\n{label}", tag, width = self.columns + 2);
        }
        let gap = if label.is_empty() { gap } else { gap.max(1) };
        weavon_data::concat3(label, &(" ".repeat(gap)), &tag)
    }

    pub(super) fn vim_rule(&self) -> String {
        " *".repeat(self.columns / 2)
    }

    pub(super) fn vim_table(
        &self,
        table: &Table,
        rows: &[Vec<String>],
        headers: &[bool],
        caption: &str,
        mut widths: Vec<usize>,
    ) -> Result<String> {
        let has_multiline_para = table
            .head
            .rows
            .iter()
            .chain(
                table
                    .bodies
                    .iter()
                    .flat_map(|body| body.head.iter().chain(&body.body)),
            )
            .chain(&table.foot.rows)
            .flat_map(|row| &row.cells)
            .any(|cell| {
                cell.content.iter().any(|block| {
                    matches!(block, Block::Para(inlines) if inlines.contains(&weavon_ast::Inline::LineBreak))
                })
            });
        if has_multiline_para {
            return Ok("[TABLE]".into());
        }
        let multiline = rows.iter().flatten().any(|text| text.contains('\n'));
        let relative = table
            .col_specs
            .iter()
            .any(|col| col.width != ColWidth::ColWidthDefault);
        if multiline && !relative {
            for (i, width) in widths.iter_mut().enumerate() {
                *width = rows
                    .iter()
                    .flat_map(|row| row.at(i).trim_matches('\n').split('\n'))
                    .map(display_width)
                    .max()
                    .unwrap_or(0);
            }
        }
        for (i, (width, spec)) in widths.iter_mut().zip(&table.col_specs).enumerate() {
            let padding = usize::from(spec.align != Alignment::AlignDefault) * 2;
            if let ColWidth::ColWidth(fraction) = spec.width {
                let minimum = rows
                    .iter()
                    .flat_map(|row| row.at(i).split_whitespace())
                    .map(display_width)
                    .max()
                    .unwrap_or(0);
                let bound = relative_width(fraction, self.columns);
                let last = usize::from(i + 1 == table.col_specs.len()) * 2;
                *width = bound.saturating_sub(last).max(minimum + padding);
            } else {
                *width = width.saturating_add(padding);
            }
        }
        let line_width = widths
            .iter()
            .copied()
            .fold(4usize, usize::saturating_add)
            .saturating_add(widths.len());
        if line_width > self.budget {
            return Err(crate::BoxError::from(output_limit()));
        }
        let mut out = String::new();
        for (index, (row, header)) in rows.iter().zip(headers).enumerate() {
            if index > 0 {
                out.push('\n');
                if relative || multiline {
                    out.push('\n');
                }
            }
            let wrapped = row
                .iter()
                .zip(&widths)
                .map(|(text, &width)| {
                    if relative {
                        wrap_cell(text, width)
                    } else if multiline {
                        text.trim_matches('\n')
                            .split('\n')
                            .map(str::to_owned)
                            .collect()
                    } else {
                        vec![text.clone()]
                    }
                })
                .collect::<Vec<_>>();
            let height = wrapped.iter().map(Vec::len).max().unwrap_or(1);
            for y in 0..height {
                if out.len() > self.budget {
                    return Err(crate::BoxError::from(output_limit()));
                }
                if y > 0 {
                    out.push('\n');
                }
                out.push_str("    ");
                let line = wrapped
                    .iter()
                    .enumerate()
                    .map(|(i, lines)| {
                        pad(
                            lines.get(y).map_or("", String::as_str),
                            widths.copy_at(i),
                            table.col_specs.at(i).align,
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                out.push_str(line.trim_end());
                if *header && y + 1 == height {
                    out.push_str(if wrapped.last().is_some_and(|lines| lines.len() <= y) {
                        "  ~"
                    } else {
                        " ~"
                    });
                }
            }
        }
        let caption = caption.trim_matches('\n');
        if !caption.is_empty() {
            out.push_str("\n\n");
            out.push_str(&indent_text(caption, 4));
        }
        Ok(out)
    }
}

pub(super) fn vim_variables(
    doc: &Pandoc,
    vars: &mut weavon_templates::Context,
    state: &mut State<'_, '_>,
) -> Result<()> {
    let text = |name| {
        doc.meta
            .get(name)
            .map(weavon_core::shared::stringify_meta)
            .unwrap_or_default()
    };
    let author = match doc.meta.get("author") {
        Some(MetaValue::MetaList(authors)) => authors
            .iter()
            .map(weavon_core::shared::stringify_meta)
            .collect::<Vec<_>>()
            .join(", "),
        _ => text("author").into_string(),
    };
    let title = text("title");
    let title = if !title.is_empty() && !author.is_empty() {
        weavon_data::concat3(&title, " by ", &author)
    } else {
        title.into_string()
    };
    if !title.is_empty() {
        vars.insert(
            "combined-title",
            Val::text(weavon_data::concat2(
                &(" ".repeat(state.columns.saturating_sub(display_width(&title)) / 2)),
                &title,
            )),
        );
    }
    vars.insert(
        "modeline",
        Val::text(weavon_data::concat_slices(&[
            "vim:tw=",
            &weavon_data::usize_str(state.columns),
            ":sw=",
            &weavon_data::i64_str(state.options.tab_stop),
            ":ts=",
            &weavon_data::i64_str(state.options.tab_stop),
            ":ft=help:norl:et:",
        ])),
    );
    vars.insert(
        "toc-reminder",
        Val::text(format!(
            "{:>width$}",
            "Type |gO| to see the table of contents.",
            width = state.columns
        )),
    );
    if state.options.table_of_contents {
        let mut lines = Vec::new();
        let base = doc
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Header(b) => {
                    let (level, _, _) = &**b;
                    Some(*level)
                }
                _ => None,
            })
            .min()
            .unwrap_or(1);
        let mut sections: Vec<i64> = Vec::new();
        let mut unnumbered = None;
        for block in &doc.blocks {
            let Block::Header(b) = block else {
                continue;
            };
            let (level, attr, xs) = &**b;
            if *level > state.options.toc_depth {
                continue;
            }
            let id = &attr.id;
            if id.is_empty() {
                continue;
            }
            if unnumbered.is_some_and(|ancestor| ancestor >= *level) {
                unnumbered = None;
            }
            if attr.has_class("unnumbered") {
                unnumbered = Some(*level);
            }
            let level = level.saturating_sub(base).clamp(0, 5) as usize + 1;
            let base_indent = (level - 1) * 2;
            let indent = " ".repeat(base_indent);
            let label = stringify(xs);
            let prefix = if state.options.number_sections && unnumbered.is_none() {
                sections.resize(level, 0);
                sections[level - 1] = sections.at(level - 1).saturating_add(1);
                let extra = if level >= 3 { 2 } else { 0 };
                weavon_data::concat3(
                    &(" ".repeat(base_indent + extra)),
                    &section_number(&sections),
                    " ",
                )
            } else {
                indent
            };
            let label = weavon_data::concat2(&prefix, &label);
            let target = weavon_data::concat4("|", &(state.vim_prefix), id, "|");
            let available = state
                .columns
                .saturating_add(1)
                .saturating_sub(display_width(&target));
            let line = if display_width(&label) + 4 > available {
                let take = available.saturating_sub(3).max(prefix.len());
                let mut short = label.chars().take(take).collect::<String>();
                if short.ends_with(' ') && short.len() > prefix.len() {
                    short.pop();
                    short.push('.');
                }
                weavon_data::concat3(&short, "... ", &target)
            } else {
                weavon_data::concat5(
                    &label,
                    " ",
                    &(".".repeat(available - display_width(&label) - 1)),
                    " ",
                    &target,
                )
            };
            lines.push(line);
        }
        if !lines.is_empty() {
            vars.insert("toc", Val::text(lines.join("\n")));
        }
    }
    Ok(())
}

pub(super) fn dimension_pixels(
    dimension: &weavon_html::shared::Dimension,
    dpi: i64,
) -> Option<String> {
    use weavon_html::shared::{Dimension, Unit};
    let pixels = match dimension {
        Dimension::Pixel(value) => return Some(value.clone()),
        Dimension::Length(value, unit) => match unit {
            Unit::Inch => value * dpi as f64,
            Unit::Centimeter => value / 2.54 * dpi as f64,
            Unit::Millimeter => value / 25.4 * dpi as f64,
            Unit::Point => value / 72.0 * dpi as f64,
            Unit::Pica => value / 6.0 * dpi as f64,
            Unit::Em => value * (16.5 / 96.0) * dpi as f64,
            Unit::Percent => return None,
        },
    };
    pixels.is_finite().then(|| format!("{}", pixels.floor()))
}

pub(super) fn vim_help(input: &str) -> Option<&str> {
    let topic = input
        .strip_prefix(":h ")
        .or_else(|| input.strip_prefix(":help "))?
        .trim();
    (!topic.is_empty() && !topic.contains(char::is_whitespace)).then_some(topic)
}

pub(super) fn vim_url(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("://")?;
    let path = rest
        .strip_prefix("vimhelp.org/")
        .or_else(|| rest.strip_prefix("neo.vimhelp.org/"))
        .or_else(|| rest.strip_prefix("neovim.io/doc/user/"))?;
    let (file, topic) = path.split_once('#').unwrap_or((path, ""));
    let file = file.strip_suffix(".html")?;
    if !topic.is_empty() {
        Some(topic.into())
    } else if file.ends_with(".txt") {
        Some(file.into())
    } else {
        Some(weavon_data::concat2(file, ".txt"))
    }
}

pub(super) fn vim_heading_case(text: &str) -> String {
    let mut keep_case = false;
    let mut result = String::new();
    for ch in text.chars() {
        if ch == '`' {
            keep_case = !keep_case;
            result.push(ch);
        } else if keep_case {
            result.push(ch);
        } else {
            result.extend(ch.to_uppercase());
        }
    }
    result
}

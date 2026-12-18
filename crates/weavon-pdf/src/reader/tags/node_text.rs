use super::*;

/// Returns `true` when a space belongs between two runs across a group/wrapper
/// boundary (where `assemble()` trims outer whitespace).
pub(super) fn boundary_needs_space(before: &TextRun, after: &TextRun) -> bool {
    before.text.ends_with(char::is_whitespace)
        || after.text.starts_with(char::is_whitespace)
        || separator(before, after) == Separator::Space
}

/// Returns `true` when an `L` -> `LI` -> `Lbl` label is a definition term
/// rather than a bullet or checkbox list marker.
pub(super) fn is_definition_term(label: &str) -> bool {
    let trimmed = label.trim();
    if trimmed.is_empty() {
        return false;
    }
    if weavon_ast::is_name!(
        trimmed,
        "-" | "--"
            | "*"
            | "+"
            | "•"
            | "–"
            | "—"
            | "◦"
            | "▪"
            | "▸"
            | "‣"
            | "⁃"
            | "○"
            | "●"
            | "■"
            | "□"
            | "☐"
            | "☑"
            | "☒"
            | "[ ]"
            | "[x]"
            | "[X]"
    ) {
        return false;
    }
    let mut chars = trimmed.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && super::super::layout::is_bullet(c)
    {
        return false;
    }
    true
}

/// Renders pieces as inlines. `previous` is the last run before the
/// pieces, for the space at the start.
pub(super) fn render<'r>(
    pieces: &[Piece<'r>],
    ignore: Ignore,
    previous: &mut Option<&'r TextRun>,
) -> Vec<Inline> {
    let mut out = Vec::new();
    let mut group: Vec<&'r TextRun> = Vec::new();
    let flush = |group: &mut Vec<&'r TextRun>,
                 out: &mut Vec<Inline>,
                 previous: &mut Option<&'r TextRun>| {
        if let Some(last) = group.last() {
            *previous = Some(*last);
            out.extend(assemble(group, ignore));
            group.clear();
        }
    };
    for piece in pieces {
        match piece {
            Piece::Run(run) => {
                if group.is_empty()
                    && let Some(before) = *previous
                    && boundary_needs_space(before, run)
                {
                    out.push(Inline::Space);
                }
                group.push(run);
            }
            Piece::Wrap(wrap, inner) => {
                flush(&mut group, &mut out, previous);
                if let (Some(before), Some(first)) = (*previous, first_run(inner))
                    && boundary_needs_space(before, first)
                {
                    out.push(Inline::Space);
                }
                let mut inner_ignore = ignore;
                match wrap {
                    Wrap::Strong => inner_ignore.bold = true,
                    Wrap::Emph => inner_ignore.italic = true,
                    Wrap::Code => inner_ignore.monospace = true,
                    Wrap::Plain | Wrap::Link(_) => {}
                }
                let mut inner_previous = None;
                let content = clean(render(inner, inner_ignore, &mut inner_previous));
                if let Some(last) = inner_previous {
                    *previous = Some(last);
                }
                if content.is_empty() {
                    continue;
                }
                match wrap {
                    Wrap::Plain => out.extend(content),
                    Wrap::Strong => out.push(Inline::Strong(content)),
                    Wrap::Emph => out.push(Inline::Emph(content)),
                    Wrap::Code => {
                        out.push(Inline::code(Attr::default(), text::plain(&content).into()));
                    }
                    Wrap::Link(uri) => {
                        out.push(Inline::link(
                            Attr::default(),
                            content,
                            Target::new(uri.as_str(), ""),
                        ));
                    }
                }
            }
            Piece::Image(alt) => {
                flush(&mut group, &mut out, previous);
                out.push(Inline::Space);
                out.push(image(alt));
                out.push(Inline::Space);
            }
            Piece::Text(value) => {
                flush(&mut group, &mut out, previous);
                out.push(Inline::Space);
                out.extend(words(value));
                out.push(Inline::Space);
            }
        }
    }
    flush(&mut group, &mut out, previous);
    out
}

pub(super) fn collect_runs<'r>(pieces: &[Piece<'r>], out: &mut Vec<&'r TextRun>) {
    for piece in pieces {
        match piece {
            Piece::Run(run) => out.push(run),
            Piece::Wrap(_, inner) => collect_runs(inner, out),
            Piece::Image(_) | Piece::Text(_) => {}
        }
    }
}

pub(super) fn first_run<'r>(pieces: &[Piece<'r>]) -> Option<&'r TextRun> {
    pieces.iter().find_map(|piece| match piece {
        Piece::Run(run) => Some(*run),
        Piece::Wrap(_, inner) => first_run(inner),
        Piece::Image(_) | Piece::Text(_) => None,
    })
}

/// Joins the runs of a code block into lines. A larger baseline gap
/// between two lines gives empty lines.
pub(super) fn code_text(runs: &[&TextRun]) -> String {
    let mut lines: Vec<(f64, f64, String)> = Vec::new();
    let mut previous: Option<&TextRun> = None;
    for run in runs {
        match (previous, lines.last_mut()) {
            (Some(before), Some((_, _, line))) if text::same_line(before, run) => {
                if separator(before, run) == Separator::Space {
                    line.push(' ');
                }
                line.push_str(&run.text);
            }
            _ => lines.push((run.y, run.font_size, run.text.clone())),
        }
        previous = Some(run);
    }
    let first_size = lines.first().map_or(0.1, |l| l.1.max(0.1));
    let step = lines
        .windows(2)
        .filter_map(|pair| match pair {
            [a, b] => Some(a.0 - b.0),
            _ => None,
        })
        .filter(|delta| *delta > 0.5 * first_size)
        .fold(f64::INFINITY, f64::min);
    let mut out = String::new();
    let mut prev_y: Option<f64> = None;
    for &(y, _, ref line) in &lines {
        if let Some(py) = prev_y {
            out.push('\n');
            let delta = py - y;
            if step.is_finite() && delta > step * 1.5 {
                let blank = ((delta / step).round() as usize).saturating_sub(1).min(10);
                for _ in 0..blank {
                    out.push('\n');
                }
            }
        }
        prev_y = Some(y);
        out.push_str(line.trim_end());
    }
    out
}

/// Removes a bullet character at the start of the first paragraph.
pub(super) fn strip_marker(body: &mut [Block]) {
    let Some(Block::Para(inlines) | Block::Plain(inlines)) = body.first_mut() else {
        return;
    };
    let Some(Inline::Str(first)) = inlines.first_mut() else {
        return;
    };
    let Some(c) = first.chars().next() else {
        return;
    };
    if !super::super::layout::is_bullet(c) {
        return;
    }
    first.drain(..c.len_utf8());
    if first.is_empty() {
        let drop = if matches!(inlines.get(1), Some(Inline::Space)) {
            2
        } else {
            1
        };
        let mut i = 0;
        inlines.retain(|_| {
            let keep = i >= drop;
            i += 1;
            keep
        });
    }
}

/// Makes a list tight when each item has at most one paragraph: the
/// paragraphs become plain blocks.
pub(crate) fn tighten(bodies: &mut [Vec<Block>]) {
    let tight = bodies.iter().all(|body| {
        body.iter()
            .filter(|block| matches!(block, Block::Para(_)))
            .count()
            <= 1
            && !matches!(body.get(1), Some(Block::Para(_)))
    });
    if !tight {
        return;
    }
    for body in bodies {
        if let Some(block) = body.first_mut()
            && let Block::Para(inlines) = block
        {
            *block = Block::Plain(std::mem::take(inlines));
        }
    }
}

/// Returns ordered list attributes when each label is a number, a letter
/// or a roman number with a delimiter.
pub(crate) fn ordered_attributes(labels: &[&str]) -> Option<ListAttributes> {
    let first = labels.first()?;
    let delim = if first.starts_with('(') && first.ends_with(')') {
        ListNumberDelim::TwoParens
    } else if first.ends_with(')') {
        ListNumberDelim::OneParen
    } else if first.ends_with('.') {
        ListNumberDelim::Period
    } else {
        return None;
    };
    let core = |label: &str| -> Option<String> {
        let label = label.trim();
        let label = label.strip_prefix('(').unwrap_or(label);
        let label = label
            .strip_suffix(')')
            .or_else(|| label.strip_suffix('.'))?;
        (!label.is_empty()).then(|| label.to_owned())
    };
    let cores: Vec<String> = labels
        .iter()
        .map(|label| core(label))
        .collect::<Option<_>>()?;
    let first_core = cores.first()?;
    let (style, start) = if cores
        .iter()
        .all(|core| core.bytes().all(|b| b.is_ascii_digit()))
    {
        (ListNumberStyle::Decimal, first_core.parse().ok()?)
    } else if (first_core == "i" || first_core == "I")
        && cores.iter().all(|core| roman(core).is_some())
    {
        let style = if first_core == "i" {
            ListNumberStyle::LowerRoman
        } else {
            ListNumberStyle::UpperRoman
        };
        (style, 1)
    } else if cores
        .iter()
        .all(|core| core.len() == 1 && core.bytes().all(|b| b.is_ascii_lowercase()))
    {
        (
            ListNumberStyle::LowerAlpha,
            i64::from(first_core.as_bytes().first().copied().unwrap_or(b'a') - b'a') + 1,
        )
    } else if cores
        .iter()
        .all(|core| core.len() == 1 && core.bytes().all(|b| b.is_ascii_uppercase()))
    {
        (
            ListNumberStyle::UpperAlpha,
            i64::from(first_core.as_bytes().first().copied().unwrap_or(b'A') - b'A') + 1,
        )
    } else {
        return None;
    };
    Some(ListAttributes {
        start,
        style,
        delim,
    })
}

pub(super) fn roman(text: &str) -> Option<i64> {
    let mut total = 0i64;
    let mut previous = 0i64;
    for c in text.chars().rev() {
        let value = match c.to_ascii_lowercase() {
            'i' => 1,
            'v' => 5,
            'x' => 10,
            'l' => 50,
            'c' => 100,
            _ => return None,
        };
        if value < previous {
            total -= value;
        } else {
            total += value;
            previous = value;
        }
    }
    (total > 0).then_some(total)
}

use weavon_core::shared::parse_roman_numeral;
use weavon_core::{Context, Result};
use weavon_pages::DocumentSummary;

use crate::UnderstandOptions;
use crate::runs::TextRun;
use crate::segments::{SEGMENT_GAP_EM, TextLine, needs_space, split_at_gaps};

const BODY_RUNS_PER_CHECK: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Band {
    Header,
    Footer,
}

pub(crate) struct MarginLine<'p> {
    pub(crate) band: Band,
    pub(crate) line: TextLine<'p>,
}

pub(crate) struct Margins<'p> {
    pub(crate) body: Vec<TextRun<'p>>,
    pub(crate) running: Vec<MarginLine<'p>>,
}

pub(crate) fn split<'p>(
    runs: Vec<TextRun<'p>>,
    page_height: f32,
    summary: Option<&DocumentSummary>,
    options: &UnderstandOptions,
    context: &Context,
) -> Result<Margins<'p>> {
    let header_end = page_height * band_ratio(options.header_band_ratio);
    let footer_start = page_height * (1.0 - band_ratio(options.footer_band_ratio));
    let mut body = Vec::new();
    let mut header = Vec::new();
    let mut footer = Vec::new();
    for run in runs {
        let middle = run.bbox.center().y();
        if (0.0..header_end).contains(&middle) {
            header.push(run);
        } else if middle > footer_start && middle <= page_height {
            footer.push(run);
        } else {
            body.push(run);
        }
    }
    let mut running = Vec::new();
    for (band, runs) in [(Band::Header, header), (Band::Footer, footer)] {
        for line in band_lines(runs) {
            let text = joined(&line);
            let repeated = summary.is_some_and(|summary| {
                summary.is_repeated_running_text(&text, band == Band::Header)
            });
            let pieces = if repeated || is_page_number(&text) {
                vec![line]
            } else {
                split_at_gaps(line)
            };
            for piece in pieces {
                if repeated
                    || (is_page_number(&joined(&piece)) && !beside_body(&piece, &body, context)?)
                {
                    if let Some(line) = TextLine::new(piece)? {
                        running.push(MarginLine { band, line });
                    }
                } else {
                    body.extend(piece);
                }
            }
        }
    }
    Ok(Margins { body, running })
}

fn joined(runs: &[TextRun<'_>]) -> String {
    let mut text = String::new();
    for (index, run) in runs.iter().enumerate() {
        if index > 0 && needs_space(&runs[index - 1], run) {
            text.push(' ');
        }
        text.push_str(run.text);
    }
    text
}

fn beside_body(piece: &[TextRun<'_>], body: &[TextRun<'_>], context: &Context) -> Result<bool> {
    for chunk in body.chunks(BODY_RUNS_PER_CHECK) {
        context.check_deadline()?;
        let beside = piece.iter().any(|run| {
            chunk.iter().any(|other| {
                let overlap =
                    run.bbox.y1().min(other.bbox.y1()) - run.bbox.y0().max(other.bbox.y0());
                let gap = (other.bbox.x0() - run.bbox.x1()).max(run.bbox.x0() - other.bbox.x1());
                overlap > 0.0 && gap <= SEGMENT_GAP_EM * run.size.max(other.size)
            })
        });
        if beside {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn band_ratio(ratio: f32) -> f32 {
    if ratio.is_nan() {
        0.0
    } else {
        ratio.clamp(0.0, 0.5)
    }
}

fn band_lines(mut runs: Vec<TextRun<'_>>) -> Vec<Vec<TextRun<'_>>> {
    runs.sort_by(|a, b| {
        a.bbox
            .y0()
            .total_cmp(&b.bbox.y0())
            .then(a.bbox.x0().total_cmp(&b.bbox.x0()))
    });
    let mut lines: Vec<(f32, Vec<TextRun<'_>>)> = Vec::new();
    for run in runs {
        match lines.last_mut() {
            Some((bottom, line)) if run.bbox.center().y() <= *bottom => {
                *bottom = bottom.max(run.bbox.y1());
                line.push(run);
            }
            _ => lines.push((run.bbox.y1(), vec![run])),
        }
    }
    lines
        .into_iter()
        .map(|(_, mut line)| {
            line.sort_by(|a, b| a.bbox.x0().total_cmp(&b.bbox.x0()));
            line
        })
        .collect()
}

pub(crate) fn is_page_number(text: &str) -> bool {
    let spaced = text.replace('/', " / ");
    let core = spaced.trim_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '-' | '\u{2013}' | '\u{2014}' | '|' | '[' | ']' | '(' | ')'
            )
    });
    let tokens: Vec<&str> = core.split_whitespace().collect();
    let numbers = match tokens.as_slice() {
        [label, rest @ ..]
            if ["page", "pg.", "p."]
                .iter()
                .any(|prefix| label.eq_ignore_ascii_case(prefix)) =>
        {
            rest
        }
        all => all,
    };
    match numbers {
        [number] => is_numeral(number),
        [number, of, total] if of.eq_ignore_ascii_case("of") || *of == "/" => {
            is_numeral(number) && is_numeral(total)
        }
        _ => false,
    }
}

fn is_numeral(token: &str) -> bool {
    let digits = token.len() <= 6 && token.bytes().all(|byte| byte.is_ascii_digit());
    !token.is_empty() && (digits || token.len() <= 8 && is_roman_numeral(token))
}

fn is_roman_numeral(token: &str) -> bool {
    const LETTERS: [(u64, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let Some(mut value) = parse_roman_numeral(token) else {
        return false;
    };
    let mut canonical = String::new();
    for (unit, letters) in LETTERS {
        while value >= unit {
            canonical.push_str(letters);
            value -= unit;
        }
    }
    canonical.eq_ignore_ascii_case(token)
}

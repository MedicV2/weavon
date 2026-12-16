use weavon_core::{Context, Result};
use weavon_pages::{PageImage, Rect};

use crate::runs::union;
use crate::segments::TextLine;
use crate::tables::{self, CellBudget, Piece, TableModel};

const MAX_CUT_DEPTH: usize = 32;
const GUTTER_EM: f32 = 1.0;
const COLUMN_EM: f32 = 4.0;
const CLOSE_STRIP_EM: f32 = 0.8;
const TOUCH: f32 = 0.5;

pub(crate) enum Element<'p> {
    Text(TextLine<'p>),
    Image(&'p PageImage),
    Table(TableModel<'p>),
}

impl Element<'_> {
    pub(crate) fn bbox(&self) -> Rect {
        match self {
            Self::Text(line) => line.bbox,
            Self::Image(image) => image.bbox,
            Self::Table(table) => table.bbox,
        }
    }
}

pub(crate) struct Strip<'p> {
    pub(crate) elements: Vec<Element<'p>>,
    pub(crate) bbox: Rect,
}

type Gap = (f32, f32);

struct Section<'p> {
    strips: Vec<Strip<'p>>,
    gutters: Vec<Gap>,
}

pub(crate) fn reading_order<'p>(
    elements: Vec<Element<'p>>,
    em: f32,
    context: &Context,
    budget: &mut CellBudget,
) -> Result<Vec<Vec<Element<'p>>>> {
    let mut flows = Vec::new();
    cut(elements, 0, em, context, budget, &mut flows)?;
    Ok(flows)
}

fn cut<'p>(
    elements: Vec<Element<'p>>,
    depth: usize,
    em: f32,
    context: &Context,
    budget: &mut CellBudget,
    flows: &mut Vec<Vec<Element<'p>>>,
) -> Result<()> {
    context.check_deadline()?;
    for piece in tables::split_borderless(strips(elements)?, em, budget, context)? {
        let strips = match piece {
            Piece::Table(table) => {
                flows.push(vec![Element::Table(table)]);
                continue;
            }
            Piece::Strips(strips) => strips,
        };
        for section in sections(strips, em) {
            if section.gutters.is_empty() || depth >= MAX_CUT_DEPTH {
                flows.push(
                    section
                        .strips
                        .into_iter()
                        .flat_map(|strip| strip.elements)
                        .collect(),
                );
                continue;
            }
            for column in columns(section) {
                cut(column, depth + 1, em, context, budget, flows)?;
            }
        }
    }
    Ok(())
}

fn strips(mut elements: Vec<Element<'_>>) -> Result<Vec<Strip<'_>>> {
    elements.sort_by(|a, b| a.bbox().y0().total_cmp(&b.bbox().y0()));
    let mut strips: Vec<Strip<'_>> = Vec::new();
    for element in elements {
        let rect = element.bbox();
        match strips.last_mut() {
            Some(strip) if rect.y0() < strip.bbox.y1() - TOUCH => {
                strip.bbox = union(strip.bbox, rect)?;
                strip.elements.push(element);
            }
            _ => strips.push(Strip {
                elements: vec![element],
                bbox: rect,
            }),
        }
    }
    for strip in &mut strips {
        strip
            .elements
            .sort_by(|a, b| a.bbox().x0().total_cmp(&b.bbox().x0()));
    }
    Ok(strips)
}

struct StripGaps {
    free: Vec<Gap>,
    interior: Vec<Gap>,
}

fn spans<'s>(strip: &'s Strip<'_>) -> impl Iterator<Item = Gap> + 's {
    strip
        .elements
        .iter()
        .map(|element| (element.bbox().x0(), element.bbox().x1()))
}

fn strip_gaps(spans: impl Iterator<Item = Gap>, extent: Gap, em: f32) -> StripGaps {
    let mut occupied: Vec<Gap> = Vec::new();
    let mut spans: Vec<Gap> = spans.collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (x0, x1) in spans {
        match occupied.last_mut() {
            Some(last) if x0 <= last.1 + TOUCH => last.1 = last.1.max(x1),
            _ => occupied.push((x0, x1)),
        }
    }
    let mut free = Vec::new();
    let mut interior = Vec::new();
    let mut edge = extent.0;
    for (index, &(x0, x1)) in occupied.iter().enumerate() {
        if x0 > edge {
            free.push((edge, x0));
            let wide_sides = index > 0 && {
                let left = occupied[index - 1];
                left.1 - left.0 >= COLUMN_EM * em && x1 - x0 >= COLUMN_EM * em
            };
            if wide_sides && x0 - edge >= GUTTER_EM * em {
                interior.push((edge, x0));
            }
        }
        edge = edge.max(x1);
    }
    if extent.1 > edge {
        free.push((edge, extent.1));
    }
    StripGaps { free, interior }
}

fn intersect(a: &[Gap], b: &[Gap], em: f32) -> Vec<Gap> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let (x0, x1) = (a[i].0.max(b[j].0), a[i].1.min(b[j].1));
        if x1 - x0 >= GUTTER_EM * em {
            out.push((x0, x1));
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

fn close(upper: &Strip<'_>, lower: &Strip<'_>, em: f32) -> bool {
    lower.bbox.y0() - upper.bbox.y1() <= CLOSE_STRIP_EM * em
}

fn continues_column(upper: &Strip<'_>, lower: &Strip<'_>, em: f32) -> bool {
    close(upper, lower, em)
        && upper.bbox.x0() < lower.bbox.x1()
        && lower.bbox.x0() < upper.bbox.x1()
}

struct Span {
    start: usize,
    end: usize,
    gutters: Vec<Gap>,
}

fn sections(strips: Vec<Strip<'_>>, em: f32) -> Vec<Section<'_>> {
    let Some(extent) = strips
        .iter()
        .map(|strip| (strip.bbox.x0(), strip.bbox.x1()))
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    else {
        return Vec::new();
    };
    let gaps: Vec<StripGaps> = strips
        .iter()
        .map(|strip| strip_gaps(spans(strip), extent, em))
        .collect();
    let mut found = Vec::new();
    let mut index = 0;
    while index < strips.len() {
        let Some(seed) = seed(&strips, &gaps, index, extent, em) else {
            index += 1;
            continue;
        };
        let floor = found.last().map_or(0, |span: &Span| span.end);
        let span = grow_span(&strips, &gaps, seed, floor, em);
        index = span.end;
        found.push(span);
    }
    let mut rest = strips.into_iter();
    let mut next = 0;
    let mut sections = Vec::new();
    for span in found {
        if span.start > next {
            sections.push(Section {
                strips: rest.by_ref().take(span.start - next).collect(),
                gutters: Vec::new(),
            });
        }
        sections.push(Section {
            strips: rest.by_ref().take(span.end - span.start).collect(),
            gutters: span.gutters,
        });
        next = span.end;
    }
    let tail: Vec<Strip<'_>> = rest.collect();
    if !tail.is_empty() {
        sections.push(Section {
            strips: tail,
            gutters: Vec::new(),
        });
    }
    sections
}

fn seed(
    strips: &[Strip<'_>],
    gaps: &[StripGaps],
    index: usize,
    extent: Gap,
    em: f32,
) -> Option<Span> {
    if !gaps[index].interior.is_empty() {
        return Some(Span {
            start: index,
            end: index + 1,
            gutters: gaps[index].interior.clone(),
        });
    }
    let upper = &strips[index];
    let lower = strips
        .get(index + 1)
        .filter(|lower| close(upper, lower, em))?;
    let above = index.checked_sub(1).map(|above| &strips[above]);
    if above.is_some_and(|above| continues_column(above, upper, em))
        || strips
            .get(index + 2)
            .is_some_and(|below| continues_column(lower, below, em))
    {
        return None;
    }
    let gutters = strip_gaps(spans(upper).chain(spans(lower)), extent, em).interior;
    (!gutters.is_empty()).then_some(Span {
        start: index,
        end: index + 2,
        gutters,
    })
}

fn grow_span(
    strips: &[Strip<'_>],
    gaps: &[StripGaps],
    mut span: Span,
    floor: usize,
    em: f32,
) -> Span {
    while span.end < strips.len() {
        let end = span.end;
        let joined = intersect(&span.gutters, &gaps[end].free, em);
        let near = !gaps[end].interior.is_empty() || close(&strips[end - 1], &strips[end], em);
        if joined.is_empty() || !near {
            break;
        }
        span.gutters = joined;
        span.end += 1;
    }
    while span.start > floor {
        let start = span.start;
        let joined = intersect(&span.gutters, &gaps[start - 1].free, em);
        if joined.is_empty() || !close(&strips[start - 1], &strips[start], em) {
            break;
        }
        span.gutters = joined;
        span.start -= 1;
    }
    span
}

fn columns(section: Section<'_>) -> Vec<Vec<Element<'_>>> {
    let mut middles: Vec<f32> = section
        .gutters
        .iter()
        .map(|&(x0, x1)| (x0 + x1) / 2.0)
        .collect();
    middles.sort_by(f32::total_cmp);
    let mut columns: Vec<Vec<Element<'_>>> = (0..=middles.len()).map(|_| Vec::new()).collect();
    for element in section.strips.into_iter().flat_map(|strip| strip.elements) {
        let center = element.bbox().center().x();
        let column = middles.partition_point(|&middle| middle < center);
        columns[column].push(element);
    }
    columns.retain(|column| !column.is_empty());
    columns
}

use weavon_ast::{Attr, Block, Caption, Inline, Target};
use weavon_core::Result;
use weavon_pages::{PageImage, Rect};

use crate::BlockKind;
use crate::flow::Draft;
use crate::runs::union;

const CAPTION_GAP_EM: f32 = 2.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaptionKind {
    Figure,
    Table,
}

pub(crate) fn caption_kind(text: &str) -> Option<CaptionKind> {
    let mut words = text.split_whitespace();
    let label = words.next()?.to_lowercase();
    let number = words.next()?.trim_end_matches([':', '.', ')', ',']);
    let kind = weavon_ast::match_name! { label.trim_end_matches('.'),
        "figure" | "fig" => CaptionKind::Figure,
        "table" => CaptionKind::Table,
        _ => return None,
    };
    let digits = number
        .trim_start_matches('S')
        .starts_with(|c: char| c.is_ascii_digit());
    let roman = !number.is_empty() && number.chars().all(|c| "IVXLC".contains(c));
    (digits || roman).then_some(kind)
}

pub(crate) fn figure_block(image: &PageImage) -> Block {
    let target = Target::new(image.key.as_str(), "");
    Block::figure(
        Attr::default(),
        Caption::default(),
        vec![Block::Plain(vec![Inline::image(
            Attr::default(),
            Vec::new(),
            target,
        )])],
    )
}

fn near(a: Rect, b: Rect, em: f32) -> bool {
    let vertical = (b.y0() - a.y1()).max(a.y0() - b.y1()).max(0.0);
    let overlap = a.x1().min(b.x1()) - a.x0().max(b.x0());
    vertical <= CAPTION_GAP_EM * em && overlap > 0.0
}

pub(crate) fn attach_captions(drafts: Vec<Draft>, em: f32) -> Result<Vec<Draft>> {
    let mut drafts: Vec<Option<Draft>> = drafts.into_iter().map(Some).collect();
    for index in 0..drafts.len() {
        let (wanted, order) = match drafts[index].as_ref().map(|draft| draft.kind) {
            Some(BlockKind::Figure) => (CaptionKind::Figure, [index + 1, index.wrapping_sub(1)]),
            Some(BlockKind::Table) => (CaptionKind::Table, [index.wrapping_sub(1), index + 1]),
            _ => continue,
        };
        let Some(bbox) = drafts[index].as_ref().map(|draft| draft.bbox) else {
            continue;
        };
        let found = order.into_iter().find(|&other| {
            drafts
                .get(other)
                .and_then(Option::as_ref)
                .is_some_and(|candidate| {
                    candidate.caption == Some(wanted) && near(bbox, candidate.bbox, em)
                })
        });
        let Some(caption) = found.and_then(|other| drafts[other].take()) else {
            continue;
        };
        if let Some(target) = drafts[index].as_mut() {
            attach(target, caption)?;
        }
    }
    Ok(drafts.into_iter().flatten().collect())
}

fn attach(target: &mut Draft, caption: Draft) -> Result<()> {
    let Block::Para(inlines) = caption.block else {
        return Ok(());
    };
    target.bbox = union(target.bbox, caption.bbox)?;
    let long = vec![Block::Plain(inlines.clone())];
    match &mut target.block {
        Block::Figure(figure) => {
            figure.1.long = long;
            if let Some(Block::Plain(content)) = figure.2.first_mut()
                && let Some(Inline::Image(image)) = content.first_mut()
            {
                image.1 = inlines;
            }
        }
        Block::Table(table) => table.caption.long = long,
        _ => {}
    }
    Ok(())
}

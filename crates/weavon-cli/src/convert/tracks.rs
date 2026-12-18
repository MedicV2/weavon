use weavon::Text;
use weavon::ast::walk::query_inlines;
use weavon::ast::{Attr, Caption, Row};
use weavon::shared::IntoText;

use super::*;
use crate::opts::{Opt, Parsed};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Track {
    Body,
    Notes,
    Comments,
    Images,
    Lang(String),
}

/// One `--map` option: keep a track, or with `-` drop it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    keep: bool,
    track: Track,
    name: String,
}

impl Step {
    fn parse(value: &str) -> Result<Self> {
        let (keep, name) = value
            .strip_prefix('-')
            .map_or((true, value), |name| (false, name));
        let track = weavon::ast::match_name! { name,
            "body" => Track::Body,
            "notes" => Track::Notes,
            "comments" => Track::Comments,
            "images" => Track::Images,
            _ => match name.strip_prefix("lang:") {
                Some(tag)
                    if !tag.is_empty()
                        && tag
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') =>
                {
                    Track::Lang(tag.to_ascii_lowercase())
                }
                _ => {
                    return Err(crate::opt_err_fmt(format_args!(
                        "weavon: --map {value} names no track. Give body, notes, comments, images or lang:TAG, with - before a track to drop it."
                    )));
                }
            },
        };
        Ok(Step {
            keep,
            track,
            name: name.to_owned(),
        })
    }
}

/// One `-o` of a command line with more than one, with its `--map` steps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputFile {
    /// The output file.
    pub path: String,
    /// The `--map` steps before this `-o`.
    pub map: Vec<Step>,
}

pub(crate) fn outputs(parsed: &Parsed) -> Result<(Vec<OutputFile>, Vec<Step>)> {
    let mut outputs = Vec::new();
    for (index, action) in parsed.actions.iter().enumerate() {
        if let (Opt::Output, Some(path)) = (action.opt, &action.value) {
            let output = OutputFile {
                path: path.clone(),
                map: Vec::new(),
            };
            outputs.push((index, output));
        }
    }
    let mut rest = Vec::new();
    for action in parsed.native.iter().filter(|action| action.name == "map") {
        let step = Step::parse(action.value.as_deref().unwrap_or_default())?;
        match outputs.iter_mut().find(|(index, _)| action.at <= *index) {
            Some((_, output)) => output.map.push(step),
            None => rest.push(step),
        }
    }
    if outputs.len() < 2 {
        let mut map = outputs
            .pop()
            .map(|(_, output)| output.map)
            .unwrap_or_default();
        map.append(&mut rest);
        return Ok((Vec::new(), map));
    }
    if !rest.is_empty() {
        return Err(crate::opt_err(
            "weavon: give each --map before the -o of its output.",
        ));
    }
    Ok((
        outputs.into_iter().map(|(_, output)| output).collect(),
        Vec::new(),
    ))
}

pub(super) fn select(doc: &mut Pandoc, steps: &[Step]) -> Result<()> {
    if steps.is_empty() {
        return Ok(());
    }
    let root = NodeTracks {
        lang: doc.meta.get("lang").map(weavon::shared::stringify_meta),
        ..NodeTracks::default()
    };
    let mut selection = Selection {
        steps,
        found: vec![false; steps.len()],
    };
    selection.blocks(&mut doc.blocks, &root);
    match steps
        .iter()
        .zip(&selection.found)
        .find(|(step, found)| step.keep && !**found)
    {
        Some((missing, _)) => Err(crate::opt_err_fmt(format_args!(
            "weavon: --map {} found nothing in the input.",
            missing.name
        ))),
        None => Ok(()),
    }
}

#[derive(Debug, Clone, Default)]
struct NodeTracks {
    notes: bool,
    comment: bool,
    image: bool,
    lang: Option<Text>,
}

impl NodeTracks {
    fn holds(&self, track: &Track) -> bool {
        match track {
            Track::Body => !self.notes,
            Track::Notes => self.notes,
            Track::Comments => self.comment,
            Track::Images => self.image,
            Track::Lang(range) => self
                .lang
                .as_ref()
                .is_some_and(|lang| lang_range_matches(range, lang)),
        }
    }

    fn tag(&mut self, attr: &Attr) {
        if let Some(lang) = attr.get("lang") {
            self.lang = Some(lang.into_text());
        }
    }
}

fn lang_range_matches(range: &str, lang: &str) -> bool {
    lang.get(..range.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(range))
        && matches!(lang.as_bytes().get(range.len()), None | Some(b'-'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kept {
    Empty,
    Dropped,
    Stays,
}

fn retain<T>(list: &mut Vec<T>, mut select: impl FnMut(&mut T) -> Kept) -> Kept {
    let mut kept = Kept::Empty;
    list.retain_mut(|node| {
        let node_kept = select(node);
        kept = kept.max(node_kept);
        node_kept != Kept::Dropped
    });
    kept
}

struct Selection<'a> {
    steps: &'a [Step],
    found: Vec<bool>,
}

impl Selection<'_> {
    fn leaf(&mut self, tracks: &NodeTracks) -> Kept {
        let mut stays = self.steps.first().is_some_and(|step| !step.keep);
        for (step, found) in self.steps.iter().zip(&mut self.found) {
            if tracks.holds(&step.track) {
                *found = true;
                stays = step.keep;
            }
        }
        if stays { Kept::Stays } else { Kept::Dropped }
    }

    fn blocks(&mut self, blocks: &mut Vec<Block>, tracks: &NodeTracks) -> Kept {
        retain(blocks, |block| self.block(block, tracks))
    }

    fn inlines(&mut self, inlines: &mut Vec<Inline>, tracks: &NodeTracks) -> Kept {
        retain(inlines, |inline| self.inline(inline, tracks))
    }

    fn items(&mut self, items: &mut Vec<Vec<Block>>, tracks: &NodeTracks) -> Kept {
        retain(items, |item| self.blocks(item, tracks))
    }

    fn rows(&mut self, rows: &mut [Row], tracks: &NodeTracks) -> Kept {
        let mut kept = Kept::Empty;
        for cell in rows.iter_mut().flat_map(|row| &mut row.cells) {
            kept = kept.max(self.blocks(&mut cell.content, tracks));
        }
        kept
    }

    fn caption(&mut self, caption: &mut Caption, tracks: &NodeTracks) -> Kept {
        let short = match &mut caption.short {
            Some(short) => self.inlines(short, tracks),
            None => Kept::Empty,
        };
        short.max(self.blocks(&mut caption.long, tracks))
    }

    fn block(&mut self, block: &mut Block, parent: &NodeTracks) -> Kept {
        let mut tracks = parent.clone();
        match block {
            Block::Div(div) => {
                tracks.notes |= div.0.has_class("notes");
                tracks.tag(&div.0);
            }
            Block::Figure(figure) => {
                query_inlines(&figure.2, |inline| {
                    tracks.image |= matches!(inline, Inline::Image(_));
                });
            }
            _ => {}
        }
        let tracks = &tracks;
        let kept = match block {
            Block::Plain(inlines) | Block::Para(inlines) => self.inlines(inlines, tracks),
            Block::Header(header) => self.inlines(&mut header.2, tracks),
            Block::LineBlock(lines) => retain(lines, |line| self.inlines(line, tracks)),
            Block::BlockQuote(blocks) => self.blocks(blocks, tracks),
            Block::Div(div) => self.blocks(&mut div.1, tracks),
            Block::OrderedList(list) => self.items(&mut list.1, tracks),
            Block::BulletList(items) => self.items(items, tracks),
            Block::DefinitionList(items) => retain(items, |(term, definitions)| {
                self.inlines(term, tracks)
                    .max(self.items(definitions, tracks))
            }),
            Block::Table(table) => {
                let mut kept = self
                    .caption(&mut table.caption, tracks)
                    .max(self.rows(&mut table.head.rows, tracks));
                for body in &mut table.bodies {
                    kept = kept
                        .max(self.rows(&mut body.head, tracks))
                        .max(self.rows(&mut body.body, tracks));
                }
                kept.max(self.rows(&mut table.foot.rows, tracks))
            }
            Block::Figure(figure) => self
                .caption(&mut figure.1, tracks)
                .max(self.blocks(&mut figure.2, tracks)),
            Block::CodeBlock(..) | Block::RawBlock(..) | Block::HorizontalRule => Kept::Empty,
        };
        if kept == Kept::Empty {
            self.leaf(tracks)
        } else {
            kept
        }
    }

    fn inline(&mut self, inline: &mut Inline, parent: &NodeTracks) -> Kept {
        let mut tracks = parent.clone();
        match inline {
            Inline::Span(span) => {
                tracks.comment |=
                    span.0.has_class("comment-start") || span.0.has_class("comment-end");
                tracks.tag(&span.0);
            }
            Inline::Image(_) => tracks.image = true,
            _ => {}
        }
        let tracks = &tracks;
        let kept = match inline {
            Inline::Emph(inlines)
            | Inline::Underline(inlines)
            | Inline::Strong(inlines)
            | Inline::Strikeout(inlines)
            | Inline::Superscript(inlines)
            | Inline::Subscript(inlines)
            | Inline::SmallCaps(inlines)
            | Inline::Quoted(_, inlines) => self.inlines(inlines, tracks),
            Inline::Link(target) | Inline::Image(target) => self.inlines(&mut target.1, tracks),
            Inline::Span(span) => self.inlines(&mut span.1, tracks),
            Inline::Cite(cite) => {
                let mut kept = Kept::Empty;
                for citation in &mut cite.0 {
                    kept = kept
                        .max(self.inlines(&mut citation.prefix, tracks))
                        .max(self.inlines(&mut citation.suffix, tracks));
                }
                kept.max(self.inlines(&mut cite.1, tracks))
            }
            Inline::Note(blocks) => self.blocks(blocks, tracks),
            Inline::Str(_)
            | Inline::Code(..)
            | Inline::Space
            | Inline::SoftBreak
            | Inline::LineBreak
            | Inline::Math(..)
            | Inline::RawInline(..) => Kept::Empty,
        };
        if kept == Kept::Empty {
            self.leaf(tracks)
        } else {
            kept
        }
    }
}

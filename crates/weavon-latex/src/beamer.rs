//! Beamer slides: frames, blocks, columns and notes.

use std::borrow::Cow;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::IntoText as _;

use weavon_ast::{Attr, Block, Inline};
use weavon_core::Result;
use weavon_core::shared::sections::slide_level;
use weavon_layout::Tape;

use crate::LatexWriter;
use crate::shared::{Dimension, parse_dimension};

/// The frame options that a class or an attribute of a slide heading can set.
const FRAME_OPTIONS: &[&str] = &[
    "allowdisplaybreaks",
    "allowframebreaks",
    "b",
    "c",
    "t",
    "environment",
    "label",
    "plain",
    "shrink",
    "standout",
    "noframenumbering",
    "squeeze",
];

/// A part of the document: a block, a section that a heading starts, or a
/// div that holds headings but is not a section.
enum Node<'b> {
    Block(&'b Block),
    /// A horizontal rule of the document level, which starts a new slide.
    Rule,
    Section {
        level: i64,
        attr: Cow<'b, Attr>,
        /// The identifier of the heading of a section div when the div has
        /// an identifier too.
        heading_id: Option<&'b str>,
        /// A rule before a section div opens an empty frame also at the slide level.
        from_div: bool,
        title: &'b [Inline],
        children: Vec<Node<'b>>,
    },
    /// A div that holds headings. The children are in sections of their
    /// own. When the first blocks of the div start with a heading,
    /// `heading_level` is its level, and the div closes the open sections of
    /// that level or deeper, as a heading does.
    Div {
        attr: &'b Attr,
        heading_level: Option<i64>,
        children: Vec<Node<'b>>,
    },
}

/// An open section: its level, its heading and its children so far.
type Frame<'b> = (i64, Option<(Cow<'b, Attr>, &'b [Inline])>, Vec<Node<'b>>);

/// Groups the blocks into sections by heading level.
///
/// A div whose first block is a heading, with only deeper headings after it,
/// is the section of that heading: the heading takes the identifier, the
/// classes and the attributes of the div. Each other div that holds a heading
/// at some level of divs is a [`Node::Div`].
///
/// Fails when the sections or the divs are nested deeper than `max_depth`.
fn sections<'b>(
    blocks: impl IntoIterator<Item = &'b Block>,
    slide_level: i64,
    max_depth: usize,
    split_rules: bool,
) -> Result<Vec<Node<'b>>> {
    let mut stack: Vec<Frame<'b>> = vec![(i64::MIN, None, Vec::new())];
    for block in blocks {
        let node = match block {
            Block::Header(b) => {
                let (level, attr, title) = &**b;
                close_sections(&mut stack, *level);
                if stack.len() > max_depth {
                    return Err(crate::too_deep());
                }
                stack.push((*level, Some((Cow::Borrowed(attr), title)), Vec::new()));
                continue;
            }
            Block::Div(b) => {
                let (attr, inner) = &**b;
                let depth = max_depth
                    .checked_sub(stack.len())
                    .ok_or_else(crate::too_deep)?;
                // A rule in a div is a block.
                let mut children = sections(inner, slide_level, depth, false)?;
                let holds_heading = children
                    .iter()
                    .any(|child| matches!(child, Node::Section { .. } | Node::Div { .. }));
                if !holds_heading {
                    Node::Block(block)
                } else if let Some(Block::Header(b)) = inner.first()
                    && is_section_div(attr, b.0, inner.at(1..))
                    && let [
                        Node::Section {
                            attr: section,
                            heading_id,
                            from_div,
                            ..
                        },
                    ] = children.as_mut_slice()
                {
                    *from_div = true;
                    let (level, heading, _) = &**b;
                    // Above the slide level, a heading with its own identifier
                    // keeps it, and the div keeps an anchor.
                    if !attr.id.is_empty() && !heading.id.is_empty() {
                        *heading_id = Some(&heading.id);
                    }
                    *section = Cow::Owned(combine(heading, attr));
                    close_sections(&mut stack, *level);
                    if let (Some(top), Some(node)) = (stack.last_mut(), children.pop()) {
                        top.2.push(node);
                    }
                    continue;
                } else {
                    // The div ends the open sections as the heading at the
                    // start of its first blocks does.
                    let heading_level = match children.first() {
                        Some(Node::Section { level, .. }) => Some(*level),
                        Some(Node::Div { heading_level, .. }) => *heading_level,
                        _ => None,
                    };
                    if let Some(level) = heading_level {
                        close_sections(&mut stack, level);
                    }
                    Node::Div {
                        attr,
                        heading_level,
                        children,
                    }
                }
            }
            Block::HorizontalRule if split_rules => {
                // A rule ends the blocks of a slide and starts a new slide.
                close_sections(&mut stack, slide_level.saturating_add(1));
                Node::Rule
            }
            other => Node::Block(other),
        };
        if let Some(top) = stack.last_mut() {
            top.2.push(node);
        }
    }
    close_sections(&mut stack, i64::MIN);
    Ok(stack.pop().map(|entry| entry.2).unwrap_or_default())
}

fn close_sections(stack: &mut Vec<Frame<'_>>, level: i64) {
    while stack.len() > 1 && stack.last().is_some_and(|top| top.0 >= level) {
        let Some((level, heading, children)) = stack.pop() else {
            break;
        };
        let Some((attr, title)) = heading else {
            continue;
        };
        if let Some(parent) = stack.last_mut() {
            parent.2.push(Node::Section {
                level,
                attr,
                heading_id: None,
                from_div: false,
                title,
                children,
            });
        }
    }
}

/// `true` for a div that is the section of its first heading: each later
/// heading is deeper, and the div is not a `columns` or `column` div.
pub(crate) fn is_section_div(attr: &Attr, level: i64, rest: &[Block]) -> bool {
    !attr.has_class("column")
        && !attr.has_class("columns")
        && rest
            .iter()
            .all(|block| !matches!(block, Block::Header(b) if b.0 <= level))
}

/// The attributes of a heading with those of its section div: the identifier
/// of the div, if it has one, and the classes and keys that the heading lacks.
fn combine(heading: &Attr, div: &Attr) -> Attr {
    let mut attr = heading.clone();
    if !div.id.is_empty() {
        attr.id = div.id.clone();
    }
    for class in &div.classes {
        if !attr.has_class(class) {
            attr.classes.push(class.clone());
        }
    }
    for (key, value) in &div.attributes {
        if attr.get(key).is_none() {
            attr.attributes.push((key.clone(), value.clone()));
        }
    }
    attr
}

impl LatexWriter<'_> {
    /// Renders the blocks of a Beamer document into `self.out`, separated by
    /// blank lines.
    pub(crate) fn write_slides(&mut self, blocks: &[&Block]) -> Result<()> {
        let level = match self.options.slide_level {
            Some(level) => level,
            None => slide_level(blocks.iter().copied()),
        };
        if blocks.is_empty() {
            return self.write_untitled_frame(&[]);
        }
        let tree = sections(blocks.iter().copied(), level, self.max_depth, true)?;
        self.slide_level = level;
        let mut wrote = false;
        // A document that does not start with a slide or a section starts
        // with a frame, also when a div ends that frame at once.
        let starts_with_heading = match blocks.first() {
            Some(Block::Header(b)) => {
                let (n, _, _) = &**b;
                *n <= level
            }
            Some(Block::Div(b)) => {
                let (_, inner) = &**b;
                matches!(inner.first(), Some(Block::Header(b)) if b.0 <= level)
            }
            _ => false,
        };
        if !starts_with_heading
            && matches!(tree.first(), Some(Node::Div { heading_level: Some(n), .. }) if *n <= level)
        {
            self.write_untitled_frame(&[])?;
            wrote = true;
        }
        self.write_top_level(&tree, level, None, false, false, &mut wrote)
    }

    fn write_top_level(
        &mut self,
        nodes: &[Node<'_>],
        level: i64,
        outer_title: Option<(&Attr, &[Inline])>,
        then_slide: bool,
        mut bare: bool,
        wrote: &mut bool,
    ) -> Result<()> {
        let mut run: Vec<&Node<'_>> = Vec::new();
        // A rule opens a frame with no title. The frame exists even when it
        // is empty, but not when a slide follows it.
        let mut opened_by_rule = false;
        for (index, node) in nodes.iter().enumerate() {
            let next_is_slide = match nodes.get(index + 1) {
                Some(Node::Section {
                    level: next,
                    from_div,
                    ..
                }) => *next == level && !from_div,
                Some(Node::Block(_) | Node::Rule | Node::Div { .. }) => false,
                None => then_slide,
            };
            match node {
                Node::Rule => {
                    self.write_end_run(&mut run, wrote, outer_title, opened_by_rule, false, bare)?;
                    opened_by_rule = true;
                }
                // In the blocks of a section above the slide level, the div
                // stays in the frame of the section.
                Node::Div {
                    attr,
                    heading_level: Some(div_level),
                    children,
                } if *div_level <= level && outer_title.is_none() => {
                    self.write_end_run(&mut run, wrote, outer_title, opened_by_rule, false, bare)?;
                    opened_by_rule = false;
                    self.write_vsep_item(wrote, |w| w.write_div_node(attr, children))?;
                    bare = true;
                }
                Node::Section {
                    level: section_level,
                    attr,
                    heading_id,
                    from_div,
                    title,
                    children,
                } if *section_level <= level => {
                    self.write_end_run(
                        &mut run,
                        wrote,
                        outer_title,
                        opened_by_rule,
                        *section_level == level && !from_div,
                        bare,
                    )?;
                    opened_by_rule = false;
                    if *section_level < level {
                        // An incremental class holds the title and the slides of the section.
                        let was_incremental = self.incremental;
                        self.apply_incremental_class(attr);
                        let result = self.write_vsep_item(wrote, |w| {
                            w.write_anchored_div(attr, heading_id.is_some(), |w| {
                                let mut inner_wrote = false;
                                w.write_vsep_item(&mut inner_wrote, |w| {
                                    w.empty_line = true;
                                    w.enter()?;
                                    let header = match heading_id {
                                        Some(id) => {
                                            let mut heading = attr.as_ref().clone();
                                            heading.id = (*id).into_text();
                                            w.write_header_command(*section_level, &heading, title)
                                        }
                                        None => w.write_header_command(*section_level, attr, title),
                                    };
                                    w.leave();
                                    header?;
                                    w.flush_pending_notes();
                                    Ok(())
                                })?;
                                w.write_top_level(
                                    children,
                                    level,
                                    Some((attr, title)),
                                    next_is_slide,
                                    false,
                                    &mut inner_wrote,
                                )
                            })
                        });
                        self.incremental = was_incremental;
                        result?;
                    } else {
                        self.write_frames(attr, title, children, next_is_slide, wrote)?;
                    }
                    // Loose blocks after a section come from a div; they get no frame.
                    bare = true;
                }
                other => run.push(other),
            }
        }
        self.write_end_run(
            &mut run,
            wrote,
            outer_title,
            opened_by_rule,
            then_slide,
            bare,
        )
    }

    fn write_end_run(
        &mut self,
        run: &mut Vec<&Node<'_>>,
        wrote: &mut bool,
        title: Option<(&Attr, &[Inline])>,
        opened_by_rule: bool,
        then_slide: bool,
        bare: bool,
    ) -> Result<()> {
        if opened_by_rule && run.is_empty() && then_slide {
            return Ok(());
        }
        if opened_by_rule {
            let nodes = std::mem::take(run);
            if *wrote {
                self.out.blankline();
            }
            *wrote = true;
            return self.write_untitled_frame(&nodes);
        }
        self.write_flush_run(run, wrote, title, bare)
    }

    fn write_flush_run(
        &mut self,
        run: &mut Vec<&Node<'_>>,
        wrote: &mut bool,
        title: Option<(&Attr, &[Inline])>,
        bare: bool,
    ) -> Result<()> {
        if run.is_empty() {
            return Ok(());
        }
        let nodes = std::mem::take(run);
        if bare
            || (title.is_some()
                && matches!(nodes.as_slice(), [Node::Block(Block::Div(b))] if b.0.has_class("notes")))
        {
            return self.write_vsep_item(wrote, |w| w.write_nodes(&nodes));
        }
        if *wrote {
            self.out.blankline();
        }
        *wrote = true;
        match title {
            Some((attr, title)) => self.write_titled_frame(attr, title, &nodes, false),
            None => self.write_untitled_frame(&nodes),
        }
    }

    fn write_titled_frame(
        &mut self,
        attr: &Attr,
        title: &[Inline],
        nodes: &[&Node<'_>],
        anchor: bool,
    ) -> Result<()> {
        self.empty_line = true;
        let title = self.record(|w| w.write_inlines(title))?;
        let (contents, has_code) = self.record_frame_contents(nodes)?;
        let options = frame_options(attr, has_code);
        self.out.text_parts(&["\\begin{frame}", &options, "{"]);
        self.emit(title);
        self.out.text("}");
        if anchor && !attr.id.is_empty() {
            self.out.cr();
            self.write_anchor(&attr.id);
        }
        self.out.cr();
        self.write_columns(attr, |w| {
            w.write_language_and_direction(attr, |w| {
                w.emit(contents);
                Ok(())
            })
        })?;
        self.out.cr();
        self.out.text("\\end{frame}");
        self.flush_pending_notes();
        Ok(())
    }

    /// Renders the contents of a frame into a tape and tells whether they hold code.
    fn record_frame_contents(&mut self, nodes: &[&Node<'_>]) -> Result<(Tape, bool)> {
        let outer = std::mem::replace(&mut self.saw_code, false);
        let contents = self.record(|w| w.write_nodes(nodes));
        let has_code = self.saw_code;
        self.saw_code |= outer;
        Ok((contents?, has_code))
    }

    fn write_untitled_frame(&mut self, nodes: &[&Node<'_>]) -> Result<()> {
        let (contents, fragile) = self.record_frame_contents(nodes)?;
        let options = if fragile { "[fragile]" } else { "" };
        self.out.text_parts(&["\\begin{frame}", options]);
        self.out.cr();
        self.emit(contents);
        self.out.cr();
        self.out.text("\\end{frame}");
        self.flush_pending_notes();
        Ok(())
    }

    fn write_frames(
        &mut self,
        attr: &Attr,
        title: &[Inline],
        children: &[Node<'_>],
        then_slide: bool,
        wrote: &mut bool,
    ) -> Result<()> {
        let mut parts: Vec<Vec<&Node<'_>>> = vec![Vec::new()];
        for child in children {
            if matches!(child, Node::Rule) {
                parts.push(Vec::new());
            } else if let Some(part) = parts.last_mut() {
                part.push(child);
            }
        }
        // A rule at the end of a slide starts no empty slide when a slide follows.
        if then_slide && parts.len() > 1 && parts.last().is_some_and(Vec::is_empty) {
            parts.pop();
        }
        let mut parts = parts.into_iter();
        let first = parts.next().unwrap_or_default();
        if *wrote {
            self.out.blankline();
        }
        *wrote = true;
        if matches!(title, [Inline::Str(marker)] if marker == "\0") {
            self.write_untitled_frame(&first)?;
        } else {
            self.write_titled_frame(attr, title, &first, true)?;
        }
        for part in parts {
            self.out.blankline();
            self.write_untitled_frame(&part)?;
        }
        Ok(())
    }

    fn write_nodes(&mut self, nodes: &[&Node<'_>]) -> Result<()> {
        let mut wrote = false;
        for node in nodes {
            self.write_vsep_item(&mut wrote, |w| w.write_node(node))?;
        }
        Ok(())
    }

    fn write_node(&mut self, node: &Node<'_>) -> Result<()> {
        match node {
            Node::Block(block) => self.write_block_with_notes(block),
            Node::Rule => self.write_block(&Block::HorizontalRule),
            Node::Div { attr, children, .. } => self.write_div_node(attr, children),
            Node::Section {
                attr,
                title,
                children,
                ..
            } => {
                self.enter()?;
                let environment = if attr.has_class("alert") {
                    "alertblock"
                } else if attr.has_class("example") {
                    "exampleblock"
                } else {
                    "block"
                };
                let result = self.write_columns(attr, |w| {
                    w.write_language_and_direction(attr, |w| {
                        w.empty_line = true;
                        w.out.text_parts(&["\\begin{", environment, "}{"]);
                        w.write_inlines(title)?;
                        w.out.text("}");
                        if !attr.id.is_empty() {
                            w.out.cr();
                            w.write_anchor(&attr.id);
                        }
                        w.out.cr();
                        let child_refs: Vec<&Node<'_>> = children.iter().collect();
                        w.write_nodes(&child_refs)?;
                        w.out.cr();
                        w.out.text_parts(&["\\end{", environment, "}"]);
                        Ok(())
                    })
                });
                self.leave();
                result
            }
        }
    }

    pub(crate) fn apply_incremental_class(&mut self, attr: &Attr) {
        if attr.has_class("incremental") {
            self.incremental = true;
        } else if attr.has_class("nonincremental") {
            self.incremental = false;
        }
    }

    /// Renders a div that holds headings: its anchor, then its sections in
    /// the environments of its language, its direction and its Beamer class.
    fn write_div_node(&mut self, attr: &Attr, children: &[Node<'_>]) -> Result<()> {
        self.write_anchored_div(attr, true, |w| {
            w.enter()?;
            let mut wrote = false;
            let res = w.write_top_level(children, w.slide_level, None, false, true, &mut wrote);
            w.leave();
            res
        })
    }

    fn write_anchored_div(
        &mut self,
        attr: &Attr,
        anchored: bool,
        body: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let deferred = if anchored && !attr.has_class("notes") && !attr.id.is_empty() {
            self.write_anchor(&attr.id);
            Some(self.out.defer_cr())
        } else {
            None
        };
        let result = self.write_beamer_div(attr, |w| w.write_language_and_direction(attr, body));
        if let Some(deferred) = deferred {
            self.out.end_deferred_cr(deferred);
        }
        result
    }

    pub(crate) fn write_beamer_div(
        &mut self,
        attr: &Attr,
        body: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        if attr.has_class("notes") {
            self.out.text("\\note{");
            let res = self.write_columns(attr, body);
            self.out.text("}");
            return res;
        }
        self.write_columns(attr, body)
    }

    fn write_columns(
        &mut self,
        attr: &Attr,
        body: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let mut ends = Vec::new();
        if attr.has_class("columns") {
            let align = column_align(attr.get("align")).unwrap_or("T");
            let total = attr
                .get("totalwidth")
                .map(|width| weavon_ast::join_text!(",totalwidth=", width))
                .unwrap_or_default();
            let text_width = if attr.has_class("onlytextwidth") {
                ",onlytextwidth"
            } else {
                ""
            };
            self.out
                .text_parts(&["\\begin{columns}[", align, &total, text_width, "]"]);
            self.out.cr();
            ends.push("\\end{columns}");
        }
        if attr.has_class("column") {
            let width = match attr.get("width") {
                Some(width) => match parse_dimension(width) {
                    Some(Dimension::Percent(percent)) => crate::shared::show_fl(percent / 100.0),
                    _ => width.to_owned(),
                },
                None => "0.48".to_owned(),
            };
            let align = column_align(attr.get("align"))
                .map(|align| weavon_ast::join_text!("[", align, "]"))
                .unwrap_or_default();
            self.out
                .text_parts(&["\\begin{column}", &align, "{", &width, "\\linewidth}"]);
            self.out.cr();
            ends.push("\\end{column}");
        }
        let res = body(self);
        for end in ends.into_iter().rev() {
            self.out.cr();
            self.out.text(end);
        }
        res
    }
}

/// The Beamer alignment option of a column or of columns. An unknown value
/// stays as it is.
fn column_align(align: Option<&str>) -> Option<&str> {
    align.map(|align| match align {
        "top" => "T",
        "top-baseline" => "t",
        "center" => "c",
        "bottom" => "b",
        other => other,
    })
}

/// The frame options of a slide heading: `fragile` for code, the classes
/// and attributes that Beamer knows, and the `frameoptions` attribute.
fn frame_options(attr: &Attr, has_code: bool) -> String {
    let mut options: Vec<String> = Vec::new();
    // A `fragile` class keeps its place among the classes.
    if has_code && !attr.has_class("fragile") && attr.get("fragile").is_none() {
        options.push("fragile".into());
    }
    for class in &attr.classes {
        let fragile = class == "fragile" && attr.get("fragile").is_none();
        if fragile || FRAME_OPTIONS.contains(&class.as_str()) {
            options.push(class.to_string());
        }
    }
    for (key, value) in &attr.attributes {
        if key == "fragile" || FRAME_OPTIONS.contains(&key.as_str()) {
            options.push(weavon_ast::join_text!(key, "=", value));
        }
    }
    if let Some(extra) = attr.get("frameoptions") {
        options.push(extra.to_owned());
    }
    if options.is_empty() {
        String::new()
    } else {
        weavon_ast::join_text!("[", options.join(","), "]")
    }
}

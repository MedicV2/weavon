use weavon_ast::{Attr, Block, Inline, ListAttributes, ListNumberDelim, ListNumberStyle, Target};
use weavon_plugin_sdk::Failure;

use crate::charset::Encoding;
use crate::html::{Token, Tokens, attr, decode_entities};
use crate::render::{is_space, push_words, trim_end, words};
use crate::{MAX_DEPTH, MAX_INLINES};

pub(crate) type Emit<'e> = dyn FnMut(Block) -> Result<(), Failure> + 'e;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tag {
    Head,
    Body,
    Br,
    Hr,
    Quote,
    List { ordered: bool },
    Item,
    Pre,
    Img,
    A,
    Heading(i64),
    Paragraph,
    Block,
    Format(Format),
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Strong,
    Emph,
    Underline,
    Strikeout,
    Superscript,
    Subscript,
    Code,
}

impl Tag {
    fn of(name: &[u8]) -> Tag {
        let mut buffer = [0; 16];
        let Some(lower) = buffer.get_mut(..name.len()) else {
            return Tag::Other;
        };
        lower.copy_from_slice(name);
        lower.make_ascii_lowercase();
        match &*lower {
            b"head" => Tag::Head,
            b"body" => Tag::Body,
            b"br" => Tag::Br,
            b"hr" => Tag::Hr,
            b"blockquote" => Tag::Quote,
            b"ul" => Tag::List { ordered: false },
            b"ol" => Tag::List { ordered: true },
            b"li" => Tag::Item,
            b"pre" => Tag::Pre,
            b"img" => Tag::Img,
            b"a" => Tag::A,
            [b'h', level @ b'1'..=b'6'] => Tag::Heading(i64::from(level - b'0')),
            b"p" => Tag::Paragraph,
            b"div" | b"section" | b"article" | b"aside" | b"header" | b"footer" | b"nav"
            | b"main" | b"center" | b"address" | b"figure" | b"figcaption" | b"html" | b"dl"
            | b"dt" | b"dd" | b"table" | b"caption" | b"thead" | b"tbody" | b"tfoot" | b"tr"
            | b"td" | b"th" | b"mbp:pagebreak" | b"mbp:section" | b"details" | b"summary" => {
                Tag::Block
            }
            b"b" | b"strong" => Tag::Format(Format::Strong),
            b"i" | b"em" | b"cite" | b"dfn" | b"var" => Tag::Format(Format::Emph),
            b"u" | b"ins" => Tag::Format(Format::Underline),
            b"s" | b"strike" | b"del" => Tag::Format(Format::Strikeout),
            b"sup" => Tag::Format(Format::Superscript),
            b"sub" => Tag::Format(Format::Subscript),
            b"code" | b"tt" | b"kbd" | b"samp" => Tag::Format(Format::Code),
            _ => Tag::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Wrap {
    Format(Format),
    Link(Target),
}

impl Wrap {
    fn apply(&self, inlines: Vec<Inline>) -> Option<Inline> {
        if inlines.is_empty() {
            return None;
        }
        Some(match self {
            Wrap::Format(Format::Strong) => Inline::Strong(inlines),
            Wrap::Format(Format::Emph) => Inline::Emph(inlines),
            Wrap::Format(Format::Underline) => Inline::Underline(inlines),
            Wrap::Format(Format::Strikeout) => Inline::Strikeout(inlines),
            Wrap::Format(Format::Superscript) => Inline::Superscript(inlines),
            Wrap::Format(Format::Subscript) => Inline::Subscript(inlines),
            Wrap::Format(Format::Code) => {
                Inline::code(Attr::default(), plain_text(&inlines).into())
            }
            Wrap::Link(target) => Inline::link(Attr::default(), inlines, target.clone()),
        })
    }
}

fn plain_text(inlines: &[Inline]) -> String {
    let mut text = String::new();
    for inline in inlines {
        match inline {
            Inline::Str(word) => text.push_str(word),
            Inline::Space => text.push(' '),
            Inline::LineBreak | Inline::SoftBreak => text.push('\n'),
            Inline::Code(code) => text.push_str(&code.1),
            Inline::Strong(inner)
            | Inline::Emph(inner)
            | Inline::Underline(inner)
            | Inline::Strikeout(inner)
            | Inline::Superscript(inner)
            | Inline::Subscript(inner) => text.push_str(&plain_text(inner)),
            Inline::Link(link) => text.push_str(&plain_text(&link.1)),
            _ => {}
        }
    }
    text
}

fn wrap_into(parent: &mut Vec<Inline>, wrap: &Wrap, mut inlines: Vec<Inline>) {
    if matches!(inlines.first(), Some(Inline::Space)) {
        inlines.remove(0);
        if !matches!(parent.last(), None | Some(Inline::Space)) {
            parent.push(Inline::Space);
        }
    }
    let trailing = matches!(inlines.last(), Some(Inline::Space));
    if trailing {
        inlines.pop();
    }
    parent.extend(wrap.apply(inlines));
    if trailing {
        parent.push(Inline::Space);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Last {
    Start,
    Content,
    Space,
    Break,
}

struct Frame {
    tag: Tag,
    wrap: Wrap,
    inlines: Vec<Inline>,
}

struct Inlines {
    root: Vec<Inline>,
    frames: Vec<Frame>,
    last: Last,
    anchors: Vec<String>,
    count: usize,
}

impl Inlines {
    fn current(&mut self) -> &mut Vec<Inline> {
        match self.frames.last_mut() {
            Some(frame) => &mut frame.inlines,
            None => &mut self.root,
        }
    }

    fn count(&mut self) -> Result<(), Failure> {
        self.count += 1;
        if self.count > MAX_INLINES {
            return Err(Failure::Limit);
        }
        Ok(())
    }

    fn content(&mut self, inline: Inline) -> Result<(), Failure> {
        if !self.anchors.is_empty() {
            for id in std::mem::take(&mut self.anchors) {
                let span = Inline::span(Attr::new(id, Vec::new(), Vec::new()), Vec::new());
                self.current().push(span);
                self.count()?;
            }
        }
        match (self.current().last_mut(), &inline) {
            (Some(Inline::Str(last)), Inline::Str(word)) => last.push_str(word),
            _ => {
                self.current().push(inline);
                self.count()?;
            }
        }
        self.last = Last::Content;
        Ok(())
    }

    fn space(&mut self) -> Result<(), Failure> {
        if self.last == Last::Content {
            self.current().push(Inline::Space);
            self.count()?;
            self.last = Last::Space;
        }
        Ok(())
    }

    fn text(&mut self, text: &str) -> Result<(), Failure> {
        let mut space = text.starts_with(is_space);
        for word in text.split_ascii_whitespace() {
            if space {
                self.space()?;
            }
            self.content(Inline::Str(word.into()))?;
            space = true;
        }
        if text.ends_with(is_space) {
            self.space()?;
        }
        Ok(())
    }

    fn line_break(&mut self) -> Result<(), Failure> {
        if self.last == Last::Start {
            return Ok(());
        }
        if matches!(self.current().last(), Some(Inline::Space)) {
            self.current().pop();
        }
        self.current().push(Inline::LineBreak);
        self.count()?;
        self.last = Last::Break;
        Ok(())
    }

    fn open(&mut self, tag: Tag, wrap: Wrap) {
        self.frames.push(Frame {
            tag,
            wrap,
            inlines: Vec::new(),
        });
    }

    fn close(&mut self, tag: Tag) {
        let Some(at) = self.frames.iter().rposition(|frame| frame.tag == tag) else {
            return;
        };
        while self.frames.len() > at {
            if let Some(frame) = self.frames.pop() {
                wrap_into(self.current(), &frame.wrap, frame.inlines);
            }
        }
    }

    /// Returns the inlines of the paragraph. The formatting elements stay
    /// open for the next paragraph, because the HTML parser reconstructs
    /// the active formatting elements.
    fn take(&mut self) -> Vec<Inline> {
        let mut inner: Vec<Inline> = Vec::new();
        for frame in self.frames.iter_mut().rev() {
            let mut inlines = std::mem::take(&mut frame.inlines);
            inlines.append(&mut inner);
            wrap_into(&mut inner, &frame.wrap, inlines);
        }
        let mut inlines = Vec::with_capacity(self.root.len() + inner.len());
        inlines.append(&mut self.root);
        inlines.append(&mut inner);
        trim_end(&mut inlines);
        self.last = Last::Start;
        self.count = 0;
        inlines
    }
}

enum Container {
    Quote(Vec<Block>),
    List {
        attributes: Option<ListAttributes>,
        items: Vec<Vec<Block>>,
    },
    Item(Vec<Block>),
}

struct Builder<'e, 'f> {
    encoding: Encoding,
    emit: &'e mut Emit<'f>,
    containers: Vec<Container>,
    inlines: Inlines,
    heading: Option<(i64, String)>,
    pre: Option<String>,
    in_head: bool,
    in_p: bool,
}

fn list_attributes(attrs: &[u8]) -> ListAttributes {
    let start = attr(attrs, "start")
        .and_then(|start| std::str::from_utf8(start).ok()?.trim().parse().ok())
        .unwrap_or(1);
    let style = match attr(attrs, "type") {
        Some(b"a") => ListNumberStyle::LowerAlpha,
        Some(b"A") => ListNumberStyle::UpperAlpha,
        Some(b"i") => ListNumberStyle::LowerRoman,
        Some(b"I") => ListNumberStyle::UpperRoman,
        _ => ListNumberStyle::Decimal,
    };
    ListAttributes {
        start,
        style,
        delim: ListNumberDelim::Period,
    }
}

impl<'e, 'f> Builder<'e, 'f> {
    fn value(&self, attrs: &[u8], name: &str) -> Option<String> {
        let raw = attr(attrs, name)?;
        Some(
            decode_entities(&self.encoding.decode(raw))
                .trim()
                .to_owned(),
        )
    }

    fn depth_check(&self) -> Result<(), Failure> {
        if self.containers.len() + self.inlines.frames.len() >= MAX_DEPTH {
            return Err(Failure::Limit);
        }
        Ok(())
    }

    fn push_block(&mut self, block: Block) -> Result<(), Failure> {
        match self.containers.last_mut() {
            None => (self.emit)(block),
            Some(Container::Quote(blocks) | Container::Item(blocks)) => {
                blocks.push(block);
                Ok(())
            }
            Some(Container::List { items, .. }) => {
                items.push(vec![block]);
                Ok(())
            }
        }
    }

    fn flush(&mut self) -> Result<(), Failure> {
        let inlines = self.inlines.take();
        if inlines.is_empty() {
            return Ok(());
        }
        let in_item = matches!(self.containers.last(), Some(Container::Item(_)));
        let block = match self.heading.take() {
            Some((level, id)) => {
                Block::header(level, Attr::new(id, Vec::new(), Vec::new()), inlines)
            }
            None if in_item && !self.in_p => Block::Plain(inlines),
            None => Block::Para(inlines),
        };
        self.push_block(block)
    }

    fn open_container(&mut self, container: Container) -> Result<(), Failure> {
        self.flush()?;
        self.in_p = false;
        self.depth_check()?;
        self.containers.push(container);
        Ok(())
    }

    fn close_container(&mut self) -> Result<(), Failure> {
        match self.containers.pop() {
            Some(Container::Quote(blocks)) if !blocks.is_empty() => {
                self.push_block(Block::BlockQuote(blocks))
            }
            Some(Container::Item(blocks)) => match self.containers.last_mut() {
                Some(Container::List { items, .. }) => {
                    items.push(blocks);
                    Ok(())
                }
                _ => blocks
                    .into_iter()
                    .try_for_each(|block| self.push_block(block)),
            },
            Some(Container::List { attributes, items }) if !items.is_empty() => {
                self.push_block(match attributes {
                    Some(attributes) => Block::ordered_list(attributes, items),
                    None => Block::BulletList(items),
                })
            }
            _ => Ok(()),
        }
    }

    fn close_to(&mut self, is: fn(&Container) -> bool) -> Result<(), Failure> {
        self.flush()?;
        if let Some(at) = self.containers.iter().rposition(is) {
            while self.containers.len() > at {
                self.close_container()?;
            }
        }
        Ok(())
    }

    fn start(&mut self, tag: Tag, attrs: &[u8], closed: bool) -> Result<(), Failure> {
        if let Some(pre) = &mut self.pre {
            if tag == Tag::Br {
                pre.push('\n');
            }
            return Ok(());
        }
        match tag {
            Tag::Head => self.in_head = !closed,
            Tag::Body => self.in_head = false,
            _ if self.in_head => {}
            Tag::Br => self.inlines.line_break()?,
            Tag::Hr => {
                self.flush()?;
                self.push_block(Block::HorizontalRule)?;
            }
            Tag::Quote if !closed => self.open_container(Container::Quote(Vec::new()))?,
            Tag::List { ordered } if !closed => {
                let attributes = ordered.then(|| list_attributes(attrs));
                self.open_container(Container::List {
                    attributes,
                    items: Vec::new(),
                })?;
            }
            Tag::Item => {
                self.flush()?;
                if matches!(self.containers.last(), Some(Container::Item(_))) {
                    self.close_container()?;
                }
                if !matches!(self.containers.last(), Some(Container::List { .. })) {
                    self.open_container(Container::List {
                        attributes: None,
                        items: Vec::new(),
                    })?;
                }
                if !closed {
                    self.open_container(Container::Item(Vec::new()))?;
                }
            }
            Tag::Pre if !closed => {
                self.flush()?;
                self.pre = Some(String::new());
            }
            Tag::Img => self.image(attrs)?,
            Tag::A => self.anchor(attrs, closed)?,
            Tag::Heading(level) => {
                self.flush()?;
                self.heading = Some((level, self.value(attrs, "id").unwrap_or_default()));
            }
            Tag::Paragraph | Tag::Block => {
                self.flush()?;
                self.in_p = tag == Tag::Paragraph;
            }
            Tag::Format(format) if !closed => {
                self.depth_check()?;
                self.inlines.open(tag, Wrap::Format(format));
            }
            _ => {}
        }
        Ok(())
    }

    fn image(&mut self, attrs: &[u8]) -> Result<(), Failure> {
        let url = match (self.value(attrs, "src"), self.value(attrs, "recindex")) {
            (Some(src), _) => src,
            (None, Some(index)) => format!("recindex:{index}"),
            (None, None) => return Ok(()),
        };
        let alt = words(&self.value(attrs, "alt").unwrap_or_default());
        let title = self.value(attrs, "title").unwrap_or_default();
        self.inlines
            .content(Inline::image(Attr::default(), alt, Target::new(url, title)))
    }

    fn anchor(&mut self, attrs: &[u8], closed: bool) -> Result<(), Failure> {
        if let Some(id) = self
            .value(attrs, "id")
            .or_else(|| self.value(attrs, "name"))
            && !id.is_empty()
        {
            self.inlines.anchors.push(id);
        }
        let filepos = self
            .value(attrs, "filepos")
            .and_then(|filepos| filepos.parse::<u64>().ok())
            .map(|filepos| format!("#filepos{filepos}"));
        if let (Some(url), false) = (filepos.or_else(|| self.value(attrs, "href")), closed) {
            self.depth_check()?;
            let title = self.value(attrs, "title").unwrap_or_default();
            self.inlines
                .open(Tag::A, Wrap::Link(Target::new(url, title)));
        }
        Ok(())
    }

    fn end(&mut self, tag: Tag) -> Result<(), Failure> {
        if self.pre.is_some() {
            if tag == Tag::Pre {
                self.end_pre()?;
            }
            return Ok(());
        }
        match tag {
            Tag::Head => self.in_head = false,
            Tag::Quote => self.close_to(|c| matches!(c, Container::Quote(_)))?,
            Tag::List { .. } => self.close_to(|c| matches!(c, Container::List { .. }))?,
            Tag::Item => {
                self.flush()?;
                if matches!(self.containers.last(), Some(Container::Item(_))) {
                    self.close_container()?;
                }
            }
            Tag::Heading(_) => {
                self.flush()?;
                self.heading = None;
            }
            Tag::Paragraph | Tag::Block | Tag::Body => {
                self.flush()?;
                self.in_p = false;
            }
            _ => self.inlines.close(tag),
        }
        Ok(())
    }

    fn end_pre(&mut self) -> Result<(), Failure> {
        let Some(text) = self.pre.take() else {
            return Ok(());
        };
        let text = text.strip_prefix('\n').unwrap_or(&text).trim_end();
        if text.is_empty() {
            return Ok(());
        }
        self.push_block(Block::code_block(Attr::default(), text.into()))
    }

    fn token(&mut self, token: Token<'_>) -> Result<(), Failure> {
        match token {
            Token::Text(bytes) if !self.in_head => {
                let text = self.encoding.decode(bytes);
                let text = decode_entities(&text);
                match &mut self.pre {
                    Some(pre) => pre.push_str(&text),
                    None => self.inlines.text(&text)?,
                }
            }
            Token::Text(_) => {}
            Token::Start {
                name,
                attrs,
                closed,
            } => self.start(Tag::of(name), attrs, closed)?,
            Token::End { name } => self.end(Tag::of(name))?,
        }
        Ok(())
    }

    fn finish(mut self) -> Result<(), Failure> {
        self.end_pre()?;
        self.flush()?;
        while !self.containers.is_empty() {
            self.close_container()?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Anchors(Vec<u32>);

impl Anchors {
    pub(crate) fn new(mut offsets: Vec<u32>) -> Anchors {
        offsets.sort_unstable();
        offsets.dedup();
        Anchors(offsets)
    }
}

pub(crate) fn blocks(
    html: &[u8],
    encoding: Encoding,
    anchors: &Anchors,
    emit: &mut Emit<'_>,
) -> Result<(), Failure> {
    let mut builder = Builder {
        encoding,
        emit,
        containers: Vec::new(),
        inlines: Inlines {
            root: Vec::new(),
            frames: Vec::new(),
            last: Last::Start,
            anchors: Vec::new(),
            count: 0,
        },
        heading: None,
        pre: None,
        in_head: false,
        in_p: false,
    };
    let mut anchors = anchors.0.iter().copied().peekable();
    for (offset, token) in Tokens::new(html) {
        while let Some(anchor) = anchors.next_if(|&anchor| anchor as usize <= offset) {
            builder.inlines.anchors.push(format!("filepos{anchor}"));
        }
        builder.token(token)?;
    }
    builder.finish()
}

pub(crate) fn plain_blocks(text: &str, emit: &mut Emit<'_>) -> Result<(), Failure> {
    let mut inlines = Vec::new();
    for line in text.lines().map(|line| line.trim_matches(is_space)) {
        if line.is_empty() {
            if !inlines.is_empty() {
                emit(Block::Para(std::mem::take(&mut inlines)))?;
            }
            continue;
        }
        if !inlines.is_empty() {
            inlines.push(Inline::SoftBreak);
        }
        push_words(&mut inlines, line);
        if inlines.len() > MAX_INLINES {
            return Err(Failure::Limit);
        }
    }
    if !inlines.is_empty() {
        emit(Block::Para(inlines))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use weavon_ast::Block;
    use weavon_plugin_sdk::Failure;

    use super::{Anchors, blocks};
    use crate::MAX_DEPTH;
    use crate::charset::Encoding;

    fn convert_in(html: &[u8], encoding: Encoding) -> Result<Vec<Block>, Failure> {
        let mut out = Vec::new();
        blocks(html, encoding, &Anchors::default(), &mut |block| {
            out.push(block);
            Ok(())
        })?;
        Ok(out)
    }

    fn convert(html: &str) -> Result<Vec<Block>, Failure> {
        convert_in(html.as_bytes(), Encoding::Utf8)
    }

    fn json(html: &str) -> String {
        let blocks = convert(html).expect("the HTML converts");
        weavon_ast::json::value_to_json(&blocks)
    }

    #[test]
    fn open_formatting_applies_to_the_next_paragraph() {
        assert_eq!(
            json("<p><b>bold</p><p>still</b> plain</p>"),
            json("<p><b>bold</b></p><p><b>still</b> plain</p>")
        );
    }

    #[test]
    fn nested_lists_keep_their_items() {
        assert_eq!(
            json("<ul><li>a<ol type=i start=2><li><p>b</p></li></ol></li><li>c</ul>"),
            r#"[{"t":"BulletList","c":[[{"t":"Plain","c":[{"t":"Str","c":"a"}]},{"t":"OrderedList","c":[[2,{"t":"LowerRoman"},{"t":"Period"}],[[{"t":"Para","c":[{"t":"Str","c":"b"}]}]]]}],[{"t":"Plain","c":[{"t":"Str","c":"c"}]}]]}]"#
        );
    }

    #[test]
    fn windows_1252_text_and_entities_decode() {
        let blocks =
            convert_in(b"<p>\x93x\x94 &amp;</p>", Encoding::Cp1252).expect("the HTML converts");
        assert_eq!(
            weavon_ast::json::value_to_json(&blocks),
            json("<p>\u{201C}x\u{201D} &</p>")
        );
    }

    #[test]
    fn raw_text_ends_only_at_its_own_end_tag() {
        let visible = json("<p>Visible</p>");
        assert_eq!(
            json("<script>var label = \"</script-name>\";</script><p>Visible</p>"),
            visible
        );
        assert_eq!(
            json("<style>p::after { content: \"</style-x>\" }</style ><p>Visible</p>"),
            visible
        );
        assert_eq!(json("<script>x</script/><p>Visible</p>"), visible);
    }

    #[test]
    fn deep_nesting_is_a_limit() {
        let quotes = "<blockquote>".repeat(MAX_DEPTH + 1);
        assert_eq!(convert(&quotes).map(|_| ()), Err(Failure::Limit));
        let bold = "<b>".repeat(MAX_DEPTH + 1);
        assert_eq!(convert(&bold).map(|_| ()), Err(Failure::Limit));
    }
}

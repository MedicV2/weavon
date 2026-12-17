use weavon_archive::xml::XmlElement;
use weavon_ast::{Attr, Block, Inline, Meta, MetaValue};
use weavon_plugin_sdk::{Failure, Input, Output};

use crate::render::{
    DocumentWriter, insert_values, is_space, meta_text, push_words, trim_end, words,
};
use crate::{MAX_INLINES, MAX_XML_BYTES, read, xml};

pub(crate) const ROOT: &str = "FinalDraft";
const IN_DIALOGUE: [&str; 3] = ["Parenthetical", "Dialogue", "Lyrics"];

fn class(text: &str) -> Attr {
    let name: String = text
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    Attr::new("", vec![name.into()], Vec::new())
}

type Wrap = fn(Vec<Inline>) -> Inline;

const STYLES: [(&str, Wrap); 6] = [
    ("Bold", Inline::Strong),
    ("Italic", Inline::Emph),
    ("Underline", Inline::Underline),
    ("Strikeout", Inline::Strikeout),
    ("Superscript", Inline::Superscript),
    ("Subscript", Inline::Subscript),
];

#[derive(Debug, Clone, Copy, Default)]
struct Style {
    wraps: [bool; STYLES.len()],
    all_caps: bool,
}

impl Style {
    fn parse(text: &str) -> Style {
        let mut style = Style::default();
        for part in text.split('+').map(str::trim) {
            if part == "AllCaps" {
                style.all_caps = true;
            } else if let Some(index) = STYLES.iter().position(|(name, _)| *name == part) {
                style.wraps[index] = true;
            }
        }
        style
    }

    fn apply(self, inlines: Vec<Inline>) -> Vec<Inline> {
        STYLES
            .iter()
            .zip(self.wraps)
            .filter(|(_, wraps)| *wraps)
            .fold(inlines, |inner, ((_, wrap), _)| vec![wrap(inner)])
    }
}

fn push_space(inlines: &mut Vec<Inline>) {
    if !matches!(
        inlines.last(),
        None | Some(Inline::Space | Inline::LineBreak)
    ) {
        inlines.push(Inline::Space);
    }
}

fn push_line_break(inlines: &mut Vec<Inline>) {
    if matches!(inlines.last(), Some(Inline::Space)) {
        inlines.pop();
    }
    if !inlines.is_empty() {
        inlines.push(Inline::LineBreak);
    }
}

fn push_line(inlines: &mut Vec<Inline>, style: Style, line: &str) {
    if line.starts_with(is_space) {
        push_space(inlines);
    }
    let mut words = Vec::new();
    push_words(&mut words, line.trim_matches(is_space));
    if words.is_empty() {
        return;
    }
    let mut words = style.apply(words).into_iter();
    if let (Some(Inline::Str(last)), Some(Inline::Str(_))) =
        (inlines.last_mut(), words.as_slice().first())
        && let Some(Inline::Str(first)) = words.next()
    {
        last.push_str(&first);
    }
    inlines.extend(words);
    if line.ends_with(is_space) {
        push_space(inlines);
    }
}

fn paragraph_inlines(paragraph: &XmlElement) -> Result<Vec<Inline>, Failure> {
    let mut inlines = Vec::new();
    for run in paragraph.children_local("Text") {
        let text = run.text();
        let style = Style::parse(xml::attr(run, "Style").unwrap_or_default());
        let text = if style.all_caps {
            text.as_str().to_uppercase()
        } else {
            text.to_string()
        };
        for (number, line) in text.split('\n').enumerate() {
            if number > 0 {
                push_line_break(&mut inlines);
            }
            push_line(&mut inlines, style, line.strip_suffix('\r').unwrap_or(line));
        }
        if inlines.len() > MAX_INLINES {
            return Err(Failure::Limit);
        }
    }
    trim_end(&mut inlines);
    Ok(inlines)
}

fn kind(paragraph: &XmlElement) -> &str {
    xml::attr(paragraph, "Type").unwrap_or("General")
}

fn end_dialogue(
    dialogue: &mut Option<Vec<Block>>,
    emit: &mut dyn FnMut(Block) -> Result<(), Failure>,
) -> Result<(), Failure> {
    match dialogue.take() {
        Some(blocks) => emit(Block::div(class("dialogue"), blocks)),
        None => Ok(()),
    }
}

fn script(
    elements: &mut dyn Iterator<Item = &XmlElement>,
    emit: &mut dyn FnMut(Block) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let mut dialogue: Option<Vec<Block>> = None;
    for element in elements {
        if element.name.local != "Paragraph" {
            continue;
        }
        if let Some(dual) = element.child_local("DualDialogue") {
            end_dialogue(&mut dialogue, emit)?;
            let mut blocks = Vec::new();
            script(&mut dual.elements(), &mut |block| {
                blocks.push(block);
                Ok(())
            })?;
            emit(Block::div(class("dual-dialogue"), blocks))?;
            continue;
        }
        let inlines = paragraph_inlines(element)?;
        if inlines.is_empty() {
            continue;
        }
        let kind = kind(element);
        if let (Some(blocks), true) = (dialogue.as_mut(), IN_DIALOGUE.contains(&kind)) {
            blocks.push(match kind {
                "Dialogue" => Block::Para(inlines),
                other => Block::div(class(other), vec![Block::Plain(inlines)]),
            });
            continue;
        }
        end_dialogue(&mut dialogue, emit)?;
        match kind {
            "Character" => {
                dialogue = Some(vec![Block::div(
                    class("character"),
                    vec![Block::Plain(inlines)],
                )]);
            }
            "Scene Heading" => {
                let number = xml::attr(element, "Number").map(str::trim);
                let attributes = number
                    .filter(|number| !number.is_empty())
                    .map(|number| vec![("number".into(), number.into())])
                    .unwrap_or_default();
                emit(Block::header(
                    2,
                    Attr::new("", Vec::new(), attributes),
                    inlines,
                ))?;
            }
            "Action" | "General" => emit(Block::Para(inlines))?,
            other => emit(Block::div(class(other), vec![Block::Para(inlines)]))?,
        }
    }
    end_dialogue(&mut dialogue, emit)
}

fn plain_text(inlines: &[Inline]) -> String {
    let mut text = String::new();
    for inline in inlines {
        match inline {
            Inline::Str(word) => text.push_str(word),
            Inline::Space | Inline::LineBreak => text.push(' '),
            Inline::Strong(inner)
            | Inline::Emph(inner)
            | Inline::Underline(inner)
            | Inline::Strikeout(inner)
            | Inline::Superscript(inner)
            | Inline::Subscript(inner) => text.push_str(&plain_text(inner)),
            _ => {}
        }
    }
    text
}

fn title_page(root: &XmlElement) -> Result<(Meta, Vec<Block>), Failure> {
    let mut meta = Meta::default();
    let mut lines = Vec::new();
    for paragraph in root
        .child_local("TitlePage")
        .and_then(|page| page.child_local("Content"))
        .into_iter()
        .flat_map(|content| content.children_local("Paragraph"))
    {
        let inlines = paragraph_inlines(paragraph)?;
        if !inlines.is_empty() {
            lines.push(inlines);
        }
    }
    let texts: Vec<String> = lines.iter().map(|line| plain_text(line)).collect();
    let is_marker = |text: &str| {
        let lower = text.trim().to_lowercase();
        lower == "by" || lower.ends_with(" by")
    };
    if let Some(title) = texts.iter().find(|text| !is_marker(text)) {
        meta.insert("title", MetaValue::MetaInlines(words(title)));
    }
    let mut authors = Vec::new();
    for (index, text) in texts.iter().enumerate() {
        let lower = text.to_lowercase();
        let author = if is_marker(text) {
            texts
                .get(index + 1)
                .filter(|next| !is_marker(next))
                .cloned()
        } else {
            lower
                .starts_with("by ")
                .then(|| text.get(3..).unwrap_or_default().to_owned())
        };
        authors.extend(author.as_deref().and_then(meta_text));
    }
    insert_values(&mut meta, "author", authors);
    let blocks = if lines.is_empty() {
        Vec::new()
    } else {
        let paragraphs = lines.into_iter().map(Block::Para).collect();
        vec![Block::div(class("title-page"), paragraphs)]
    };
    Ok((meta, blocks))
}

pub(crate) fn write(input: &Input, output: &mut Output) -> Result<(), Failure> {
    let bytes = read(input, 0, input.len(), MAX_XML_BYTES)?;
    let tree = match xml::parse(&bytes) {
        Ok(tree) => tree,
        Err(_) if !xml::has_start_tag(&bytes, ROOT) => return Err(Failure::UnknownFormat),
        Err(failure) => return Err(failure),
    };
    drop(bytes);
    let root = &tree.root;
    if root.name.local != ROOT {
        return Err(Failure::UnknownFormat);
    }
    let (meta, title_blocks) = title_page(root)?;
    let mut doc = DocumentWriter::start(output, &meta)?;
    for block in &title_blocks {
        doc.block(block)?;
    }
    let mut paragraphs = root
        .child_local("Content")
        .into_iter()
        .flat_map(XmlElement::elements);
    script(&mut paragraphs, &mut |block| doc.block(&block))?;
    doc.finish()
}

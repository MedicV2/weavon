use std::collections::BTreeMap;
use std::ops::Range;

use weavon_archive::xml::{XmlElement, XmlNode};
use weavon_ast::{Attr, Block, Inline, Meta, MetaValue, Target};
use weavon_plugin_kit::zip::Archive;
use weavon_plugin_sdk::{Failure, Output};

use crate::render::{DocumentWriter, insert_values, is_space, meta_text, push_words, trim_end};
use crate::{MAX_GLYPH_RUNS, MAX_INLINES, MAX_PAGES, MAX_XML_BYTES, xml};

const NAMESPACES: [&str; 2] = [
    "http://schemas.microsoft.com/xps/2005/06",
    "http://schemas.openxps.org/oxps/v1.0",
];
const FIXED_REPRESENTATION: [&str; 2] = [
    "http://schemas.microsoft.com/xps/2005/06/fixedrepresentation",
    "http://schemas.openxps.org/oxps/v1.0/fixedrepresentation",
];
const DOCUMENT_STRUCTURE: [&str; 2] = [
    "http://schemas.microsoft.com/xps/2005/06/documentstructure",
    "http://schemas.openxps.org/oxps/v1.0/documentstructure",
];
const STORY_FRAGMENTS: [&str; 2] = [
    "http://schemas.microsoft.com/xps/2005/06/storyfragments",
    "http://schemas.openxps.org/oxps/v1.0/storyfragments",
];
const CORE_PROPERTIES: [&str; 2] = [
    "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties",
    "http://schemas.openxps.org/oxps/v1.0/metadata/core-properties",
];
const CORE_FIELDS: [(&str, &str); 5] = [
    ("title", "title"),
    ("subject", "subject"),
    ("description", "description"),
    ("language", "lang"),
    ("created", "date"),
];
const PACKAGE_RELS: &str = "_rels/.rels";
const DEFAULT_ADVANCE_EMS: f64 = 0.5;
const INDICES_ADVANCE_PER_EM: f64 = 100.0;
const LINE_TOLERANCE_EMS: f64 = 0.5;
const WORD_GAP_EMS: f64 = 0.25;
const PARAGRAPH_GAP_EMS: f64 = 1.5;
const FONT_SIZE_CHANGE: f64 = 1.2;

/// Tells whether the package relationships of `archive` name a fixed
/// document sequence. Part names are only recommendations (ECMA-388 9.2).
pub(crate) fn is_package(archive: &mut Archive<'_>) -> Result<bool, Failure> {
    let Some(bytes) = read_optional_part(archive, PACKAGE_RELS)? else {
        return Ok(false);
    };
    match xml::parse(&bytes) {
        Ok(tree) => Ok(!targets(&tree.root, "", &FIXED_REPRESENTATION)?.is_empty()),
        Err(Failure::Malformed) => Ok(false),
        Err(failure) => Err(failure),
    }
}

fn resolve(base: &str, target: &str) -> Option<String> {
    let target = target.split(['#', '?']).next().unwrap_or_default().trim();
    if target.is_empty() || target.contains("://") {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    if !target.starts_with('/') {
        parts.extend(base.split('/').map(str::to_owned));
        parts.pop();
    }
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(percent_decode(part)),
        }
    }
    parts.retain(|part| !part.is_empty());
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        let hex = bytes
            .get(index + 1..index + 3)
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match (byte, hex) {
            (b'%', Some(value)) => {
                out.push(value);
                index += 3;
            }
            _ => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// Reads the part `name` from one entry or from its interleaved pieces
/// (ECMA-388 17.1.3).
fn read_optional_part(archive: &mut Archive<'_>, name: &str) -> Result<Option<Vec<u8>>, Failure> {
    if let Some(index) = archive.find(name) {
        return archive.read(index, MAX_XML_BYTES).map(Some);
    }
    let mut bytes = Vec::new();
    for number in 0.. {
        let piece = archive.find(&format!("{name}/[{number}].piece"));
        let last = archive.find(&format!("{name}/[{number}].last.piece"));
        let index = match piece.or(last) {
            Some(index) => index,
            None if number == 0 => return Ok(None),
            None => return Err(Failure::Malformed),
        };
        let left = MAX_XML_BYTES - bytes.len() as u64;
        bytes.extend(archive.read(index, left)?);
        if last.is_some() {
            break;
        }
    }
    Ok(Some(bytes))
}

fn read_part(archive: &mut Archive<'_>, name: &str) -> Result<Vec<u8>, Failure> {
    read_optional_part(archive, name)?.ok_or(Failure::Malformed)
}

fn relationships(
    archive: &mut Archive<'_>,
    part: &str,
    types: &[&str],
) -> Result<Vec<String>, Failure> {
    let rels = match part.rsplit_once('/') {
        Some((folder, file)) => format!("{folder}/_rels/{file}.rels"),
        None if part.is_empty() => PACKAGE_RELS.to_owned(),
        None => format!("_rels/{part}.rels"),
    };
    let Some(bytes) = read_optional_part(archive, &rels)? else {
        return Ok(Vec::new());
    };
    targets(&xml::parse(&bytes)?.root, part, types)
}

fn targets(root: &XmlElement, part: &str, types: &[&str]) -> Result<Vec<String>, Failure> {
    let mut targets = Vec::new();
    for relationship in root.children_local("Relationship") {
        let kind = xml::attr(relationship, "Type").unwrap_or_default();
        let external = xml::attr(relationship, "TargetMode") == Some("External");
        if types.contains(&kind) && !external {
            let target = xml::attr(relationship, "Target").unwrap_or_default();
            targets.push(resolve(part, target).ok_or(Failure::Malformed)?);
        }
    }
    Ok(targets)
}

fn root_element(archive: &mut Archive<'_>, part: &str, local: &str) -> Result<XmlElement, Failure> {
    let tree = xml::parse(&read_part(archive, part)?)?;
    if xml::is(&tree.root, &NAMESPACES, local) {
        Ok(tree.root)
    } else {
        Err(Failure::Malformed)
    }
}

fn sources(
    archive: &mut Archive<'_>,
    part: &str,
    root: &str,
    local: &str,
) -> Result<Vec<String>, Failure> {
    let element = root_element(archive, part, root)?;
    element
        .children_local(local)
        .map(|child| {
            let source = xml::attr(child, "Source").unwrap_or_default();
            resolve(part, source).ok_or(Failure::Malformed)
        })
        .collect()
}

fn core_properties(archive: &mut Archive<'_>) -> Result<Meta, Failure> {
    let mut meta = Meta::default();
    let Some(part) = relationships(archive, "", &CORE_PROPERTIES)?
        .into_iter()
        .next()
    else {
        return Ok(meta);
    };
    let tree = xml::parse(&read_part(archive, &part)?)?;
    for (local, key) in CORE_FIELDS {
        let text = tree.root.child_local(local).map(XmlElement::all_text);
        let text = text.as_deref().map(str::trim).unwrap_or_default();
        match key {
            "lang" | "date" if !text.is_empty() => {
                meta.insert(key, MetaValue::MetaString(text.into()));
            }
            _ => {
                if let Some(value) = meta_text(text) {
                    meta.insert(key, value);
                }
            }
        }
    }
    let creators = tree
        .root
        .children_local("creator")
        .flat_map(|creator| {
            let text = creator.all_text();
            text.split(';').filter_map(meta_text).collect::<Vec<_>>()
        })
        .collect();
    insert_values(&mut meta, "author", creators);
    Ok(meta)
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Matrix([f64; 6]);

impl Matrix {
    const IDENTITY: Matrix = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    fn parse(text: &str) -> Result<Matrix, Failure> {
        let mut values = [0.0; 6];
        let mut numbers = text
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|part| !part.is_empty());
        for value in &mut values {
            *value = number(numbers.next())?;
        }
        if numbers.next().is_some() {
            return Err(Failure::Malformed);
        }
        Ok(Matrix(values))
    }

    fn then(self, outer: Matrix) -> Matrix {
        let [a11, a12, a21, a22, adx, ady] = self.0;
        let [b11, b12, b21, b22, bdx, bdy] = outer.0;
        Matrix([
            a11 * b11 + a12 * b21,
            a11 * b12 + a12 * b22,
            a21 * b11 + a22 * b21,
            a21 * b12 + a22 * b22,
            adx * b11 + ady * b21 + bdx,
            adx * b12 + ady * b22 + bdy,
        ])
    }

    fn apply(self, x: f64, y: f64) -> (f64, f64) {
        let [m11, m12, m21, m22, dx, dy] = self.0;
        (x * m11 + y * m21 + dx, x * m12 + y * m22 + dy)
    }

    fn x_scale(self) -> f64 {
        self.0[0].hypot(self.0[1])
    }

    fn y_scale(self) -> f64 {
        self.0[2].hypot(self.0[3])
    }
}

fn number(text: Option<&str>) -> Result<f64, Failure> {
    text.and_then(|text| text.trim().parse::<f64>().ok())
        .filter(|value| value.is_finite())
        .ok_or(Failure::Malformed)
}

fn is_resource_reference(value: &str) -> bool {
    value.trim_start().starts_with('{')
}

fn unescape_unicode_string(text: &str) -> &str {
    text.strip_prefix("{}").unwrap_or(text)
}

fn render_transform(element: &XmlElement) -> Result<Matrix, Failure> {
    if let Some(text) = xml::attr(element, "RenderTransform") {
        return if is_resource_reference(text) {
            Ok(Matrix::IDENTITY)
        } else {
            Matrix::parse(text)
        };
    }
    let property = format!("{}.RenderTransform", element.name.local);
    let matrix = element
        .child_local(&property)
        .and_then(|property| property.child_local("MatrixTransform"))
        .and_then(|transform| xml::attr(transform, "Matrix"));
    matrix.map_or(Ok(Matrix::IDENTITY), Matrix::parse)
}

#[derive(Debug)]
struct Run {
    x: f64,
    y: f64,
    em: f64,
    width: f64,
    text: String,
    link: Option<String>,
}

type Names = BTreeMap<String, Range<usize>>;

fn advance(indices: &str, chars: usize) -> f64 {
    let mut given = 0.0;
    let mut glyphs = 0;
    for entry in indices.split(';') {
        glyphs += 1;
        let entry = entry.rsplit_once(')').map_or(entry, |(_, rest)| rest);
        let advance = entry.split(',').nth(1).map(str::trim).unwrap_or_default();
        match advance.parse::<f64>() {
            Ok(value) if value.is_finite() => given += value / INDICES_ADVANCE_PER_EM,
            _ => given += DEFAULT_ADVANCE_EMS,
        }
    }
    let rest = chars.saturating_sub(glyphs) as f64;
    given + rest * DEFAULT_ADVANCE_EMS
}

fn glyph_run(element: &XmlElement, transform: Matrix) -> Result<Option<Run>, Failure> {
    let text = xml::attr(element, "UnicodeString").unwrap_or_default();
    let text = unescape_unicode_string(text);
    if text.trim_matches(is_space).is_empty() {
        return Ok(None);
    }
    let transform = render_transform(element)?.then(transform);
    let origin_x = number(xml::attr(element, "OriginX"))?;
    let origin_y = number(xml::attr(element, "OriginY"))?;
    let size = number(xml::attr(element, "FontRenderingEmSize"))?;
    let (x, y) = transform.apply(origin_x, origin_y);
    let chars = text.chars().count();
    let advance = match xml::attr(element, "Indices") {
        Some(indices) if !indices.trim().is_empty() => advance(indices, chars),
        _ => chars as f64 * DEFAULT_ADVANCE_EMS,
    };
    Ok(Some(Run {
        x,
        y,
        em: size.abs() * transform.y_scale(),
        width: advance * size.abs() * transform.x_scale(),
        text: text.to_owned(),
        link: xml::attr(element, "FixedPage.NavigateUri").map(str::to_owned),
    }))
}

fn collect_runs(
    nodes: &[XmlNode],
    transform: Matrix,
    runs: &mut Vec<Run>,
    names: &mut Names,
) -> Result<(), Failure> {
    for node in nodes {
        let XmlNode::Element(element) = node else {
            continue;
        };
        let start = runs.len();
        match element.name.local.as_str() {
            "Glyphs" => {
                if let Some(run) = glyph_run(element, transform)? {
                    if runs.len() == MAX_GLYPH_RUNS {
                        return Err(Failure::Limit);
                    }
                    runs.push(run);
                }
            }
            "Canvas" => {
                let inner = render_transform(element)?.then(transform);
                collect_runs(&element.children, inner, runs, names)?;
            }
            "AlternateContent" => {
                let branch = element
                    .child_local("Fallback")
                    .or_else(|| element.child_local("Choice"));
                if let Some(branch) = branch {
                    collect_runs(&branch.children, transform, runs, names)?;
                }
                continue;
            }
            _ => continue,
        }
        if let Some(name) = xml::attr(element, "Name") {
            names.entry(name.to_owned()).or_insert(start..runs.len());
        }
    }
    Ok(())
}

struct Line {
    y: f64,
    em: f64,
    runs: Vec<Run>,
}

fn line_groups(runs: Vec<Run>) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    for run in runs {
        match lines.last_mut() {
            Some(line) if (run.y - line.y).abs() <= LINE_TOLERANCE_EMS * line.em.max(run.em) => {
                line.em = line.em.max(run.em);
                line.runs.push(run);
            }
            _ => lines.push(Line {
                y: run.y,
                em: run.em,
                runs: vec![run],
            }),
        }
    }
    lines
}

fn lines(mut runs: Vec<Run>) -> Vec<Line> {
    runs.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    let mut lines = line_groups(runs);
    for line in &mut lines {
        line.runs.sort_by(|a, b| a.x.total_cmp(&b.x));
    }
    lines
}

fn line_inlines(line: &Line, inlines: &mut Vec<Inline>) {
    let mut end: Option<f64> = None;
    for run in &line.runs {
        if end.is_some_and(|end| run.x - end > WORD_GAP_EMS * run.em)
            && !matches!(inlines.last(), None | Some(Inline::Space))
        {
            inlines.push(Inline::Space);
        }
        match &run.link {
            Some(url) => {
                let mut words = Vec::new();
                push_words(&mut words, run.text.trim_matches(is_space));
                inlines.push(Inline::link(
                    Attr::default(),
                    words,
                    Target::new(url.as_str(), ""),
                ));
            }
            None => push_words(inlines, &run.text),
        }
        end = Some(run.x + run.width);
    }
}

fn is_new_paragraph(previous: &Line, line: &Line) -> bool {
    let em = previous.em.max(line.em);
    let ratio = previous.em.max(line.em) / previous.em.min(line.em).max(f64::MIN_POSITIVE);
    line.y - previous.y > PARAGRAPH_GAP_EMS * em || ratio > FONT_SIZE_CHANGE
}

fn push_paragraphs(
    lines: &[Line],
    is_new_paragraph: fn(&Line, &Line) -> bool,
    blocks: &mut Vec<Block>,
) -> Result<(), Failure> {
    let mut inlines = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let previous = index
            .checked_sub(1)
            .and_then(|previous| lines.get(previous));
        if let Some(previous) = previous {
            trim_end(&mut inlines);
            if is_new_paragraph(previous, line) {
                blocks.push(Block::Para(std::mem::take(&mut inlines)));
            } else {
                inlines.push(Inline::SoftBreak);
            }
        }
        line_inlines(line, &mut inlines);
        if inlines.len() > MAX_INLINES {
            return Err(Failure::Limit);
        }
    }
    trim_end(&mut inlines);
    if !inlines.is_empty() {
        blocks.push(Block::Para(inlines));
    }
    Ok(())
}

fn page_blocks(page: &XmlElement, story: &[Vec<String>]) -> Result<Vec<Block>, Failure> {
    let mut runs = Vec::new();
    let mut names = Names::new();
    collect_runs(&page.children, Matrix::IDENTITY, &mut runs, &mut names)?;
    let mut runs: Vec<Option<Run>> = runs.into_iter().map(Some).collect();
    let mut blocks = Vec::new();
    for paragraph in story {
        let ordered: Vec<Run> = paragraph
            .iter()
            .filter_map(|name| names.remove(name))
            .flatten()
            .filter_map(|index| runs.get_mut(index)?.take())
            .collect();
        push_paragraphs(&line_groups(ordered), |_, _| false, &mut blocks)?;
    }
    let rest: Vec<Run> = runs.into_iter().flatten().collect();
    push_paragraphs(&lines(rest), is_new_paragraph, &mut blocks)?;
    Ok(blocks)
}

fn story_paragraphs(element: &XmlElement, in_paragraph: bool, paragraphs: &mut Vec<Vec<String>>) {
    for child in element.elements() {
        match child.name.local.as_str() {
            "NamedElement" => {
                let Some(name) = xml::attr(child, "NameReference") else {
                    continue;
                };
                match paragraphs.last_mut() {
                    Some(names) if in_paragraph => names.push(name.to_owned()),
                    _ => paragraphs.push(vec![name.to_owned()]),
                }
            }
            "Paragraph" if !in_paragraph => {
                paragraphs.push(Vec::new());
                story_paragraphs(child, true, paragraphs);
            }
            _ => story_paragraphs(child, in_paragraph, paragraphs),
        }
    }
}

/// Reads the reading order of `page` from its StoryFragments parts
/// (ECMA-388 9.1.12).
fn story(archive: &mut Archive<'_>, page: &str) -> Result<Vec<Vec<String>>, Failure> {
    let mut paragraphs = Vec::new();
    for part in relationships(archive, page, &STORY_FRAGMENTS)? {
        let tree = xml::parse(&read_part(archive, &part)?)?;
        if !xml::is(&tree.root, &DOCUMENT_STRUCTURE, "StoryFragments") {
            return Err(Failure::Malformed);
        }
        story_paragraphs(&tree.root, false, &mut paragraphs);
    }
    Ok(paragraphs)
}

pub(crate) fn write(mut archive: Archive<'_>, output: &mut Output) -> Result<(), Failure> {
    let sequence = relationships(&mut archive, "", &FIXED_REPRESENTATION)?
        .into_iter()
        .next()
        .ok_or(Failure::Malformed)?;
    let meta = core_properties(&mut archive)?;
    let mut doc = DocumentWriter::start(output, &meta)?;
    let mut number = 0;
    for document in sources(
        &mut archive,
        &sequence,
        "FixedDocumentSequence",
        "DocumentReference",
    )? {
        let structured = !relationships(&mut archive, &document, &DOCUMENT_STRUCTURE)?.is_empty();
        for page in sources(&mut archive, &document, "FixedDocument", "PageContent")? {
            number += 1;
            if number > MAX_PAGES {
                return Err(Failure::Limit);
            }
            let element = root_element(&mut archive, &page, "FixedPage")?;
            let story = if structured {
                story(&mut archive, &page)?
            } else {
                Vec::new()
            };
            let attr = Attr::new(format!("page-{number}"), vec!["page".into()], Vec::new());
            doc.block(&Block::div(attr, page_blocks(&element, &story)?))?;
        }
    }
    doc.finish()
}

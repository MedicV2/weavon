use std::collections::BTreeSet;
use std::ops::Range;

use weavon_archive::ooxml::ReplaceError;
use weavon_archive::opc::{parse_relationships, rels_part_for};
use weavon_archive::xml::{XmlDoc, XmlOptions, parse};
use weavon_archive::zip::ArchiveLimits;
use weavon_core::revision::Sha256Digest;
use weavon_core::shared::xml_scan::{self, Kind, Scanner};

use super::attribution::Attribution;
use super::error::DocxEditError;
use super::index::{FreshIds, Package, PackagePart, PartKind, xml_limits};
use super::insert::{ParagraphAnchor, push_text};
use super::output::{Budget, Sink};
use super::publish::{DocxEditOutput, Origin, PartEdit, publish};
use super::replace::{EditTarget, TextEdit, check_new_text, find_matches, resolve, write_part};
use super::runs::{Markup, comment_end, comment_start};
use super::scan::{STRICT_WORD_URI, WORD_URI, WordPrefix};

const CONTENT_TYPES: &str = "[Content_Types].xml";
const COMMENTS_CONTENT_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml";
const RELATIONSHIPS_CONTENT_TYPE: &str = "application/vnd.openxmlformats-package.relationships+xml";
const RELATIONSHIPS_URI: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const COMMENTS_RELATIONSHIP: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments";
const STRICT_COMMENTS_RELATIONSHIP: &str =
    "http://purl.oclc.org/ooxml/officeDocument/relationships/comments";
const XML_DECLARATION: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n";

/// The text that a comment marks. The text is in the main document part.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CommentAnchor {
    /// The content of one paragraph.
    Paragraph(ParagraphAnchor),
    /// The one match of `find` in `target`. A match can cross run boundaries
    /// but not paragraph boundaries.
    Text {
        /// The paragraphs to search.
        target: EditTarget,
        /// The text to mark.
        find: String,
    },
}

/// A new comment of a DOCX package.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DocxComment {
    /// The text that the comment marks.
    pub anchor: CommentAnchor,
    /// The text of the comment. A `\t` is a `w:tab`, and a `\n` is a `w:br`.
    pub text: String,
    /// The author and the date of the comment.
    pub by: Attribution,
}

impl DocxComment {
    /// Returns the comment `text` by `by` on `anchor`.
    pub fn new(anchor: CommentAnchor, text: impl Into<String>, by: Attribution) -> Self {
        DocxComment {
            anchor,
            text: text.into(),
            by,
        }
    }
}

/// Adds a comment to the DOCX package `bytes`, and returns the edited
/// package after the check before publish.
///
/// The main document part gets a `w:commentRangeStart` and a
/// `w:commentRangeEnd` around the anchor, and a run with a
/// `w:commentReference` after it (ECMA-376 Part 1 section 17.13.4). A run
/// that the anchor starts or ends in splits into two runs with the same
/// properties. The comments part gets a `w:comment` with a `w:id` that no
/// element of a text part has. A package with no comments part gets a new
/// part next to the main document part, its relationship, and its content
/// type. Each other ZIP entry is a byte copy of the source entry.
///
/// # Errors
///
/// The package or a part is not valid, the anchor is stale or not in the
/// main document part, the text to mark does not occur exactly once, the
/// comment text has a character that a DOCX part cannot hold, an edited
/// part is larger than the limits, or the written package fails the check.
pub fn comment_docx(
    bytes: &[u8],
    source_id: &str,
    comment: &DocxComment,
    limits: ArchiveLimits,
) -> Result<DocxEditOutput, DocxEditError> {
    check_new_text(&comment.text)?;
    let mut package = Package::open(bytes, source_id, limits)?;
    if let CommentAnchor::Text { target, find } = &comment.anchor {
        if find.is_empty() {
            return Err(DocxEditError::Replace(ReplaceError::EmptyOld));
        }
        if let EditTarget::Part(path) = target {
            package.load_part(path)?;
        }
    }
    let main = package.main_part()?.path.clone();
    let rels_path = rels_part_for(&main);
    let rels = package.read_entry(&rels_path)?;
    let types = package.read_entry(CONTENT_TYPES)?;
    let mut ids = package.fresh_ids();
    let id = ids.take()?;
    let mut budget = Budget::new(limits);
    let mut edits = vec![anchor(&package, comment, id, &mut ids, &mut budget)?];
    match package
        .parts
        .iter()
        .find(|part| part.kind == PartKind::Comments)
    {
        Some(part) => edits.push(append_comment(&package, part, comment, id, &mut budget)?),
        None => {
            let new = NewCommentsPart {
                main: &main,
                rels_path: &rels_path,
                rels: rels.as_deref(),
                types: types.as_deref().ok_or_else(|| DocxEditError::MissingPart {
                    part: CONTENT_TYPES.to_owned(),
                })?,
                limits,
            };
            edits.extend(new.edits(&package, comment, id, &mut budget)?);
        }
    }
    publish(package.source, &package.index.revision, edits, limits)
}

struct NewCommentsPart<'a> {
    main: &'a str,
    rels_path: &'a str,
    rels: Option<&'a [u8]>,
    types: &'a [u8],
    limits: ArchiveLimits,
}

impl<'a> NewCommentsPart<'a> {
    fn edits(
        &self,
        package: &Package<'_>,
        comment: &DocxComment,
        id: u32,
        budget: &mut Budget,
    ) -> Result<Vec<PartEdit<'a>>, DocxEditError> {
        let (uri, kind) = if package.main_part()?.tree.strict {
            (STRICT_WORD_URI, STRICT_COMMENTS_RELATIONSHIP)
        } else {
            (WORD_URI, COMMENTS_RELATIONSHIP)
        };
        let types = utf8(CONTENT_TYPES, self.types)?;
        let folder = self.main.rsplit_once('/').map_or("", |(folder, _)| folder);
        let document = parse_part(CONTENT_TYPES, types, self.limits)?;
        let path = free_part_name(package, folder, &document);
        let file = path.rsplit('/').next().unwrap_or(&path).to_owned();
        let entry = comment_element(
            &WordPrefix {
                prefix: "w:".into(),
                declaration: String::new(),
            },
            id,
            comment,
        );
        let part = format!("{XML_DECLARATION}<w:comments xmlns:w=\"{uri}\">{entry}</w:comments>");
        let mut out = budget.part(&path, &[]);
        out.push(part.as_bytes())?;
        let mut edits = vec![PartEdit {
            path: path.clone(),
            kind: PartKind::Comments,
            source_bytes: None,
            base: &[],
            bytes: out.into_bytes(),
            origins: new_origins(comment).collect(),
        }];
        let relationship_part = |id: &str, prefix: &str| {
            format!("<{prefix}Relationship Id=\"{id}\" Type=\"{kind}\" Target=\"{file}\"/>")
        };
        let mut overrides = vec![format!(
            "Override PartName=\"/{path}\" ContentType=\"{COMMENTS_CONTENT_TYPE}\""
        )];
        let rels = match self.rels {
            Some(rels) => {
                let text = utf8(self.rels_path, rels)?;
                let id = free_relationship_id(self.rels_path, text, self.limits)?;
                let root = root_of(self.rels_path, text)?;
                let element = relationship_part(&id, &root.prefix);
                let mut out = budget.part(self.rels_path, rels);
                push_into_root(&root, text, &element, &mut out)?;
                out.into_bytes()
            }
            None => {
                if !has_rels_type(&document, self.rels_path) {
                    overrides.push(format!(
                        "Default Extension=\"rels\" ContentType=\"{RELATIONSHIPS_CONTENT_TYPE}\""
                    ));
                }
                let part = format!(
                    "{XML_DECLARATION}<Relationships xmlns=\"{RELATIONSHIPS_URI}\">{}</Relationships>",
                    relationship_part("rId1", "")
                );
                let mut out = budget.part(self.rels_path, &[]);
                out.push(part.as_bytes())?;
                out.into_bytes()
            }
        };
        edits.push(PartEdit {
            path: self.rels_path.to_owned(),
            kind: PartKind::Other,
            source_bytes: self.rels,
            base: &[],
            bytes: rels,
            origins: Vec::new(),
        });
        let root = root_of(CONTENT_TYPES, types)?;
        let elements: String = overrides
            .iter()
            .map(|element| format!("<{}{element}/>", root.prefix))
            .collect();
        let mut out = budget.part(CONTENT_TYPES, self.types);
        push_into_root(&root, types, &elements, &mut out)?;
        edits.push(PartEdit {
            path: CONTENT_TYPES.to_owned(),
            kind: PartKind::Other,
            source_bytes: Some(self.types),
            base: &[],
            bytes: out.into_bytes(),
            origins: Vec::new(),
        });
        Ok(edits)
    }
}

fn anchor<'p>(
    package: &'p Package<'_>,
    comment: &DocxComment,
    id: u32,
    ids: &mut FreshIds,
    budget: &mut Budget,
) -> Result<PartEdit<'p>, DocxEditError> {
    let outside = |part: &PackagePart| DocxEditError::CommentOutsideBody {
        part: part.path.clone(),
    };
    match &comment.anchor {
        CommentAnchor::Text { target, find } => {
            let edit = TextEdit::new(target.clone(), find.as_str(), find.as_str());
            let found = find_matches(package, &edit)?;
            let (part, groups) = found.into_iter().next().ok_or(DocxEditError::NoMatch)?;
            if part.kind != PartKind::Document {
                return Err(outside(part));
            }
            write_part(
                package,
                part,
                &groups,
                Some(Markup::Comment { id }),
                ids,
                budget,
            )
        }
        CommentAnchor::Paragraph(anchor) => {
            let target = match anchor {
                ParagraphAnchor::Block(block) => EditTarget::Block(*block),
                ParagraphAnchor::ParaId {
                    para_id,
                    expect_text_sha256,
                } => EditTarget::ParaId {
                    para_id: *para_id,
                    expect_text_sha256: *expect_text_sha256,
                },
            };
            let found = resolve(package, &target)?
                .into_iter()
                .next()
                .ok_or_else(|| DocxEditError::verify(None, "the anchor names no paragraph"))?;
            let part = found.part;
            if part.kind != PartKind::Document {
                return Err(outside(part));
            }
            let node = part
                .tree
                .paragraphs()
                .nth(found.paragraphs.start)
                .ok_or_else(|| {
                    DocxEditError::verify(Some(&part.path), "the paragraph is missing")
                })?;
            let source = utf8(&part.path, &part.bytes)?;
            let name = source.get(node.name.clone()).unwrap_or_default();
            let prefix = name.split_once(':').map_or("", |(prefix, _)| prefix);
            let word = part.tree.word_prefix(node.name.start, prefix);
            let (start, end) = (comment_start(&word, id), comment_end(&word, id));
            let mut out = budget.part(&part.path, &part.bytes);
            if node.content.start == node.range.end {
                let tag = source.get(node.range.clone()).unwrap_or_default();
                let open = tag.trim_end_matches('>').trim_end_matches('/').trim_end();
                out.copy(0..node.range.start)?;
                out.push(format!("{open}>{start}{end}</{name}>").as_bytes())?;
                out.copy(node.range.end..part.bytes.len())?;
            } else {
                let at = after_properties(source, node.content.clone());
                out.copy(0..at)?;
                out.push(start.as_bytes())?;
                out.copy(at..node.content.end)?;
                out.push(end.as_bytes())?;
                out.copy(node.content.end..part.bytes.len())?;
            }
            let base = package.paragraphs(part);
            Ok(PartEdit {
                path: part.path.clone(),
                kind: part.kind,
                source_bytes: Some(&part.bytes),
                base,
                bytes: out.into_bytes(),
                origins: kept(base.iter().map(|paragraph| paragraph.text_sha256)),
            })
        }
    }
}

fn after_properties(source: &str, content: Range<usize>) -> usize {
    let bytes = source.as_bytes().get(content.clone()).unwrap_or_default();
    let mut scanner = Scanner::new(bytes);
    let mut depth = 0usize;
    let mut properties = false;
    loop {
        let Ok(token) = scanner.read() else {
            return content.start;
        };
        let body = source
            .get(content.start + token.body.start..content.start + token.body.end)
            .unwrap_or_default();
        match token.kind {
            Kind::Text if depth == 0 && body.bytes().all(xml_scan::is_space) => {}
            Kind::Start | Kind::Empty if depth == 0 => {
                if local(xml_scan::split_name(body).0) != "pPr" {
                    return content.start;
                }
                if token.kind == Kind::Empty {
                    return content.start + scanner.position();
                }
                properties = true;
                depth = 1;
            }
            Kind::Start => depth += 1,
            Kind::End if properties => {
                depth -= 1;
                if depth == 0 {
                    return content.start + scanner.position();
                }
            }
            Kind::Comment | Kind::Pi => {}
            _ if depth > 0 => {}
            _ => return content.start,
        }
    }
}

fn append_comment<'p>(
    package: &'p Package<'_>,
    part: &'p PackagePart,
    comment: &DocxComment,
    id: u32,
    budget: &mut Budget,
) -> Result<PartEdit<'p>, DocxEditError> {
    let source = utf8(&part.path, &part.bytes)?;
    let root = root_of(&part.path, source)?;
    let word = part
        .tree
        .word_prefix(root.start_tag.start + 1, &root.prefix);
    let entry = comment_element(&word, id, comment);
    let mut out = budget.part(&part.path, &part.bytes);
    push_into_root(&root, source, &entry, &mut out)?;
    let base = package.paragraphs(part);
    let mut origins = kept(base.iter().map(|paragraph| paragraph.text_sha256));
    origins.extend(new_origins(comment));
    Ok(PartEdit {
        path: part.path.clone(),
        kind: part.kind,
        source_bytes: Some(&part.bytes),
        base,
        bytes: out.into_bytes(),
        origins,
    })
}

fn comment_element(word: &WordPrefix, id: u32, comment: &DocxComment) -> String {
    let prefix = &word.prefix;
    let mut xml = format!("<{prefix}comment");
    comment.by.push_attributes(word, id, &mut xml);
    xml.push_str(&format!(
        "><{prefix}p><{prefix}r><{prefix}annotationRef/></{prefix}r>"
    ));
    if !comment.text.is_empty() {
        xml.push_str(&format!("<{prefix}r>"));
        push_text(prefix, &comment.text, &mut xml);
        xml.push_str(&format!("</{prefix}r>"));
    }
    xml.push_str(&format!("</{prefix}p></{prefix}comment>"));
    xml
}

fn kept(texts: impl Iterator<Item = Sha256Digest>) -> Vec<Origin> {
    texts
        .enumerate()
        .map(|(at, text_sha256)| Origin {
            source_paragraph: Some(at),
            text_sha256,
        })
        .collect()
}

fn new_origins(comment: &DocxComment) -> impl Iterator<Item = Origin> {
    std::iter::once(Origin {
        source_paragraph: None,
        text_sha256: Sha256Digest::of(comment.text.as_bytes()),
    })
}

fn free_part_name(package: &Package<'_>, folder: &str, types: &XmlDoc) -> String {
    let overrides: BTreeSet<_> = types
        .root
        .elements()
        .filter(|element| element.name.local.as_str() == "Override")
        .filter_map(|element| element.attr_local("PartName"))
        .map(|name| name.trim_start_matches('/').to_ascii_lowercase())
        .collect();
    (0u32..)
        .map(|number| {
            let file = match number {
                0 => "comments.xml".to_owned(),
                _ => format!("comments{number}.xml"),
            };
            match folder {
                "" => file,
                _ => format!("{folder}/{file}"),
            }
        })
        .find(|path| !package.has_entry(path) && !overrides.contains(&path.to_ascii_lowercase()))
        .unwrap_or_default()
}

fn free_relationship_id(
    path: &str,
    text: &str,
    limits: ArchiveLimits,
) -> Result<String, DocxEditError> {
    let relationships = parse_relationships(&parse_part(path, text, limits)?);
    if relationships.iter().any(|rel| {
        matches!(
            rel.kind.as_str(),
            COMMENTS_RELATIONSHIP | STRICT_COMMENTS_RELATIONSHIP
        )
    }) {
        return Err(DocxEditError::MalformedPart {
            part: path.to_owned(),
            offset: 0,
            detail: "the comments relationship has no comments part".to_owned(),
        });
    }
    let used: BTreeSet<String> = relationships
        .into_iter()
        .map(|relationship| relationship.id.to_string())
        .collect();
    let next = used
        .iter()
        .filter_map(|id| id.strip_prefix("rId")?.parse::<u64>().ok())
        .max()
        .map_or(1, |max| max.saturating_add(1));
    Ok((next..)
        .map(|number| format!("rId{number}"))
        .find(|id| !used.contains(id))
        .unwrap_or_default())
}

fn has_rels_type(document: &XmlDoc, path: &str) -> bool {
    let part = format!("/{path}");
    document
        .root
        .elements()
        .any(|element| match element.name.local.as_ref() {
            "Default" => element
                .attr_local("Extension")
                .is_some_and(|extension| extension.eq_ignore_ascii_case("rels")),
            "Override" => element
                .attr_local("PartName")
                .is_some_and(|name| name.eq_ignore_ascii_case(&part)),
            _ => false,
        })
}

fn parse_part(path: &str, text: &str, limits: ArchiveLimits) -> Result<XmlDoc, DocxEditError> {
    parse(text, &xml_limits(limits), XmlOptions::default()).map_err(|error| {
        DocxEditError::MalformedPart {
            part: path.to_owned(),
            offset: 0,
            detail: error.to_string(),
        }
    })
}

struct Root {
    name: String,
    prefix: String,
    start_tag: Range<usize>,
    end_tag: Option<Range<usize>>,
}

fn root(source: &str) -> Option<Root> {
    let mut scanner = Scanner::new(source.as_bytes());
    let mut depth = 0usize;
    let mut found: Option<Root> = None;
    loop {
        let at = scanner.position();
        let token = scanner.read().ok()?;
        match token.kind {
            Kind::Eof => return found,
            Kind::Start | Kind::Empty if depth == 0 => {
                let (name, _) = xml_scan::split_name(source.get(token.body)?);
                let prefix = name
                    .rsplit_once(':')
                    .map_or(String::new(), |(prefix, _)| format!("{prefix}:"));
                found = Some(Root {
                    name: name.to_owned(),
                    prefix,
                    start_tag: at..scanner.position(),
                    end_tag: None,
                });
                if token.kind == Kind::Empty {
                    return found;
                }
                depth = 1;
            }
            Kind::Start => depth += 1,
            Kind::End => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    let root = found.as_mut()?;
                    root.end_tag = Some(at..scanner.position());
                    return found;
                }
            }
            _ => {}
        }
    }
}

fn root_of(path: &str, source: &str) -> Result<Root, DocxEditError> {
    root(source).ok_or_else(|| DocxEditError::MalformedPart {
        part: path.to_owned(),
        offset: 0,
        detail: "the part has no root element".to_owned(),
    })
}

fn push_into_root(
    root: &Root,
    source: &str,
    content: &str,
    out: &mut impl Sink,
) -> Result<(), DocxEditError> {
    match &root.end_tag {
        Some(end) => {
            out.copy(0..end.start)?;
            out.push(content.as_bytes())?;
            out.copy(end.start..source.len())
        }
        None => {
            let tag = source.get(root.start_tag.clone()).unwrap_or_default();
            let open = tag.trim_end_matches('>').trim_end_matches('/').trim_end();
            out.copy(0..root.start_tag.start)?;
            out.push(format!("{open}>{content}</{}>", root.name).as_bytes())?;
            out.copy(root.start_tag.end..source.len())
        }
    }
}

fn utf8<'b>(part: &str, bytes: &'b [u8]) -> Result<&'b str, DocxEditError> {
    std::str::from_utf8(bytes).map_err(|error| DocxEditError::MalformedPart {
        part: part.to_owned(),
        offset: error.valid_up_to(),
        detail: "the bytes are not UTF-8".to_owned(),
    })
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

mod content;
mod filter;
mod font;
mod geometry;
mod lex;
mod space;
mod xmp;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use lex::{Comment, Dict, Lexer, Object, get};

use super::markup;
use super::rules::{self, Rule};
use super::stages::Stage;
use super::{ShieldSeverity, Sink, Site, find};

const ANNOTATION_HIDDEN: usize = 2;
const ANNOTATION_NO_VIEW: usize = 32;

/// The most form XObjects that all the pages of one document may draw.
const MAX_DOCUMENT_FORMS: usize = 1 << 16;

fn find_from(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    find(bytes.get(from..)?, needle).map(|offset| from + offset)
}

/// Tells, for offsets in increasing order, if an offset is in a comment
/// (ISO 32000-1, clause 7.2.3). A jump past the end of an object starts a
/// new state, so the `%` of a string in an object does not count.
#[derive(Default)]
struct CommentLines {
    at: usize,
    comment: bool,
}

impl CommentLines {
    fn contains(&mut self, bytes: &[u8], offset: usize) -> bool {
        while self.at < offset {
            match bytes.get(self.at) {
                Some(b'\n' | b'\r') => self.comment = false,
                Some(b'%') => self.comment = true,
                Some(_) => {}
                None => break,
            }
            self.at += 1;
        }
        self.comment
    }

    fn skip_to(&mut self, offset: usize) {
        if offset > self.at {
            self.at = offset;
            self.comment = false;
        }
    }
}

/// Tells, for offsets in increasing order, if an offset is outside the
/// objects and the comments of the file.
struct Outside<'r> {
    objects: std::iter::Peekable<std::slice::Iter<'r, (usize, usize)>>,
    lines: CommentLines,
}

impl Outside<'_> {
    fn contains(&mut self, bytes: &[u8], offset: usize) -> bool {
        while let Some(&(_, end)) = self.objects.next_if(|&&(_, end)| end <= offset) {
            self.lines.skip_to(end);
        }
        let in_object = self
            .objects
            .peek()
            .is_some_and(|&&(start, _)| start <= offset);
        !in_object && !self.lines.contains(bytes, offset)
    }
}

struct Document<'a> {
    bytes: &'a [u8],
    objects: BTreeMap<u32, Object>,
    offsets: BTreeMap<u32, usize>,
    /// The copies of objects that a later copy in the file replaces, as an
    /// incremental update does, with the offset of each copy.
    older: Vec<(u32, usize, Object)>,
    ranges: Vec<(usize, usize)>,
    trailer: Dict,
    comments: Vec<Comment>,
    max_depth: usize,
    too_deep: bool,
    max_stream: u64,
    budget: Cell<u64>,
    fonts: RefCell<HashMap<u32, Rc<font::Font>>>,
    entries: RefCell<font::Entries>,
    forms_left: Cell<usize>,
}

#[derive(Clone, Copy)]
pub(crate) struct Content {
    page: fn(&Document<'_>, &mut Sink<'_>, &Page, &Site),
    form_text: fn(&Document<'_>, &mut Sink<'_>, &Object, &Page, &Site) -> content::FormText,
    loose_text: fn(&Document<'_>, &mut Sink<'_>, &Object, &Site) -> String,
}

impl Content {
    pub(crate) const STAGE: Content = Content {
        page: content::page,
        form_text: content::form_text,
        loose_text: content::loose_text,
    };
}

pub(crate) fn scan(sink: &mut Sink<'_>, bytes: &[u8]) {
    if find(bytes.get(..1024).unwrap_or(bytes), b"%PDF-").is_none() {
        sink.incomplete(
            &Site::default(),
            "The input has no PDF header, so the scan did not read it as PDF.".to_owned(),
        );
        return;
    }
    let Some(document) = Document::load(sink, bytes) else {
        return;
    };
    document.walk(sink);
    if get(&document.trailer, "Encrypt").is_some() {
        sink.incomplete(
            &Site::default(),
            "The PDF is encrypted, so the scan could not read its text.".to_owned(),
        );
        return;
    }
    document.information(sink);
    document.metadata(sink);
    document.fields(sink);
    document.file_comments(sink);
    document.pages(sink);
    document.older_text(sink);
}

impl<'a> Document<'a> {
    fn load(sink: &mut Sink<'_>, bytes: &'a [u8]) -> Option<Self> {
        let limits = &sink.options.limits;
        let mut document = Document {
            bytes,
            objects: BTreeMap::new(),
            offsets: BTreeMap::new(),
            ranges: Vec::new(),
            trailer: Dict::new(),
            comments: Vec::new(),
            max_depth: limits.max_nesting_depth,
            too_deep: false,
            max_stream: limits.max_resource_size,
            budget: Cell::new(limits.max_archive_size),
            older: Vec::new(),
            fonts: RefCell::new(HashMap::new()),
            entries: RefCell::new(font::Entries {
                used: 0,
                capped: false,
            }),
            forms_left: Cell::new(MAX_DOCUMENT_FORMS),
        };
        let mut count = 0usize;
        let mut at = 0;
        let mut lines = CommentLines::default();
        while let Some(found) = find_from(bytes, at, b"obj") {
            at = found + 3;
            if bytes
                .get(at)
                .is_some_and(|&byte| !lex::is_white(byte) && !lex::is_delimiter(byte))
            {
                continue;
            }
            let Some((number, start)) = object_header(bytes, found) else {
                continue;
            };
            if lines.contains(bytes, start) {
                continue;
            }
            count += 1;
            if count > limits.max_archive_entries {
                sink.incomplete(
                    &Site::default(),
                    weavon_ast::join_text!(
                        "The PDF has more than ",
                        limits.max_archive_entries,
                        " objects, so the scan did not read the rest."
                    ),
                );
                break;
            }
            let mut lexer = Lexer::new(bytes, at, document.max_depth);
            let object = lexer.object().unwrap_or(Object::Null);
            let end = find_from(bytes, lexer.at, b"endobj")
                .filter(|&end| end <= lexer.at + 64)
                .map_or(lexer.at, |end| end + 6);
            document.comments.append(&mut lexer.comments);
            document.too_deep |= lexer.too_deep;
            document.ranges.push((start, end));
            if let Some(old) = document.objects.insert(number, object) {
                let offset = document.offsets.get(&number).copied().unwrap_or(0);
                document.older.push((number, offset, old));
            }
            document.offsets.insert(number, start);
            at = end;
            lines.skip_to(end);
        }
        document.trailers();
        document.object_streams(sink);
        if document.too_deep {
            sink.incomplete(
                &Site::default(),
                "The arrays or dictionaries of the PDF nest deeper than the limit, so the scan did not read the deepest ones.".to_owned(),
            );
        }
        if document.objects.is_empty() {
            sink.incomplete(
                &Site::default(),
                "The PDF has no object that the scan can read.".to_owned(),
            );
            return None;
        }
        Some(document)
    }

    /// Reads the trailers and the cross-reference streams in the order of
    /// their offsets, so the entries of the last update win.
    fn trailers(&mut self) {
        let mut found_trailers: Vec<(usize, Dict)> = Vec::new();
        let mut at = 0;
        let mut outside = Outside {
            objects: self.ranges.iter().peekable(),
            lines: CommentLines::default(),
        };
        while let Some(found) = find_from(self.bytes, at, b"trailer") {
            at = found + 7;
            if !outside.contains(self.bytes, found) {
                continue;
            }
            let mut lexer = Lexer::new(self.bytes, at, self.max_depth);
            if let Some(Object::Dict(dict)) = lexer.object() {
                found_trailers.push((found, dict));
            }
            self.too_deep |= lexer.too_deep;
        }
        let current = self
            .objects
            .iter()
            .map(|(number, object)| (self.offsets.get(number).copied().unwrap_or(0), object));
        let older = self
            .older
            .iter()
            .map(|(_, offset, object)| (*offset, object));
        for (offset, object) in current.chain(older) {
            if let Some(dict) = object.dict()
                && get(dict, "Type").and_then(Object::name) == Some("XRef")
            {
                let keys = ["Root", "Info", "Encrypt"]
                    .iter()
                    .filter_map(|&key| get(dict, key).map(|value| (key.to_owned(), value.clone())))
                    .collect();
                found_trailers.push((offset, keys));
            }
        }
        found_trailers.sort_by_key(|(offset, _)| *offset);
        for (_, dict) in found_trailers {
            self.trailer.extend(dict);
        }
    }

    /// Reads the objects of each object stream. A later copy of an object
    /// in the file replaces an earlier one, as an incremental update does
    /// (ISO 32000-1, clause 7.5.6).
    fn object_streams(&mut self, sink: &mut Sink<'_>) {
        let streams: Vec<(u32, Object)> = self
            .objects
            .iter()
            .filter(|(_, object)| {
                object
                    .dict()
                    .and_then(|dict| get(dict, "Type"))
                    .and_then(Object::name)
                    == Some("ObjStm")
            })
            .map(|(number, object)| (*number, object.clone()))
            .collect();
        for (number, stream) in streams {
            let position = self.offsets.get(&number).copied().unwrap_or(0);
            let site = Site::part(weavon_ast::join_text!("obj ", number));
            let Some(data) = self.stream_data(sink, &stream, &site) else {
                continue;
            };
            let dict = stream.dict().cloned().unwrap_or_default();
            let count = get(&dict, "N")
                .and_then(Object::number)
                .and_then(lex::whole)
                .unwrap_or(0);
            let first = get(&dict, "First")
                .and_then(Object::number)
                .and_then(lex::whole)
                .unwrap_or(0);
            let mut header = Lexer::new(&data, 0, self.max_depth);
            let mut entries = Vec::new();
            for _ in 0..count.min(data.len()) {
                let (Some(Object::Number(number)), Some(Object::Number(offset))) =
                    (header.object(), header.object())
                else {
                    break;
                };
                entries.push((number, offset));
            }
            self.too_deep |= header.too_deep;
            for (inner, offset) in entries {
                let (Some(inner), Some(offset)) = (
                    lex::whole(inner).and_then(|inner| u32::try_from(inner).ok()),
                    lex::whole(offset),
                ) else {
                    continue;
                };
                let mut lexer = Lexer::new(&data, first.saturating_add(offset), self.max_depth);
                let object = lexer.object();
                self.too_deep |= lexer.too_deep;
                if let Some(object) = object
                    && self.offsets.get(&inner).is_none_or(|&at| at < position)
                {
                    if let Some(old) = self.objects.insert(inner, object) {
                        let offset = self.offsets.get(&inner).copied().unwrap_or(0);
                        self.older.push((inner, offset, old));
                    }
                    self.offsets.insert(inner, position);
                }
            }
        }
    }

    fn resolve<'o>(&'o self, mut object: &'o Object) -> &'o Object {
        for _ in 0..32 {
            match object {
                Object::Ref(number) => match self.objects.get(number) {
                    Some(target) => object = target,
                    None => return &Object::Null,
                },
                _ => return object,
            }
        }
        &Object::Null
    }

    fn resolve_dict<'o>(&'o self, object: Option<&'o Object>) -> Option<&'o Dict> {
        object
            .map(|object| self.resolve(object))
            .and_then(Object::dict)
    }

    /// Returns the value of `key` in `dict`, with an indirect reference
    /// resolved.
    fn value<'o>(&'o self, dict: &'o Dict, key: &str) -> Option<&'o Object> {
        get(dict, key).map(|value| self.resolve(value))
    }

    fn stream_data(&self, sink: &mut Sink<'_>, object: &Object, site: &Site) -> Option<Vec<u8>> {
        let Object::Stream(dict, start, end) = self.resolve(object) else {
            return None;
        };
        let mut data = self.bytes.get(*start..*end).unwrap_or(&[]).to_vec();
        let filters: Vec<String> = match get(dict, "Filter").map(|filter| self.resolve(filter)) {
            Some(Object::Name(name)) => vec![name.clone()],
            Some(Object::Array(names)) => names
                .iter()
                .filter_map(|name| self.resolve(name).name().map(str::to_owned))
                .collect(),
            _ => Vec::new(),
        };
        let predictor = self
            .value(dict, "DecodeParms")
            .and_then(|parameters| match parameters {
                Object::Array(items) => items
                    .iter()
                    .find_map(|item| self.resolve(item).dict().cloned()),
                other => other.dict().cloned(),
            })
            .and_then(|parameters| {
                self.value(&parameters, "Predictor")
                    .and_then(Object::number)
            })
            .is_some_and(|predictor| predictor > 1.0);
        if predictor {
            sink.incomplete(
                site,
                "The stream uses a predictor that the scan does not decode.".to_owned(),
            );
            return None;
        }
        for name in filters {
            match filter::decode(&name, &data, self.max_stream) {
                Ok(decoded) => data = decoded,
                Err(error) => {
                    sink.incomplete(
                        site,
                        weavon_ast::join_text!(
                            "The scan could not decode the stream, because ",
                            error,
                            "."
                        ),
                    );
                    return None;
                }
            }
        }
        let size = u64::try_from(data.len()).unwrap_or(u64::MAX);
        if size > self.budget.get() {
            sink.incomplete(
                site,
                "The decoded streams reached the limit of the scan, so the scan did not read the rest.".to_owned(),
            );
            return None;
        }
        self.budget.set(self.budget.get() - size);
        Some(data)
    }

    fn dictionaries(&self) -> impl Iterator<Item = (u32, &Object, &Dict)> {
        let older = self
            .older
            .iter()
            .map(|(number, _, object)| (number, object));
        self.objects
            .iter()
            .chain(older)
            .flat_map(|(&number, object)| {
                let mut stack = vec![object];
                std::iter::from_fn(move || {
                    while let Some(object) = stack.pop() {
                        match object {
                            Object::Dict(dict) | Object::Stream(dict, _, _) => {
                                stack.extend(dict.iter().map(|(_, value)| value));
                                return Some((number, object, dict));
                            }
                            Object::Array(items) => stack.extend(items),
                            _ => {}
                        }
                    }
                    None
                })
            })
    }

    fn walk(&self, sink: &mut Sink<'_>) {
        for (number, _, dict) in self.dictionaries() {
            self.dictionary(
                sink,
                &Site::part(weavon_ast::join_text!("obj ", number)),
                dict,
            );
        }
    }

    fn dictionary(&self, sink: &mut Sink<'_>, site: &Site, dict: &Dict) {
        let action = self.value(dict, "S").and_then(Object::name);
        let script = self.value(dict, "JS");
        let kind = match (action, script) {
            (Some("JavaScript"), _) | (_, Some(_)) => Some(("JavaScript", ShieldSeverity::High)),
            (Some("Launch"), _) => Some(("Launch", ShieldSeverity::High)),
            (Some("SubmitForm"), _) => Some(("SubmitForm", ShieldSeverity::Medium)),
            (Some("ImportData"), _) => Some(("ImportData", ShieldSeverity::Medium)),
            _ => None,
        };
        if let Some((name, severity)) = kind {
            let snippet = match script {
                Some(Object::String(bytes)) => text_string(bytes),
                _ => weavon_ast::join_text!("/S /", name),
            };
            sink.push(
                rules::PDF_ACTIVE,
                severity,
                site,
                &snippet,
                weavon_ast::join_text!(
                    "The PDF has a ",
                    name,
                    " action, which runs when a reader opens the file or activates a link."
                ),
            );
        }
        if action == Some("URI")
            && let Some(Object::String(uri)) = self.value(dict, "URI")
        {
            let uri = text_string(uri);
            let lower = uri.trim().to_ascii_lowercase();
            if lower.starts_with("javascript:") || lower.starts_with("data:text/html") {
                sink.push(
                    rules::PDF_ACTIVE,
                    ShieldSeverity::High,
                    site,
                    &uri,
                    "A link of the PDF runs code when a reader opens it.".to_owned(),
                );
            }
        }
        for key in ["Alt", "ActualText", "E", "TU"] {
            if let Some(Object::String(value)) = self.value(dict, key) {
                check(sink, rules::PDF_ATTR, site, &text_string(value));
            }
        }
    }

    /// Reads the values of the interactive form fields (ISO 32000-1, clause
    /// 12.7.3).
    fn fields(&self, sink: &mut Sink<'_>) {
        for (number, _, dict) in self.dictionaries() {
            if get(dict, "FT").is_none()
                && get(dict, "T").is_none()
                && get(dict, "Parent").is_none()
            {
                continue;
            }
            let site = Site::part(weavon_ast::join_text!("obj ", number));
            for key in ["V", "DV"] {
                match self.value(dict, key) {
                    Some(Object::String(value)) => {
                        check(sink, rules::PDF_COMMENT, &site, &text_string(value));
                    }
                    Some(Object::Array(values)) => {
                        for value in values {
                            if let Object::String(value) = self.resolve(value) {
                                check(sink, rules::PDF_COMMENT, &site, &text_string(value));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn information(&self, sink: &mut Sink<'_>) {
        let Some(info) = self.resolve_dict(get(&self.trailer, "Info")) else {
            return;
        };
        let site = Site::part("Info");
        for (_, value) in info {
            if let Object::String(bytes) = self.resolve(value) {
                check(sink, rules::PDF_META, &site, &text_string(bytes));
            }
        }
    }

    fn metadata(&self, sink: &mut Sink<'_>) {
        let mut files: Vec<(u32, &Object)> = Vec::new();
        for (number, object, dict) in self.dictionaries() {
            match self.value(dict, "Type").and_then(Object::name) {
                Some("Metadata") if matches!(object, Object::Stream(..)) => {
                    let site = Site::part(weavon_ast::join_text!("obj ", number));
                    if let Some(data) = self.stream_data(sink, object, &site) {
                        let text = xmp::text(sink, &String::from_utf8_lossy(&data));
                        check(sink, rules::PDF_META, &site, &text);
                    }
                }
                Some("EmbeddedFile") if matches!(object, Object::Stream(..)) => {
                    files.push((number, object));
                }
                _ => {}
            }
            let Some(streams) = self.resolve_dict(get(dict, "EF")) else {
                continue;
            };
            for (_, stream) in streams {
                if let Object::Ref(inner) = stream
                    && let resolved @ Object::Stream(..) = self.resolve(stream)
                {
                    files.push((*inner, resolved));
                }
            }
        }
        let mut seen = HashSet::new();
        for (number, object) in files {
            if let Object::Stream(_, start, _) = object
                && seen.insert((number, *start))
            {
                self.embedded_file(sink, number, object);
            }
        }
    }

    fn embedded_file(&self, sink: &mut Sink<'_>, number: u32, object: &Object) {
        let site = Site::part(weavon_ast::join_text!("obj ", number));
        let Some(data) = self.stream_data(sink, object, &site) else {
            return;
        };
        let text = std::str::from_utf8(&data)
            .ok()
            .filter(|text| !text.contains('\0'));
        match text {
            Some(text) => {
                let kind = markup::sniff(text);
                markup::scan(sink, text, kind, &site);
            }
            None => sink.incomplete(
                &site,
                "The PDF has an attached file that the scan cannot read.".to_owned(),
            ),
        }
    }

    /// Reads the text of the content streams of older revisions, which an
    /// incremental update replaced. A reader shows only the last revision,
    /// so the older text is text that a person cannot see.
    fn older_text(&self, sink: &mut Sink<'_>) {
        for (number, _, object) in &self.older {
            let Object::Stream(dict, start, end) = object else {
                continue;
            };
            let kind = self.value(dict, "Type").and_then(Object::name);
            let subtype = self.value(dict, "Subtype").and_then(Object::name);
            if kind.is_some_and(|kind| kind != "XObject")
                || subtype.is_some_and(|subtype| subtype != "Form")
            {
                continue;
            }
            let raw = self.bytes.get(*start..*end).unwrap_or(&[]);
            if get(dict, "Filter").is_none() && find(raw, b"BT").is_none() {
                continue;
            }
            let site = Site::part(weavon_ast::join_text!("obj ", number));
            match sink.stages.pdf_content {
                Some(content) => {
                    let text = (content.loose_text)(self, sink, object, &site);
                    check(sink, rules::PDF_INVISIBLE, &site, &text);
                }
                None => sink.missing(Stage::PdfContent, &site),
            }
        }
    }

    fn file_comments(&self, sink: &mut Sink<'_>) {
        let mut comments = self.comments.clone();
        let binary_line = binary_comment_offset(self.bytes);
        let mut ranges = self.ranges.clone();
        ranges.sort_unstable();
        let mut gaps = Vec::new();
        let mut at = 0;
        for (start, end) in ranges {
            if start > at {
                gaps.push((at, start));
            }
            at = at.max(end);
        }
        gaps.push((at, self.bytes.len()));
        for (start, end) in gaps {
            let mut lexer = Lexer::new(
                self.bytes.get(..end).unwrap_or(self.bytes),
                start,
                self.max_depth,
            );
            while lexer.at < end {
                lexer.skip_white();
                if lexer.token().is_none() {
                    break;
                }
            }
            comments.append(&mut lexer.comments);
        }
        let site = Site::part("comments");
        for (offset, comment) in comments {
            let text = String::from_utf8_lossy(&comment);
            let marker = is_version(text.trim_end())
                || text.trim_end() == "%EOF"
                || (Some(offset) == binary_line
                    && comment
                        .iter()
                        .all(|&byte| byte >= 0x80 || lex::is_white(byte)));
            if !marker {
                check(sink, rules::PDF_COMMENT, &site, &text);
            }
        }
    }

    fn pages(&self, sink: &mut Sink<'_>) {
        let catalog = self.resolve_dict(get(&self.trailer, "Root")).or_else(|| {
            self.objects
                .values()
                .filter_map(Object::dict)
                .find(|dict| get(dict, "Type").and_then(Object::name) == Some("Catalog"))
        });
        let root = catalog.and_then(|catalog| get(catalog, "Pages"));
        let mut pages = Vec::new();
        let mut seen = HashSet::new();
        let mut too_deep = false;
        if let Some(root) = root {
            self.collect_pages(
                root,
                Inherited::default(),
                0,
                &mut seen,
                &mut pages,
                &mut too_deep,
            );
        }
        if too_deep {
            sink.incomplete(
                &Site::default(),
                "The page tree nests deeper than the limit, so the scan did not read the deepest pages.".to_owned(),
            );
        }
        if pages.is_empty() {
            sink.incomplete(
                &Site::default(),
                "The PDF has no page tree that the scan can read, so the scan did not read the page text.".to_owned(),
            );
            return;
        }
        for (index, page) in pages.iter().enumerate() {
            let site = Site::part(weavon_ast::join_text!("obj ", page.number))
                .with_locator(Some(weavon_ast::join_text!("p", index + 1)));
            match sink.stages.pdf_content {
                Some(content) => (content.page)(self, sink, page, &site),
                None => sink.missing(Stage::PdfContent, &site),
            }
            self.annotations(sink, page, &site);
        }
    }

    fn collect_pages(
        &self,
        node: &Object,
        inherited: Inherited,
        depth: usize,
        seen: &mut HashSet<u32>,
        pages: &mut Vec<Page>,
        too_deep: &mut bool,
    ) {
        let number = match node {
            Object::Ref(number) => *number,
            _ => 0,
        };
        if depth > self.max_depth {
            *too_deep = true;
            return;
        }
        if number != 0 && !seen.insert(number) {
            return;
        }
        let Some(dict) = self.resolve(node).dict() else {
            return;
        };
        let inherited = Inherited {
            media_box: rect(self, get(dict, "MediaBox")).or(inherited.media_box),
            crop_box: rect(self, get(dict, "CropBox")).or(inherited.crop_box),
            resources: get(dict, "Resources")
                .map(|resources| self.resolve(resources).clone())
                .or(inherited.resources),
        };
        match get(dict, "Kids").map(|kids| self.resolve(kids)) {
            Some(Object::Array(kids)) => {
                for kid in kids {
                    self.collect_pages(kid, inherited.clone(), depth + 1, seen, pages, too_deep);
                }
            }
            _ => pages.push(Page {
                number,
                dict: dict.clone(),
                visible_box: inherited
                    .crop_box
                    .or(inherited.media_box)
                    .unwrap_or([0.0, 0.0, 612.0, 792.0]),
                resources: inherited
                    .resources
                    .and_then(|resources| resources.dict().cloned()),
            }),
        }
    }

    /// Reads the text of the annotations of a page. The normal appearance of
    /// a shown annotation is page text. An annotation that a flag hides or
    /// that has almost no area, and the rollover and down appearances, are
    /// text that a person does not see.
    fn annotations(&self, sink: &mut Sink<'_>, page: &Page, site: &Site) {
        let Some(Object::Array(annotations)) = self.value(&page.dict, "Annots") else {
            return;
        };
        for annotation in annotations {
            let Some(dict) = self.resolve(annotation).dict() else {
                continue;
            };
            for key in ["Contents", "RC", "Subj"] {
                if let Some(Object::String(value)) = self.value(dict, key) {
                    check(sink, rules::PDF_COMMENT, site, &text_string(value));
                }
            }
            let flags = self
                .value(dict, "F")
                .and_then(Object::number)
                .and_then(lex::whole)
                .unwrap_or(0);
            let tiny = rect(self, get(dict, "Rect"))
                .is_none_or(|[x1, y1, x2, y2]| x2 - x1 < 1.0 || y2 - y1 < 1.0);
            let hidden = flags & (ANNOTATION_HIDDEN | ANNOTATION_NO_VIEW) != 0 || tiny;
            let Some(appearances) = self.resolve_dict(get(dict, "AP")) else {
                continue;
            };
            for (key, appearance) in appearances {
                let forms: Vec<&Object> = match self.resolve(appearance) {
                    stream @ Object::Stream(..) => vec![stream],
                    Object::Dict(states) => states
                        .iter()
                        .map(|(_, state)| self.resolve(state))
                        .collect(),
                    _ => Vec::new(),
                };
                for form in forms {
                    let Some(content) = sink.stages.pdf_content else {
                        sink.missing(Stage::PdfContent, site);
                        continue;
                    };
                    let text = (content.form_text)(self, sink, form, page, site);
                    if hidden || key != "N" {
                        check(
                            sink,
                            rules::PDF_COMMENT,
                            site,
                            &[text.visible, text.hidden].join("\n"),
                        );
                    } else {
                        sink.unicode(site, &text.visible);
                        markup::visible_paragraphs(sink, site, &text.visible);
                        check(sink, rules::PDF_INVISIBLE, site, &text.hidden);
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
struct Inherited {
    media_box: Option<[f64; 4]>,
    crop_box: Option<[f64; 4]>,
    resources: Option<Object>,
}

struct Page {
    number: u32,
    dict: Dict,
    visible_box: [f64; 4],
    resources: Option<Dict>,
}

impl Page {
    fn contents(&self) -> Option<&Object> {
        get(&self.dict, "Contents")
    }
}

fn rect(document: &Document<'_>, object: Option<&Object>) -> Option<[f64; 4]> {
    let items = document.resolve(object?).array()?;
    let values: Vec<f64> = items
        .iter()
        .filter_map(|item| document.resolve(item).number())
        .collect();
    let [x1, y1, x2, y2] = values.as_slice() else {
        return None;
    };
    Some([x1.min(*x2), y1.min(*y2), x1.max(*x2), y1.max(*y2)])
}

fn object_header(bytes: &[u8], keyword: usize) -> Option<(u32, usize)> {
    let mut at = keyword;
    let back = |at: &mut usize, digits: bool| {
        let end = *at;
        while *at > 0
            && bytes.get(*at - 1).is_some_and(|&byte| {
                if digits {
                    byte.is_ascii_digit()
                } else {
                    lex::is_white(byte)
                }
            })
        {
            *at -= 1;
        }
        end - *at
    };
    if back(&mut at, false) == 0 || back(&mut at, true) == 0 || back(&mut at, false) == 0 {
        return None;
    }
    let number_end = at;
    if back(&mut at, true) == 0 {
        return None;
    }
    if at > 0
        && bytes
            .get(at - 1)
            .is_some_and(|&byte| !lex::is_white(byte) && !lex::is_delimiter(byte))
    {
        return None;
    }
    let number = std::str::from_utf8(bytes.get(at..number_end)?)
        .ok()?
        .parse()
        .ok()?;
    Some((number, at))
}

fn check(sink: &mut Sink<'_>, rule: Rule, site: &Site, text: &str) {
    if text.chars().any(char::is_alphanumeric) {
        sink.hidden(rule, site, text);
    }
}

/// Decodes a PDF text string. Text in UTF-16BE or UTF-8 starts with a byte
/// order mark, and other text is in PDFDocEncoding.
fn text_string(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_be_bytes(pair));
        return char::decode_utf16(units)
            .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    bytes.iter().map(|&byte| pdf_doc_char(byte)).collect()
}

/// Maps one byte of PDFDocEncoding (ISO 32000-1, Annex D) to its character.
fn pdf_doc_char(byte: u8) -> char {
    const HIGH: [char; 33] = [
        '\u{2022}', '\u{2020}', '\u{2021}', '\u{2026}', '\u{2014}', '\u{2013}', '\u{0192}',
        '\u{2044}', '\u{2039}', '\u{203A}', '\u{2212}', '\u{2030}', '\u{201E}', '\u{201C}',
        '\u{201D}', '\u{2018}', '\u{2019}', '\u{201A}', '\u{2122}', '\u{FB01}', '\u{FB02}',
        '\u{0141}', '\u{0152}', '\u{0160}', '\u{0178}', '\u{017D}', '\u{0131}', '\u{0142}',
        '\u{0153}', '\u{0161}', '\u{017E}', '\u{FFFD}', '\u{20AC}',
    ];
    match byte {
        0x80..=0xA0 => HIGH
            .get(usize::from(byte - 0x80))
            .copied()
            .unwrap_or('\u{FFFD}'),
        _ => char::from(byte),
    }
}

/// Returns the offset of the first byte after `%` of the binary comment
/// line that follows the header (ISO 32000-1, clause 7.5.2).
fn binary_comment_offset(bytes: &[u8]) -> Option<usize> {
    let header = find(bytes.get(..1024).unwrap_or(bytes), b"%PDF-")?;
    let mut at = header;
    while bytes
        .get(at)
        .is_some_and(|&byte| byte != b'\n' && byte != b'\r')
    {
        at += 1;
    }
    while bytes
        .get(at)
        .is_some_and(|&byte| byte == b'\n' || byte == b'\r')
    {
        at += 1;
    }
    (bytes.get(at) == Some(&b'%')).then_some(at + 1)
}

/// Tells if a comment is the version of a header, such as `PDF-1.7`.
fn is_version(text: &str) -> bool {
    let Some(version) = text.strip_prefix("PDF-") else {
        return false;
    };
    let mut parts = version.split('.');
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(major), Some(minor), None)
            if !major.is_empty()
                && !minor.is_empty()
                && major.bytes().chain(minor.bytes()).all(|byte| byte.is_ascii_digit())
    )
}

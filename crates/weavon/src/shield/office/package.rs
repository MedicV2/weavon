use std::collections::{HashMap, HashSet};

use weavon_archive::xml::{XmlBudget, XmlElement, XmlLimits, XmlNode, XmlOptions};
use weavon_archive::zip::{Archive, ArchiveLimits};

use crate::shield::markup::{self, check_url};
use crate::shield::rules;
use crate::shield::stages::Stage;
use crate::shield::{ShieldSeverity, Sink, Site, decode_lossy};

use super::Formats;

pub(super) type MainScan = fn(&mut Sink<'_>, &mut Package<'_>, &str, &XmlElement);

pub(super) type PackageScan = fn(&mut Sink<'_>, &mut Package<'_>);

/// A ZIP package. The part names of an OPC package are not case sensitive
/// (ECMA-376 Part 2, clause 6.2.2.3, rule `[M1.12]`), so each lookup
/// ignores ASCII case. ODF and EPUB packages use the same lookup, so the
/// scan also reads a part whose name differs only in case.
pub(super) struct Package<'a> {
    archive: Archive<'a>,
    names: Vec<String>,
    by_key: HashMap<String, String>,
    read: HashSet<String>,
}

impl Package<'_> {
    pub(super) fn entry(&self, name: &str) -> Option<&str> {
        self.by_key
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    pub(super) fn has(&self, name: &str) -> bool {
        self.entry(name).is_some()
    }

    pub(super) fn names(&self, prefix: &str, suffix: &str) -> Vec<String> {
        let prefix = prefix.to_ascii_lowercase();
        let suffix = suffix.to_ascii_lowercase();
        self.names
            .iter()
            .filter(|name| {
                let key = name.to_ascii_lowercase();
                key.starts_with(&prefix) && key.ends_with(&suffix)
            })
            .cloned()
            .collect()
    }

    pub(super) fn read(&mut self, sink: &mut Sink<'_>, name: &str) -> Option<Vec<u8>> {
        let name = self.entry(name)?.to_owned();
        self.read.insert(name.to_ascii_lowercase());
        match self.archive.read(&name) {
            Ok(bytes) => bytes,
            Err(error) => {
                sink.incomplete(
                    &Site::part(name),
                    weavon_ast::join_text!(
                        "The scan could not read the part, because ",
                        error,
                        "."
                    ),
                );
                None
            }
        }
    }

    pub(super) fn text(&mut self, sink: &mut Sink<'_>, name: &str) -> Option<String> {
        self.read(sink, name).map(|bytes| decode_lossy(&bytes))
    }

    pub(super) fn xml(&mut self, sink: &mut Sink<'_>, name: &str) -> Option<XmlElement> {
        let text = self.text(sink, name)?;
        let budget = XmlBudget::new(XmlLimits::from_limits(&sink.options.limits));
        match budget.parse(text.trim_start_matches('\u{FEFF}'), XmlOptions::default()) {
            Ok(doc) => Some(doc.root),
            Err(error) => {
                sink.incomplete(
                    &Site::part(name),
                    weavon_ast::join_text!(
                        "The scan could not parse the XML of the part, because ",
                        error,
                        "."
                    ),
                );
                None
            }
        }
    }

    pub(super) fn relationships(&mut self, sink: &mut Sink<'_>, part: &str) -> Vec<Relationship> {
        let (folder, file) = part.rsplit_once('/').unwrap_or(("", part));
        let rels = if folder.is_empty() {
            weavon_ast::join_text!("_rels/", file, ".rels")
        } else {
            weavon_ast::join_text!(folder, "/_rels/", file, ".rels")
        };
        if !self.has(&rels) {
            return Vec::new();
        }
        let Some(root) = self.xml(sink, &rels) else {
            return Vec::new();
        };
        root.children_local("Relationship")
            .map(|relationship| {
                let target = relationship.attr_unqualified("Target").unwrap_or("");
                let external = relationship
                    .attr_unqualified("TargetMode")
                    .is_some_and(|mode| mode.eq_ignore_ascii_case("External"));
                Relationship {
                    id: relationship.attr_unqualified("Id").unwrap_or("").to_owned(),
                    external,
                    kind: relationship
                        .attr_unqualified("Type")
                        .unwrap_or("")
                        .to_owned(),
                    target: if external {
                        target.to_owned()
                    } else {
                        resolve(folder, target)
                    },
                }
            })
            .collect()
    }
}

pub(super) struct Relationship {
    pub(super) id: String,
    pub(super) external: bool,
    pub(super) kind: String,
    pub(super) target: String,
}

impl Relationship {
    /// Tells if the relationship type ends with `/{kind}`, which holds for
    /// both the transitional and the strict namespace.
    pub(super) fn is(&self, kind: &str) -> bool {
        !self.external
            && self
                .kind
                .rsplit_once('/')
                .is_some_and(|(_, last)| last.eq_ignore_ascii_case(kind))
    }
}

/// Returns the internal targets of the relationships of `part` that have one
/// of the types in `kinds`.
pub(super) fn related(
    sink: &mut Sink<'_>,
    package: &mut Package<'_>,
    part: &str,
    kinds: &[&str],
) -> Vec<String> {
    package
        .relationships(sink, part)
        .into_iter()
        .filter(|relationship| kinds.iter().any(|kind| relationship.is(kind)))
        .map(|relationship| relationship.target)
        .collect()
}

/// Returns the stored name of the first part of type `kind` that `main`
/// relates, or of the part `usual` when no such relationship exists.
pub(super) fn first_part(
    sink: &mut Sink<'_>,
    package: &mut Package<'_>,
    main: &str,
    kind: &str,
    usual: &str,
) -> Option<String> {
    let mut names = related(sink, package, main, &[kind]);
    union(&mut names, [usual.to_owned()]);
    names
        .iter()
        .find_map(|name| package.entry(name).map(str::to_owned))
}

/// Adds each name of `more` that `parts` does not hold yet, without regard to
/// ASCII case.
pub(super) fn union(parts: &mut Vec<String>, more: impl IntoIterator<Item = String>) {
    for name in more {
        if !parts.iter().any(|part| part.eq_ignore_ascii_case(&name)) {
            parts.push(name);
        }
    }
}

/// Returns the `r:id` attribute of an element, which is an attribute `id`
/// in the relationships namespace.
pub(super) fn relationship_id(element: &XmlElement) -> Option<&str> {
    element
        .attrs
        .iter()
        .find(|(name, _)| name.local == "id" && name.ns.is_some())
        .map(|(_, value)| value.as_str())
}

pub(super) fn resolve(folder: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        folder.split('/').filter(|part| !part.is_empty()).collect()
    };
    for piece in target.split('/') {
        match piece {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            piece => parts.push(piece),
        }
    }
    parts.join("/")
}

const MAIN_PARTS: [&str; 3] = [
    "word/document.xml",
    "ppt/presentation.xml",
    "xl/workbook.xml",
];

pub(super) fn scan(sink: &mut Sink<'_>, bytes: &[u8], formats: Formats) {
    let archive = match Archive::open(bytes, ArchiveLimits::from_limits(&sink.options.limits)) {
        Ok(archive) => archive,
        Err(error) => {
            sink.incomplete(
                &Site::default(),
                weavon_ast::join_text!(
                    "The scan could not open the ZIP package, because ",
                    error,
                    "."
                ),
            );
            return;
        }
    };
    let names: Vec<String> = archive
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let mut by_key = HashMap::with_capacity(names.len());
    for name in &names {
        if by_key
            .insert(name.to_ascii_lowercase(), name.clone())
            .is_some()
        {
            sink.incomplete(
                &Site::part(name.as_str()),
                "The package has two parts whose names differ only in case, so a program can read either part.".to_owned(),
            );
        }
    }
    let mut package = Package {
        archive,
        names,
        by_key,
        read: HashSet::new(),
    };
    let mimetype = if package.has("mimetype") {
        package.text(sink, "mimetype").unwrap_or_default()
    } else {
        String::new()
    };
    let mimetype = mimetype.trim();
    let mut known = office_open_xml(sink, &mut package, formats);
    if mimetype.starts_with("application/epub") || package.has("META-INF/container.xml") {
        known = true;
        match formats.epub {
            Some(scan) => scan(sink, &mut package),
            None => sink.missing(Stage::OfficeDocxEpub, &Site::default()),
        }
    }
    if mimetype.starts_with("application/vnd.oasis.opendocument") || package.has("content.xml") {
        known = true;
        match formats.odf {
            Some(scan) => scan(sink, &mut package),
            None => sink.missing(Stage::OfficePptxOdf, &Site::default()),
        }
    }
    if !known {
        other(sink, &mut package);
    }
}

/// Scans each main part of an Office Open XML package. The package
/// relationship `officeDocument` names the main part, and the root element of
/// the part tells its format. The scan also reads the usual main part names,
/// so one package that holds the parts of more than one format gets each scan.
fn office_open_xml(sink: &mut Sink<'_>, package: &mut Package<'_>, formats: Formats) -> bool {
    let mut mains = related(sink, package, "", &["officeDocument"]);
    union(&mut mains, MAIN_PARTS.iter().map(|&name| name.to_owned()));
    let mains: Vec<String> = mains
        .iter()
        .filter_map(|main| package.entry(main).map(str::to_owned))
        .collect();
    if mains.is_empty() {
        return false;
    }
    properties(sink, package);
    for main in &mains {
        let Some(root) = package.xml(sink, main) else {
            continue;
        };
        let (scan, stage) = weavon_ast::match_name! { root.name.local.as_str(),
            "document" => (formats.docx, Stage::OfficeDocxEpub),
            "presentation" => (formats.pptx, Stage::OfficePptxOdf),
            "workbook" => (formats.xlsx, Stage::OfficeXlsx),
            _ => {
                part_text(sink, main, &root);
                continue;
            }
        };
        match scan {
            Some(scan) => scan(sink, package, main, &root),
            None => sink.missing(stage, &Site::part(main.as_str())),
        }
    }
    unread_parts(sink, package, mains);
    true
}

fn part_text(sink: &mut Sink<'_>, name: &str, root: &XmlElement) {
    let text = paragraph_text(root);
    if text.chars().any(char::is_alphanumeric) {
        sink.hidden(rules::OFFICE_META, &Site::part(name), &text);
    }
}

/// Reads each XML part that a relationship of the package or of a main
/// part reaches and that no format scan read.
fn unread_parts(sink: &mut Sink<'_>, package: &mut Package<'_>, mains: Vec<String>) {
    let mut seen: HashSet<String> = mains.iter().map(|main| main.to_ascii_lowercase()).collect();
    let mut queue = mains;
    queue.push(String::new());
    while let Some(part) = queue.pop() {
        for relationship in package.relationships(sink, &part) {
            if relationship.external {
                continue;
            }
            let Some(target) = package.entry(&relationship.target).map(str::to_owned) else {
                continue;
            };
            let key = target.to_ascii_lowercase();
            if !seen.insert(key.clone()) {
                continue;
            }
            if key.ends_with(".xml")
                && !package.read.contains(&key)
                && let Some(root) = package.xml(sink, &target)
            {
                part_text(sink, &target, &root);
            }
            queue.push(target);
        }
    }
}

fn properties(sink: &mut Sink<'_>, package: &mut Package<'_>) {
    let mut parts = related(
        sink,
        package,
        "",
        &[
            "core-properties",
            "extended-properties",
            "custom-properties",
        ],
    );
    union(
        &mut parts,
        [
            "docProps/core.xml",
            "docProps/app.xml",
            "docProps/custom.xml",
        ]
        .map(str::to_owned),
    );
    union(
        &mut parts,
        package
            .names("customXml/", ".xml")
            .into_iter()
            .filter(|name| {
                let key = name.to_ascii_lowercase();
                !key.contains("/itemprops") && !key.contains("/_rels/")
            }),
    );
    for name in parts {
        let Some(name) = package.entry(&name).map(str::to_owned) else {
            continue;
        };
        if let Some(root) = package.xml(sink, &name) {
            leaves(sink, rules::OFFICE_META, &Site::part(name.as_str()), &root);
        }
    }
    let names = package.names.clone();
    for name in &names {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with("vbaproject.bin") || lower.ends_with("vbadata.xml") {
            macro_part(sink, name, "a VBA macro project", ShieldSeverity::High);
        } else if lower.contains("/activex/") && lower.ends_with(".bin") {
            macro_part(sink, name, "an ActiveX control", ShieldSeverity::Medium);
        } else if lower.contains("/embeddings/") {
            sink.incomplete(
                &Site::part(name.as_str()),
                "The part is an embedded object, and the scan does not read embedded objects."
                    .to_owned(),
            );
        } else if lower.ends_with(".rels") {
            outside_links(sink, package, name);
        }
    }
}

pub(super) fn macro_part(sink: &mut Sink<'_>, name: &str, what: &str, severity: ShieldSeverity) {
    sink.push(
        rules::OFFICE_MACRO,
        severity,
        &Site::part(name),
        name,
        weavon_ast::join_text!(
            "The package holds ",
            what,
            ", which can run code when a program opens it."
        ),
    );
}

fn outside_links(sink: &mut Sink<'_>, package: &mut Package<'_>, name: &str) {
    let Some(root) = package.xml(sink, name) else {
        return;
    };
    for relationship in root.children_local("Relationship") {
        let external = relationship
            .attr_unqualified("TargetMode")
            .is_some_and(|mode| mode.eq_ignore_ascii_case("External"));
        let kind = relationship.attr_unqualified("Type").unwrap_or("");
        if let (true, Some(target)) = (external, relationship.attr_unqualified("Target")) {
            let loads = kind.ends_with("/image") || kind.ends_with("/frame");
            check_url(
                sink,
                &Site::part(name),
                target,
                "target of a package relationship",
                loads,
            );
        }
    }
}

fn other(sink: &mut Sink<'_>, package: &mut Package<'_>) {
    const TEXT: &[&str] = &[
        ".xml", ".html", ".xhtml", ".htm", ".txt", ".md", ".json", ".csv",
    ];
    let names = package.names.clone();
    for name in &names {
        let lower = name.to_ascii_lowercase();
        if !TEXT.iter().any(|suffix| lower.ends_with(suffix)) {
            continue;
        }
        if let Some(text) = package.text(sink, name) {
            let kind = markup::sniff(&text);
            markup::scan(sink, &text, kind, &Site::part(name.as_str()));
        }
    }
    sink.incomplete(
        &Site::default(),
        "The ZIP package is of no kind that the scan knows, so the scan read only its text entries.".to_owned(),
    );
}

pub(super) fn leaves(sink: &mut Sink<'_>, rule: rules::Rule, site: &Site, root: &XmlElement) {
    let mut stack = vec![root];
    while let Some(element) = stack.pop() {
        for (_, value) in &element.attrs {
            if value.chars().any(char::is_alphabetic) {
                sink.hidden(rule, site, value);
            }
        }
        let text = element.text();
        if text.chars().any(char::is_alphanumeric) {
            sink.hidden(rule, site, &text);
        }
        stack.extend(element.elements().collect::<Vec<_>>().into_iter().rev());
    }
}

const INLINE: &[&str] = &[
    "r",
    "t",
    "rPr",
    "pPr",
    "endParaRPr",
    "span",
    "a",
    "hyperlink",
    "ins",
    "fld",
    "fldSimple",
    "smartTag",
    "bookmark",
    "bookmarkStart",
    "bookmarkEnd",
    "soft-page-break",
];

pub(super) fn paragraph_text(root: &XmlElement) -> String {
    let mut out = String::new();
    let mut stack: Vec<(&XmlNode, bool)> = root
        .children
        .iter()
        .rev()
        .map(|node| (node, false))
        .collect();
    while let Some((node, closing)) = stack.pop() {
        match node {
            XmlNode::Text(text) => out.push_str(text),
            XmlNode::Element(element) if closing => {
                if !INLINE.contains(&&*element.name.local)
                    && !out.is_empty()
                    && !out.ends_with('\n')
                {
                    out.push('\n');
                }
            }
            XmlNode::Element(element) => match &*element.name.local {
                "tab" => out.push('\t'),
                "s" => out.push(' '),
                _ => {
                    stack.push((node, true));
                    stack.extend(element.children.iter().rev().map(|node| (node, false)));
                }
            },
        }
    }
    out
}

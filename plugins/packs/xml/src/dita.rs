use weavon_archive::xml::XmlElement;
use weavon_ast::{Attr, Block, Inline, Meta, MetaValue, Target};
use weavon_plugin_kit::doc::{DocumentWriter, meta_text, words};
use weavon_plugin_kit::markup::{Dialect, Role, Walker};
use weavon_plugin_kit::xml::{attr, find, text};
use weavon_plugin_sdk::{Failure, Output};

pub(crate) const MAX_MAP_ENTRIES: usize = 10_000;

struct Dita;

impl Dialect for Dita {
    fn role(&self, element: &XmlElement) -> Role {
        match element.name.local.as_str() {
            "topic" | "concept" | "task" | "reference" | "glossentry" | "glossgroup"
            | "troubleshooting" | "section" | "example" | "refsyn" | "fig" => Role::Section,
            "title" | "glossterm" => Role::Title,
            "prolog" | "titlealts" | "indexterm" | "draft-comment" | "required-cleanup"
            | "data" | "data-about" | "foreign" | "unknown" | "colspec" | "spanspec" | "dlhead"
            | "desc" | "object" => Role::Skip,
            "p" | "shortdesc" | "abstract" | "context" | "prereq" | "result" | "postreq"
            | "info" | "stepresult" | "stepxmp" | "cmd" | "tutorialinfo" | "glossdef"
            | "related-links" | "steps-informal" | "bodydiv" | "sectiondiv" => Role::Para,
            "note" | "lq" | "hazardstatement" => Role::Quote,
            "codeblock" | "pre" | "screen" | "msgblock" | "lines" => Role::Code,
            "ul" | "sl" | "choices" | "steps-unordered" => Role::List { ordered: false },
            "ol" => Role::List { ordered: true },
            "li" | "sli" | "choice" => Role::Item,
            "step" | "substep" => Role::Step,
            "dl" | "parml" => Role::Definitions,
            "dt" | "pt" => Role::Term,
            "dd" | "pd" => Role::Definition,
            "table" | "simpletable" | "choicetable" | "properties" => Role::Table,
            "thead" | "sthead" | "chhead" | "prophead" => Role::TableHead,
            "row" | "strow" | "chrow" | "property" => Role::Row,
            "entry" | "stentry" | "choption" | "chdesc" | "proptype" | "propvalue" | "propdesc" => {
                Role::Cell
            }
            "choptionhd" | "chdeschd" | "proptypehd" | "propvaluehd" | "propdeschd" => {
                Role::HeaderCell
            }
            "b" | "uicontrol" => Role::Strong,
            "i" | "cite" | "wintitle" => Role::Emph,
            "u" => Role::Underline,
            "line-through" => Role::Strike,
            "sup" => Role::Superscript,
            "sub" => Role::Subscript,
            "tt" | "codeph" | "apiname" | "cmdname" | "filepath" | "option" | "parmname"
            | "userinput" | "systemoutput" | "msgph" | "msgnum" | "varname" => Role::CodeSpan,
            "xref" | "link" => Role::Link("href"),
            "image" => Role::Image("href"),
            "fn" => Role::Note,
            _ => Role::Transparent,
        }
    }
}

fn is_map(root: &XmlElement) -> bool {
    matches!(root.name.local.as_str(), "map" | "bookmap")
}

fn title(root: &XmlElement) -> Option<String> {
    let element = root
        .child_local("title")
        .or_else(|| root.child_local("glossterm"))
        .or_else(|| root.child_local("booktitle")?.child_local("mainbooktitle"));
    element
        .map(text)
        .or_else(|| attr(root, "title").map(str::to_owned))
}

fn meta(root: &XmlElement) -> Meta {
    let mut meta = Meta::default();
    if let Some(title) = title(root).as_deref().and_then(meta_text) {
        meta.insert("title", title);
    }
    let prolog = root
        .child_local("prolog")
        .or_else(|| root.child_local("topicmeta"))
        .or_else(|| root.child_local("bookmeta"));
    if let Some(prolog) = prolog {
        let authors: Vec<MetaValue> = prolog
            .children_local("author")
            .filter_map(|author| meta_text(&text(author)))
            .collect();
        if !authors.is_empty() {
            meta.insert("author", MetaValue::MetaList(authors));
        }
        let created = find(prolog, "created").and_then(|created| attr(created, "date"));
        if let Some(date) = created {
            meta.insert("date", MetaValue::MetaString(date.into()));
        }
    }
    meta
}

fn label(entry: &XmlElement) -> Vec<Inline> {
    let navtitle = attr(entry, "navtitle").map(str::to_owned).or_else(|| {
        let navtitle = entry.child_local("topicmeta")?.child_local("navtitle")?;
        Some(text(navtitle))
    });
    let href = attr(entry, "href");
    let inlines = words(navtitle.as_deref().or(href).unwrap_or_default());
    match href {
        Some(href) if !inlines.is_empty() => {
            vec![Inline::link(
                Attr::default(),
                inlines,
                Target::new(href, ""),
            )]
        }
        _ => inlines,
    }
}

fn map_items(element: &XmlElement, count: &mut usize) -> Result<Vec<Vec<Block>>, Failure> {
    let mut items = Vec::new();
    for child in element.elements() {
        match child.name.local.as_str() {
            "title" | "topicmeta" | "bookmeta" | "booktitle" | "reltable" | "keydef" => {}
            "topicgroup" | "frontmatter" | "backmatter" | "booklists" => {
                items.extend(map_items(child, count)?);
            }
            _ => {
                *count += 1;
                if *count > MAX_MAP_ENTRIES {
                    return Err(Failure::Limit);
                }
                let label = label(child);
                let nested = map_items(child, count)?;
                let mut item = Vec::new();
                if !label.is_empty() {
                    item.push(Block::Plain(label));
                }
                if !nested.is_empty() {
                    item.push(Block::BulletList(nested));
                }
                if !item.is_empty() {
                    items.push(item);
                }
            }
        }
    }
    Ok(items)
}

pub(crate) fn write(root: &XmlElement, output: &mut Output) -> Result<(), Failure> {
    let mut doc = DocumentWriter::start(output, &meta(root))?;
    if is_map(root) {
        let items = map_items(root, &mut 0)?;
        if !items.is_empty() {
            doc.block(&Block::BulletList(items))?;
        }
    } else {
        Walker::new(&Dita).write(&root.children, 1, &mut doc)?;
    }
    doc.finish()
}

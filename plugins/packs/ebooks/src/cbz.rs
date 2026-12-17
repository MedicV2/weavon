use std::cmp::Ordering;

use weavon_archive::xml::XmlElement;
use weavon_ast::{Attr, Block, Caption, Inline, Meta, MetaValue, Target};
use weavon_plugin_kit::zip::{Archive, Entry};
use weavon_plugin_sdk::{Failure, Output};

use crate::render::{DocumentWriter, insert_values, meta_text, words};
use crate::{MAX_XML_BYTES, xml};

const COMIC_INFO: &str = "comicinfo.xml";
const IMAGE_EXTENSIONS: [&str; 6] = ["jpg", "jpeg", "png", "webp", "gif", "avif"];
const TEXT_FIELDS: [(&str, &str); 6] = [
    ("Title", "title"),
    ("Series", "series"),
    ("Number", "number"),
    ("Volume", "volume"),
    ("Summary", "summary"),
    ("Publisher", "publisher"),
];
const LIST_FIELDS: [(&str, &str); 2] = [("Writer", "author"), ("Genre", "genre")];

fn is_visible(name: &str) -> bool {
    name.split('/')
        .all(|part| !part.is_empty() && !part.starts_with('.'))
}

fn is_page(entry: &Entry) -> bool {
    let extension = entry.name.rsplit_once('.').map(|(_, extension)| extension);
    is_visible(&entry.name)
        && extension.is_some_and(|extension| {
            IMAGE_EXTENSIONS
                .iter()
                .any(|image| image.eq_ignore_ascii_case(extension))
        })
}

#[derive(Clone, Copy)]
enum Piece<'a> {
    Digits(&'a str),
    Char(char),
}

fn next_piece(text: &str) -> Option<(Piece<'_>, &str)> {
    let first = text.chars().next()?;
    if first.is_ascii_digit() {
        let end = text
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len());
        let (digits, rest) = text.split_at(end);
        Some((Piece::Digits(digits), rest))
    } else {
        Some((Piece::Char(first), &text[first.len_utf8()..]))
    }
}

fn first_lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn cmp_piece(a: Piece<'_>, b: Piece<'_>) -> Ordering {
    match (a, b) {
        (Piece::Digits(x), Piece::Digits(y)) => {
            let (x, y) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
            x.len().cmp(&y.len()).then_with(|| x.cmp(y))
        }
        (Piece::Char(x), Piece::Char(y)) => first_lower(x).cmp(&first_lower(y)),
        (Piece::Digits(x), Piece::Char(y)) => x.chars().next().cmp(&Some(first_lower(y))),
        (Piece::Char(x), Piece::Digits(y)) => Some(first_lower(x)).cmp(&y.chars().next()),
    }
}

fn natural_cmp(left: &str, right: &str) -> Ordering {
    let (mut a, mut b) = (left, right);
    loop {
        let order = match (next_piece(a), next_piece(b)) {
            (None, None) => return left.cmp(right),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some((x, x_rest)), Some((y, y_rest))) => {
                (a, b) = (x_rest, y_rest);
                cmp_piece(x, y)
            }
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

fn comic_info(entries: &[Entry]) -> Result<Option<usize>, Failure> {
    let depth = |entry: &Entry| {
        let (folder, file) = entry.name.rsplit_once('/').unwrap_or(("", &entry.name));
        let at_top = folder.is_empty();
        let in_folder = !at_top && !folder.contains('/');
        let found = file.eq_ignore_ascii_case(COMIC_INFO) && is_visible(&entry.name);
        (found && (at_top || in_folder)).then_some(at_top)
    };
    let mut top = None;
    let mut nested = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        match depth(entry) {
            Some(true) => top = top.or(Some(index)),
            Some(false) => nested.push(index),
            None => {}
        }
    }
    match (top, nested.as_slice()) {
        (Some(index), _) => Ok(Some(index)),
        (None, []) => Ok(None),
        (None, [index]) => Ok(Some(*index)),
        (None, _) => Err(Failure::Malformed),
    }
}

struct ComicInfo {
    meta: Meta,
    bookmarks: Vec<(usize, String)>,
}

fn child_text(root: &XmlElement, local: &str) -> Option<String> {
    let text = root.child_local(local)?.all_text();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn read_comic_info(root: &XmlElement) -> Result<ComicInfo, Failure> {
    if root.name.local != "ComicInfo" {
        return Err(Failure::Malformed);
    }
    let mut meta = Meta::default();
    for (element, key) in TEXT_FIELDS {
        if let Some(value) = child_text(root, element).as_deref().and_then(meta_text) {
            meta.insert(key, value);
        }
    }
    for (element, key) in LIST_FIELDS {
        let text = child_text(root, element).unwrap_or_default();
        let values = text.split(',').filter_map(meta_text).collect();
        insert_values(&mut meta, key, values);
    }
    if let Some(language) = child_text(root, "LanguageISO") {
        meta.insert("lang", MetaValue::MetaString(language.into()));
    }
    let date: Vec<String> = ["Year", "Month", "Day"]
        .into_iter()
        .map_while(|part| child_text(root, part)?.parse::<u16>().ok())
        .enumerate()
        .map(|(index, value)| match index {
            0 => format!("{value:04}"),
            _ => format!("{value:02}"),
        })
        .collect();
    if !date.is_empty() {
        meta.insert("date", MetaValue::MetaString(date.join("-").into()));
    }
    if let Some(count) = child_text(root, "PageCount") {
        meta.insert("page-count", MetaValue::MetaString(count.into()));
    }
    let mut bookmarks = Vec::new();
    for page in root
        .child_local("Pages")
        .into_iter()
        .flat_map(|pages| pages.children_local("Page"))
    {
        let image = xml::attr(page, "Image").and_then(|image| image.parse::<usize>().ok());
        let bookmark = xml::attr(page, "Bookmark").map(str::trim);
        if let (Some(image), Some(bookmark)) = (image, bookmark)
            && !bookmark.is_empty()
        {
            bookmarks.push((image, bookmark.to_owned()));
        }
    }
    bookmarks.sort_by_key(|(image, _)| *image);
    Ok(ComicInfo { meta, bookmarks })
}

fn page_figure(number: usize, path: &str) -> Block {
    let label = format!("Page {number}");
    let image = Inline::image(Attr::default(), words(&label), Target::new(path, ""));
    Block::figure(
        Attr::new(format!("page-{number}"), Vec::new(), Vec::new()),
        Caption {
            short: None,
            long: vec![Block::Plain(words(&label))],
        },
        vec![Block::Plain(vec![image])],
    )
}

pub(crate) fn write(mut archive: Archive<'_>, output: &mut Output) -> Result<(), Failure> {
    let entries = archive.entries();
    let mut pages: Vec<&Entry> = entries.iter().filter(|entry| is_page(entry)).collect();
    if pages.iter().any(|entry| entry.is_encrypted()) {
        return Err(Failure::Encrypted);
    }
    pages.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    let paths: Vec<String> = pages.into_iter().map(|entry| entry.name.clone()).collect();
    let info = match comic_info(entries)? {
        Some(index) => Some(read_comic_info(
            &xml::parse(&archive.read(index, MAX_XML_BYTES)?)?.root,
        )?),
        None if paths.is_empty() => return Err(Failure::UnknownFormat),
        None => None,
    };
    let (mut meta, bookmarks) = info.map_or_else(
        || (Meta::default(), Vec::new()),
        |info| (info.meta, info.bookmarks),
    );
    if meta.get("page-count").is_none() {
        meta.insert(
            "page-count",
            MetaValue::MetaString(paths.len().to_string().into()),
        );
    }
    let mut doc = DocumentWriter::start(output, &meta)?;
    let mut bookmarks = bookmarks.iter().peekable();
    for (index, path) in paths.iter().enumerate() {
        while let Some((_, title)) = bookmarks.next_if(|(image, _)| *image <= index) {
            doc.block(&Block::header(2, Attr::default(), words(title)))?;
        }
        doc.block(&page_figure(index + 1, path))?;
    }
    doc.finish()
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;

    use super::natural_cmp;

    #[test]
    fn natural_order_compares_numbers_by_value() {
        let mut names = [
            "page10.jpg",
            "Page2.jpg",
            "page1.jpg",
            "page01.jpg",
            "ch2/p1.jpg",
            "ch10/p1.jpg",
            "page.jpg",
        ];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            [
                "ch2/p1.jpg",
                "ch10/p1.jpg",
                "page.jpg",
                "page01.jpg",
                "page1.jpg",
                "Page2.jpg",
                "page10.jpg"
            ]
        );
        assert_eq!(natural_cmp("a1", "a1"), Ordering::Equal);
    }
}

use crate::CrateResult as Result;
use weavon_ast::Block;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::IntoText;
use weavon_core::{Context, WriterOptions};
use weavon_html::{EpubVersion, write_epub_chapter};

use super::{chapters::Heading, escape_package as escape, metadata::Metadata, resources::file_id};

pub(super) fn documents(
    headings: &[Heading],
    metadata: &Metadata,
    options: &WriterOptions,
    context: &mut Context,
    version: EpubVersion,
    cover: Option<&str>,
) -> Result<(String, String)> {
    let modern = version == EpubVersion::Epub3;
    let native = context.compat_mode().is_native();
    let title = escape(&metadata.title);
    let uid = escape(&metadata.identifier);
    let nav_tag = if modern { "nav" } else { "div" };
    let toc_attrs = if modern {
        " epub:type=\"toc\" role=\"doc-toc\""
    } else {
        ""
    };
    let mut nav = weavon_data::concat_slices(&[
        "<",
        nav_tag,
        toc_attrs,
        " id=\"toc\"><h1 id=\"toc-title\">",
        &title,
        "</h1>",
    ]);
    let cover_meta = cover.map_or_else(String::new, |source| {
        let id = escape(&file_id(crate::path::basename(source)));
        weavon_data::concat3("    <meta name=\"cover\" content=\"", &id, "\" />\n")
    });
    let mut ncx = weavon_data::concat_slices(&[
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<ncx version=\"2005-1\" xmlns=\"http://www.daisy.org/z3986/2005/ncx/\">\n  <head>\n    <meta name=\"dtb:uid\" content=\"",
        &uid,
        "\" />\n    <meta name=\"dtb:depth\" content=\"1\" />\n    <meta name=\"dtb:totalPageCount\" content=\"0\" />\n    <meta name=\"dtb:maxPageNumber\" content=\"0\" />\n",
        &cover_meta,
        "  </head>\n  <docTitle>\n    <text>",
        &title,
        "</text>\n  </docTitle>\n  <navMap>\n",
    ]);
    if options.epub_title_page {
        let label = match metadata.document_title.as_deref() {
            Some(text) if !native || !text.trim().is_empty() => escape(text),
            None if !native => String::new(),
            _ => title.clone(),
        };
        nav_point(&mut ncx, 0, 0, &label, "text/title_page.xhtml");
        close_nav_point(&mut ncx, 0);
    }
    nav.push_str("<ol class=\"toc\">");
    let mut fragment_options = options.clone();
    fragment_options.highlight_style = None;
    let book = Heading {
        level: 1,
        label: metadata.title.clone(),
        inlines: Vec::new(),
        number: None,
        href: weavon_data::concat2("text/", &super::chapters::name(0)),
    };
    let mut entries = Vec::with_capacity(headings.len());
    for heading in headings {
        let label = write_epub_chapter(
            &[Block::Plain(without_links(&heading.inlines))],
            &fragment_options,
            context,
            version,
        )?
        .body;
        if native && heading.number.is_none() && label.trim().is_empty() {
            continue;
        }
        entries.push((heading, label));
    }
    if native && entries.is_empty() {
        entries.push((&book, title.clone().into_text()));
    }
    let mut levels = Vec::new();
    for (index, (heading, label)) in entries.iter().enumerate() {
        while levels.last().is_some_and(|level| *level >= heading.level) {
            levels.pop();
            nav.push_str("</li>");
            close_nav_point(&mut ncx, levels.len());
            if levels.last().is_some_and(|level| *level >= heading.level) {
                nav.push_str("</ol>");
            }
        }
        if !levels.is_empty() && (index == 0 || entries.at(index - 1).0.level < heading.level) {
            nav.push_str("<ol class=\"toc\">");
        }
        levels.push(heading.level);
        let id = index + 1;
        let href = escape(&heading.href);
        {
            weavon_data::push_wrap_u64(&mut nav, "<li id=\"toc-li-", (id) as u64, "\"><a href=\"");
            nav.push_str(&href);
            nav.push('"');
        }
        if heading.number.is_none() && label.is_empty() {
            nav.push_str(" />");
        } else {
            nav.push('>');
            if let Some(number) = &heading.number {
                weavon_data::push3(
                    &mut nav,
                    "<span class=\"section-header-number\">",
                    &escape(number),
                    "</span>\u{a0}",
                );
            }
            weavon_data::push2(&mut nav, label, "</a>");
        }
        let label = match &heading.number {
            Some(number) => weavon_data::concat3(number, " ", &heading.label),
            None => heading.label.clone(),
        };
        nav_point(&mut ncx, levels.len() - 1, id, &escape(&label), &href);
    }
    while levels.pop().is_some() {
        nav.push_str("</li>");
        close_nav_point(&mut ncx, levels.len());
        if !levels.is_empty() {
            nav.push_str("</ol>");
        }
    }
    weavon_data::push3(&mut nav, "</ol></", nav_tag, ">\n");
    ncx.push_str("  </navMap>\n</ncx>\n");
    if modern && (options.epub_title_page || cover.is_some() || options.table_of_contents) {
        nav.push_str("<nav epub:type=\"landmarks\" id=\"landmarks\" hidden=\"hidden\">\n  <ol>\n");
        if options.epub_title_page {
            nav.push_str("    <li>\n      <a href=\"text/title_page.xhtml\" epub:type=\"titlepage\">Title Page</a>\n    </li>\n");
        }
        if cover.is_some() {
            nav.push_str("    <li>\n      <a href=\"text/cover.xhtml\" epub:type=\"cover\">Cover</a>\n    </li>\n");
        }
        if options.table_of_contents {
            nav.push_str("    <li>\n      <a href=\"#toc\" epub:type=\"toc\">Table of Contents</a>\n    </li>\n");
        }
        nav.push_str("  </ol>\n</nav>\n");
    }
    Ok((nav, ncx))
}

fn without_links(inlines: &[weavon_ast::Inline]) -> Vec<weavon_ast::Inline> {
    use weavon_ast::Inline;
    let mut inlines = inlines.to_vec();
    weavon_ast::walk::walk_inlines_mut(&mut inlines, |inline| match inline {
        Inline::Link(b) => {
            let (_, text, _) = &mut **b;
            *inline = Inline::span(Default::default(), std::mem::take(text))
        }
        Inline::Note(_) => *inline = Inline::Str(Default::default()),
        _ => {}
    });
    inlines
}

fn nav_point(ncx: &mut String, depth: usize, id: usize, label: &str, href: &str) {
    let indent = "  ".repeat(depth + 2);
    {
        (ncx).push_str(&indent);
        weavon_data::push_wrap_u64(ncx, "<navPoint id=\"navPoint-", (id) as u64, "\">\n");
        (ncx).push_str(&indent);
        (ncx).push_str("  <navLabel>\n");
        (ncx).push_str(&indent);
        (ncx).push_str("    <text>");
        (ncx).push_str(label);
        (ncx).push_str("</text>\n");
        (ncx).push_str(&indent);
        (ncx).push_str("  </navLabel>\n");
        (ncx).push_str(&indent);
        (ncx).push_str("  <content src=\"");
        (ncx).push_str(href);
        (ncx).push_str("\" />\n");
    }
}

fn close_nav_point(ncx: &mut String, depth: usize) {
    let indent = "  ".repeat(depth + 2);
    weavon_data::push2(ncx, &indent, "</navPoint>\n");
}

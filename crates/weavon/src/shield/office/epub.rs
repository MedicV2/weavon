use crate::shield::markup::css::Sheet;
use crate::shield::markup::html::Mode;
use crate::shield::rules;
use crate::shield::{ShieldSeverity, Sink, Site};

use super::package::{Package, children, leaves, macro_part, paragraph_text, report, resolve};

struct Item {
    name: String,
    media_type: String,
    scripted: bool,
    non_linear: bool,
}

pub(super) fn scan(sink: &mut Sink<'_>, package: &mut Package<'_>) {
    let rootfile = package
        .xml(sink, "META-INF/container.xml")
        .and_then(|root| {
            root.child_local("rootfiles")?
                .children_local("rootfile")
                .find_map(|file| file.attr_unqualified("full-path").map(str::to_owned))
        });
    let Some(rootfile) = rootfile.filter(|name| package.has(name)) else {
        sink.incomplete(
            &Site::part("META-INF/container.xml"),
            "The EPUB package names no package document that the scan can read.".to_owned(),
        );
        return;
    };
    let Some(opf) = package.xml(sink, &rootfile) else {
        return;
    };
    if let Some(metadata) = opf.child_local("metadata") {
        leaves(
            sink,
            rules::OFFICE_META,
            &Site::part(rootfile.as_str()),
            metadata,
        );
    }
    let folder = rootfile.rsplit_once('/').map_or("", |(folder, _)| folder);
    let mut non_linear = Vec::new();
    for itemref in children(&opf, "spine", "itemref") {
        if itemref.attr_unqualified("linear") == Some("no") {
            non_linear.extend(itemref.attr_unqualified("idref"));
        }
    }
    let mut items = Vec::new();
    for item in children(&opf, "manifest", "item") {
        let Some(href) = item.attr_unqualified("href") else {
            continue;
        };
        let href = href.split('#').next().unwrap_or(href);
        let media_type = item.attr_unqualified("media-type").unwrap_or("");
        items.push(Item {
            name: resolve(folder, &percent_decode(href)),
            media_type: media_type
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase(),
            scripted: item
                .attr_unqualified("properties")
                .is_some_and(|properties| {
                    properties
                        .split_whitespace()
                        .any(|value| value == "scripted")
                }),
            non_linear: item
                .attr_unqualified("id")
                .is_some_and(|id| non_linear.contains(&id)),
        });
    }
    let mut sheet = Sheet::default();
    for item in &items {
        if item.media_type == "text/css"
            && let Some(css) = package.text(sink, &item.name)
        {
            sink.style(&mut sheet, &css, &Site::part(item.name.as_str()));
        }
    }
    for item in &items {
        if item.media_type.contains("javascript") || item.media_type.contains("ecmascript") {
            macro_part(sink, &item.name, "a script", ShieldSeverity::High);
            continue;
        }
        if item.scripted {
            macro_part(sink, &item.name, "a scripted page", ShieldSeverity::Medium);
        }
        let site = Site {
            hidden_part: item.non_linear.then_some(rules::OFFICE_META),
            ..Site::part(item.name.as_str())
        };
        weavon_ast::match_name! { item.media_type.as_str(),
            "application/xhtml+xml" | "text/html" | "image/svg+xml" => {
                if let Some(text) = package.text(sink, &item.name) {
                    sink.unicode(&site, &text);
                    sink.html(&text, Mode::Html, &sheet, &site);
                }
            },
            "application/x-dtbncx+xml" => {
                if let Some(root) = package.xml(sink, &item.name) {
                    report(sink, None, &site, &paragraph_text(&root));
                }
            },
            _ => {}
        }
    }
    for name in package.names("", ".js") {
        if !items.iter().any(|item| item.name == name) {
            macro_part(sink, &name, "a script", ShieldSeverity::High);
        }
    }
}

fn percent_decode(href: &str) -> String {
    let bytes = href.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        let escaped = (byte == b'%')
            .then(|| href.get(index + 1..index + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escaped {
            Some(value) => {
                out.push(value);
                index += 3;
            }
            None => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| href.to_owned())
}

use std::rc::Rc;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::IntoText;

use weavon_archive::media::sha1_hex;
use weavon_core::{Result, Text};
use weavon_tagsoup::{PANDOC, TokenKind, render, tokenize};

use crate::attribute;
use crate::fetch::{Fetcher, Resource};

type Attributes = Vec<(Text, Text)>;

#[derive(Default)]
pub(crate) struct Inliner {
    images: Vec<Image>,
}

struct Image {
    position: usize,
    attributes: Attributes,
    resource: Rc<Resource>,
    has_close: bool,
}

pub(crate) fn source(attributes: &[(Text, Text)]) -> Option<&str> {
    let classes = attribute(attributes, "class")?;
    if classes
        .split_whitespace()
        .any(|class| class == "inline-svg")
    {
        attribute(attributes, "src")
    } else {
        None
    }
}

impl Inliner {
    pub(crate) fn push(
        &mut self,
        position: usize,
        attributes: Attributes,
        resource: Rc<Resource>,
        has_close: bool,
    ) {
        self.images.push(Image {
            position,
            attributes,
            resource,
            has_close,
        });
    }

    pub(crate) fn expand(
        self,
        document: Vec<TokenKind>,
        fetcher: &mut Fetcher<'_>,
    ) -> Result<Vec<TokenKind>> {
        if self.images.is_empty() {
            return Ok(document);
        }
        let mut definitions: Vec<(String, Attributes)> = Vec::new();
        let mut digests: Vec<(*const crate::fetch::Resource, String)> = Vec::new();
        let mut replacements = Vec::with_capacity(self.images.len());
        // Keep the last copy of each SVG. Earlier copies refer to its ID.
        for image in self.images.into_iter().rev() {
            let bytes = &image.resource.bytes;
            let ptr = Rc::as_ptr(&image.resource);
            let digest_idx = if let Some(idx) = digests.iter().position(|&(p, _)| p == ptr) {
                idx
            } else {
                digests.push((ptr, sha1_hex(bytes)));
                digests.len() - 1
            };
            let digest = digests.at(digest_idx).1.as_str();
            let tokens = if let Some((_, root)) = definitions.iter().find(|(k, _)| k == digest) {
                duplicate(image.attributes, root)
            } else if let Some((svg_attributes, mut body)) = parse(bytes) {
                let id = attribute(&image.attributes, "id")
                    .or_else(|| attribute(&svg_attributes, "id"))
                    .map_or_else(
                        || weavon_ast::join_text!("svg_", &digest[..20]),
                        str::to_owned,
                    );
                let mut root = merge(image.attributes, &svg_attributes);
                root.insert_at(0, ("id".into_text(), id.clone().into_text()));
                dimensions(&mut root);
                for token in &mut body {
                    if let TokenKind::Open(_, attributes) = token {
                        prefix_references(attributes, &id);
                    }
                }
                definitions.push((digest.to_owned(), root.clone()));
                svg(root, body)
            } else {
                let mut attributes = image.attributes;
                attributes.retain(|(name, _)| name != "src");
                let mut tokens = vec![TokenKind::Open("img".into_text(), attributes)];
                if image.has_close {
                    tokens.push(TokenKind::Close("img".into_text()));
                }
                tokens
            };
            let mut output = String::new();
            render(&tokens, &PANDOC, &mut output);
            fetcher.charge(output.len())?;
            replacements.push((image.position, tokens));
        }
        let mut output = Vec::with_capacity(document.len() + replacements.len());
        let mut document = document.into_iter();
        let mut position = 0;
        for (index, tokens) in replacements.into_iter().rev() {
            output.extend(document.by_ref().take(index - position));
            output.extend(tokens);
            position = index;
        }
        output.extend(document);
        Ok(output)
    }
}

fn parse(bytes: &[u8]) -> Option<(Attributes, Vec<TokenKind>)> {
    let mut tokens = tokenize(std::str::from_utf8(bytes).ok()?)
        .into_iter()
        .map(|token| token.kind)
        .skip_while(|token| !matches!(token, TokenKind::Open(name, _) if name == "svg"));
    let TokenKind::Open(_, attributes) = tokens.next()? else {
        return None;
    };
    let mut depth = 1usize;
    let mut body = Vec::new();
    for token in tokens {
        match &token {
            TokenKind::Open(name, _) if name == "svg" => depth += 1,
            TokenKind::Close(name) if name == "svg" => {
                depth -= 1;
                if depth == 0 {
                    return Some((attributes, body));
                }
            }
            _ => {}
        }
        body.push(token);
    }
    None
}

fn duplicate(attributes: Attributes, root: &[(Text, Text)]) -> Vec<TokenKind> {
    let href = weavon_ast::join_text!("#", attribute(root, "id").unwrap_or_default());
    svg(
        merge(attributes, root),
        vec![
            TokenKind::Open(
                "use".into_text(),
                vec![
                    ("href".into_text(), href.into_text()),
                    ("width".into_text(), "100%".into_text()),
                    ("height".into_text(), "100%".into_text()),
                ],
            ),
            TokenKind::Close("use".into_text()),
        ],
    )
}

fn svg(attributes: Attributes, body: Vec<TokenKind>) -> Vec<TokenKind> {
    let mut tokens = Vec::with_capacity(body.len() + 2);
    tokens.push(TokenKind::Open("svg".into_text(), attributes));
    tokens.extend(body);
    tokens.push(TokenKind::Close("svg".into_text()));
    tokens
}

fn merge(mut image: Attributes, fallback: &[(Text, Text)]) -> Attributes {
    let classes = attribute(fallback, "class").map(|classes| {
        attribute(&image, "class").map_or_else(
            || classes.to_owned(),
            |image_classes| weavon_ast::join_text!(image_classes, " ", classes),
        )
    });
    image.retain(|(name, _)| !weavon_ast::is_name!(name.as_str(), "src" | "id" | "class"));
    if attribute(&image, "aria-label").is_none()
        && let Some(alt) = attribute(&image, "alt").filter(|alt| !alt.is_empty())
    {
        image.insert_at(0, ("aria-label".into_text(), alt.into_text()));
    }
    if attribute(&image, "role").is_none() {
        image.insert_at(0, ("role".into_text(), "img".into_text()));
    }
    for (name, value) in fallback {
        if !weavon_ast::is_name!(
            name.as_str(),
            "id" | "role" | "class" | "version" | "xmlns" | "xmlns:xlink"
        ) && attribute(&image, name).is_none()
        {
            image.push((name.clone(), value.clone()));
        }
    }
    if let Some(classes) = classes {
        image.push(("class".into_text(), classes.into_text()));
    }
    image
}

fn dimensions(attributes: &mut Attributes) {
    let width = attribute(attributes, "width");
    let height = attribute(attributes, "height");
    let view_box = attribute(attributes, "viewBox");
    match (width, height, view_box) {
        (Some(width), Some(height), None)
            if width.parse::<u32>().is_ok() && height.parse::<u32>().is_ok() =>
        {
            attributes.push((
                "viewBox".into_text(),
                weavon_ast::join_text!("0 0 ", width, " ", height).into_text(),
            ));
        }
        (None, None, Some(view_box)) => {
            let mut fields = view_box.split_whitespace().skip(2);
            if let (Some(width), Some(height), None) = (fields.next(), fields.next(), fields.next())
                && width.parse::<u32>().is_ok()
                && height.parse::<u32>().is_ok()
            {
                let (width, height) = (width.to_owned(), height.to_owned());
                attributes.push(("width".into_text(), width.into_text()));
                attributes.push(("height".into_text(), height.into_text()));
            }
        }
        _ => {}
    }
}

fn prefix_references(attributes: &mut Attributes, prefix: &str) {
    for (name, value) in attributes {
        if name == "id" {
            *value = weavon_ast::join_text!(prefix, "_", value).into_text();
        } else if matches!(name.as_str(), "href" | "xlink:href")
            && let Some(fragment) = value.strip_prefix('#')
        {
            *value = weavon_ast::join_text!("#", prefix, "_", fragment).into_text();
        } else if value.contains("url(#") {
            *value = weavon_ast::Text::from(
                value.replace("url(#", &weavon_ast::join_text!("url(#", prefix, "_")),
            );
        }
    }
}

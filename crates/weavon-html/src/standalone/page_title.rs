use weavon_ast::Block;
use weavon_core::shared::stringify;
use weavon_templates::{Context as TemplateContext, Val};

pub(super) fn native(blocks: &[Block]) -> String {
    let mut title = None;
    for block in blocks {
        weavon_ast::walk::query_blocks(block, |block| {
            if title.is_none()
                && let Block::Header(header) = block
                && (1..=6).contains(&header.0)
            {
                let heading = stringify(&header.2);
                if !heading.trim().is_empty() {
                    title = Some(heading.trim().to_owned());
                }
            }
        });
        if let Some(title) = title {
            return title;
        }
    }
    "Document".to_owned()
}

/// Returns `true` for a `pagetitle` value that Pandoc keeps. Pandoc keeps
/// text whose HTML is not empty, also when the HTML is only white space.
pub(super) fn is_kept(value: &Val) -> bool {
    matches!(value, Val::Simple(text) if !text.render(None).is_empty())
}

/// Returns the page title that Pandoc sets when the template `source` names
/// `pagetitle`. The title is the base name of the first `sourcefile` when
/// that is text, else `Untitled`.
pub(super) fn fallback(source: &str, variables: &TemplateContext) -> Option<String> {
    if !names_page_title(source) {
        return None;
    }
    let file = match variables.get("sourcefile") {
        Some(Val::List(items)) => items.first(),
        other => other,
    };
    Some(match file {
        Some(Val::Simple(file)) => base_name(&file.render(None)),
        _ => "Untitled".to_owned(),
    })
}

/// The file name of a path without its extension, as Haskell's `takeBaseName`.
fn base_name(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.rfind('.').map_or(file, |dot| &file[..dot]).to_owned()
}

/// Returns `true` when a template source names the top-level variable
/// `pagetitle`, also in a branch that does not render.
fn names_page_title(source: &str) -> bool {
    let bytes = source.as_bytes();
    let mut i = 0;
    while let Some(offset) = source.get(i..).and_then(|rest| rest.find('$')) {
        let next = i + offset + 1;
        let Some(&byte) = bytes.get(next) else {
            return false;
        };
        if byte == b'$' {
            i = next + 1;
            continue;
        }
        if bytes.get(next..next + 2) == Some(b"--") {
            i = source[next..]
                .find('\n')
                .map_or(bytes.len(), |end| next + end + 1);
            continue;
        }
        let directive = if byte == b'{' {
            source[next + 1..]
                .find('}')
                .map(|end| (&source[next + 1..next + 1 + end], next + end + 2))
        } else if byte.is_ascii_alphabetic() || matches!(byte, b' ' | b'\t') {
            let rest = &source[next..];
            let line = &rest[..rest.find('\n').unwrap_or(rest.len())];
            line.trim_start_matches([' ', '\t'])
                .starts_with(|c: char| c.is_ascii_alphabetic())
                .then(|| line.find('$'))
                .flatten()
                .map(|end| (&rest[..end], next + end + 1))
        } else {
            None
        };
        let Some((directive, after)) = directive else {
            i = next;
            continue;
        };
        if variable_of(directive.trim()) == Some("pagetitle") {
            return true;
        }
        i = after;
    }
    false
}

fn variable_of(directive: &str) -> Option<&str> {
    let argument = ["if(", "elseif(", "for("]
        .iter()
        .find_map(|keyword| directive.strip_prefix(keyword));
    if let Some(inner) = argument {
        return Some(inner.strip_suffix(')').unwrap_or(inner).trim());
    }
    if directive.contains('(') {
        return directive.split_once(':').map(|(value, _)| value.trim());
    }
    directive.split(['/', '[']).next().map(str::trim)
}

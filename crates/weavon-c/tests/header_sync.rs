//! Checks that `include/weavon.h` declares the same functions, structs and
//! constants as the Rust source of the C ABI.

#![allow(
    clippy::unwrap_used,
    reason = "a failed step stops the test with a panic"
)]

use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Default, PartialEq)]
struct Surface {
    parameter_counts: BTreeMap<String, usize>,
    structs: BTreeMap<String, Vec<String>>,
    constants: BTreeMap<String, String>,
}

fn crate_file(path: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).unwrap()
}

fn without_c_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        let end = rest[start..].find("*/").unwrap();
        rest = &rest[start + end + 2..];
    }
    out.push_str(rest);
    out
}

fn without_rust_comments(text: &str) -> String {
    text.lines()
        .map(|line| line.find("//").map_or(line, |start| &line[..start]))
        .collect::<Vec<_>>()
        .join("\n")
}

fn last_word(text: &str) -> String {
    let text = text.split('[').next().unwrap();
    text.rsplit(|c: char| !(c.is_alphanumeric() || c == '_'))
        .find(|word| !word.is_empty())
        .unwrap()
        .to_owned()
}

fn parameter_count(list: &str) -> usize {
    let list = list.trim();
    if list.is_empty() || list == "void" {
        return 0;
    }
    list.split(',')
        .filter(|item| !item.trim().is_empty())
        .count()
}

fn header_surface(header: &str) -> Surface {
    let header = without_c_comments(header);
    let mut surface = Surface::default();
    for line in header.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if let ["#define", name, value] = words[..] {
            surface.constants.insert(name.to_owned(), value.to_owned());
        }
    }
    let code: String = header
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join(" ");
    let mut rest = code.as_str();
    while let Some(start) = rest.find("typedef struct ") {
        let body = &rest[start..];
        let end = body.find(';').unwrap();
        if let Some(open) = body[..end].find('{') {
            let close = body.find('}').unwrap();
            let name = last_word(&body[..open]);
            let fields = body[open + 1..close]
                .split(';')
                .filter(|field| !field.trim().is_empty())
                .map(last_word)
                .collect();
            surface.structs.insert(name, fields);
            rest = &body[close..];
        } else {
            rest = &body[end..];
        }
        rest = &rest[rest.find(';').unwrap() + 1..];
    }
    let without_structs = code
        .split(';')
        .filter(|statement| !statement.contains('{') && !statement.contains('}'));
    for statement in without_structs {
        let Some(open) = statement.find('(') else {
            continue;
        };
        let name = last_word(&statement[..open]);
        if name.starts_with("weavon_") {
            let close = statement.rfind(')').unwrap();
            let count = parameter_count(&statement[open + 1..close]);
            surface.parameter_counts.insert(name, count);
        }
    }
    surface
}

fn rust_surface(sources: &[String]) -> Surface {
    let mut surface = Surface::default();
    for source in sources {
        let source = without_rust_comments(source);
        let mut rest = source.as_str();
        while let Some(start) = rest.find("extern \"C\" fn ") {
            let body = &rest[start + "extern \"C\" fn ".len()..];
            let open = body.find('(').unwrap();
            let close = body.find(')').unwrap();
            let count = parameter_count(&body[open + 1..close]);
            surface
                .parameter_counts
                .insert(body[..open].to_owned(), count);
            rest = &body[close..];
        }
        let mut rest = source.as_str();
        while let Some(start) = rest.find("\n#[repr(C)]") {
            let body = &rest[start..];
            let name_start = body.find("pub struct ").unwrap() + "pub struct ".len();
            let open = body.find('{').unwrap();
            let close = body.find("\n}").unwrap();
            let fields = body[open + 1..close]
                .lines()
                .map(str::trim)
                .filter(|line| !line.starts_with('#') && line.contains(':'))
                .map(|line| last_word(line.split(':').next().unwrap()))
                .collect();
            surface
                .structs
                .insert(body[name_start..open].trim().to_owned(), fields);
            rest = &body[close..];
        }
        for line in source.lines() {
            if let Some(constant) = line.trim().strip_prefix("pub const WEAVON_") {
                let (name, value) = constant.split_once(':').unwrap();
                let value = value.split('=').nth(1).unwrap().trim_end_matches(';');
                surface
                    .constants
                    .insert(format!("WEAVON_{name}"), value.trim().to_owned());
            }
        }
    }
    surface
}

#[test]
fn the_header_declares_the_exported_functions_structs_and_constants() {
    let header = header_surface(&crate_file("include/weavon.h"));
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources: Vec<String> = std::fs::read_dir(src)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect();
    sources.sort();
    let rust = rust_surface(&sources);
    assert!(
        rust.parameter_counts.contains_key("weavon_convert_ex"),
        "{rust:?}"
    );
    assert!(rust.structs.contains_key("WeavonResult"), "{rust:?}");
    assert!(rust.constants.contains_key("WEAVON_OK"), "{rust:?}");
    assert_eq!(header.parameter_counts, rust.parameter_counts);
    assert_eq!(header.structs, rust.structs);
    assert_eq!(header.constants, rust.constants);
}

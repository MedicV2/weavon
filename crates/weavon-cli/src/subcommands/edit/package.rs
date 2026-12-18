use std::collections::{BTreeSet, HashSet};

use weavon::Limits;
use weavon_archive::opc::{parse_relationships, resolve_target};
use weavon_archive::xml::{XmlDoc, XmlLimits, XmlOptions, parse};
use weavon_archive::zip::{Archive, ArchiveLimits};

const CONTENT_TYPES: &str = "[Content_Types].xml";
const ROOT_RELS: &str = "_rels/.rels";

pub(super) fn check(before: &[u8], after: &[u8]) -> Result<(), String> {
    let old = faults(before);
    let new: Vec<String> = faults(after)
        .into_iter()
        .filter(|fault| !old.contains(fault))
        .collect();
    if new.is_empty() {
        return Ok(());
    }
    Err(format!(
        "The edited file did not pass the package check: {}.",
        new.join("; ")
    ))
}

fn faults(bytes: &[u8]) -> BTreeSet<String> {
    let mut faults = BTreeSet::new();
    let mut archive = match Archive::open(bytes, ArchiveLimits::default()) {
        Ok(archive) => archive,
        Err(error) => {
            faults.insert(format!("the archive does not open ({error})"));
            return faults;
        }
    };
    let names: Vec<String> = archive
        .entry_names()
        .into_iter()
        .filter(|name| !name.ends_with('/'))
        .map(str::to_owned)
        .collect();
    let parts: HashSet<String> = names.iter().map(|name| name.to_ascii_lowercase()).collect();
    let mut read = |name: &str, faults: &mut BTreeSet<String>| -> Option<XmlDoc> {
        let bytes = match archive.read(name) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                faults.insert(format!("{name} is missing"));
                return None;
            }
            Err(error) => {
                faults.insert(format!("{name} does not read ({error})"));
                return None;
            }
        };
        let limits = XmlLimits::from_limits(&Limits::default());
        let doc = std::str::from_utf8(&bytes)
            .map_err(|error| error.to_string())
            .and_then(|text| {
                parse(text, &limits, XmlOptions::default()).map_err(|error| error.to_string())
            });
        doc.map_err(|error| faults.insert(format!("{name} is not XML ({error})")))
            .ok()
    };
    if let Some(types) = read(CONTENT_TYPES, &mut faults) {
        let mut defaults = HashSet::new();
        let mut overrides = HashSet::new();
        for element in types.root.elements() {
            match (element.name.local.as_ref(), element.attr_local("Extension")) {
                ("Default", Some(extension)) => {
                    defaults.insert(extension.to_ascii_lowercase());
                }
                ("Override", _) => {
                    let name = element.attr_local("PartName").unwrap_or_default();
                    let name = name.trim_start_matches('/').to_ascii_lowercase();
                    if !parts.contains(&name) {
                        faults.insert(format!("{CONTENT_TYPES} names the missing part {name}"));
                    }
                    overrides.insert(name);
                }
                _ => {}
            }
        }
        for name in names.iter().filter(|name| *name != CONTENT_TYPES) {
            let lower = name.to_ascii_lowercase();
            let extension = lower
                .rsplit_once('.')
                .map_or("", |(_, extension)| extension);
            if !overrides.contains(&lower) && !defaults.contains(extension) {
                faults.insert(format!("{name} has no content type"));
            }
        }
    }
    let mut office_document = false;
    for name in names
        .iter()
        .filter(|name| name.to_ascii_lowercase().ends_with(".rels"))
    {
        let Some((folder, file)) = name.rsplit_once("_rels/") else {
            continue;
        };
        let source = format!(
            "{folder}{}",
            file.get(..file.len().saturating_sub(5)).unwrap_or_default()
        );
        let Some(doc) = read(name, &mut faults) else {
            continue;
        };
        let mut ids = HashSet::new();
        for rel in parse_relationships(&doc) {
            if !ids.insert(rel.id.to_string()) {
                faults.insert(format!("{name} has the id {} twice", rel.id));
            }
            office_document |= name == ROOT_RELS && rel.kind.ends_with("/officeDocument");
            let target = resolve_target(&source, &rel.target).map(|t| t.to_ascii_lowercase());
            if !rel.external && !target.is_some_and(|target| parts.contains(&target)) {
                faults.insert(format!(
                    "{name}: {} names the missing part {}",
                    rel.id, rel.target
                ));
            }
        }
    }
    if !office_document {
        faults.insert(format!("{ROOT_RELS} has no officeDocument relationship"));
    }
    faults
}

#[cfg(test)]
mod tests {
    use super::check;

    const TYPES: &str = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/></Types>"#;
    const ROOT: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;

    fn package(parts: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = weavon_archive::zip::ArchiveWriter::new();
        for (name, text) in parts {
            zip.write_deflated(name, text.as_bytes()).unwrap();
        }
        zip.finish().unwrap()
    }

    fn good() -> Vec<(&'static str, &'static str)> {
        vec![
            ("[Content_Types].xml", TYPES),
            ("_rels/.rels", ROOT),
            ("word/document.xml", "<document/>"),
        ]
    }

    #[test]
    fn a_planted_fault_of_each_rule_fails_the_check() {
        let before = package(&good());
        assert_eq!(check(&before, &before), Ok(()));
        let dangling = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="t" Target="media/image1.png"/></Relationships>"#;
        let cases = [
            (
                ("word/media/image1.png", "png"),
                "word/media/image1.png has no content type",
            ),
            (
                ("word/_rels/document.xml.rels", dangling),
                "rId1 names the missing part media/image1.png",
            ),
            (
                ("_rels/.rels", "<Relationships/>"),
                "_rels/.rels has no officeDocument relationship",
            ),
            (
                ("[Content_Types].xml", "<Types"),
                "[Content_Types].xml is not XML",
            ),
        ];
        for ((name, text), fault) in cases {
            let mut parts = good();
            parts.retain(|(part, _)| *part != name);
            parts.push((name, text));
            let error = check(&before, &package(&parts)).unwrap_err();
            assert!(error.contains(fault), "{error}");
        }
        assert!(
            check(&before, b"not a zip")
                .unwrap_err()
                .contains("does not open")
        );
    }

    #[test]
    fn a_fault_that_the_input_has_does_not_fail_the_check() {
        let mut parts = good();
        parts.push(("customXml/item1.bin", "data"));
        let input = package(&parts);
        parts.push(("word/new.xml", "<new/>"));
        assert_eq!(check(&input, &package(&parts)), Ok(()));
    }
}

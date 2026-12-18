//! The names of the data files of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->, grouped by shared prefix and
//! suffix so the static table stays compact.

fn group(index: usize) -> &'static str {
    weavon_data::cold::get(weavon_data::cold::CLI_DATA_FILES)
        .lines()
        .nth(index)
        .unwrap_or_default()
}

/// Returns `true` when `path` is one of the default data files of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
pub(crate) fn contains(path: &str) -> bool {
    if let Some(tag) = path
        .strip_prefix("translations/")
        .and_then(|rest| rest.strip_suffix(".yaml"))
    {
        return has_word(group(8), tag);
    }
    if let Some(rest) = path.strip_prefix("templates/") {
        return match rest.strip_prefix("default.") {
            Some(name) => has_word(group(7), name),
            None => has_word(group(6), rest),
        };
    }
    if let Some(rest) = path.strip_prefix("pptx/") {
        return match rest.strip_prefix("ppt/") {
            Some(ppt) => contains_pptx_ppt(ppt),
            None => has_word(group(4), rest),
        };
    }
    if let Some(rest) = path.strip_prefix("docx/") {
        return match rest.strip_prefix("word/") {
            Some(word) => has_word(group(2), word),
            None => has_word(group(1), rest),
        };
    }
    if let Some(rest) = path.strip_prefix("odt/") {
        return has_word(group(3), rest);
    }
    has_word(group(0), path)
}

fn contains_pptx_ppt(ppt: &str) -> bool {
    if let Some(num) = ppt
        .strip_prefix("slideLayouts/_rels/slideLayout")
        .and_then(|rest| rest.strip_suffix(".xml.rels"))
        .or_else(|| {
            ppt.strip_prefix("slideLayouts/slideLayout")
                .and_then(|rest| rest.strip_suffix(".xml"))
        })
    {
        return weavon::ast::is_name!(
            num,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "10" | "11"
        );
    }
    if let Some(num) = ppt
        .strip_prefix("slides/_rels/slide")
        .and_then(|rest| rest.strip_suffix(".xml.rels"))
        .or_else(|| {
            ppt.strip_prefix("slides/slide")
                .and_then(|rest| rest.strip_suffix(".xml"))
        })
    {
        return weavon::ast::is_name!(num, "1" | "2" | "3" | "4");
    }
    has_word(group(5), ppt)
}

fn has_word(list: &str, needle: &str) -> bool {
    !needle.is_empty() && list.split(' ').any(|entry| entry == needle)
}

#[cfg(test)]
mod tests {
    use weavon::ast::sort::SortCold;

    use super::*;

    fn all_paths() -> Vec<String> {
        let mut paths = Vec::new();
        for item in group(0).split(' ') {
            paths.push(item.to_owned());
        }
        for item in group(1).split(' ') {
            paths.push(format!("docx/{item}"));
        }
        for item in group(2).split(' ') {
            paths.push(format!("docx/word/{item}"));
        }
        for item in group(3).split(' ') {
            paths.push(format!("odt/{item}"));
        }
        for item in group(4).split(' ') {
            paths.push(format!("pptx/{item}"));
        }
        for item in group(5).split(' ') {
            paths.push(format!("pptx/ppt/{item}"));
        }
        for n in 1..=11 {
            paths.push(format!(
                "pptx/ppt/slideLayouts/_rels/slideLayout{n}.xml.rels"
            ));
            paths.push(format!("pptx/ppt/slideLayouts/slideLayout{n}.xml"));
        }
        for n in 1..=4 {
            paths.push(format!("pptx/ppt/slides/_rels/slide{n}.xml.rels"));
            paths.push(format!("pptx/ppt/slides/slide{n}.xml"));
        }
        for item in group(6).split(' ') {
            paths.push(format!("templates/{item}"));
        }
        for item in group(7).split(' ') {
            paths.push(format!("templates/default.{item}"));
        }
        for tag in group(8).split(' ') {
            paths.push(format!("translations/{tag}.yaml"));
        }
        paths.sort_cold();
        paths
    }

    #[test]
    fn every_translation_file_has_an_embedded_table() {
        let tags: Vec<_> = group(8).split(' ').collect();
        assert_eq!(tags.len(), 107);
        for tag in tags {
            assert!(weavon_data::terms::term_table(tag).is_some(), "{tag}");
        }
    }

    #[test]
    fn data_files_table_matches_pre_pack_fingerprint() {
        let paths = all_paths();
        assert_eq!(paths.len(), 247);
        let mut fp: u64 = 0xcbf2_9ce4_8422_2325;
        for path in &paths {
            assert!(contains(path), "{path}");
            for byte in path.bytes().chain([0xFF]) {
                fp = (fp ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        assert_eq!(fp, 0x0c1c_c93c_81dc_9b77);
        assert!(!contains(""));
        assert!(!contains("nosuch"));
        assert!(!contains("translations/.yaml"));
        assert!(!contains("pptx/ppt/slides/slide0.xml"));
        assert!(!contains("pptx/ppt/slideLayouts/slideLayout12.xml"));
    }
}

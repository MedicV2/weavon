//! The parts are at the top of the archive, or in one folder such as
//! `Report.pages/` when a program zipped the document bundle.

use weavon_plugin_sdk::{Failure, Input};

use crate::zip::Archive;

const MAC_METADATA: &str = "__MACOSX/";
const MARKERS: [&str; 3] = ["Index/Document.iwa", "index.xml", "index.apxl"];
const PREVIEWS: [&str; 5] = [
    "preview.jpg",
    "preview-web.jpg",
    "preview-micro.jpg",
    "QuickLook/Preview.jpg",
    "QuickLook/Thumbnail.jpg",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Part {
    Document,
    Stylesheet,
    Slide,
    MasterSlide,
    Table,
    OtherIwa,
    /// `index.xml` of Pages or Numbers '09
    LegacyIndex,
    /// `index.apxl` of Keynote '09
    LegacyPresentation,
    Preview,
}

impl Part {
    fn of(name: &str) -> Option<Part> {
        match name {
            "Index/Document.iwa" => return Some(Part::Document),
            "Index/DocumentStylesheet.iwa" => return Some(Part::Stylesheet),
            "index.xml" => return Some(Part::LegacyIndex),
            "index.apxl" => return Some(Part::LegacyPresentation),
            _ if PREVIEWS.contains(&name) => return Some(Part::Preview),
            _ => {}
        }
        let stem = name.strip_prefix("Index/")?.strip_suffix(".iwa")?;
        Some(if stem == "Slide" || stem.starts_with("Slide-") {
            Part::Slide
        } else if stem.starts_with("MasterSlide") {
            Part::MasterSlide
        } else if stem.starts_with("Tables/") {
            Part::Table
        } else {
            Part::OtherIwa
        })
    }

    pub(crate) fn is_decoded(self) -> bool {
        matches!(
            self,
            Part::Document | Part::Stylesheet | Part::Slide | Part::Table
        )
    }

    pub(crate) fn is_iwa(self) -> bool {
        self.is_decoded() || matches!(self, Part::MasterSlide | Part::OtherIwa)
    }
}

fn relative<'n>(name: &'n str, root: &str) -> Option<&'n str> {
    let rest = name.strip_prefix(root)?;
    let normal = rest
        .split('/')
        .all(|part| !matches!(part, "" | "." | "..") && !part.contains('\\'));
    normal.then_some(rest)
}

fn marked_root<'n>(names: &[&'n str]) -> Result<Option<&'n str>, Failure> {
    let mut roots: Vec<&str> = names
        .iter()
        .filter(|name| relative(name, "").is_some())
        .filter_map(|name| MARKERS.iter().find_map(|marker| name.strip_suffix(marker)))
        .filter(|root| root.is_empty() || root.ends_with('/'))
        .collect();
    roots.sort_unstable();
    roots.dedup();
    let mut outer = roots.iter().copied().filter(|root| {
        !roots
            .iter()
            .any(|other| other.len() < root.len() && root.starts_with(*other))
    });
    match (outer.next(), outer.next()) {
        (Some(_), Some(_)) => Err(Failure::Malformed),
        (root, _) => Ok(root),
    }
}

fn fallback_root<'n>(names: &[&'n str]) -> &'n str {
    if names
        .iter()
        .any(|name| relative(name, "").and_then(Part::of).is_some())
    {
        return "";
    }
    let Some(first) = names.first() else {
        return "";
    };
    let folder = first.split_inclusive('/').next().unwrap_or_default();
    let shared = folder.ends_with('/') && names.iter().all(|name| name.starts_with(folder));
    if shared { folder } else { "" }
}

#[derive(Debug)]
pub(crate) struct Entry {
    pub(crate) part: Part,
    pub(crate) package_path: String,
    archive_index: usize,
}

pub(crate) struct Package<'i> {
    archive: Archive<'i>,
    entries: Vec<Entry>,
}

impl<'i> Package<'i> {
    pub(crate) fn open(input: &'i Input) -> Result<Self, Failure> {
        let archive = Archive::open(input)?;
        let mut names: Vec<(&str, usize)> = archive
            .entries()
            .iter()
            .enumerate()
            .map(|(index, entry)| (entry.name.as_str(), index))
            .filter(|(name, _)| !name.ends_with('/') && !name.starts_with(MAC_METADATA))
            .collect();
        names.sort_unstable();
        let paths: Vec<&str> = names.iter().map(|(name, _)| *name).collect();
        let root = marked_root(&paths)?.unwrap_or_else(|| fallback_root(&paths));
        let entries = names
            .iter()
            .filter_map(|(name, archive_index)| {
                let path = relative(name, root)?;
                Some(Entry {
                    part: Part::of(path)?,
                    package_path: path.to_owned(),
                    archive_index: *archive_index,
                })
            })
            .collect();
        Ok(Package { archive, entries })
    }

    pub(crate) fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub(crate) fn first(&self, part: Part) -> Option<usize> {
        self.entries.iter().position(|entry| entry.part == part)
    }

    pub(crate) fn read(&mut self, index: usize, cap: u64) -> Result<Vec<u8>, Failure> {
        let entry = self.entries.get(index).ok_or(Failure::Malformed)?;
        self.archive.read(entry.archive_index, cap)
    }
}

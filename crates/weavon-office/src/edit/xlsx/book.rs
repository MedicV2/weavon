use weavon_archive::xml::Splice;
use weavon_core::locator::{ColNo, RowNo};

use super::sheet::{Area, cell_at, item_text};
use crate::edit::markup;
use crate::edit::opc::{ContentTypes, Rels};
use crate::edit::session::{Parts, Session};
use crate::edit::tree::{Vocab, XmlPart};
use crate::edit::types::{
    EditError, EditErrorKind, EditResult, not_found, parse_error, unsupported,
};

/// The children of `workbook` that come after `calcPr`, in schema order.
const AFTER_CALC: &[&str] = &[
    "oleSize",
    "customWorkbookViews",
    "pivotCaches",
    "smartTagPr",
    "smartTagTypes",
    "webPublishing",
    "fileRecoveryPr",
    "webPublishObjects",
    "extLst",
];

pub(super) struct Book {
    pub(super) workbook: XmlPart,
    pub(super) rels: Rels,
    pub(super) sheets: Vec<SheetRef>,
}

#[derive(Debug, Clone)]
pub(super) struct SheetRef {
    pub(super) name: String,
    pub(super) path: String,
    pub(super) worksheet: bool,
}

impl Book {
    pub(super) fn open(parts: &mut Parts<'_>) -> EditResult<Self> {
        let root = Rels::load(parts, "")?;
        let path = root
            .first("officeDocument")
            .map_or_else(|| "xl/workbook.xml".to_owned(), |(_, path)| path);
        let workbook = parts.xml(&path)?;
        let rels = Rels::load(parts, &path)?;
        let tree = workbook.tree();
        if !tree.is(0, Vocab::Spreadsheet, "workbook") {
            return Err(parse_error(format!(
                "The part {path} is not a SpreadsheetML workbook"
            )));
        }
        let mut sheets = Vec::new();
        if let Some(list) = tree.child(0, Vocab::Spreadsheet, "sheets") {
            for node in tree.children(list) {
                if !tree.is(node, Vocab::Spreadsheet, "sheet") {
                    continue;
                }
                let bad = || parse_error(format!("A sheet entry of {path} is not valid"));
                let rel = tree
                    .rel_id(node)
                    .and_then(|id| rels.get(id))
                    .ok_or_else(bad)?;
                sheets.push(SheetRef {
                    name: tree.attr(node, "name").ok_or_else(bad)?.to_owned(),
                    path: rels.target(rel).ok_or_else(bad)?,
                    worksheet: rel.is("worksheet"),
                });
            }
        }
        Ok(Book {
            workbook,
            rels,
            sheets,
        })
    }

    pub(super) fn sheet(
        &self,
        session: &Session<'_>,
        name: &str,
        ambiguity_area: Option<Area>,
    ) -> EditResult<&SheetRef> {
        let found = match self.sheets.iter().find(|sheet| sheet.name == name) {
            Some(sheet) => sheet,
            None => {
                let lower = name.to_lowercase();
                let mut matches = self
                    .sheets
                    .iter()
                    .filter(|sheet| sheet.name.to_lowercase() == lower);
                match (matches.next(), matches.next()) {
                    (Some(sheet), None) => sheet,
                    (Some(_), Some(_)) => {
                        let mut error = EditError::new(
                            EditErrorKind::AmbiguousLocator,
                            format!("More than one sheet has the name {name:?} in other case"),
                        );
                        let area = ambiguity_area.or_else(|| {
                            Area::new(cell_at(1, 1)?, cell_at(ColNo::MAX, RowNo::MAX)?)
                        });
                        for sheet in self
                            .sheets
                            .iter()
                            .filter(|sheet| sheet.name.to_lowercase() == lower)
                        {
                            if let Some(locator) = area
                                .and_then(|area| session.locator(area.part(&sheet.name).ok()?).ok())
                            {
                                error = error
                                    .with_secondary(locator, format!("The sheet {:?}", sheet.name));
                            }
                        }
                        return Err(error);
                    }
                    (None, _) => {
                        let names: Vec<&str> = self
                            .sheets
                            .iter()
                            .map(|sheet| sheet.name.as_str())
                            .collect();
                        return Err(not_found(format!(
                            "The workbook has no sheet {name:?}. Its sheets are {names:?}"
                        )));
                    }
                }
            }
        };
        if !found.worksheet {
            return Err(unsupported(format!(
                "The sheet {:?} is not a worksheet",
                found.name
            )));
        }
        Ok(found)
    }

    pub(super) fn defined(
        &self,
        session: &Session<'_>,
        name: &str,
    ) -> EditResult<(&SheetRef, Area)> {
        let tree = self.workbook.tree();
        let names: Vec<(bool, String)> = tree
            .find(Vocab::Spreadsheet, "definedName")
            .filter(|&node| {
                tree.attr(node, "name")
                    .is_some_and(|known| known.eq_ignore_ascii_case(name))
            })
            .filter_map(|node| {
                let text = tree.el(node)?.text().to_string();
                Some((tree.attr(node, "localSheetId").is_none(), text))
            })
            .collect();
        let global: Vec<&String> = names
            .iter()
            .filter(|(global, _)| *global)
            .map(|(_, text)| text)
            .collect();
        let candidates = if global.is_empty() {
            names.iter().map(|(_, text)| text).collect()
        } else {
            global
        };
        let chosen = match candidates.as_slice() {
            [one] => *one,
            [] => {
                return Err(not_found(format!(
                    "The workbook has no defined name {name:?}"
                )));
            }
            _ => {
                let mut error = EditError::new(
                    EditErrorKind::AmbiguousLocator,
                    format!("More than one sheet defines the name {name:?}"),
                );
                for text in candidates {
                    if let Some(locator) = parse_reference(text)
                        .and_then(|(sheet, area)| session.locator(area.part(&sheet).ok()?).ok())
                    {
                        error =
                            error.with_secondary(locator, format!("The name {name:?} is {text:?}"));
                    }
                }
                return Err(error);
            }
        };
        let (sheet, area) = parse_reference(chosen).ok_or_else(|| {
            unsupported(format!(
                "The defined name {name:?} is {chosen:?}, not one cell range of one sheet"
            ))
        })?;
        Ok((self.sheet(session, &sheet, Some(area))?, area))
    }

    pub(super) fn has_formulas(&self, parts: &mut Parts<'_>) -> EditResult<bool> {
        for sheet in self.sheets.iter().filter(|sheet| sheet.worksheet) {
            let part = parts.xml(&sheet.path)?;
            let tree = part.tree();
            if tree.find(Vocab::Spreadsheet, "f").next().is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn strings_path(&self, parts: &Parts<'_>) -> Option<String> {
        self.rels
            .first("sharedStrings")
            .map(|(_, path)| path)
            .filter(|path| parts.has(path))
    }

    pub(super) fn strings(&self, parts: &mut Parts<'_>) -> EditResult<Vec<String>> {
        let Some(path) = self.strings_path(parts) else {
            return Ok(Vec::new());
        };
        let part = parts.xml(&path)?;
        let tree = part.tree();
        Ok(tree
            .children(0)
            .filter(|&item| tree.is(item, Vocab::Spreadsheet, "si"))
            .map(|item| item_text(&tree, item))
            .collect())
    }
}

fn parse_reference(text: &str) -> Option<(String, Area)> {
    let text = text.trim();
    let (sheet, area) = match text.strip_prefix('\'') {
        Some(quoted) => {
            let mut name = String::new();
            let mut rest = quoted;
            loop {
                let at = rest.find('\'')?;
                name.push_str(rest.get(..at)?);
                rest = rest.get(at + 1..)?;
                match rest.strip_prefix('\'') {
                    Some(after) => {
                        name.push('\'');
                        rest = after;
                    }
                    None => break,
                }
            }
            (name, rest.strip_prefix('!')?)
        }
        None => {
            let (sheet, area) = text.split_once('!')?;
            (sheet.to_owned(), area)
        }
    };
    if sheet.is_empty() || sheet.contains([':', '\\', '/', '?', '*', '[', ']']) {
        return None;
    }
    Some((sheet, Area::parse(area)?))
}

/// A cell edit makes the cached values of formulas stale, and
/// `fullCalcOnLoad` makes a spreadsheet program compute each formula when it
/// opens the workbook. The calculation chain lists the formula cells, so a
/// formula that the edit writes or removes, `formulas_changed`, also makes
/// the chain stale.
pub(super) fn recalculate(
    session: &mut Session<'_>,
    book: &Book,
    formulas_changed: bool,
) -> EditResult<()> {
    let chain = book.rels.first("calcChain");
    if !formulas_changed && chain.is_none() && !book.has_formulas(&mut session.parts)? {
        return Ok(());
    }
    if let Some((rel, path)) = chain.filter(|_| formulas_changed) {
        let types = ContentTypes::load(&mut session.parts)?;
        if session.parts.has(&path) {
            session.parts.remove(&path)?;
        }
        if let Some(splice) = types.remove(&path) {
            let bytes = markup::apply(&types.part.bytes, vec![splice])?;
            session.parts.replace(&types.part, bytes)?;
        }
        book.rels.edit(&mut session.parts, |tree| {
            vec![markup::remove(tree, rel.node)]
        })?;
    }
    let tree = book.workbook.tree();
    let splice = match tree.child(0, Vocab::Spreadsheet, "calcPr") {
        Some(calc) => markup::set_attr(&tree, calc, "fullCalcOnLoad", "1"),
        None => {
            let element = format!(
                r#"<{} fullCalcOnLoad="1"/>"#,
                tree.sibling_name(0, "calcPr")
            )
            .into_bytes();
            match tree.children(0).find(|&child| {
                tree.vocab(child) == Vocab::Spreadsheet && AFTER_CALC.contains(&tree.local(child))
            }) {
                Some(next) => {
                    let at = tree.outer(next).start;
                    Splice {
                        range: at..at,
                        bytes: element,
                    }
                }
                None => markup::append_child(&tree, 0, &element),
            }
        }
    };
    let bytes = markup::apply(&book.workbook.bytes, vec![splice])?;
    session.parts.replace(&book.workbook, bytes)
}

use std::collections::HashMap;
use weavon_core::shared::IntoText;

use weavon_scene::{LabelSuffix, ListId, NumberFormat};

use super::props::{ParaProps, RunProps, ThemeFonts, decimal, on};
use crate::ns::DocxNs;
use crate::symbol::decode_symbol;
use crate::xml::{CompactDoc, ElemRef};

pub(super) const LEVELS: usize = 9;

/// One level of a list definition (`w:lvl`).
#[derive(Debug, Default)]
pub(super) struct Level {
    pub(super) start: u32,
    pub(super) format: NumberFormat,
    pub(super) pattern: String,
    pub(super) suffix: LabelSuffix,
    legal: bool,
    pub(super) para: ParaProps,
    pub(super) run: RunProps,
}

impl Level {
    #[inline(never)]
    fn read(&mut self, ns: &DocxNs, lvl: ElemRef<'_>) {
        for child in lvl.elements().filter(|c| ns.in_w(*c)) {
            let val = ns.w_attr_val(child);
            weavon_ast::match_name! { child.local(),
                "start" => self.start = decimal(val).unwrap_or(0),
                "numFmt" => self.format = number_format(val.unwrap_or_default()),
                "lvlText" => self.pattern = val.unwrap_or_default().to_owned(),
                "suff" => {
                    self.suffix = match val {
                        Some("space") => LabelSuffix::Space,
                        Some("nothing") => LabelSuffix::Nothing,
                        _ => LabelSuffix::Tab,
                    };
                },
                "isLgl" => self.legal = on(ns, child),
                "pPr" => self.para = ParaProps::read(ns, child),
                "rPr" => self.run = RunProps::read(ns, child),
                _ => {}
            }
        }
    }
}

/// The count of each level of a list. A level has no count before its
/// first paragraph.
type Counts = [Option<u32>; LEVELS];

/// A list definition (`w:abstractNum`).
#[derive(Debug)]
pub(super) struct Def {
    pub(super) levels: Vec<Level>,
    /// The count of the lists of the definition with no start override.
    counts: Counts,
}

/// A list (`w:num`).
#[derive(Debug)]
pub(super) struct Num {
    /// The index of the definition in [`Lists::defs`].
    pub(super) def: usize,
    /// The start override of each level.
    pub(super) starts: [Option<u32>; LEVELS],
    /// The count of a list with a start override.
    counts: Counts,
    /// The scene list. It is `None` before the first paragraph of the list,
    /// and `Some(None)` when the builder refused the list.
    pub(super) list: Option<Option<ListId>>,
}

/// The lists of `numbering.xml`.
#[derive(Debug, Default)]
pub(super) struct Lists {
    pub(super) defs: Vec<Def>,
    pub(super) nums: Vec<Num>,
    /// The index in `nums` of each `w:numId`.
    index: HashMap<u32, u32>,
}

impl Lists {
    #[inline(never)]
    pub(super) fn read(doc: Option<&CompactDoc>) -> Self {
        let mut lists = Self::default();
        let Some(doc) = doc else {
            return lists;
        };
        let ns = DocxNs::from_doc(doc);
        let root = doc.root();
        let mut defs = HashMap::new();
        // The schema puts each `w:abstractNum` before the first `w:num`, so
        // one pass finds the definition of each list.
        for el in root.elements().filter(|el| ns.in_w(*el)) {
            match el.local() {
                "abstractNum" => lists.read_def(&ns, el, &mut defs),
                "num" => lists.read_num(&ns, el, &defs),
                _ => {}
            }
        }
        lists
    }

    fn read_def(&mut self, ns: &DocxNs, def: ElemRef<'_>, defs: &mut HashMap<u32, u32>) {
        let Some(id) = decimal(ns.w_attr(def, "abstractNumId")) else {
            return;
        };
        let mut levels = Vec::with_capacity(LEVELS);
        for _ in 0..LEVELS {
            levels.push(Level::default());
        }
        for lvl in ns.w_children(def, "lvl") {
            if let Some(slot) = ilvl(ns, lvl).and_then(|at| levels.get_mut(at)) {
                slot.read(ns, lvl);
            }
        }
        add(defs, id, self.defs.len());
        let counts = [None; LEVELS];
        self.defs.push(Def { levels, counts });
    }

    fn read_num(&mut self, ns: &DocxNs, num: ElemRef<'_>, defs: &HashMap<u32, u32>) {
        let def = ns
            .w_child(num, "abstractNumId")
            .and_then(|el| find(defs, decimal(ns.w_attr_val(el))?));
        let (Some(id), Some(def)) = (decimal(ns.w_attr(num, "numId")), def) else {
            return;
        };
        let mut starts = [None; LEVELS];
        for over in ns.w_children(num, "lvlOverride") {
            let start = ns
                .w_child(over, "startOverride")
                .and_then(|el| decimal(ns.w_attr_val(el)));
            if let Some(slot) = ilvl(ns, over).and_then(|at| starts.get_mut(at)) {
                *slot = start;
            }
        }
        add(&mut self.index, id, self.nums.len());
        let (counts, list) = ([None; LEVELS], None);
        self.nums.push(Num {
            def,
            starts,
            counts,
            list,
        });
    }

    /// The index in [`Lists::nums`] of the list `id`.
    pub(super) fn num(&self, id: u32) -> Option<usize> {
        find(&self.index, id)
    }

    /// Counts the next paragraph of the list `num` at the level `ilvl`, and
    /// returns its label. A list with a start override counts on its own.
    /// Lists of one definition with no override share their count.
    #[inline(never)]
    pub(super) fn next_label(
        &mut self,
        num: usize,
        ilvl: usize,
        theme: &ThemeFonts,
    ) -> Option<String> {
        let Num {
            def,
            starts,
            counts,
            ..
        } = self.nums.get_mut(num)?;
        let Def {
            levels,
            counts: shared,
        } = self.defs.get_mut(*def)?;
        let counts = if starts.iter().any(Option::is_some) {
            counts
        } else {
            shared
        };
        let levels: &[Level; LEVELS] = levels.get(..LEVELS)?.try_into().ok()?;
        let level = levels.get(ilvl)?;
        let start = |at: usize| starts[at].unwrap_or(levels[at].start);
        counts[ilvl] = Some(counts[ilvl].map_or(start(ilvl), |n| n.saturating_add(1)));
        counts[ilvl + 1..].fill(None);
        let font = level.run.latin_font(theme);
        let mut text = String::new();
        let mut chars = level.pattern.chars().peekable();
        while let Some(c) = chars.next() {
            let place = chars
                .peek()
                .and_then(|digit| digit.to_digit(10))
                .filter(|digit| c == '%' && (1..=9).contains(digit));
            if let Some(place) = place {
                chars.next();
                let at = place as usize - 1;
                let format = match &levels[at].format {
                    NumberFormat::None => &NumberFormat::None,
                    _ if level.legal => &NumberFormat::Decimal,
                    format => format,
                };
                push_number(&mut text, format, counts[at].unwrap_or(start(at)));
            } else {
                let symbol = decode_symbol(font, &format!("{:X}", u32::from(c)));
                text.push_str(symbol.as_deref().unwrap_or(c.encode_utf8(&mut [0; 4])));
            }
        }
        Some(text)
    }
}

fn ilvl(ns: &DocxNs, el: ElemRef<'_>) -> Option<usize> {
    usize::try_from(decimal(ns.w_attr(el, "ilvl"))?).ok()
}

#[inline(never)]
fn find(map: &HashMap<u32, u32>, id: u32) -> Option<usize> {
    usize::try_from(*map.get(&id)?).ok()
}

#[inline(never)]
fn add(map: &mut HashMap<u32, u32>, id: u32, at: usize) {
    if let Ok(at) = u32::try_from(at) {
        map.insert(id, at);
    }
}

#[inline(never)]
fn number_format(name: &str) -> NumberFormat {
    weavon_ast::match_name! { name,
        "decimal" => NumberFormat::Decimal,
        "lowerRoman" => NumberFormat::LowerRoman,
        "upperRoman" => NumberFormat::UpperRoman,
        "lowerLetter" => NumberFormat::LowerLetter,
        "upperLetter" => NumberFormat::UpperLetter,
        "bullet" => NumberFormat::Bullet,
        "none" => NumberFormat::None,
        _ => NumberFormat::Other {
            name: name.into_text(),
        },
    }
}

/// Writes `n` in the format `format`. A letter repeats after `z`, as `aa`
/// and `bb` in Word. The roman and letter formats write a number from 4,000
/// in decimal.
#[inline(never)]
fn push_number(out: &mut String, format: &NumberFormat, n: u32) {
    /// The one, the five and the ten of each decimal place, from the
    /// thousands. A thousands digit is at most 3, so it needs only `M`.
    const ROMAN: [[u8; 3]; 4] = [*b"M  ", *b"CDM", *b"XLC", *b"IVX"];
    let lower = matches!(format, NumberFormat::LowerRoman | NumberFormat::LowerLetter);
    let mut push = |b: u8| out.push(char::from(if lower { b.to_ascii_lowercase() } else { b }));
    match format {
        NumberFormat::None => {}
        NumberFormat::LowerRoman | NumberFormat::UpperRoman if (1..4000).contains(&n) => {
            let mut unit = 1000;
            for [one, five, ten] in ROMAN {
                let digit = n / unit % 10;
                unit /= 10;
                let digits: &[u8] = match digit {
                    4 => &[one, five],
                    9 => &[one, ten],
                    5.. => &[five, one, one, one][..digit as usize - 4],
                    _ => &[one, one, one][..digit as usize],
                };
                digits.iter().for_each(|&b| push(b));
            }
        }
        NumberFormat::LowerLetter | NumberFormat::UpperLetter if (1..4000).contains(&n) => {
            let letter = b'A' + ((n - 1) % 26) as u8;
            (0..=(n - 1) / 26).for_each(|_| push(letter));
        }
        _ => weavon_data::push_u64(out, u64::from(n)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_take_the_roman_and_letter_forms_of_word() {
        let label = |format: NumberFormat, n: u32| {
            let mut text = String::new();
            push_number(&mut text, &format, n);
            text
        };
        let roman = [1, 4, 9, 14, 40, 90, 400, 1994, 3999, 4000]
            .map(|n| label(NumberFormat::LowerRoman, n));
        assert_eq!(
            roman,
            [
                "i",
                "iv",
                "ix",
                "xiv",
                "xl",
                "xc",
                "cd",
                "mcmxciv",
                "mmmcmxcix",
                "4000"
            ]
        );
        assert_eq!(label(NumberFormat::UpperRoman, 8), "VIII");
        let letters = [1, 26, 27, 53].map(|n| label(NumberFormat::LowerLetter, n));
        assert_eq!(letters, ["a", "z", "aa", "aaa"]);
        assert_eq!(label(NumberFormat::UpperLetter, 28), "BB");
        assert_eq!(label(NumberFormat::None, 3), "");
    }
}

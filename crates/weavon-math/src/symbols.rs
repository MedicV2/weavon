//! Lookups in the compressed math symbol tables.

use std::{io::Read, sync::OnceLock};
use weavon_ast::slicing::SliceExt as _;

use crate::tree::Class;

/// Lists the symbol commands in name order with their class, MathML text, and inline text.
pub(crate) fn symbols() -> impl Iterator<Item = (&'static str, Class, &'static str, &'static str)> {
    let table = table();
    table.symbols.iter().map(|&(name, class, mathml, inline)| {
        (
            table.text(name),
            class,
            table.text(mathml),
            table.text(inline),
        )
    })
}

/// Returns the class and MathML text of a symbol command.
pub(crate) fn symbol(name: &str) -> Option<(Class, &'static str)> {
    let table = table();
    let index = table
        .symbols
        .binary_search_by(|&(key, ..)| table.text(key).cmp(name))
        .ok()?;
    table
        .symbols
        .get(index)
        .map(|&(_, class, mathml, _)| (class, table.text(mathml)))
}

/// Returns the class of a character in the symbol table.
pub(crate) fn char_class(c: char) -> Option<Class> {
    let table = table();
    let index = table.chars.binary_search_by_key(&c, |&(key, _)| key).ok()?;
    table.chars.get(index).map(|&(_, class)| class)
}

/// Returns the character pairs of a `mathvariant` value.
pub(crate) fn variant_chars(variant: &str) -> &'static [(char, char)] {
    let table = table();
    table
        .find(&table.variants, variant)
        .and_then(|(start, end)| {
            table
                .variant_chars
                .get(usize::from(start)..usize::from(end))
        })
        .unwrap_or(&[])
}

/// Returns the symbol that `\not` makes from a symbol.
pub(crate) fn negation(base: &str) -> Option<&'static str> {
    let table = table();
    table
        .find(&table.negations, base)
        .map(|span| table.text(span))
}

/// Returns `true` when `symbol` is an accent above or below a base.
pub(crate) fn is_accent_symbol(symbol: &str) -> bool {
    let table = table();
    table.contains(&table.accents, symbol)
}

/// Returns `true` when `name` is accepted by `\left`, `\right` or `\middle`.
pub(crate) fn is_delimiter(name: &str) -> bool {
    let table = table();
    table.contains(&table.delimiters, name)
}

/// Returns `true` when a sizing command such as `\big` accepts `name`.
pub(crate) fn is_sized_delimiter(name: &str) -> bool {
    let table = table();
    table.contains(&table.sized, name)
}

/// Returns `true` when `code` is in the MathML unprintable range table.
pub(crate) fn is_unprintable(code: u32) -> bool {
    table()
        .unprintable
        .binary_search_by(|&(start, end)| {
            if end < code {
                std::cmp::Ordering::Less
            } else if start > code {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// Returns the Typst symbol spelling for `text`, if mapped.
pub(crate) fn typst_name(text: &str) -> Option<&'static str> {
    let table = table();
    table.find_extra(&table.typst, text)
}

/// Returns the eqn symbol spelling for `text`, if mapped.
pub(crate) fn eqn_name(text: &str) -> Option<&'static str> {
    let table = table();
    table.find_extra(&table.eqn, text)
}

/// Returns the StarMath symbol spelling for `text`, if mapped.
pub(crate) fn starmath_name(text: &str) -> Option<&'static str> {
    let table = table();
    table.find_extra(&table.starmath, text)
}

type Span = (u16, u16);

static BLOB: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/symbols.zlib"));

#[derive(Default)]
struct Table {
    text: String,
    symbols: Vec<(Span, Class, Span, Span)>,
    chars: Vec<(char, Class)>,
    variant_chars: Vec<(char, char)>,
    variants: Vec<(Span, Span)>,
    negations: Vec<(Span, Span)>,
    accents: Vec<Span>,
    delimiters: Vec<Span>,
    sized: Vec<Span>,
    unprintable: Vec<(u32, u32)>,
    extra_text: String,
    typst: Vec<(Span, Span)>,
    eqn: Vec<(Span, Span)>,
    starmath: Vec<(Span, Span)>,
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Box<Table>> = OnceLock::new();
    TABLE.get_or_init(|| Table::load().unwrap_or_default())
}

impl Table {
    #[inline(never)]
    fn load() -> Option<Box<Self>> {
        let mut bytes = Vec::new();
        flate2::read::ZlibDecoder::new(BLOB)
            .read_to_end(&mut bytes)
            .ok()?;
        let mut input = bytes.as_slice();
        let len = read_usize(&mut input)?;
        let (text, rest) = input.split_at_checked(len)?;
        let text = std::str::from_utf8(text).ok()?.to_owned();
        input = rest;

        let sym_count = read_usize(&mut input)?;
        let (sym_flags, rest) = input.split_at_checked(sym_count)?;
        input = rest;
        let sym_names = read_spans_col(&mut input)?;
        let sym_mathml = read_spans_col(&mut input)?;
        let sym_inline_diff = read_spans_col(&mut input)?;
        if sym_names.len() != sym_count || sym_mathml.len() != sym_count {
            return None;
        }
        let mut symbols = Vec::with_capacity(sym_count);
        let mut diff_i = 0usize;
        for (i, &flag) in sym_flags.iter().enumerate() {
            let cls = class(flag & 0x7F)?;
            let mathml = sym_mathml.copy_at(i);
            let inline = if flag & 0x80 != 0 {
                mathml
            } else {
                let sp = *sym_inline_diff.get(diff_i)?;
                diff_i += 1;
                sp
            };
            symbols.push((sym_names.copy_at(i), cls, mathml, inline));
        }
        if diff_i != sym_inline_diff.len() {
            return None;
        }

        let char_count = read_usize(&mut input)?;
        let mut char_codes = Vec::with_capacity(char_count);
        let mut prev_c = 0u32;
        for _ in 0..char_count {
            prev_c = prev_c.checked_add(read_varint(&mut input)?)?;
            char_codes.push(char::from_u32(prev_c)?);
        }
        let (char_classes, rest) = input.split_at_checked(char_count)?;
        input = rest;
        let mut chars = Vec::with_capacity(char_count);
        for (c, &tag) in char_codes.into_iter().zip(char_classes) {
            chars.push((c, class(tag)?));
        }

        let vc_count = read_usize(&mut input)?;
        let mut vc_a = Vec::with_capacity(vc_count);
        let mut prev_a = 0i64;
        for _ in 0..vc_count {
            prev_a = prev_a.checked_add(read_zigzag(&mut input)?)?;
            vc_a.push(char::from_u32(u32::try_from(prev_a).ok()?)?);
        }
        let mut variant_chars = Vec::with_capacity(vc_count);
        let mut prev_b = 0i64;
        for plain in vc_a {
            prev_b = prev_b.checked_add(read_zigzag(&mut input)?)?;
            let styled = char::from_u32(u32::try_from(prev_b).ok()?)?;
            variant_chars.push((plain, styled));
        }

        let variants = read_span_pairs_col(&mut input)?;
        let negations = read_span_pairs_col(&mut input)?;
        let accents = read_spans_col(&mut input)?;
        let delimiters = read_spans_col(&mut input)?;
        let sized = read_spans_col(&mut input)?;

        let unprintable_count = read_usize(&mut input)?;
        let mut unprintable = Vec::with_capacity(unprintable_count);
        let mut prev = 0u32;
        for _ in 0..unprintable_count {
            let gap = read_varint(&mut input)?;
            let span_len = read_varint(&mut input)?;
            let start = prev.checked_add(gap)?;
            let end = start.checked_add(span_len)?;
            unprintable.push((start, end));
            prev = end;
        }

        let mut extra_text = String::new();
        let typst = read_nul_pairs(&mut input, &mut extra_text)?;
        let eqn = read_nul_pairs(&mut input, &mut extra_text)?;
        let starmath = read_nul_pairs(&mut input, &mut extra_text)?;
        if !input.is_empty() {
            return None;
        }
        Some(Box::new(Self {
            text,
            symbols,
            chars,
            variant_chars,
            variants,
            negations,
            accents,
            delimiters,
            sized,
            unprintable,
            extra_text,
            typst,
            eqn,
            starmath,
        }))
    }

    fn text(&self, (start, end): Span) -> &str {
        self.text
            .get(usize::from(start)..usize::from(end))
            .unwrap_or_default()
    }

    fn extra(&self, (start, end): Span) -> &str {
        self.extra_text
            .get(usize::from(start)..usize::from(end))
            .unwrap_or_default()
    }

    fn find(&self, rows: &[(Span, Span)], name: &str) -> Option<Span> {
        let index = rows
            .binary_search_by(|&(key, _)| self.text(key).cmp(name))
            .ok()?;
        rows.get(index).map(|&(_, value)| value)
    }

    fn find_extra(&self, rows: &[(Span, Span)], name: &str) -> Option<&str> {
        let index = rows
            .binary_search_by(|&(key, _)| self.extra(key).cmp(name))
            .ok()?;
        rows.get(index).map(|&(_, value)| self.extra(value))
    }

    fn contains(&self, rows: &[Span], name: &str) -> bool {
        rows.binary_search_by(|&key| self.text(key).cmp(name))
            .is_ok()
    }
}

fn read_usize(input: &mut &[u8]) -> Option<usize> {
    usize::try_from(read_varint(input)?).ok()
}

fn read_varint(input: &mut &[u8]) -> Option<u32> {
    let mut value = 0u32;
    let mut shift = 0u32;
    loop {
        let (&byte, rest) = input.split_first()?;
        *input = rest;
        value |= u32::from(byte & 0x7F).checked_shl(shift)?;
        if byte & 0x80 == 0 {
            return Some(value);
        }
        shift += 7;
        if shift >= 32 {
            return None;
        }
    }
}

fn read_zigzag(input: &mut &[u8]) -> Option<i64> {
    let zz = u64::from(read_varint(input)?);
    let mag = (zz >> 1) as i64;
    Some(if zz & 1 == 0 { mag } else { -(mag + 1) })
}

fn read_spans_col(input: &mut &[u8]) -> Option<Vec<Span>> {
    let count = read_usize(input)?;
    let (lo, rest) = input.split_at_checked(count)?;
    let (hi, rest) = rest.split_at_checked(count)?;
    *input = rest;
    let mut out = Vec::with_capacity(count);
    for (&l, &h) in lo.iter().zip(hi) {
        let start = u16::from_le_bytes([l, h]);
        let len = u16::try_from(read_varint(input)?).ok()?;
        let end = start.checked_add(len)?;
        out.push((start, end));
    }
    Some(out)
}

fn read_span_pairs_col(input: &mut &[u8]) -> Option<Vec<(Span, Span)>> {
    let firsts = read_spans_col(input)?;
    let seconds = read_spans_col(input)?;
    if firsts.len() != seconds.len() {
        return None;
    }
    Some(firsts.into_iter().zip(seconds).collect())
}

fn read_nul_str<'a>(input: &mut &'a [u8]) -> Option<&'a str> {
    let pos = input.iter().position(|&b| b == 0)?;
    let (head, tail) = input.split_at(pos);
    *input = tail.get(1..)?;
    std::str::from_utf8(head).ok()
}

fn read_nul_pairs(input: &mut &[u8], pool: &mut String) -> Option<Vec<(Span, Span)>> {
    let count = read_usize(input)?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let k = read_nul_str(input)?;
        let ks = u16::try_from(pool.len()).ok()?;
        pool.push_str(k);
        let ke = u16::try_from(pool.len()).ok()?;
        let v = read_nul_str(input)?;
        let vs = u16::try_from(pool.len()).ok()?;
        pool.push_str(v);
        let ve = u16::try_from(pool.len()).ok()?;
        out.push(((ks, ke), (vs, ve)));
    }
    Some(out)
}

fn class(tag: u8) -> Option<Class> {
    Class::ALL.get(usize::from(tag)).copied()
}

#[cfg(test)]
#[path = "../data/symbols.rs"]
mod original;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_table_preserves_each_lookup() {
        let table = table();
        assert_eq!(table.text, original::SYMBOL_TEXT);
        assert_eq!(table.symbols, original::SYMBOLS);
        assert_eq!(table.chars, original::CHARS);
        assert_eq!(table.variant_chars, original::VARIANT_CHARS);
        assert_eq!(table.variants, original::VARIANTS);
        assert_eq!(table.negations, original::NEGATIONS);
        assert_eq!(table.accents, original::ACCENT_SYMBOLS);
        assert_eq!(table.delimiters, original::DELIMITERS);
        assert_eq!(table.sized, original::SIZED);
        for (name, class, mathml, _) in symbols() {
            assert_eq!(symbol(name), Some((class, mathml)), "{name}");
        }
        for (c, class) in original::CHARS {
            assert_eq!(char_class(c), Some(class), "{c}");
        }
        for (key, (start, end)) in original::VARIANTS {
            assert_eq!(
                variant_chars(table.text(key)),
                &original::VARIANT_CHARS[usize::from(start)..usize::from(end)]
            );
        }
        for (key, value) in original::NEGATIONS {
            assert_eq!(negation(table.text(key)), Some(table.text(value)));
        }
        for key in original::ACCENT_SYMBOLS {
            assert!(is_accent_symbol(table.text(key)));
        }
        for key in original::DELIMITERS {
            assert!(is_delimiter(table.text(key)));
        }
        for key in original::SIZED {
            assert!(is_sized_delimiter(table.text(key)));
        }
        assert_eq!(symbol("\0"), None);
        assert_eq!(char_class('\0'), None);
        assert_eq!(negation("\0"), None);
        assert!(variant_chars("\0").is_empty());
        assert!(!is_accent_symbol("\0"));
        assert!(!is_delimiter("\0"));
        assert!(!is_sized_delimiter("\0"));
    }

    use original::{ACCENT_SYMBOLS, DELIMITERS, NEGATIONS, SIZED, SYMBOL_TEXT, SYMBOLS, VARIANTS};

    fn text(span: Span) -> &'static str {
        table().text(span)
    }

    fn feed_bytes(fp: &mut u64, bytes: &[u8]) {
        for &b in bytes {
            *fp = (*fp ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
        *fp = (*fp ^ 0xFF).wrapping_mul(0x0100_0000_01b3);
    }

    #[test]
    fn packed_tables_match_pre_pack_fingerprints() {
        let mut fp = 0xcbf2_9ce4_8422_2325_u64;
        for &(name, cls, mathml, inl) in &SYMBOLS {
            let n = SYMBOL_TEXT
                .get(usize::from(name.0)..usize::from(name.1))
                .expect("span");
            let m = SYMBOL_TEXT
                .get(usize::from(mathml.0)..usize::from(mathml.1))
                .expect("span");
            let i = SYMBOL_TEXT
                .get(usize::from(inl.0)..usize::from(inl.1))
                .expect("span");
            assert_eq!(symbol(n), Some((cls, m)));
            feed_bytes(&mut fp, n.as_bytes());
            feed_bytes(&mut fp, m.as_bytes());
            feed_bytes(&mut fp, i.as_bytes());
        }
        assert_eq!(fp, 0x9985_48cd_156e_c7b3);

        assert!(VARIANTS.windows(2).all(|w| text(w[0].0) < text(w[1].0)));
        let mut fp = 0xcbf2_9ce4_8422_2325_u64;
        for &(name, range) in &VARIANTS {
            let n = SYMBOL_TEXT
                .get(usize::from(name.0)..usize::from(name.1))
                .expect("span");
            let pairs = variant_chars(n);
            assert_eq!(pairs.len(), usize::from(range.1 - range.0));
            assert!(pairs.windows(2).all(|w| w[0].0 < w[1].0));
            feed_bytes(&mut fp, n.as_bytes());
            feed_bytes(&mut fp, &(pairs.len() as u32).to_le_bytes());
            for &(a, b) in pairs {
                feed_bytes(&mut fp, &u32::from(a).to_le_bytes());
                feed_bytes(&mut fp, &u32::from(b).to_le_bytes());
            }
        }
        assert_eq!(fp, 0xd136_3427_080d_8071);
        assert!(variant_chars("unknown").is_empty());

        assert!(NEGATIONS.windows(2).all(|w| text(w[0].0) < text(w[1].0)));
        let mut fp = 0xcbf2_9ce4_8422_2325_u64;
        for &(k, v) in &NEGATIONS {
            let ks = SYMBOL_TEXT
                .get(usize::from(k.0)..usize::from(k.1))
                .expect("span");
            let vs = SYMBOL_TEXT
                .get(usize::from(v.0)..usize::from(v.1))
                .expect("span");
            assert_eq!(negation(ks), Some(vs));
            feed_bytes(&mut fp, ks.as_bytes());
            feed_bytes(&mut fp, vs.as_bytes());
        }
        assert_eq!(fp, 0x3d92_f2a9_5022_4ccd);
        assert_eq!(negation("unknown"), None);

        let check_list = |table: &[Span], lookup: fn(&str) -> bool, expected: u64| {
            assert!(table.windows(2).all(|w| text(w[0]) < text(w[1])));
            let mut fp = 0xcbf2_9ce4_8422_2325_u64;
            for &sp in table {
                let s = SYMBOL_TEXT
                    .get(usize::from(sp.0)..usize::from(sp.1))
                    .expect("span");
                assert!(lookup(s), "{s}");
                feed_bytes(&mut fp, s.as_bytes());
            }
            assert_eq!(fp, expected);
            assert!(!lookup(""));
            assert!(!lookup("not-in-table"));
        };
        check_list(&ACCENT_SYMBOLS, is_accent_symbol, 0x2894_87ca_ec15_bf81);
        check_list(&DELIMITERS, is_delimiter, 0x8fcb_7c0d_c23a_db57);
        check_list(&SIZED, is_sized_delimiter, 0x8fcb_7c0d_c23a_db57);
    }
}

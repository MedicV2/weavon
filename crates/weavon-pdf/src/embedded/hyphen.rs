//! Language-aware Liang/Knuth pattern hyphenation for the embedded PDF engine.
//!
//! The pattern table ([`PATTERNS`]) stores 11 audited, strictly permissive
//! languages from `hyphenation/tex-hyphen` (MIT, BSD-3-Clause, or Kuiken/Knuth
//! all-permissive notice), front-coded and zlib-compressed independently so
//! each language decompresses lazily on first use.

use std::io::Read as _;
use std::sync::OnceLock;

use flate2::read::ZlibDecoder;

/// The indexed compressed pattern archive built by
/// `crates/weavon-pdf/tools/build_hyphen_patterns.py`.
const PATTERNS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/patterns.bin"));

/// The magic prefix of [`PATTERNS`].
const MAGIC: &[u8; 4] = b"WVHY";

/// Minimum core alphabetic character count before automatic hyphenation runs.
const MIN_WORD_CHARS: usize = 5;

/// Maximum core alphabetic character count for automatic hyphenation (guards
/// against adversarial megabyte tokens).
const MAX_WORD_CHARS: usize = 128;

/// How the embedded PDF engine inserts discretionary hyphens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Hyphens {
    /// Disable automatic hyphenation and soft-hyphen breaks.
    None,
    /// Break only at explicit soft hyphens (`U+00AD`).
    Manual,
    /// Automatic language-aware Liang/Knuth hyphenation plus soft hyphens.
    #[default]
    Auto,
}

impl Hyphens {
    /// Parses a CSS `hyphens` value (`none`, `manual`, `auto`) or a boolean
    /// metadata value (`true`, `false`, `yes`, `no`, `on`, `off`).
    pub(super) fn parse(value: &str) -> Option<Self> {
        weavon_ast::match_name! { value.trim().to_ascii_lowercase().as_str(),
            "none" | "false" | "no" | "off" | "0" => Some(Self::None),
            "manual" => Some(Self::Manual),
            "auto" | "true" | "yes" | "on" | "1" => Some(Self::Auto),
            _ => None,
        }
    }
}

/// Supported hyphenation languages with verified permissive pattern data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum HyphenLang {
    /// American English (`en-US`, default for `en`).
    EnUs = 0,
    /// British English (`en-GB`, `en-AU`, `en-NZ`, `en-IE`, `en-ZA`, `en-IN`).
    EnGb = 1,
    /// German reformed orthography (`de`, `de-DE`, `de-AT`, `de-CH`).
    De = 2,
    /// French (`fr`, `fr-FR`, `fr-CA`, `fr-BE`, `fr-CH`).
    Fr = 3,
    /// Spanish (`es`, `es-ES`, `es-MX`, ...).
    Es = 4,
    /// Italian (`it`, `it-IT`, ...).
    It = 5,
    /// Portuguese (`pt`, `pt-BR`, `pt-PT`).
    Pt = 6,
    /// Dutch (`nl`, `nl-NL`, `nl-BE`).
    Nl = 7,
    /// Polish (`pl`, `pl-PL`).
    Pl = 8,
    /// Danish (`da`, `da-DK`).
    Da = 9,
    /// Latin (`la`).
    La = 10,
}

impl HyphenLang {
    const COUNT: usize = 11;

    /// Returns the archive key of this language in [`PATTERNS`].
    const fn code(self) -> &'static str {
        match self {
            Self::EnUs => "en-us",
            Self::EnGb => "en-gb",
            Self::De => "de",
            Self::Fr => "fr",
            Self::Es => "es",
            Self::It => "it",
            Self::Pt => "pt",
            Self::Nl => "nl",
            Self::Pl => "pl",
            Self::Da => "da",
            Self::La => "la",
        }
    }

    /// Maps a BCP-47 language tag (such as `en`, `en-US`, `en_GB`, `de-DE`,
    /// `fr-CA`) to a supported hyphenation table, or `None` if unsupported.
    pub(super) fn from_bcp47(tag: &str) -> Option<Self> {
        let normalized = tag.trim().to_ascii_lowercase().replace('_', "-");
        let mut parts = normalized.split('-').filter(|p| !p.is_empty());
        let primary = parts.next()?;
        weavon_ast::match_name! { primary,
            "en" => {
                for subtag in parts {
                    if weavon_ast::is_name!(subtag, "gb" | "uk" | "au" | "nz" | "ie" | "za" | "in") {
                        return Some(Self::EnGb);
                    }
                    if matches!(subtag, "us" | "ca") {
                        return Some(Self::EnUs);
                    }
                }
                Some(Self::EnUs)
            },
            "de" => Some(Self::De),
            "fr" => Some(Self::Fr),
            "es" => Some(Self::Es),
            "it" => Some(Self::It),
            "pt" => Some(Self::Pt),
            "nl" => Some(Self::Nl),
            "pl" => Some(Self::Pl),
            "da" => Some(Self::Da),
            "la" => Some(Self::La),
            _ => None,
        }
    }
}

/// One node in the compact flat Liang pattern trie.
#[derive(Clone, Copy, Debug, Default)]
struct TrieNode {
    edges_start: u32,
    edges_len: u16,
    values_start: u32,
    values_len: u16,
}

/// Decompressed Liang/Knuth hyphenation automaton for one language.
pub(super) struct HyphenTable {
    nodes: Vec<TrieNode>,
    edges: Vec<(char, u32)>,
    values: Vec<(u8, u8)>,
    exceptions: Vec<(String, Vec<u8>)>,
    left_min: usize,
    right_min: usize,
}

/// Per-language lazy cache of decompressed tables.
static TABLES: [OnceLock<Option<HyphenTable>>; HyphenLang::COUNT] =
    [const { OnceLock::new() }; HyphenLang::COUNT];

/// Returns the cached hyphenation table for `lang`, decompressing it on first use.
pub(super) fn table(lang: HyphenLang) -> Option<&'static HyphenTable> {
    TABLES[lang as usize]
        .get_or_init(|| load_table(lang.code()))
        .as_ref()
}

/// Strips soft hyphens (`U+00AD`) from `text` and returns the clean string
/// along with the byte offsets in the clean string where soft hyphens occurred.
pub(super) fn strip_soft_hyphens(text: &str) -> (String, Vec<usize>) {
    if !text.contains('\u{00AD}') {
        return (text.to_owned(), Vec::new());
    }
    let mut clean = String::with_capacity(text.len());
    let mut offsets = Vec::new();
    for ch in text.chars() {
        if ch == '\u{00AD}' {
            let pos = clean.len();
            if pos > 0 && offsets.last().copied() != Some(pos) {
                offsets.push(pos);
            }
        } else {
            clean.push(ch);
        }
    }
    while offsets.last().copied() == Some(clean.len()) {
        offsets.pop();
    }
    (clean, offsets)
}

/// Computes discretionary hyphenation byte offsets for a single clean word
/// token (with `U+00AD` already stripped and any explicit soft-hyphen offsets
/// supplied in `soft_offsets`).
///
/// Returns sorted, unique byte offsets into `word` where a discretionary `-`
/// may be inserted on a line break.
pub(super) fn opportunities(
    word: &str,
    soft_offsets: &[usize],
    lang: Option<HyphenLang>,
    mode: Hyphens,
) -> Vec<usize> {
    match mode {
        Hyphens::None => Vec::new(),
        Hyphens::Manual => soft_offsets
            .iter()
            .copied()
            .filter(|&o| o > 0 && o < word.len() && word.is_char_boundary(o))
            .collect(),
        Hyphens::Auto => {
            if !soft_offsets.is_empty() {
                return soft_offsets
                    .iter()
                    .copied()
                    .filter(|&o| o > 0 && o < word.len() && word.is_char_boundary(o))
                    .collect();
            }
            let Some(lang) = lang else {
                return Vec::new();
            };
            let Some(tbl) = table(lang) else {
                return Vec::new();
            };
            tbl.hyphenate_token(word)
        }
    }
}

impl HyphenTable {
    /// Returns byte offsets inside `token` (which may have leading or trailing
    /// punctuation) where automatic hyphenation is permitted.
    fn hyphenate_token(&self, token: &str) -> Vec<usize> {
        // Quick rejection of URLs, emails, paths, identifiers, and digits.
        if token.contains(['@', '/', '\\', '_', ':'])
            || token.contains("www.")
            || token.chars().any(char::is_numeric)
        {
            return Vec::new();
        }
        // Trim leading/trailing non-alphabetic punctuation (quotes, parens, commas).
        let Some(core_start) = token.find(char::is_alphabetic) else {
            return Vec::new();
        };
        let Some(last_alpha_offset) = token.rfind(char::is_alphabetic) else {
            return Vec::new();
        };
        let last_ch_len = token
            .get(last_alpha_offset..)
            .and_then(|s| s.chars().next())
            .map_or(0, char::len_utf8);
        let core_end = last_alpha_offset + last_ch_len;
        let Some(core) = token.get(core_start..core_end) else {
            return Vec::new();
        };

        // Core must be strictly alphabetic (no internal hyphens, apostrophes,
        // dots, or symbols; compound hyphenated words already break at `-`).
        let mut char_starts: Vec<usize> = Vec::with_capacity(core.len() + 1);
        let mut lowered: Vec<char> = Vec::with_capacity(core.len() + 2);
        let mut has_lowercase = false;
        lowered.push('.');
        for (offset, ch) in core.char_indices() {
            if !ch.is_alphabetic() {
                return Vec::new();
            }
            if ch.is_lowercase() {
                has_lowercase = true;
            }
            let mut lc = ch.to_lowercase();
            let Some(first) = lc.next() else {
                return Vec::new();
            };
            // Skip words whose case folding changes character count (e.g. U+0130).
            if lc.next().is_some() {
                return Vec::new();
            }
            char_starts.push(core_start + offset);
            lowered.push(first);
        }
        let word_len = char_starts.len();
        let left_min = self.left_min.max(2);
        let right_min = self.right_min.max(2);
        if !has_lowercase
            || word_len < MIN_WORD_CHARS.max(left_min + right_min)
            || word_len > MAX_WORD_CHARS
        {
            return Vec::new();
        }
        lowered.push('.');

        // Check explicit hyphenation exception dictionary first.
        let lower_word: String = lowered
            .get(1..=word_len)
            .unwrap_or_default()
            .iter()
            .collect();
        if let Ok(idx) = self
            .exceptions
            .binary_search_by(|(k, _)| k.as_str().cmp(lower_word.as_str()))
            && let Some((_, positions)) = self.exceptions.get(idx)
        {
            return positions
                .iter()
                .filter_map(|&pos| {
                    let k = usize::from(pos);
                    (k >= left_min && word_len.saturating_sub(k) >= right_min)
                        .then(|| char_starts.get(k).copied())
                        .flatten()
                })
                .collect();
        }

        // Standard Liang algorithm over `.word.`.
        let mut levels = vec![0u8; lowered.len() + 1];
        for start in 0..lowered.len() {
            let mut node_idx = 0usize;
            for &ch in lowered.get(start..).unwrap_or_default() {
                let Some(node) = self.nodes.get(node_idx) else {
                    break;
                };
                let e_start = node.edges_start as usize;
                let e_end = e_start + usize::from(node.edges_len);
                let Some(slice) = self.edges.get(e_start..e_end) else {
                    break;
                };
                let Ok(found) = slice.binary_search_by_key(&ch, |&(edge_ch, _)| edge_ch) else {
                    break;
                };
                node_idx = slice.get(found).map_or(0, |e| e.1 as usize);
                let Some(next_node) = self.nodes.get(node_idx) else {
                    break;
                };
                let v_start = next_node.values_start as usize;
                let v_end = v_start + usize::from(next_node.values_len);
                for &(rel_pos, level) in self.values.get(v_start..v_end).unwrap_or_default() {
                    let target = start + usize::from(rel_pos);
                    if let Some(slot) = levels.get_mut(target)
                        && level > *slot
                    {
                        *slot = level;
                    }
                }
            }
        }

        let mut breaks = Vec::new();
        let max_k = word_len.saturating_sub(right_min);
        for k in left_min..=max_k {
            // `lowered` has a leading '.', so break before char `k` is index `k + 1`.
            if levels.get(k + 1).is_some_and(|&lvl| lvl % 2 == 1)
                && let Some(&byte_offset) = char_starts.get(k)
            {
                breaks.push(byte_offset);
            }
        }
        breaks
    }
}

/// Builder node used transiently while constructing the flat trie.
#[derive(Default)]
struct BuildNode {
    children: Vec<(char, usize)>,
    values: Vec<(u8, u8)>,
}

/// Shared decompressed solid buffer for version-2 pattern archives.
static SOLID_RAW: OnceLock<Option<Vec<u8>>> = OnceLock::new();

/// Decodes one language entry from [`PATTERNS`] and compiles its trie.
fn load_table(code: &str) -> Option<HyphenTable> {
    if PATTERNS.len() < 8 || &PATTERNS[..4] != MAGIC || !matches!(PATTERNS[4], 1..=3) {
        return None;
    }
    let version = PATTERNS[4];
    let count = usize::from(PATTERNS[5]);
    let header_end = 8usize.checked_add(count.checked_mul(20)?)?;
    if PATTERNS.len() < header_end {
        return None;
    }

    let mut entry = None;
    for i in 0..count {
        let base = 8 + i * 20;
        let id_bytes = &PATTERNS[base..base + 8];
        let id_end = id_bytes.iter().position(|&b| b == 0).unwrap_or(8);
        let id = std::str::from_utf8(&id_bytes[..id_end]).ok()?;
        if id == code {
            let left_min = usize::from(PATTERNS[base + 8]);
            let right_min = usize::from(PATTERNS[base + 9]);
            let offset = u32::from_le_bytes([
                PATTERNS[base + 12],
                PATTERNS[base + 13],
                PATTERNS[base + 14],
                PATTERNS[base + 15],
            ]) as usize;
            let len = u32::from_le_bytes([
                PATTERNS[base + 16],
                PATTERNS[base + 17],
                PATTERNS[base + 18],
                PATTERNS[base + 19],
            ]) as usize;
            entry = Some((left_min, right_min, offset, len));
            break;
        }
    }
    let (left_min, right_min, offset, len) = entry?;
    let end = offset.checked_add(len)?;
    let owned_raw;
    let raw: &[u8] = if version == 3 {
        let solid = SOLID_RAW
            .get_or_init(|| {
                weavon_core::decompress_bwt(PATTERNS.get(header_end..).unwrap_or_default())
            })
            .as_ref()?;
        solid.get(offset..end)?
    } else if version == 2 {
        let solid = SOLID_RAW
            .get_or_init(|| {
                let mut decoder = ZlibDecoder::new(PATTERNS.get(header_end..).unwrap_or_default());
                let mut buf = Vec::new();
                decoder.read_to_end(&mut buf).ok()?;
                Some(buf)
            })
            .as_ref()?;
        solid.get(offset..end)?
    } else {
        let compressed = PATTERNS.get(offset..end)?;
        let mut decoder = ZlibDecoder::new(compressed);
        let mut buf = Vec::new();
        decoder.read_to_end(&mut buf).ok()?;
        owned_raw = buf;
        &owned_raw
    };

    let mut builder: Vec<BuildNode> = vec![BuildNode::default()];
    let mut prev: Vec<u8> = Vec::new();
    let mut pos = 0usize;

    // Decode front-coded patterns until 255 sentinel.
    while let Some(&lcp) = raw.get(pos) {
        pos += 1;
        if lcp == 255 {
            break;
        }
        let lcp = usize::from(lcp);
        if lcp > prev.len() {
            return None;
        }
        let rest = raw.get(pos..)?;
        let nul = rest.iter().position(|&b| b == 0)?;
        prev.truncate(lcp);
        prev.extend_from_slice(rest.get(..nul)?);
        pos += nul + 1;
        let pat = std::str::from_utf8(&prev).ok()?;
        insert_pattern(&mut builder, pat);
    }

    // Decode null-terminated hyphenation exceptions.
    let mut exceptions: Vec<(String, Vec<u8>)> = Vec::new();
    while let Some(rest) = raw.get(pos..).filter(|r| !r.is_empty()) {
        let nul = rest.iter().position(|&b| b == 0)?;
        let exc = std::str::from_utf8(rest.get(..nul)?).ok()?;
        pos += nul + 1;
        let mut word = String::with_capacity(exc.len());
        let mut breaks = Vec::new();
        let mut char_idx = 0usize;
        for ch in exc.chars() {
            if ch == '-' {
                if let Ok(idx) = u8::try_from(char_idx) {
                    breaks.push(idx);
                }
            } else {
                for lc in ch.to_lowercase() {
                    word.push(lc);
                    char_idx += 1;
                }
            }
        }
        if !word.is_empty() {
            exceptions.push((word, breaks));
        }
    }
    weavon_ast::sort::SortCold::sort_cold_by(exceptions.as_mut_slice(), |a, b| a.0.cmp(&b.0));
    exceptions.dedup_by(|later, earlier| {
        if later.0 == earlier.0 {
            earlier.1 = std::mem::take(&mut later.1);
            true
        } else {
            false
        }
    });

    // Flatten the builder trie into contiguous sorted arrays.
    let mut nodes = Vec::with_capacity(builder.len());
    let mut edges = Vec::new();
    let mut values = Vec::new();
    for mut node in builder {
        weavon_ast::sort::SortCold::sort_cold_by_key(node.children.as_mut_slice(), |&(ch, _)| ch);
        let edges_start = u32::try_from(edges.len()).ok()?;
        let edges_len = u16::try_from(node.children.len()).ok()?;
        for (ch, target) in node.children {
            edges.push((ch, u32::try_from(target).ok()?));
        }
        let values_start = u32::try_from(values.len()).ok()?;
        let values_len = u16::try_from(node.values.len()).ok()?;
        values.extend(node.values);
        nodes.push(TrieNode {
            edges_start,
            edges_len,
            values_start,
            values_len,
        });
    }

    Some(HyphenTable {
        nodes,
        edges,
        values,
        exceptions,
        left_min,
        right_min,
    })
}

/// Inserts a single TeX Liang pattern (e.g. `4m1p`, `.hy3ph`) into `nodes`.
fn insert_pattern(nodes: &mut Vec<BuildNode>, pat: &str) {
    let mut node_idx = 0usize;
    let mut char_pos = 0usize;
    let mut pending: Vec<(u8, u8)> = Vec::new();

    for ch in pat.chars() {
        if let Some(digit) = ch.to_digit(10) {
            if let (Ok(pos), Ok(val)) = (u8::try_from(char_pos), u8::try_from(digit))
                && val > 0
            {
                pending.push((pos, val));
            }
            continue;
        }
        let next = if let Some(&(_, child)) = nodes
            .get(node_idx)
            .and_then(|n| n.children.iter().find(|&&(edge_ch, _)| edge_ch == ch))
        {
            child
        } else {
            let child = nodes.len();
            nodes.push(BuildNode::default());
            if let Some(node) = nodes.get_mut(node_idx) {
                node.children.push((ch, child));
            }
            child
        };
        node_idx = next;
        char_pos += 1;
    }

    if !pending.is_empty()
        && let Some(node) = nodes.get_mut(node_idx)
    {
        node.values.extend(pending);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hyphenated(word: &str, lang: HyphenLang) -> String {
        let (clean, soft) = strip_soft_hyphens(word);
        let breaks = opportunities(&clean, &soft, Some(lang), Hyphens::Auto);
        let mut out = String::new();
        let mut prev = 0;
        for b in breaks {
            out.push_str(&clean[prev..b]);
            out.push('-');
            prev = b;
        }
        out.push_str(&clean[prev..]);
        out
    }

    #[test]
    fn maps_bcp47_tags_to_supported_languages() {
        assert_eq!(HyphenLang::from_bcp47("en"), Some(HyphenLang::EnUs));
        assert_eq!(HyphenLang::from_bcp47("en-US"), Some(HyphenLang::EnUs));
        assert_eq!(HyphenLang::from_bcp47("en_GB"), Some(HyphenLang::EnGb));
        assert_eq!(HyphenLang::from_bcp47("en-AU"), Some(HyphenLang::EnGb));
        assert_eq!(HyphenLang::from_bcp47("de-DE"), Some(HyphenLang::De));
        assert_eq!(HyphenLang::from_bcp47("fr-CA"), Some(HyphenLang::Fr));
        assert_eq!(HyphenLang::from_bcp47("es-MX"), Some(HyphenLang::Es));
        assert_eq!(HyphenLang::from_bcp47("it"), Some(HyphenLang::It));
        assert_eq!(HyphenLang::from_bcp47("pt-BR"), Some(HyphenLang::Pt));
        assert_eq!(HyphenLang::from_bcp47("nl-BE"), Some(HyphenLang::Nl));
        assert_eq!(HyphenLang::from_bcp47("pl"), Some(HyphenLang::Pl));
        assert_eq!(HyphenLang::from_bcp47("da"), Some(HyphenLang::Da));
        assert_eq!(HyphenLang::from_bcp47("la"), Some(HyphenLang::La));
        assert_eq!(HyphenLang::from_bcp47("ja"), None);
    }

    #[test]
    fn hyphenates_english_german_french_and_spanish_words() {
        assert_eq!(hyphenated("hyphenation", HyphenLang::EnUs), "hy-phen-ation");
        assert_eq!(hyphenated("algorithm", HyphenLang::EnUs), "al-go-rithm");
        assert_eq!(hyphenated("typography", HyphenLang::EnUs), "ty-pog-ra-phy");
        assert_eq!(
            hyphenated("\u{201C}typography,\u{201D}", HyphenLang::EnUs),
            "\u{201C}ty-pog-ra-phy,\u{201D}"
        );
        // Exception dictionary check (`as-so-ciate` is in hyph-en-us.hyp.txt).
        assert_eq!(hyphenated("associate", HyphenLang::EnUs), "as-so-ciate");
        // German compound word.
        assert_eq!(
            hyphenated("Wahrscheinlichkeit", HyphenLang::De),
            "Wahr-schein-lich-keit"
        );
        // French word.
        assert_eq!(hyphenated("typographie", HyphenLang::Fr), "ty-po-gra-phie");
        // Spanish word with accent.
        assert_eq!(
            hyphenated("tipograf\u{00ED}a", HyphenLang::Es),
            "ti-po-gra-f\u{00ED}a"
        );
    }

    #[test]
    fn skips_short_words_acronyms_urls_emails_and_respects_modes() {
        assert_eq!(hyphenated("word", HyphenLang::EnUs), "word");
        assert_eq!(hyphenated("UNESCO", HyphenLang::EnUs), "UNESCO");
        assert_eq!(
            hyphenated("https://example.org/typography", HyphenLang::EnUs),
            "https://example.org/typography"
        );
        assert_eq!(
            hyphenated("alice@typography.org", HyphenLang::EnUs),
            "alice@typography.org"
        );
        assert_eq!(
            hyphenated("snake_case_name", HyphenLang::EnUs),
            "snake_case_name"
        );
        assert_eq!(hyphenated("version2026", HyphenLang::EnUs), "version2026");

        // Soft hyphen handling across None / Manual / Auto.
        let (clean, soft) = strip_soft_hyphens("super\u{00AD}nova");
        assert_eq!(clean, "supernova");
        assert_eq!(soft, vec![5]);
        assert!(opportunities(&clean, &soft, Some(HyphenLang::EnUs), Hyphens::None).is_empty());
        assert_eq!(
            opportunities(&clean, &soft, Some(HyphenLang::EnUs), Hyphens::Manual),
            vec![5]
        );
        // Explicit soft hyphen takes precedence over auto patterns on that word.
        assert_eq!(
            opportunities(&clean, &soft, Some(HyphenLang::EnUs), Hyphens::Auto),
            vec![5]
        );
        // Manual mode never auto-hyphenates words without soft hyphens.
        assert!(
            opportunities("typography", &[], Some(HyphenLang::EnUs), Hyphens::Manual).is_empty()
        );
    }

    #[test]
    fn all_eleven_language_tables_load_cleanly() {
        for lang in [
            HyphenLang::EnUs,
            HyphenLang::EnGb,
            HyphenLang::De,
            HyphenLang::Fr,
            HyphenLang::Es,
            HyphenLang::It,
            HyphenLang::Pt,
            HyphenLang::Nl,
            HyphenLang::Pl,
            HyphenLang::Da,
            HyphenLang::La,
        ] {
            let tbl = table(lang);
            assert!(tbl.is_some(), "failed to load {lang:?}");
        }
    }
}

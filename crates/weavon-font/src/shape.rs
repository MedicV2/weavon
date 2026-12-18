//! Font fallback and minimal shaping: character mapping, Arabic joining,
//! lam-alef ligatures and kerning.

use std::ops::Range;
use std::sync::Arc;
use weavon_ast::slicing::SliceExt as _;

use crate::face::{Face, GlyphId};
use crate::facedata::FaceData;
use crate::fallback::{
    grapheme_clusters, is_extended_pictographic, is_ignorable_char, is_preserved_variation_or_tag,
    resolve_cluster_in_faces,
};
use crate::nfc::nfc_clusters;
use crate::otl;
use crate::text::{Direction, needs_complex_shaper};

/// An ordered list of fonts. A character uses the first font that has it.
#[derive(Clone, Debug, Default)]
pub struct FontStack {
    /// The fonts in fallback order.
    pub faces: Vec<Arc<FaceData>>,
}

impl FontStack {
    /// Returns an empty stack.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a font at the end of the fallback chain.
    pub fn push(&mut self, face: Arc<FaceData>) {
        self.faces.push(face);
    }

    /// Returns the index of the first font that maps `c`, and its glyph.
    pub fn resolve_char(&self, c: char) -> Option<(usize, GlyphId)> {
        self.faces
            .iter()
            .enumerate()
            .find_map(|(i, f)| f.face().glyph(c).map(|g| (i, g)))
    }

    /// Returns the index of the first font that covers every visible
    /// (non-ignorable) code point of the grapheme cluster `cluster`.
    pub fn resolve_cluster(&self, cluster: &str) -> Option<usize> {
        resolve_cluster_in_faces(self.faces.iter(), cluster)
    }
}

/// One positioned glyph of a shaped run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShapedGlyph {
    /// The index of the font in the [`FontStack`].
    pub face: usize,
    /// The glyph in that font.
    pub glyph: GlyphId,
    /// The byte range of the source text of the glyph in the run.
    pub cluster: Range<usize>,
    /// The advance width in font units of that font.
    pub advance: u16,
    /// The kerning in font units between this glyph and the next glyph in
    /// visual order (negative moves the next glyph closer).
    pub kern: i16,
    /// `true` when an RTL paired bracket or symbol was mirrored to its
    /// `Bidi_Mirroring_Glyph` while [`ShapedGlyph::cluster`] keeps the
    /// logical character.
    pub mirrored: bool,
}

/// Returns the Unicode `Bidi_Mirroring_Glyph` for common paired brackets,
/// parentheses, guillemets, and directional math relations in RTL runs
/// (UAX #9 rule L4).
pub fn mirror_bidi_char(c: char) -> Option<char> {
    Some(match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '\u{00AB}' => '\u{00BB}', // « »
        '\u{00BB}' => '\u{00AB}',
        '\u{2039}' => '\u{203A}', // ‹ ›
        '\u{203A}' => '\u{2039}',
        '\u{2208}' => '\u{220B}', // ∈ ∋
        '\u{220B}' => '\u{2208}',
        '\u{2209}' => '\u{220C}', // ∉ ∌
        '\u{220C}' => '\u{2209}',
        '\u{2264}' => '\u{2265}', // ≤ ≥
        '\u{2265}' => '\u{2264}',
        '\u{226A}' => '\u{226B}', // ≪ ≫
        '\u{226B}' => '\u{226A}',
        '\u{2282}' => '\u{2283}', // ⊂ ⊃
        '\u{2283}' => '\u{2282}',
        '\u{2286}' => '\u{2287}', // ⊆ ⊇
        '\u{2287}' => '\u{2286}',
        '\u{2308}' => '\u{2309}', // ⌈ ⌉
        '\u{2309}' => '\u{2308}',
        '\u{230A}' => '\u{230B}', // ⌊ ⌋
        '\u{230B}' => '\u{230A}',
        '\u{27E8}' => '\u{27E9}', // ⟨ ⟩
        '\u{27E9}' => '\u{27E8}',
        '\u{27EA}' => '\u{27EB}', // ⟪ ⟫
        '\u{27EB}' => '\u{27EA}',
        '\u{FF08}' => '\u{FF09}', // （ ）
        '\u{FF09}' => '\u{FF08}',
        '\u{FF1C}' => '\u{FF1E}', // ＜ ＞
        '\u{FF1E}' => '\u{FF1C}',
        '\u{FF3B}' => '\u{FF3D}', // ［ ］
        '\u{FF3D}' => '\u{FF3B}',
        '\u{FF5B}' => '\u{FF5D}', // ｛ ｝
        '\u{FF5D}' => '\u{FF5B}',
        _ => return None,
    })
}

/// The result of [`shape`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShapedRun {
    /// The direction of the run.
    pub direction: Direction,
    /// The glyphs in visual order (left to right).
    pub glyphs: Vec<ShapedGlyph>,
    /// The characters that no font has, each once. They use `.notdef` of
    /// the first font.
    pub missing_chars: Vec<char>,
    /// The scripts in the run that need a complex shaper, each once.
    pub complex_scripts: Vec<&'static str>,
}

/// The Arabic joining type of a character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Joining {
    /// Non-joining.
    U,
    /// Right-joining: joins only to the previous character.
    R,
    /// Dual-joining.
    D,
    /// Join-causing (tatweel and zero width joiner).
    C,
    /// Transparent (combining marks).
    T,
}

/// The positional form of an Arabic letter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Isol,
    Fina,
    Init,
    Medi,
}

/// Returns the Unicode `Joining_Type` of `c` for the Arabic blocks.
fn joining(c: char) -> Joining {
    use Joining::{C, D, R, T, U};
    match u32::from(c) {
        0x0610..=0x061A
        | 0x064B..=0x065F
        | 0x0670
        | 0x06D6..=0x06DC
        | 0x06DF..=0x06E4
        | 0x06E7..=0x06E8
        | 0x06EA..=0x06ED
        | 0x08D3..=0x08E1
        | 0x08E3..=0x08FF
        | 0x0300..=0x036F
        | 0xFE20..=0xFE2F => T,
        0x0620 | 0x0626 | 0x0628 | 0x062A..=0x062E | 0x0633..=0x063F => D,
        0x0641..=0x0647 | 0x0649..=0x064A | 0x066E..=0x066F | 0x0678..=0x0687 => D,
        0x069A..=0x06B9 | 0x06BB..=0x06BF | 0x06C1..=0x06C2 | 0x06CC | 0x06CE | 0x06D0..=0x06D1 => {
            D
        }
        0x06FA..=0x06FC | 0x06FF | 0x0750..=0x0758 | 0x075C..=0x076A => D,
        0x076D..=0x0770 | 0x0772 | 0x0775..=0x0777 | 0x077A..=0x077F => D,
        0x0622..=0x0625 | 0x0627 | 0x0629 | 0x062F..=0x0632 | 0x0648 => R,
        0x0671..=0x0673 | 0x0675..=0x0677 | 0x0688..=0x0699 | 0x06BA | 0x06C0 => R,
        0x06C3..=0x06CB | 0x06CD | 0x06CF | 0x06D2..=0x06D3 | 0x06D5 => R,
        0x06EE..=0x06EF | 0x0759..=0x075B | 0x076B..=0x076C | 0x0771 => R,
        0x0773..=0x0774 | 0x0778..=0x0779 => R,
        0x0640 | 0x200D => C,
        _ => U,
    }
}

/// Returns true for characters that never have a visible glyph: controls,
/// format characters and variation selectors.
fn ignorable(c: char) -> bool {
    is_ignorable_char(c)
}

/// Arabic Presentation Forms-B and Forms-A (for Persian and Urdu): the base
/// letter, the first form, and the number of forms (isolated, final, initial,
/// medial).
const PRESENTATION_FORMS: &[(u16, u16, u8)] = &[
    (0x0621, 0xFE80, 1),
    (0x0622, 0xFE81, 2),
    (0x0623, 0xFE83, 2),
    (0x0624, 0xFE85, 2),
    (0x0625, 0xFE87, 2),
    (0x0626, 0xFE89, 4),
    (0x0627, 0xFE8D, 2),
    (0x0628, 0xFE8F, 4),
    (0x0629, 0xFE93, 2),
    (0x062A, 0xFE95, 4),
    (0x062B, 0xFE99, 4),
    (0x062C, 0xFE9D, 4),
    (0x062D, 0xFEA1, 4),
    (0x062E, 0xFEA5, 4),
    (0x062F, 0xFEA9, 2),
    (0x0630, 0xFEAB, 2),
    (0x0631, 0xFEAD, 2),
    (0x0632, 0xFEAF, 2),
    (0x0633, 0xFEB1, 4),
    (0x0634, 0xFEB5, 4),
    (0x0635, 0xFEB9, 4),
    (0x0636, 0xFEBD, 4),
    (0x0637, 0xFEC1, 4),
    (0x0638, 0xFEC5, 4),
    (0x0639, 0xFEC9, 4),
    (0x063A, 0xFECD, 4),
    (0x0641, 0xFED1, 4),
    (0x0642, 0xFED5, 4),
    (0x0643, 0xFED9, 4),
    (0x0644, 0xFEDD, 4),
    (0x0645, 0xFEE1, 4),
    (0x0646, 0xFEE5, 4),
    (0x0647, 0xFEE9, 4),
    (0x0648, 0xFEED, 2),
    (0x0649, 0xFEEF, 2),
    (0x064A, 0xFEF1, 4),
    // Arabic Presentation Forms-A (Persian and Urdu letters).
    (0x0671, 0xFB50, 2), // alef wasla
    (0x0679, 0xFB66, 4), // tteh
    (0x067E, 0xFB56, 4), // peh
    (0x0686, 0xFB7A, 4), // tcheh
    (0x0688, 0xFB88, 2), // ddal
    (0x0691, 0xFB8C, 2), // rreh
    (0x0698, 0xFB8A, 2), // jeh
    (0x06A9, 0xFB8E, 4), // keheh
    (0x06AF, 0xFB92, 4), // gaf
    (0x06BA, 0xFB9E, 2), // noon ghunna
    (0x06BE, 0xFBAA, 4), // heh doachashmee
    (0x06C0, 0xFBA4, 2), // heh with yeh above
    (0x06C1, 0xFBA6, 4), // heh goal
    (0x06CC, 0xFBFC, 4), // farsi yeh
    (0x06D2, 0xFBAE, 2), // yeh barree
    (0x06D3, 0xFBB0, 2), // yeh barree with hamza above
];

/// Returns the presentation form of an Arabic letter.
fn presentation_form(c: char, form: Form) -> Option<char> {
    let cp = u16::try_from(u32::from(c)).ok()?;
    let &(_, first, count) = PRESENTATION_FORMS.iter().find(|(b, _, _)| *b == cp)?;
    let index = match (form, count) {
        (_, 1) | (Form::Isol, _) => 0,
        (Form::Fina, _) => 1,
        (Form::Init, 2) => 0,
        (Form::Medi, 2) => 1,
        (Form::Init, _) => 2,
        (Form::Medi, _) => 3,
    };
    char::from_u32(u32::from(first) + index)
}

/// Returns `true` when a non-GSUB face has at least one joined presentation
/// form (or lam-alef ligature) for `c`.
fn has_presentation_joining(face: &Face<'_>, c: char) -> bool {
    if [Form::Fina, Form::Init, Form::Medi].into_iter().any(|f| {
        presentation_form(c, f)
            .and_then(|pf| face.glyph(pf))
            .is_some()
    }) {
        return true;
    }
    if c == '\u{0644}' {
        return ['\u{0622}', '\u{0623}', '\u{0625}', '\u{0627}']
            .into_iter()
            .any(|alef| {
                lam_alef(alef, false).and_then(|g| face.glyph(g)).is_some()
                    || lam_alef(alef, true).and_then(|g| face.glyph(g)).is_some()
            });
    }
    if matches!(c, '\u{0622}' | '\u{0623}' | '\u{0625}' | '\u{0627}') {
        return lam_alef(c, false).and_then(|g| face.glyph(g)).is_some()
            || lam_alef(c, true).and_then(|g| face.glyph(g)).is_some();
    }
    false
}

/// Returns the lam-alef ligature of the presentation forms for `alef`.
/// `joined` is true when the lam joins the previous letter.
fn lam_alef(alef: char, joined: bool) -> Option<char> {
    let base = match alef {
        '\u{0622}' => 0xFEF5,
        '\u{0623}' => 0xFEF7,
        '\u{0625}' => 0xFEF9,
        '\u{0627}' => 0xFEFB,
        _ => return None,
    };
    char::from_u32(base + u32::from(joined))
}

/// Computes the positional form of each character from its effective joining
/// type (logical order).
fn arabic_forms_from_types(types: &[Joining]) -> Vec<Option<Form>> {
    let n = types.len();
    let mut prev = vec![None; n];
    let mut last = None;
    for (i, &t) in types.iter().enumerate() {
        if let Some(slot) = prev.get_mut(i) {
            *slot = last;
        }
        if t != Joining::T {
            last = Some(t);
        }
    }
    let mut next = vec![None; n];
    last = None;
    for (i, &t) in types.iter().enumerate().rev() {
        if let Some(slot) = next.get_mut(i) {
            *slot = last;
        }
        if t != Joining::T {
            last = Some(t);
        }
    }
    types
        .iter()
        .zip(prev.iter().zip(&next))
        .map(|(&t, (&p, &nx))| {
            if !matches!(t, Joining::R | Joining::D) {
                return None;
            }
            let join_prev = matches!(p, Some(Joining::D | Joining::C));
            let join_next =
                t == Joining::D && matches!(nx, Some(Joining::R | Joining::D | Joining::C));
            Some(match (join_prev, join_next) {
                (true, true) => Form::Medi,
                (true, false) => Form::Fina,
                (false, true) => Form::Init,
                (false, false) => Form::Isol,
            })
        })
        .collect()
}

/// A glyph during shaping, in logical order.
struct Item {
    face: usize,
    glyph: GlyphId,
    cluster: Range<usize>,
    ch: char,
    form: Option<Form>,
    ligature_group: usize,
    mirrored: bool,
}

/// Returns the kerning between two glyphs of one face with cached `GPOS`
/// lookups.
fn kern_with(face: &Face<'_>, lookups: &[u16], a: GlyphId, b: GlyphId) -> i16 {
    let gpos = face.opt_table(face.idx.gpos);
    if !lookups.is_empty()
        && let Some(v) = otl::pair_adjust(gpos, lookups, a.0, b.0)
    {
        return v;
    }
    face.kern_table(a, b)
}

/// The Arabic `GSUB` lookups of one face.
struct ArabicLookups {
    isol: Vec<u16>,
    fina: Vec<u16>,
    init: Vec<u16>,
    medi: Vec<u16>,
    rlig: Vec<u16>,
    liga: Vec<u16>,
}

impl ArabicLookups {
    fn new(face: &Face<'_>) -> Self {
        let gsub = face.opt_table(face.idx.gsub);
        let lookups = |feature: &[u8; 4]| otl::feature_lookups(gsub, *feature);
        ArabicLookups {
            isol: lookups(b"isol"),
            fina: lookups(b"fina"),
            init: lookups(b"init"),
            medi: lookups(b"medi"),
            rlig: lookups(b"rlig"),
            liga: lookups(b"liga"),
        }
    }

    fn uses_gsub(&self) -> bool {
        !(self.init.is_empty() && self.medi.is_empty() && self.fina.is_empty())
    }

    fn form(&self, form: Form) -> &[u16] {
        match form {
            Form::Isol => &self.isol,
            Form::Fina => &self.fina,
            Form::Init => &self.init,
            Form::Medi => &self.medi,
        }
    }
}

/// Returns the ligature that starts at the first item of `window`, and the
/// number of items that it replaces. `gsub` is `None` for a face that uses
/// the presentation forms.
fn ligature_at(
    face: &Face<'_>,
    gsub: Option<&ArabicLookups>,
    window: &[Item],
    form: Form,
) -> Option<(GlyphId, usize)> {
    let first = window.first()?;
    let end = window.partition_point(|item| item.ligature_group == first.ligature_group);
    let window = &window[..end];
    match gsub {
        Some(lookups) => {
            let seq: Vec<u16> = window
                .iter()
                .take_while(|x| x.face == first.face && x.form.is_some())
                .map(|x| x.glyph.0)
                .collect();
            let table = face.opt_table(face.idx.gsub);
            otl::ligature_subst(table, &lookups.rlig, &seq)
                .or_else(|| otl::ligature_subst(table, &lookups.liga, &seq))
                .map(|(g, n)| (GlyphId(g), n))
        }
        None => {
            let next = window.get(1).filter(|next| next.face == first.face)?;
            if first.ch != '\u{0644}' {
                return None;
            }
            let joined = matches!(form, Form::Fina | Form::Medi);
            lam_alef(next.ch, joined)
                .and_then(|lig| face.glyph(lig))
                .map(|g| (g, 2))
        }
    }
}

/// Shapes one run of text with one direction.
///
/// The function segments `run` into extended grapheme clusters and resolves
/// each cluster atomically against `stack` so base letters with combining
/// marks, emoji modifier/ZWJ sequences, and variation sequences stay in one
/// font. It then gives Arabic letters their joining forms (`isol`, `init`,
/// `medi`, `fina` from `GSUB`, or Arabic Presentation Forms-B when the font
/// has no `GSUB`), makes the `rlig` and `liga` ligatures of Arabic text
/// (lam-alef), and applies the kerning of each font. `run` is in logical
/// order; the result is in visual order.
pub fn shape(run: &str, stack: &FontStack, dir: Direction) -> ShapedRun {
    let chars = nfc_clusters(run);
    let faces: Vec<Face<'_>> = stack.faces.iter().map(|f| f.face()).collect();
    let Itemized {
        mut items,
        char_to_item,
        missing_chars,
        complex_scripts,
        has_joining,
    } = itemize(run, &chars, &faces, stack, dir);

    // The `GSUB` lookups of each face, read once for the run. A font uses
    // `GSUB` for Arabic only when it has the positional features.
    let arabic: Vec<ArabicLookups> = if has_joining {
        faces.iter().map(ArabicLookups::new).collect()
    } else {
        Vec::new()
    };
    if has_joining {
        apply_arabic_joining(&chars, &char_to_item, &faces, &arabic, &mut items);
    }
    let items = merge_arabic_ligatures(items, &faces, &arabic);
    let mut glyphs = position_glyphs(&items, &faces);
    if dir == Direction::Rtl {
        glyphs.reverse();
        // The kerning of a logical pair now sits on its right glyph; move it
        // to the left glyph of the visual pair.
        let kerns: Vec<i16> = glyphs.iter().map(|g| g.kern).collect();
        for (j, g) in glyphs.iter_mut().enumerate() {
            g.kern = kerns.get(j + 1).copied().unwrap_or(0);
        }
    }
    ShapedRun {
        direction: dir,
        glyphs,
        missing_chars,
        complex_scripts,
    }
}

struct Itemized {
    items: Vec<Item>,
    char_to_item: Vec<Option<usize>>,
    missing_chars: Vec<char>,
    complex_scripts: Vec<&'static str>,
    has_joining: bool,
}

fn itemize(
    run: &str,
    chars: &[(Range<usize>, char)],
    faces: &[Face<'_>],
    stack: &FontStack,
    dir: Direction,
) -> Itemized {
    let clusters = grapheme_clusters(run);
    let mut missing_chars = Vec::new();
    let mut complex_scripts = Vec::new();
    let mut items: Vec<Item> = Vec::with_capacity(chars.len());
    let mut char_to_item: Vec<Option<usize>> = Vec::with_capacity(chars.len());
    let mut ligature_group = 0;
    let mut has_joining = false;
    let mut char_cursor = 0usize;

    for cluster_range in clusters {
        let group_start = char_cursor;
        while char_cursor < chars.len() && chars[char_cursor].0.start < cluster_range.end {
            char_cursor += 1;
        }
        let group = chars.at(group_start..char_cursor);
        if group.is_empty() {
            continue;
        }
        let cluster_has_pictograph = group.iter().any(|(_, c)| is_extended_pictographic(*c));

        // When a grapheme cluster has multiple visible code points (such as a
        // base letter plus combining mark or an emoji sequence), pick the first
        // face in `stack` that covers every visible code point in the cluster.
        let visible_count = group.iter().filter(|(_, c)| !ignorable(*c)).count();
        let atomic_face = if visible_count > 1 {
            faces.iter().position(|face| {
                group
                    .iter()
                    .filter(|(_, c)| !ignorable(*c))
                    .all(|(_, c)| face.glyph(*c).is_some())
            })
        } else {
            None
        };

        let mut last_item_in_cluster: Option<usize> = None;
        for (span, c) in group {
            let c = *c;
            if matches!(joining(c), Joining::R | Joining::D) {
                has_joining = true;
            }
            if let Some(script) = needs_complex_shaper(c)
                && !complex_scripts.contains(&script)
            {
                complex_scripts.push(script);
            }
            if ignorable(c) {
                // Both join controls interrupt Arabic ligatures, even though neither draws a glyph.
                if matches!(c, '\u{200c}' | '\u{200d}') {
                    ligature_group += 1;
                }
                // Preserve cluster-internal variation selectors, tags, and emoji
                // ZWJ in the preceding glyph's cluster range so PDF `/ToUnicode`
                // recovers the exact source text.
                let preserve_in_cluster =
                    is_preserved_variation_or_tag(c) || (c == '\u{200D}' && cluster_has_pictograph);
                if preserve_in_cluster
                    && let Some(prev_idx) = last_item_in_cluster
                    && let Some(prev_item) = items.get_mut(prev_idx)
                    && prev_item.cluster.end == span.start
                {
                    prev_item.cluster.end = span.end;
                }
                char_to_item.push(None);
                continue;
            }
            let mirrored_char = if dir == Direction::Rtl && visible_count == 1 {
                mirror_bidi_char(c)
            } else {
                None
            };
            let (face, glyph, mirrored) = if let Some(f) = atomic_face {
                if let Some(g) = faces.get(f).and_then(|face| face.glyph(c)) {
                    (f, g, false)
                } else {
                    (f, GlyphId(0), false)
                }
            } else {
                match mirrored_char.and_then(|m| stack.resolve_char(m)) {
                    Some((f, g)) => (f, g, true),
                    None => match stack.resolve_char(c) {
                        Some((f, g)) => (f, g, false),
                        None => {
                            if !missing_chars.contains(&c) {
                                missing_chars.push(c);
                            }
                            if faces.is_empty() {
                                char_to_item.push(None);
                                continue;
                            }
                            (0, GlyphId(0), false)
                        }
                    },
                }
            };
            let idx = items.len();
            items.push(Item {
                face,
                glyph,
                cluster: span.clone(),
                ch: c,
                ligature_group,
                form: None,
                mirrored,
            });
            last_item_in_cluster = Some(idx);
            char_to_item.push(Some(idx));
        }
    }
    Itemized {
        items,
        char_to_item,
        missing_chars,
        complex_scripts,
        has_joining,
    }
}

#[inline]
fn arabic_gsub(arabic: &[ArabicLookups], face: usize) -> Option<&ArabicLookups> {
    arabic.get(face).filter(|lookups| lookups.uses_gsub())
}

fn apply_arabic_joining(
    chars: &[(Range<usize>, char)],
    char_to_item: &[Option<usize>],
    faces: &[Face<'_>],
    arabic: &[ArabicLookups],
    items: &mut [Item],
) {
    let types: Vec<Joining> = chars
        .iter()
        .enumerate()
        .map(|(k, &(_, c))| {
            let t = joining(c);
            if !matches!(t, Joining::R | Joining::D) {
                return t;
            }
            let Some(item_idx) = char_to_item.get(k).copied().flatten() else {
                return Joining::U;
            };
            let item = items.at(item_idx);
            if item.glyph.0 == 0 {
                return Joining::U;
            }
            if arabic_gsub(arabic, item.face).is_none() {
                let has_pf = faces
                    .get(item.face)
                    .is_some_and(|face| has_presentation_joining(face, item.ch));
                if !has_pf {
                    return Joining::U;
                }
            }
            t
        })
        .collect();
    let forms = arabic_forms_from_types(&types);
    for (k, form) in forms.into_iter().enumerate() {
        if let Some(item_idx) = char_to_item.get(k).copied().flatten() {
            items[item_idx].form = form;
        }
    }

    // Positional forms.
    for item in items.iter_mut() {
        let (Some(form), Some(face)) = (item.form, faces.get(item.face)) else {
            continue;
        };
        if let Some(lookups) = arabic_gsub(arabic, item.face) {
            let gsub = face.opt_table(face.idx.gsub);
            if let Some(g) = otl::single_subst(gsub, lookups.form(form), item.glyph.0) {
                item.glyph = GlyphId(g);
            }
        } else if let Some(g) = presentation_form(item.ch, form).and_then(|pf| face.glyph(pf)) {
            item.glyph = g;
        }
    }
}

fn merge_arabic_ligatures(
    items: Vec<Item>,
    faces: &[Face<'_>],
    arabic: &[ArabicLookups],
) -> Vec<Item> {
    let mut merged: Vec<Item> = Vec::with_capacity(items.len());
    let mut rest = items.into_iter();
    let mut window: Vec<Item> = Vec::with_capacity(8);
    loop {
        while window.len() < 8
            && let Some(next) = rest.next()
        {
            window.push(next);
        }
        let Some(item) = window.first() else { break };
        let merge = match (faces.get(item.face), item.form) {
            (Some(face), Some(form)) => {
                ligature_at(face, arabic_gsub(arabic, item.face), &window, form)
                    .filter(|(_, n)| *n >= 2)
            }
            _ => None,
        };
        let n = merge.map_or(1, |(_, n)| n.min(window.len()));
        let mut consumed = window.drain(..n);
        let Some(mut first) = consumed.next() else {
            break;
        };
        if let Some((glyph, _)) = merge {
            first.glyph = glyph;
            if let Some(last) = consumed.next_back() {
                first.cluster.end = last.cluster.end;
            }
        }
        merged.push(first);
    }
    merged
}

fn position_glyphs(items: &[Item], faces: &[Face<'_>]) -> Vec<ShapedGlyph> {
    let kern_lookups: Vec<Vec<u16>> = faces
        .iter()
        .map(|f| {
            let gpos = f.opt_table(f.idx.gpos);
            if gpos.is_empty() {
                Vec::new()
            } else {
                otl::feature_lookups(gpos, *b"kern")
            }
        })
        .collect();
    let mut glyphs: Vec<ShapedGlyph> = Vec::with_capacity(items.len());
    for (k, item) in items.iter().enumerate() {
        let Some(face) = faces.get(item.face) else {
            continue;
        };
        let kern = match items.get(k + 1) {
            Some(next) if next.face == item.face => {
                let lookups = kern_lookups.get(item.face).map_or(&[][..], Vec::as_slice);
                kern_with(face, lookups, item.glyph, next.glyph)
            }
            _ => 0,
        };
        glyphs.push(ShapedGlyph {
            face: item.face,
            glyph: item.glyph,
            cluster: item.cluster.clone(),
            advance: face.advance(item.glyph),
            kern,
            mirrored: item.mirrored,
        });
    }
    glyphs
}

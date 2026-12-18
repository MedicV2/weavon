//! Unit tests with small fonts that the tests build byte by byte.

use std::sync::Arc;

use crate::subset::{build_cmap, build_sfnt};
use crate::*;

mod collection;
mod fallback;

fn u16s(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

fn i16b(v: i16) -> [u8; 2] {
    v.to_be_bytes()
}

/// A simple glyph with one contour of on-curve or off-curve points.
fn simple(points: &[(i16, i16, bool)]) -> Vec<u8> {
    let xs: Vec<i16> = points.iter().map(|p| p.0).collect();
    let ys: Vec<i16> = points.iter().map(|p| p.1).collect();
    let mut out = Vec::new();
    out.extend(i16b(1));
    for v in [
        *xs.iter().min().unwrap_or(&0),
        *ys.iter().min().unwrap_or(&0),
        *xs.iter().max().unwrap_or(&0),
        *ys.iter().max().unwrap_or(&0),
    ] {
        out.extend(i16b(v));
    }
    let n = u16::try_from(points.len()).unwrap_or(0);
    out.extend(u16s(&[n - 1]));
    // Two bytes of instructions, which the subsetter removes.
    out.extend(u16s(&[2]));
    out.extend([0xB0, 0x00]);
    for p in points {
        out.push(u8::from(p.2));
    }
    let mut prev = 0i16;
    for p in points {
        out.extend(i16b(p.0 - prev));
        prev = p.0;
    }
    prev = 0;
    for p in points {
        out.extend(i16b(p.1 - prev));
        prev = p.1;
    }
    out
}

/// A composite glyph of (glyph, dx, dy) parts.
fn composite(parts: &[(u16, i16, i16)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(i16b(-1));
    out.extend(i16b(0));
    out.extend(i16b(0));
    out.extend(i16b(400));
    out.extend(i16b(400));
    for (k, &(g, dx, dy)) in parts.iter().enumerate() {
        let more = if k + 1 < parts.len() { 0x20 } else { 0 };
        out.extend(u16s(&[0x0001 | 0x0002 | more, g]));
        out.extend(i16b(dx));
        out.extend(i16b(dy));
    }
    out
}

/// Builds a font from glyph records, a `cmap` table and extra tables.
fn font(glyphs: &[Vec<u8>], cmap: Vec<u8>, extra: Vec<([u8; 4], Vec<u8>)>) -> Vec<u8> {
    let n = u16::try_from(glyphs.len()).unwrap_or(0);
    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    for g in glyphs {
        loca.extend(u32::try_from(glyf.len()).unwrap_or(0).to_be_bytes());
        glyf.extend(g);
        while glyf.len() % 4 != 0 {
            glyf.push(0);
        }
    }
    loca.extend(u32::try_from(glyf.len()).unwrap_or(0).to_be_bytes());
    let mut head = vec![0u8; 54];
    head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    head[50..52].copy_from_slice(&1u16.to_be_bytes());
    let mut hhea = vec![0u8; 36];
    hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
    hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
    hhea[34..36].copy_from_slice(&n.to_be_bytes());
    let mut maxp = vec![0u8; 32];
    maxp[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    maxp[4..6].copy_from_slice(&n.to_be_bytes());
    let mut hmtx = Vec::new();
    for g in 0..n {
        hmtx.extend(u16s(&[500 + 10 * g, 0]));
    }
    let mut tables = vec![
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"maxp", maxp),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"glyf", glyf),
        (*b"cmap", cmap),
    ];
    tables.extend(extra);
    build_sfnt(tables).unwrap_or_default()
}

fn square() -> Vec<u8> {
    simple(&[
        (0, 0, true),
        (0, 700, true),
        (500, 700, true),
        (500, 0, true),
    ])
}

fn curve() -> Vec<u8> {
    simple(&[
        (0, 0, false),
        (0, 400, false),
        (400, 400, false),
        (400, 0, false),
    ])
}

/// A `cmap` table with one subtable for (3,1).
fn cmap_one(sub: Vec<u8>) -> Vec<u8> {
    let mut out = u16s(&[0, 1, 3, 1]);
    out.extend(12u32.to_be_bytes());
    out.extend(sub);
    out
}

/// Records path commands as text.
#[derive(Default)]
struct Recorder(Vec<String>);

impl PathSink for Recorder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.push(format!("M{x},{y}"));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.push(format!("L{x},{y}"));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0.push(format!("Q{x1},{y1},{x},{y}"));
    }
    fn cubic_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.0.push(format!("C{x1},{y1},{x2},{y2},{x},{y}"));
    }
    fn close(&mut self) {
        self.0.push("Z".into());
    }
}

/// The glyphs of the main test font:
/// 0 `.notdef`, 1 `a`, 2 `b`, 3 composite of 1 and 2, 4 and 5 a composite
/// cycle, 6 a ligature of `a b`, 7 an alternate.
fn test_glyphs() -> Vec<Vec<u8>> {
    vec![
        square(),
        square(),
        curve(),
        composite(&[(1, 0, 0), (2, 100, 50)]),
        composite(&[(5, 0, 0)]),
        composite(&[(4, 0, 0)]),
        square(),
        curve(),
    ]
}

/// A `GSUB` table: `liga` (a b -> 6) and `smcp` (a, b -> 7).
fn gsub() -> Vec<u8> {
    // Lookup 0: ligature substitution.
    let cov_a = u16s(&[1, 1, 1]);
    let lig = u16s(&[6, 2, 2]);
    let lig_set = {
        let mut v = u16s(&[1, 4]);
        v.extend(&lig);
        v
    };
    let lig_sub = {
        // format, coverage offset, set count, set offset
        let mut v = u16s(&[1, 8, 1, 8 + 6]);
        v.extend(&cov_a);
        v.extend(&lig_set);
        v
    };
    // Lookup 1: single substitution format 2 with a range coverage.
    let single_sub = {
        let mut v = u16s(&[2, 10, 2, 7, 7]);
        v.extend(u16s(&[2, 1, 1, 2, 0]));
        v
    };
    let lookup = |kind: u16, sub: &[u8]| {
        let mut v = u16s(&[kind, 0, 1, 8]);
        v.extend(sub);
        v
    };
    let l0 = lookup(4, &lig_sub);
    let l1 = lookup(1, &single_sub);
    let lookup_list = {
        let off0 = 6u16;
        let off1 = off0 + u16::try_from(l0.len()).unwrap_or(0);
        let mut v = u16s(&[2, off0, off1]);
        v.extend(&l0);
        v.extend(&l1);
        v
    };
    let feature_list = {
        // count, then two records of 6 bytes, then two feature tables.
        let mut v = u16s(&[2]);
        v.extend(b"liga");
        v.extend(u16s(&[14]));
        v.extend(b"smcp");
        v.extend(u16s(&[20]));
        v.extend(u16s(&[0, 1, 0]));
        v.extend(u16s(&[0, 1, 1]));
        v
    };
    let script_list = u16s(&[0]);
    let mut out = Vec::new();
    out.extend(0x0001_0000u32.to_be_bytes());
    let s_off = 10u16;
    let f_off = s_off + 2;
    let l_off = f_off + u16::try_from(feature_list.len()).unwrap_or(0);
    out.extend(u16s(&[s_off, f_off, l_off]));
    out.extend(script_list);
    out.extend(feature_list);
    out.extend(lookup_list);
    out
}

/// A `GPOS` table with one `kern` lookup of two pair subtables:
/// format 1 (1, 3) = -30 and format 2 (class of 2, class of 1) = -70.
fn gpos() -> Vec<u8> {
    let fmt1 = {
        // format, coverage, vf1, vf2, set count, set offset
        let mut v = u16s(&[1, 12, 4, 0, 1, 18]);
        v.extend(u16s(&[1, 1, 1]));
        v.extend(u16s(&[1, 3]));
        v.extend(i16b(-30));
        v
    };
    let fmt2 = {
        // The class records follow the 16-byte header; then the coverage
        // and the two class definitions.
        let mut v = u16s(&[2, 24, 4, 0, 30, 38, 2, 2]);
        for value in [0i16, 0, 0, -70] {
            v.extend(i16b(value));
        }
        v.extend(u16s(&[1, 1, 2]));
        v.extend(u16s(&[1, 2, 1, 1]));
        v.extend(u16s(&[2, 1, 1, 1, 1]));
        v
    };
    let lookup = {
        let off0 = 10u16;
        let off1 = off0 + u16::try_from(fmt1.len()).unwrap_or(0);
        let mut v = u16s(&[2, 0, 2, off0, off1]);
        v.extend(&fmt1);
        v.extend(&fmt2);
        v
    };
    let lookup_list = {
        let mut v = u16s(&[1, 4]);
        v.extend(&lookup);
        v
    };
    let feature_list = {
        let mut v = u16s(&[1]);
        v.extend(b"kern");
        v.extend(u16s(&[8, 0, 1, 0]));
        v
    };
    let mut out = Vec::new();
    out.extend(0x0001_0000u32.to_be_bytes());
    let f_off = 12u16;
    let l_off = f_off + u16::try_from(feature_list.len()).unwrap_or(0);
    out.extend(u16s(&[10, f_off, l_off, 0]));
    out.extend(feature_list);
    out.extend(lookup_list);
    out
}

/// A `kern` table with the pair (1, 2) = -50.
fn kern() -> Vec<u8> {
    let mut v = u16s(&[0, 1, 0, 20, 0x0001, 1, 6, 0, 0, 1, 2]);
    v.extend(i16b(-50));
    v
}

fn main_font() -> Vec<u8> {
    let cmap = build_cmap(&[
        (u32::from('a'), 1),
        (u32::from('b'), 2),
        (u32::from('c'), 3),
    ])
    .unwrap_or_default();
    font(
        &test_glyphs(),
        cmap,
        vec![(*b"GSUB", gsub()), (*b"GPOS", gpos()), (*b"kern", kern())],
    )
}

#[test]
fn complex_scripts_include_extensions_and_exclude_gaps() {
    for (c, name) in [
        ('\u{0900}', "Devanagari"),
        ('\u{097F}', "Devanagari"),
        ('\u{0980}', "Bengali"),
        ('\u{19E0}', "Khmer"),
        ('\u{A8FF}', "Devanagari"),
        ('\u{A9E0}', "Myanmar"),
        ('\u{AA7F}', "Myanmar"),
    ] {
        assert_eq!(needs_complex_shaper(c), Some(name));
    }
    for c in [
        'A',
        '\u{08FF}',
        '\u{10A0}',
        '\u{19DF}',
        '\u{AA80}',
        char::MAX,
    ] {
        assert_eq!(needs_complex_shaper(c), None);
    }
}

#[test]
fn parses_the_synthetic_font() {
    let data = main_font();
    let face = Face::parse(&data, &FontLimits::default()).expect("parse");
    assert_eq!(face.num_glyphs(), 8);
    assert_eq!(face.units_per_em(), 1000);
    assert_eq!(face.outline_format(), OutlineFormat::TrueType);
    assert_eq!(face.glyph('a'), Some(GlyphId(1)));
    assert_eq!(face.glyph('c'), Some(GlyphId(3)));
    assert_eq!(face.glyph('d'), None);
    assert_eq!(face.advance(GlyphId(2)), 520);
    assert_eq!(face.advance(GlyphId(99)), 0);
    let m = face.metrics();
    assert_eq!((m.ascender, m.descender), (800, -200));
    // No OS/2 table and no `H`: the fallback is 70 % of the em.
    assert_eq!(m.cap_height, 700);
}

#[test]
fn outlines_simple_off_curve_and_composite_glyphs() {
    let data = main_font();
    let face = Face::parse(&data, &FontLimits::default()).expect("parse");
    let mut rec = Recorder::default();
    face.outline(GlyphId(1), &mut rec).expect("square");
    assert_eq!(rec.0, ["M0,0", "L0,700", "L500,700", "L500,0", "Z"]);
    let mut rec = Recorder::default();
    face.outline(GlyphId(2), &mut rec).expect("curve");
    // All points are off the curve: the start is the midpoint of the last
    // and first points.
    assert_eq!(rec.0.first().map(String::as_str), Some("M200,0"));
    assert_eq!(rec.0.iter().filter(|c| c.starts_with('Q')).count(), 4);
    let mut rec = Recorder::default();
    face.outline(GlyphId(3), &mut rec).expect("composite");
    assert_eq!(rec.0.iter().filter(|c| *c == "Z").count(), 2);
    assert!(rec.0.contains(&"M300,50".to_string()), "{:?}", rec.0);
    let mut rec = Recorder::default();
    assert_eq!(
        face.outline(GlyphId(4), &mut rec),
        Err(FontError::CompositeTooDeep)
    );
    assert_eq!(
        face.outline(GlyphId(8), &mut rec),
        Err(FontError::GlyphOutOfRange(8))
    );
}

#[test]
fn applies_gsub_single_and_ligature() {
    let data = main_font();
    let face = Face::parse(&data, &FontLimits::default()).expect("parse");
    assert_eq!(face.gsub_single(*b"smcp", GlyphId(1)), Some(GlyphId(7)));
    assert_eq!(face.gsub_single(*b"smcp", GlyphId(2)), Some(GlyphId(7)));
    assert_eq!(face.gsub_single(*b"smcp", GlyphId(3)), None);
    assert_eq!(face.gsub_single(*b"liga", GlyphId(1)), None);
    assert_eq!(
        face.gsub_ligature(*b"liga", &[GlyphId(1), GlyphId(2), GlyphId(1)]),
        Some((GlyphId(6), 2))
    );
    assert_eq!(face.gsub_ligature(*b"liga", &[GlyphId(1)]), None);
    assert_eq!(
        face.gsub_ligature(*b"liga", &[GlyphId(2), GlyphId(1)]),
        None
    );
}

#[test]
fn kerning_uses_gpos_formats_then_the_kern_table() {
    let data = main_font();
    let face = Face::parse(&data, &FontLimits::default()).expect("parse");
    assert_eq!(face.kern(GlyphId(1), GlyphId(3)), -30);
    assert_eq!(face.kern(GlyphId(2), GlyphId(1)), -70);
    assert_eq!(face.kern(GlyphId(2), GlyphId(2)), 0);
    // GPOS has no value for (1, 2): the kern table gives it.
    assert_eq!(face.kern(GlyphId(1), GlyphId(2)), -50);
}

#[test]
fn cmap_formats_6_and_13() {
    let mut f6 = u16s(&[6, 0, 0, 0x61, 3]);
    f6.extend(u16s(&[1, 0, 2]));
    let len = u16::try_from(f6.len()).unwrap_or(0);
    f6[2..4].copy_from_slice(&len.to_be_bytes());
    let data = font(&test_glyphs(), cmap_one(f6), vec![]);
    let face = Face::parse(&data, &FontLimits::default()).expect("format 6");
    assert_eq!(face.glyph('a'), Some(GlyphId(1)));
    assert_eq!(face.glyph('b'), None, "glyph 0 means no glyph");
    assert_eq!(face.glyph('c'), Some(GlyphId(2)));
    assert_eq!(face.glyph('d'), None);

    let mut f13 = u16s(&[13, 0]);
    f13.extend(28u32.to_be_bytes());
    f13.extend(0u32.to_be_bytes());
    f13.extend(1u32.to_be_bytes());
    for v in [0x4E00u32, 0x9FFF, 7] {
        f13.extend(v.to_be_bytes());
    }
    let data = font(&test_glyphs(), cmap_one(f13), vec![]);
    let face = Face::parse(&data, &FontLimits::default()).expect("format 13");
    assert_eq!(face.glyph('一'), Some(GlyphId(7)));
    assert_eq!(face.glyph('鿿'), Some(GlyphId(7)));
    assert_eq!(face.glyph('a'), None);
}

#[test]
fn subset_closes_composites_and_strips_instructions() {
    let data = main_font();
    let face = Face::parse(&data, &FontLimits::default()).expect("parse");
    let used = GlyphSet::from([(GlyphId(3), vec!['c'])]);
    let subset = subset(&face, &used).expect("subset");
    let keys: Vec<u16> = subset.gid_map.keys().map(|g| g.0).collect();
    assert_eq!(keys, [0, 1, 2, 3]);
    let sub = Face::parse(&subset.bytes, &FontLimits::default()).expect("reparse");
    assert_eq!(sub.num_glyphs(), 4);
    assert_eq!(sub.glyph('c'), Some(GlyphId(3)));
    let (mut a, mut b) = (Recorder::default(), Recorder::default());
    face.outline(GlyphId(3), &mut a).expect("old");
    sub.outline(GlyphId(3), &mut b).expect("new");
    assert_eq!(a.0, b.0);
    // The instruction bytes 0xB0 0x00 are gone.
    assert!(!subset.bytes.windows(4).any(|w| w == [0, 2, 0xB0, 0]));
    assert_eq!(subset.widths, [(0, 500), (1, 510), (2, 520), (3, 530)]);
    assert_eq!(subset.w_array(), "[0 [500 510 520 530]]");
}

#[test]
fn subset_of_a_composite_cycle_does_not_hang() {
    let data = main_font();
    let face = Face::parse(&data, &FontLimits::default()).expect("parse");
    let used = GlyphSet::from([(GlyphId(4), vec![])]);
    assert_eq!(subset(&face, &used), Err(FontError::CompositeTooDeep));
    assert_eq!(
        subset(&face, &GlyphSet::from([(GlyphId(50), vec![])])),
        Err(FontError::GlyphOutOfRange(50))
    );
}

#[test]
fn subset_checks_the_composite_depth_on_each_path() {
    // 2 -> 1, 3 -> 2 -> 1 and 4 -> 3 -> 2 -> 1: glyph 3 is reachable at
    // depth 0 and at depth 1, and only the deeper path is too deep.
    let glyphs = vec![
        square(),
        square(),
        composite(&[(1, 0, 0)]),
        composite(&[(2, 0, 0)]),
        composite(&[(3, 0, 0), (1, 10, 0)]),
    ];
    let cmap = build_cmap(&[(u32::from('a'), 1)]).unwrap_or_default();
    let data = font(&glyphs, cmap, vec![]);
    let limits = FontLimits {
        max_composite_depth: 2,
        ..FontLimits::default()
    };
    let face = Face::parse(&data, &limits).expect("parse");
    let set = |ids: &[u16]| -> GlyphSet { ids.iter().map(|&g| (GlyphId(g), vec![])).collect() };
    let shallow = subset(&face, &set(&[2, 3])).expect("depth 2 fits");
    assert_eq!(shallow.gid_map.len(), 4);
    assert_eq!(
        subset(&face, &set(&[2, 3, 4])),
        Err(FontError::CompositeTooDeep)
    );
    assert_eq!(subset(&face, &set(&[4])), Err(FontError::CompositeTooDeep));
}

#[test]
fn shape_falls_back_to_presentation_forms_without_gsub() {
    let glyphs: Vec<Vec<u8>> = (0..8).map(|_| square()).collect();
    let cmap = build_cmap(&[
        (0x0627, 6),
        (0x0628, 1),
        (0x0644, 5),
        (0xFE8E, 2),
        (0xFE90, 4),
        (0xFE91, 2),
        (0xFE92, 3),
        (0xFEDF, 3),
        (0xFEFB, 7),
    ])
    .unwrap_or_default();
    let data = font(&glyphs, cmap, vec![]);
    let face = FaceData::new(data, &FontLimits::default()).expect("parse");
    let stack = FontStack {
        faces: vec![Arc::new(face)],
    };
    let run = shape("ببب", &stack, Direction::Rtl);
    let ids: Vec<u16> = run.glyphs.iter().map(|g| g.glyph.0).collect();
    // Logical init, medi, fina; visual order is reversed.
    assert_eq!(ids, [4, 3, 2]);
    let run = shape("لا", &stack, Direction::Rtl);
    let ids: Vec<u16> = run.glyphs.iter().map(|g| g.glyph.0).collect();
    assert_eq!(ids, [7]);
    assert_eq!(run.glyphs.first().map(|g| g.cluster.clone()), Some(0..4));
    assert!(run.missing_chars.is_empty());

    for (control, alef, lam) in [('\u{200c}', 6, 5), ('\u{200d}', 2, 3)] {
        let run = shape(&format!("ل{control}ا"), &stack, Direction::Rtl);
        let glyphs: Vec<_> = run
            .glyphs
            .iter()
            .map(|g| (g.glyph.0, g.cluster.clone()))
            .collect();
        assert_eq!(glyphs, [(alef, 5..7), (lam, 0..2)]);
    }
}

#[test]
fn shape_merges_each_lam_alef_pair_in_one_pass() {
    let glyphs: Vec<Vec<u8>> = (0..8).map(|_| square()).collect();
    let cmap =
        build_cmap(&[(0x0627, 6), (0x0644, 5), (0xFEFB, 7), (0xFEFC, 3)]).unwrap_or_default();
    let data = font(&glyphs, cmap, vec![]);
    let face = FaceData::new(data, &FontLimits::default()).expect("parse");
    let stack = FontStack {
        faces: vec![Arc::new(face)],
    };
    let text = "لا ".repeat(2000);
    let run = shape(&text, &stack, Direction::Ltr);
    let ligatures: Vec<_> = run.glyphs.iter().filter(|g| g.glyph.0 == 7).collect();
    assert_eq!(ligatures.len(), 2000);
    assert_eq!(
        run.glyphs.len(),
        4000,
        "one ligature and one space per pair"
    );
    let step = "لا ".len();
    for (k, glyph) in ligatures.iter().enumerate() {
        assert_eq!(glyph.cluster, k * step..k * step + 4);
    }
}

#[test]
fn feature_lookups_are_unique_and_bounded() {
    // 2000 `liga` records that all point at one feature table with 2000
    // references to lookup 0 and one to lookup 1.
    let records = 2000u16;
    let refs = 2000u16;
    let mut feature_list = u16s(&[records]);
    let table_offset = 2 + 6 * records;
    for _ in 0..records {
        feature_list.extend(b"liga");
        feature_list.extend(u16s(&[table_offset]));
    }
    feature_list.extend(u16s(&[0, refs + 1]));
    feature_list.extend(u16s(&[1]));
    for _ in 0..refs {
        feature_list.extend(u16s(&[0]));
    }
    let lookup_list = u16s(&[2, 0, 0]);
    let mut table = Vec::new();
    table.extend(0x0001_0000u32.to_be_bytes());
    let f_off = 10u16;
    let l_off = f_off + u16::try_from(feature_list.len()).expect("small list");
    table.extend(u16s(&[0, f_off, l_off]));
    table.extend(&feature_list);
    table.extend(&lookup_list);
    let started = std::time::Instant::now();
    assert_eq!(crate::otl::feature_lookups(&table, *b"liga"), [0, 1]);
    if std::env::var_os("WEAVON_TIMING").is_some() {
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }
    // An index past the lookup list is not a lookup.
    let mut short = table.clone();
    let count_at = usize::from(l_off);
    short[count_at..count_at + 2].copy_from_slice(&1u16.to_be_bytes());
    assert_eq!(crate::otl::feature_lookups(&short, *b"liga"), [0]);
}

#[test]
fn shape_kerning_moves_to_the_visual_pair_in_rtl() {
    let data = main_font();
    let face = FaceData::new(data, &FontLimits::default()).expect("parse");
    let stack = FontStack {
        faces: vec![Arc::new(face)],
    };
    let ltr = shape("ab", &stack, Direction::Ltr);
    let kerns: Vec<i16> = ltr.glyphs.iter().map(|g| g.kern).collect();
    assert_eq!(kerns, [-50, 0]);
    let rtl = shape("ab", &stack, Direction::Rtl);
    let ids: Vec<u16> = rtl.glyphs.iter().map(|g| g.glyph.0).collect();
    let kerns: Vec<i16> = rtl.glyphs.iter().map(|g| g.kern).collect();
    assert_eq!(ids, [2, 1]);
    assert_eq!(kerns, [-50, 0]);
}

#[test]
fn detects_the_ros_operator_of_a_cid_keyed_cff() {
    let cff = |top: &[u8]| {
        let mut out = vec![1, 0, 4, 1, 0, 1, 1, 1, 2, b'A', 0, 1, 1, 1];
        out.push(1 + u8::try_from(top.len()).unwrap_or(0));
        out.extend(top);
        out
    };
    let is_cid = crate::face::cff_is_cid_keyed;
    assert!(is_cid(&cff(&[139, 139, 139, 12, 30, 139, 17])));
    assert!(is_cid(&cff(&[
        28, 12, 30, 29, 0, 0, 0, 0, 30, 0xFF, 12, 30
    ])));
    // The bytes 12 30 inside an operand are not the operator.
    assert!(!is_cid(&cff(&[28, 12, 30, 139, 17])));
    assert!(!is_cid(&cff(&[139, 17])));
    assert!(!is_cid(&cff(&[12, 30])[..16]), "a truncated dictionary");
    assert!(!is_cid(&[]));
}

#[test]
fn limits_are_enforced() {
    let data = main_font();
    let small = FontLimits {
        max_font_bytes: 100,
        ..FontLimits::default()
    };
    assert!(matches!(
        Face::parse(&data, &small),
        Err(FontError::TooLarge { .. })
    ));
    let few = FontLimits {
        max_glyphs: 4,
        ..FontLimits::default()
    };
    assert_eq!(
        Face::parse(&data, &few).err(),
        Some(FontError::TooManyGlyphs(8))
    );
    let tables = FontLimits {
        max_table_count: 3,
        ..FontLimits::default()
    };
    assert_eq!(
        Face::parse(&data, &tables).err(),
        Some(FontError::TooManyTables(10))
    );
    let shallow = FontLimits {
        max_composite_depth: 0,
        ..FontLimits::default()
    };
    let face = Face::parse(&data, &shallow).expect("parse");
    let mut rec = Recorder::default();
    assert_eq!(
        face.outline(GlyphId(3), &mut rec),
        Err(FontError::CompositeTooDeep)
    );
}

#[test]
fn nfc_composes_hangul_jamo_and_vietnamese_nfd() {
    // macOS NFD Hangul "한국어" -> NFC "한국어"
    let nfd_ko = "\u{1112}\u{1161}\u{11AB}\u{1100}\u{116E}\u{11A8}\u{110B}\u{1165}";
    assert_eq!(normalize_nfc(nfd_ko).as_ref(), "한국어");
    // NFD Vietnamese "Tiếng Việt" (both NFD order and mixed precomposed + dot below)
    let nfd_vi = "Tie\u{0302}\u{0301}ng Vie\u{0323}\u{0302}t";
    assert_eq!(normalize_nfc(nfd_vi).as_ref(), "Tiếng Việt");
    let mixed_vi = "Vi\u{00EA}\u{0323}t";
    assert_eq!(normalize_nfc(mixed_vi).as_ref(), "Việt");
    // Already-NFC ASCII borrows without allocating.
    assert!(matches!(
        normalize_nfc("hello world"),
        std::borrow::Cow::Borrowed(_)
    ));
    // Shape maps NFD Hangul directly to the precomposed syllable glyph.
    let glyphs: Vec<Vec<u8>> = (0..4).map(|_| square()).collect();
    let cmap = build_cmap(&[(0xAD6D, 2), (0xC5B4, 3), (0xD55C, 1)]).unwrap_or_default();
    let data = font(&glyphs, cmap, vec![]);
    let face = FaceData::new(data, &FontLimits::default()).expect("parse");
    let stack = FontStack {
        faces: vec![Arc::new(face)],
    };
    let run = shape(nfd_ko, &stack, Direction::Ltr);
    let ids: Vec<u16> = run.glyphs.iter().map(|g| g.glyph.0).collect();
    assert_eq!(ids, [1, 2, 3]);
    assert!(run.missing_chars.is_empty());
}

#[test]
fn rtl_mirrors_paired_brackets_and_keeps_logical_clusters() {
    let glyphs: Vec<Vec<u8>> = (0..6).map(|_| square()).collect();
    let cmap = build_cmap(&[
        (u32::from('('), 1),
        (u32::from(')'), 2),
        (u32::from('['), 3),
        (u32::from(']'), 4),
        (0x0646, 5),
    ])
    .unwrap_or_default();
    let data = font(&glyphs, cmap, vec![]);
    let face = FaceData::new(data, &FontLimits::default()).expect("parse");
    let stack = FontStack {
        faces: vec![Arc::new(face)],
    };
    let text = "(ن)";
    let run = shape(text, &stack, Direction::Rtl);
    // Visual order (left to right): logical ')' drawn with '(' glyph (1),
    // then 'ن' (5), then logical '(' drawn with ')' glyph (2).
    let summary: Vec<(u16, &str, bool)> = run
        .glyphs
        .iter()
        .map(|g| (g.glyph.0, &text[g.cluster.clone()], g.mirrored))
        .collect();
    assert_eq!(summary, [(1, ")", true), (5, "ن", false), (2, "(", true)]);
}

#[test]
fn persian_and_urdu_join_via_presentation_forms_a_without_gsub() {
    let glyphs: Vec<Vec<u8>> = (0..22).map(|_| square()).collect();
    let mut entries = [
        (0x0679, 1),  // tteh
        (0xFB67, 2),  // tteh fina
        (0xFB68, 3),  // tteh init
        (0x067E, 4),  // peh
        (0xFB58, 5),  // peh init
        (0x0686, 6),  // tcheh
        (0xFB7D, 7),  // tcheh medi
        (0x06A9, 8),  // keheh
        (0xFB8F, 9),  // keheh fina
        (0x06AF, 10), // gaf
        (0xFB93, 11), // gaf fina
        (0x06CC, 12), // farsi yeh
        (0xFBFE, 13), // farsi yeh init
        (0xFBFF, 14), // farsi yeh medi
        (0x0633, 15), // seen
        (0xFEB4, 16), // seen medi
        // Letter 0x06C1 (heh goal) present ONLY in base form (no PF-A glyphs)
        // to test non-joining fallback for neighbours.
        (0x06C1, 17),
        (0x0628, 18), // beh
        (0xFE8F, 19), // beh isol
        (0xFE91, 20), // beh init
        (0xFE90, 21), // beh fina
    ];
    entries.sort_by_key(|&(cp, _)| cp);
    let cmap = build_cmap(&entries).unwrap_or_default();
    let data = font(&glyphs, cmap, vec![]);
    let face = FaceData::new(data, &FontLimits::default()).expect("parse");
    let stack = FontStack {
        faces: vec![Arc::new(face)],
    };
    let yek = shape("یک", &stack, Direction::Rtl);
    let yek_ids: Vec<u16> = yek.glyphs.iter().map(|g| g.glyph.0).collect();
    assert_eq!(yek_ids, [9, 13], "visual keheh-fina then yeh-init");

    let pcg = shape("پچگ", &stack, Direction::Rtl);
    let pcg_ids: Vec<u16> = pcg.glyphs.iter().map(|g| g.glyph.0).collect();
    assert_eq!(pcg_ids, [11, 7, 5], "visual gaf-fina, tcheh-medi, peh-init");

    let test_ur = shape("ٹیسٹ", &stack, Direction::Rtl);
    let ur_ids: Vec<u16> = test_ur.glyphs.iter().map(|g| g.glyph.0).collect();
    assert_eq!(ur_ids, [2, 16, 14, 3]);

    // When a joining letter lacks presentation forms in a non-GSUB font,
    // its neighbours stay isolated instead of half-joining into a gap.
    let gap_avoid = shape("ب\u{06C1}ب", &stack, Direction::Rtl);
    let gap_ids: Vec<u16> = gap_avoid.glyphs.iter().map(|g| g.glyph.0).collect();
    assert_eq!(gap_ids, [19, 17, 19]);
}

#[test]
fn paragraph_direction_follows_first_strong_character() {
    assert_eq!(paragraph_direction("123 كلمة X1"), Direction::Rtl);
    assert_eq!(paragraph_direction("Weavon هو برنامج"), Direction::Ltr);
    assert_eq!(paragraph_direction("12345"), Direction::Ltr);
}

#[test]
fn lookup_names_bounds_overlapping_and_repeated_name_records() {
    let build_face = |name_table: Vec<u8>| {
        let cmap = build_cmap(&[(u32::from('a'), 1)]).unwrap_or_default();
        let data = font(&[square(), square()], cmap, vec![(*b"name", name_table)]);
        FaceData::new(data, &FontLimits::default()).expect("parse")
    };

    // Case 1: 500 overlapping records slicing into one 32 KiB storage buffer.
    let record_count: u16 = 500;
    let storage_offset: u16 = 6 + 12 * record_count;
    let mut overlapping = u16s(&[0, record_count, storage_offset]);
    let mut storage = Vec::with_capacity(32 * 1024);
    for i in 0..(16 * 1024u32) {
        let ch = u16::from(b'A' + (i % 26) as u8);
        storage.extend(ch.to_be_bytes());
    }
    for i in 0..record_count {
        let off = (i * 2) % 1024;
        overlapping.extend(u16s(&[3, 1, 0x409, 1, 20_000, off]));
    }
    overlapping.extend(&storage);
    let face = build_face(overlapping);
    let names = face.face().lookup_names();
    assert!(!names.is_empty());
    assert!(names.len() <= 64);
    let total_bytes: usize = names.iter().map(|(_, s)| s.len()).sum();
    assert!(total_bytes <= 64 * 1024);

    // Case 2: 200 distinct short names are capped at 64.
    let distinct_count: u16 = 200;
    let mut distinct = u16s(&[0, distinct_count, 6 + 12 * distinct_count]);
    let mut distinct_storage: Vec<u8> = Vec::new();
    for i in 0..distinct_count {
        let label = format!("Font{i:03}");
        let off = u16::try_from(distinct_storage.len()).unwrap_or(0);
        let len = u16::try_from(label.len()).unwrap_or(0);
        distinct.extend(u16s(&[1, 0, 0, 1, len, off]));
        distinct_storage.extend(label.as_bytes());
    }
    distinct.extend(distinct_storage);
    let distinct_face = build_face(distinct);
    assert_eq!(distinct_face.face().lookup_names().len(), 64);

    // Case 3: Repeated records pointing to the same storage bytes deduplicate.
    let repeat_count: u16 = 500;
    let mut repeated = u16s(&[0, repeat_count, 6 + 12 * repeat_count]);
    let label = b"Repeated";
    let len = u16::try_from(label.len()).unwrap_or(0);
    for _ in 0..repeat_count {
        repeated.extend(u16s(&[1, 0, 0, 1, len, 0]));
    }
    repeated.extend(label);
    let repeated_face = build_face(repeated);
    assert_eq!(
        repeated_face.face().lookup_names(),
        vec![(1, "Repeated".to_owned())]
    );
}

#[test]
fn nfc_composes_starter_starter_two_part_vowels() {
    assert_eq!(normalize_nfc("\u{09C7}\u{09BE}").as_ref(), "\u{09CB}");
    assert_eq!(normalize_nfc("\u{0BC6}\u{0BBE}").as_ref(), "\u{0BCA}");
    assert_eq!(normalize_nfc("\u{0B47}\u{0B3E}").as_ref(), "\u{0B4B}");
    assert_eq!(normalize_nfc("\u{0D46}\u{0D3E}").as_ref(), "\u{0D4A}");
    assert_eq!(
        normalize_nfc("\u{0CC6}\u{0CC2}\u{0CD5}").as_ref(),
        "\u{0CCB}"
    );
    assert_eq!(normalize_nfc("\u{0DD9}\u{0DCF}").as_ref(), "\u{0DDC}");
}

#[test]
fn nfc_clusters_covers_full_source_span_across_non_adjacent_composition() {
    let assert_exact_byte_partition = |text: &str, expected_chars: &[char]| {
        let clusters = crate::nfc::nfc_clusters(text);
        let chars: Vec<char> = clusters.iter().map(|(_, c)| *c).collect();
        assert_eq!(chars, expected_chars, "composed chars for {text:?}");
        let mut covered = vec![0usize; text.len()];
        for (range, _) in &clusters {
            assert!(!range.is_empty(), "empty range for {text:?}");
            assert!(
                text.is_char_boundary(range.start) && text.is_char_boundary(range.end),
                "non-boundary range {range:?} for {text:?}"
            );
            for slot in &mut covered[range.clone()] {
                *slot += 1;
            }
        }
        assert!(
            covered.iter().all(|&n| n == 1),
            "cluster ranges for {text:?} must partition 0..{} without gaps or overlap: {clusters:?}",
            text.len()
        );
    };

    assert_exact_byte_partition("a\u{0316}\u{0301}", &['\u{00E1}', '\u{0316}']);
    assert_exact_byte_partition("a\u{0301}\u{0316}", &['\u{00E1}', '\u{0316}']);
    assert_exact_byte_partition("c\u{0300}\u{0327}", &['\u{00E7}', '\u{0300}']);
    assert_exact_byte_partition("a\u{0316}\u{0301}b", &['\u{00E1}', '\u{0316}', 'b']);

    // Verify `shape` exposes the full cluster span across the emitted glyphs.
    let text = "a\u{0316}\u{0301}";
    let glyphs: Vec<Vec<u8>> = (0..3).map(|_| square()).collect();
    let cmap = build_cmap(&[(0x00E1, 1), (0x0316, 2)]).unwrap_or_default();
    let data = font(&glyphs, cmap, vec![]);
    let face = FaceData::new(data, &FontLimits::default()).expect("parse");
    let stack = FontStack {
        faces: vec![Arc::new(face)],
    };
    let run = shape(text, &stack, Direction::Ltr);
    assert_eq!(run.glyphs.len(), 2);
    assert_eq!(run.glyphs[0].glyph.0, 1);
    assert_eq!(run.glyphs[1].glyph.0, 2);
    let min_start = run.glyphs.iter().map(|g| g.cluster.start).min();
    let max_end = run.glyphs.iter().map(|g| g.cluster.end).max();
    assert_eq!((min_start, max_end), (Some(0), Some(text.len())));
}

/// Builds a minimal SFNT font with bitmap tables (`sbix` or `CBDT`/`CBLC`) and
/// no `glyf`/`loca` vector outline tables.
fn bitmap_only_sfnt(cmap: Vec<u8>, extra: Vec<([u8; 4], Vec<u8>)>) -> Vec<u8> {
    let n = 2u16;
    let mut head = vec![0u8; 54];
    head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    head[50..52].copy_from_slice(&1u16.to_be_bytes());
    let mut hhea = vec![0u8; 36];
    hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
    hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
    hhea[34..36].copy_from_slice(&n.to_be_bytes());
    let mut maxp = vec![0u8; 32];
    maxp[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    maxp[4..6].copy_from_slice(&n.to_be_bytes());
    let mut hmtx = Vec::new();
    for g in 0..n {
        hmtx.extend(u16s(&[800 + 10 * g, 0]));
    }
    let mut tables = vec![
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"maxp", maxp),
        (*b"hmtx", hmtx),
        (*b"cmap", cmap),
    ];
    tables.extend(extra);
    build_sfnt(tables).unwrap_or_default()
}

/// A 2-contour, 1-point-per-contour dummy `glyf` record matching Apple Color
/// Emoji's bounding-box placeholder glyphs (zero enclosed area).
fn dummy_sbix_bbox_glyph() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(i16b(2)); // 2 contours
    out.extend(i16b(1)); // xMin
    out.extend(i16b(0)); // yMin
    out.extend(i16b(801)); // xMax
    out.extend(i16b(800)); // yMax
    out.extend(u16s(&[0, 1])); // endPtsOfContours: 1 point in each contour
    out.extend(u16s(&[0])); // instructionLength = 0
    out.extend([0x01, 0x01]); // 2 on-curve flags
    out.extend(i16b(1));
    out.extend(i16b(800));
    out.extend(i16b(0));
    out.extend(i16b(800));
    out
}

#[test]
fn detects_bitmap_only_sbix_and_cbdt_fonts_and_rejects_subsetting() {
    let emoji_cp = 0x1F469u32;
    let cmap = build_cmap(&[(emoji_cp, 1)]).unwrap_or_default();
    let minimal_sbix = vec![0u8; 16];

    // 1. Pure `sbix`-only SFNT (no `glyf`/`loca`).
    let sbix_bytes = bitmap_only_sfnt(cmap.clone(), vec![(*b"sbix", minimal_sbix.clone())]);
    let sbix_data = FaceData::new(sbix_bytes, &FontLimits::default()).expect("parse sbix");
    let sbix_face = sbix_data.face();
    assert_eq!(sbix_face.outline_format(), OutlineFormat::Bitmap);
    assert!(sbix_data.is_bitmap_only());
    assert!(!sbix_data.has_vector_outlines());
    assert!(sbix_face.is_bitmap_only());
    assert!(!sbix_face.has_vector_outlines());
    assert!(sbix_face.has_bitmap_tables());
    assert!(!sbix_face.has_glyph_outline(GlyphId(1)));
    let mut used = GlyphSet::new();
    used.insert(GlyphId(1), vec!['\u{1F469}']);
    assert_eq!(
        subset(&sbix_face, &used).unwrap_err(),
        FontError::UnsupportedOutline
    );

    // 2. Pure `CBDT`/`CBLC`-only SFNT (no `glyf`/`loca`).
    let cbdt_bytes = bitmap_only_sfnt(
        cmap.clone(),
        vec![(*b"CBDT", vec![0u8; 16]), (*b"CBLC", vec![0u8; 16])],
    );
    let cbdt_data = FaceData::new(cbdt_bytes, &FontLimits::default()).expect("parse cbdt");
    assert_eq!(cbdt_data.face().outline_format(), OutlineFormat::Bitmap);
    assert!(cbdt_data.is_bitmap_only());
    assert!(!cbdt_data.has_vector_outlines());

    // 3. `sbix` paired with degenerate 1-point-per-contour `glyf` bbox placeholders
    // (as shipped in macOS Apple Color Emoji).
    let dummy_glyf_bytes = font(
        &[square(), dummy_sbix_bbox_glyph(), dummy_sbix_bbox_glyph()],
        cmap.clone(),
        vec![(*b"sbix", minimal_sbix)],
    );
    let dummy_data =
        FaceData::new(dummy_glyf_bytes, &FontLimits::default()).expect("parse sbix+dummy glyf");
    assert_eq!(dummy_data.face().outline_format(), OutlineFormat::TrueType);
    assert!(dummy_data.is_bitmap_only());
    assert!(!dummy_data.has_vector_outlines());
    assert!(dummy_data.face().has_glyph_outline(GlyphId(0)));
    assert!(!dummy_data.face().has_glyph_outline(GlyphId(1)));
    assert_eq!(
        subset(&dummy_data.face(), &used).unwrap_err(),
        FontError::UnsupportedOutline
    );

    // 4. Normal TrueType font with `EBDT`/`EBLC` small-size embedded bitmaps AND
    // real vector `glyf` outlines must remain usable as a vector font.
    let ebdt_vector_bytes = font(
        &[square(), square()],
        cmap,
        vec![(*b"EBDT", vec![0u8; 16]), (*b"EBLC", vec![0u8; 16])],
    );
    let ebdt_data =
        FaceData::new(ebdt_vector_bytes, &FontLimits::default()).expect("parse ebdt+glyf");
    assert!(!ebdt_data.is_bitmap_only());
    assert!(ebdt_data.has_vector_outlines());
    assert!(ebdt_data.face().has_bitmap_tables());
    assert!(ebdt_data.face().has_glyph_outline(GlyphId(1)));
    assert!(subset(&ebdt_data.face(), &used).is_ok());
}

#[test]
fn gpos_halt_palt_and_chws_features_return_expected_adjustments() {
    // Build a minimal GPOS v1.0 table with two features:
    // - `halt` -> lookup 0 (SinglePos Format 2: gid 1 => (-500, -500), gid 2 => (0, -500))
    // - `chws` -> lookup 1 (PairPos Format 1: (gid 1, gid 2) => xAdvance -400)
    let mut gpos = Vec::new();
    let push_u16 = |buf: &mut Vec<u8>, v: u16| buf.extend_from_slice(&v.to_be_bytes());
    let push_i16 = |buf: &mut Vec<u8>, v: i16| buf.extend_from_slice(&v.to_be_bytes());

    // Header (10 bytes): major=1, minor=0, scriptList=10, featureList=12, lookupList=42
    push_u16(&mut gpos, 1);
    push_u16(&mut gpos, 0);
    push_u16(&mut gpos, 10); // scriptList
    push_u16(&mut gpos, 12); // featureList
    push_u16(&mut gpos, 42); // lookupList
    // ScriptList at 10 (2 bytes): count=0
    push_u16(&mut gpos, 0);
    // FeatureList at 12 (30 bytes total: 2 + 2*6 = 14 bytes header + two 6-byte FeatureTables = 26 -> pad to 30)
    assert_eq!(gpos.len(), 12);
    push_u16(&mut gpos, 2); // 2 features
    gpos.extend_from_slice(b"chws");
    push_u16(&mut gpos, 14); // offset from featureList -> 26
    gpos.extend_from_slice(b"halt");
    push_u16(&mut gpos, 20); // offset from featureList -> 32
    // FeatureTable `chws` at 26 (6 bytes): params=0, lookupCount=1, lookup[0]=1
    assert_eq!(gpos.len(), 26);
    push_u16(&mut gpos, 0);
    push_u16(&mut gpos, 1);
    push_u16(&mut gpos, 1);
    // FeatureTable `halt` at 32 (6 bytes): params=0, lookupCount=1, lookup[0]=0
    assert_eq!(gpos.len(), 32);
    push_u16(&mut gpos, 0);
    push_u16(&mut gpos, 1);
    push_u16(&mut gpos, 0);
    // Pad 4 bytes to offset 42
    gpos.extend_from_slice(&[0u8; 4]);
    // LookupList at 42: count=2, off0=6 (->48), off1=38 (->80)
    assert_eq!(gpos.len(), 42);
    push_u16(&mut gpos, 2);
    push_u16(&mut gpos, 6);
    push_u16(&mut gpos, 38);
    // Lookup 0 at 48 (SinglePos, 1 subtable at offset 8 -> 56)
    assert_eq!(gpos.len(), 48);
    push_u16(&mut gpos, 1); // type 1 SinglePos
    push_u16(&mut gpos, 0); // flag
    push_u16(&mut gpos, 1); // subTableCount
    push_u16(&mut gpos, 8); // subtable offset -> 56
    // SinglePos Format 2 at 56 (24 bytes -> ends at 80)
    assert_eq!(gpos.len(), 56);
    push_u16(&mut gpos, 2); // format 2
    push_u16(&mut gpos, 16); // coverage offset -> 72
    push_u16(&mut gpos, 0x0005); // valueFormat: XPlacement (0x1) | XAdvance (0x4)
    push_u16(&mut gpos, 2); // valueCount
    push_i16(&mut gpos, -500);
    push_i16(&mut gpos, -500);
    push_i16(&mut gpos, 0);
    push_i16(&mut gpos, -500);
    // Coverage Format 1 at 72 (8 bytes -> ends at 80): count=2, gids=[1, 2]
    assert_eq!(gpos.len(), 72);
    push_u16(&mut gpos, 1);
    push_u16(&mut gpos, 2);
    push_u16(&mut gpos, 1);
    push_u16(&mut gpos, 2);
    // Lookup 1 at 80 (PairPos, 1 subtable at offset 8 -> 88)
    assert_eq!(gpos.len(), 80);
    push_u16(&mut gpos, 2); // type 2 PairPos
    push_u16(&mut gpos, 0); // flag
    push_u16(&mut gpos, 1); // subTableCount
    push_u16(&mut gpos, 8); // subtable offset -> 88
    // PairPos Format 1 at 88: format=1, cov=12 (->100), vf1=4 (XAdvance), vf2=0, pairSetCount=1, pairSetOff=18 (->106)
    assert_eq!(gpos.len(), 88);
    push_u16(&mut gpos, 1);
    push_u16(&mut gpos, 12);
    push_u16(&mut gpos, 0x0004);
    push_u16(&mut gpos, 0);
    push_u16(&mut gpos, 1);
    push_u16(&mut gpos, 18);
    // Coverage Format 1 at 100 (6 bytes): count=1, gid=[1]
    assert_eq!(gpos.len(), 100);
    push_u16(&mut gpos, 1);
    push_u16(&mut gpos, 1);
    push_u16(&mut gpos, 1);
    // PairSet 0 at 106: pairValueCount=1, secondGlyph=2, xAdvance=-400
    assert_eq!(gpos.len(), 106);
    push_u16(&mut gpos, 1);
    push_u16(&mut gpos, 2);
    push_i16(&mut gpos, -400);

    let bytes = font(
        &[square(), square(), square()],
        build_cmap(&[(u32::from('（'), 1), (u32::from('「'), 2)]).unwrap_or_default(),
        vec![(*b"GPOS", gpos)],
    );
    let data = FaceData::new(bytes, &FontLimits::default()).expect("parse gpos font");
    let face = data.face();
    assert!(face.has_kerning());
    assert_eq!(face.punct_halfwidth_adjust(GlyphId(1)), Some((-500, -500)));
    assert_eq!(face.punct_halfwidth_adjust(GlyphId(2)), Some((0, -500)));
    assert_eq!(face.punct_halfwidth_adjust(GlyphId(0)), None);
    assert_eq!(face.chws_adjust(GlyphId(1), GlyphId(2)), Some(-400));
    assert_eq!(face.chws_adjust(GlyphId(2), GlyphId(1)), None);
}

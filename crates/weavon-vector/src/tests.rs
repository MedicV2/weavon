#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Read as _;

use flate2::read::ZlibDecoder;

use crate::{
    Color, Fill, FillRule, GlyphOutliner, GradientStop, GradientUnits, Item, LineCap, LineJoin,
    LinearGradient, Paint, PathSeg, PdfExtGState, PdfTextEmitter, Rgba8, Scene, SpreadMethod,
    Stroke, SvgLimits, TextAnchor, TextItem, Transform, VectorError, emit_pdf,
    emit_pdf_with_gstates, encode_png, parse_svg, render, svg_to_png, svg_to_png_with_outliner,
};

fn decode_and_verify_png(png: &[u8]) -> (u32, u32, Vec<u8>) {
    assert!(png.len() >= 8 + 25 + 12 + 12, "PNG too short");
    assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);

    let mut pos = 8usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut idat = Vec::new();
    let mut saw_ihdr = false;
    let mut saw_iend = false;

    while pos < png.len() {
        let len = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
        let ctype: [u8; 4] = png[pos + 4..pos + 8].try_into().unwrap();
        let data = &png[pos + 8..pos + 8 + len];
        let stored_crc = u32::from_be_bytes(png[pos + 8 + len..pos + 12 + len].try_into().unwrap());
        let computed_crc = reference_crc32(&ctype, data);
        assert_eq!(
            stored_crc,
            computed_crc,
            "CRC mismatch on chunk {:?}",
            std::str::from_utf8(&ctype)
        );
        pos += 12 + len;

        match &ctype {
            b"IHDR" => {
                assert_eq!(len, 13);
                width = u32::from_be_bytes(data[0..4].try_into().unwrap());
                height = u32::from_be_bytes(data[4..8].try_into().unwrap());
                assert_eq!(data[8], 8, "bit depth");
                assert_eq!(data[9], 6, "color type RGBA");
                assert_eq!(data[10], 0);
                assert_eq!(data[11], 0);
                assert_eq!(data[12], 0);
                saw_ihdr = true;
            }
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => {
                assert_eq!(len, 0);
                saw_iend = true;
                break;
            }
            _ => {}
        }
    }
    assert!(saw_ihdr && saw_iend && pos == png.len());

    let mut dec = ZlibDecoder::new(idat.as_slice());
    let mut raw = Vec::new();
    dec.read_to_end(&mut raw).unwrap();

    let row_bytes = (width as usize) * 4;
    assert_eq!(raw.len(), (height as usize) * (row_bytes + 1));
    let mut pixels = vec![0u8; (height as usize) * row_bytes];
    for y in 0..(height as usize) {
        let src = &raw[y * (row_bytes + 1)..(y + 1) * (row_bytes + 1)];
        let filter = src[0];
        let filt = &src[1..];
        let row_start = y * row_bytes;
        for i in 0..row_bytes {
            let a = if i >= 4 { pixels[row_start + i - 4] } else { 0 };
            let b = if y > 0 {
                pixels[row_start - row_bytes + i]
            } else {
                0
            };
            let c = if y > 0 && i >= 4 {
                pixels[row_start - row_bytes + i - 4]
            } else {
                0
            };
            let recon = match filter {
                0 => filt[i],
                1 => filt[i].wrapping_add(a),
                2 => filt[i].wrapping_add(b),
                4 => filt[i].wrapping_add(paeth(a, b, c)),
                other => panic!("unexpected PNG filter {other}"),
            };
            pixels[row_start + i] = recon;
        }
    }
    (width, height, pixels)
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (a, b, c) = (i32::from(a), i32::from(b), i32::from(c));
    let p = a + b - c;
    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

fn reference_crc32(ctype: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &b in ctype.iter().chain(data.iter()) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if (crc & 1) != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[test]
fn css_color_parser_handles_hex_rgb_hsl_and_named_colors() {
    assert_eq!(Color::parse("#f0a"), Some(Color::rgb(255, 0, 170)));
    assert_eq!(Color::parse("#f0a8"), Some(Color::rgba(255, 0, 170, 136)));
    assert_eq!(Color::parse("#123456"), Some(Color::rgb(0x12, 0x34, 0x56)));
    assert_eq!(
        Color::parse("#12345680"),
        Some(Color::rgba(0x12, 0x34, 0x56, 0x80))
    );
    assert_eq!(
        Color::parse("rgb(10, 20, 30)"),
        Some(Color::rgb(10, 20, 30))
    );
    assert_eq!(
        Color::parse("rgba(255, 128, 0, 0.5)"),
        Some(Color::rgba(255, 128, 0, 128))
    );
    assert_eq!(
        Color::parse("rgb(100%, 50%, 0%)"),
        Some(Color::rgb(255, 128, 0))
    );
    assert_eq!(
        Color::parse("rgb(255 0 128 / 50%)"),
        Some(Color::rgba(255, 0, 128, 128))
    );
    assert_eq!(
        Color::parse("hsl(120, 100%, 50%)"),
        Some(Color::rgb(0, 255, 0))
    );
    assert_eq!(Color::parse("transparent"), Some(Color::TRANSPARENT));
    assert_eq!(
        Color::parse("RebeccaPurple"),
        Some(Color::rgb(0x66, 0x33, 0x99))
    );
    assert_eq!(
        Color::parse("cornflowerblue"),
        Some(Color::rgb(0x64, 0x95, 0xED))
    );
    assert_eq!(Color::parse("slategrey"), Color::parse("slategray"));
    assert_eq!(Color::parse("aqua"), Color::parse("cyan"));
    assert_eq!(Color::parse("notacolor"), None);
}

#[test]
fn transform_operations_and_inverse_round_trip() {
    let t = Transform::translate(10.0, -5.0)
        .multiply(Transform::rotate(std::f64::consts::FRAC_PI_2))
        .multiply(Transform::scale(2.0, 3.0));
    let (x, y) = t.apply(4.0, 5.0);
    // scale -> (8, 15), rotate 90deg CW in Y-down -> (-15, 8), translate -> (-5, 3)
    assert!((x - (-5.0)).abs() < 1e-9, "x={x}");
    assert!((y - 3.0).abs() < 1e-9, "y={y}");

    let inv = t.inverse().unwrap();
    let (rx, ry) = inv.apply(x, y);
    assert!((rx - 4.0).abs() < 1e-9 && (ry - 5.0).abs() < 1e-9);

    let skew = Transform::skew_x(std::f64::consts::FRAC_PI_4).multiply(Transform::skew_y(0.0));
    let (sx, sy) = skew.apply(1.0, 2.0);
    assert!((sx - 3.0).abs() < 1e-9 && (sy - 2.0).abs() < 1e-9);
}

#[test]
fn parses_and_renders_all_svg_shapes_path_commands_and_arcs() {
    let svg = br##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120" viewBox="0 0 120 120">
  <rect x="4" y="4" width="30" height="20" rx="5" ry="5" fill="#e63946"/>
  <circle cx="60" cy="18" r="12" fill="royalblue"/>
  <ellipse cx="98" cy="18" rx="14" ry="8" fill="mediumseagreen"/>
  <line x1="6" y1="44" x2="114" y2="44" stroke="#111" stroke-width="3" stroke-linecap="round"/>
  <polyline points="6,56 30,68 54,56" fill="none" stroke="darkorange" stroke-width="2.5" stroke-linejoin="round"/>
  <polygon points="80,52 108,52 94,74" fill="gold" stroke="#333" stroke-width="1.5"/>
  <path d="M10 90 H30 v10 h-15 L10 90 Z" fill="purple"/>
  <path d="M40 95 C45 80 55 80 60 95 S75 110 80 95" fill="none" stroke="teal" stroke-width="2"/>
  <path d="M40 112 Q50 102 60 112 T80 112" fill="none" stroke="crimson" stroke-width="2"/>
  <path d="M90 95 a12,12 0 0124,0 a12,12 0 11-24,0 z" fill="dodgerblue"/>
</svg>"##;

    let limits = SvgLimits::default();
    let (scene, unsupported) = parse_svg(svg, &limits).unwrap();
    assert!(unsupported.is_empty(), "{unsupported:?}");
    assert_eq!(scene.width, 120.0);
    assert_eq!(scene.height, 120.0);
    assert_eq!(scene.items.len(), 10);

    let (png, w, h, unsup) = svg_to_png(svg, 1.0, &limits).unwrap();
    assert!(unsup.is_empty());
    assert_eq!((w, h), (120, 120));
    let (dw, dh, pixels) = decode_and_verify_png(&png);
    assert_eq!((dw, dh), (120, 120));
    let img = Rgba8 {
        width: dw,
        height: dh,
        data: pixels,
    };
    // Verify pixels inside each painted region:
    assert_eq!(
        img.pixel(18, 14),
        Some([0xe6, 0x39, 0x46, 255]),
        "rounded rect"
    );
    assert_eq!(img.pixel(60, 18), Some([0x41, 0x69, 0xe1, 255]), "circle");
    assert_eq!(img.pixel(98, 18), Some([0x3c, 0xb3, 0x71, 255]), "ellipse");
    assert_eq!(img.pixel(94, 60), Some([0xff, 0xd7, 0x00, 255]), "polygon");
    // Center of the arc circle at (102, 95) should be dodgerblue!
    assert_eq!(
        img.pixel(102, 95),
        Some([0x1e, 0x90, 0xff, 255]),
        "compressed elliptical arc circle"
    );
    // Unpainted corner pixel stays transparent.
    assert_eq!(img.pixel(0, 0), Some([0, 0, 0, 0]));
}

#[test]
fn nested_svg_percentages_use_the_local_viewport() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80">
  <svg width="40%" height="25%">
    <rect width="50%" height="50%" fill="red"/>
  </svg>
  <svg y="30" width="40" height="20" viewBox="0 0 8 4">
    <rect width="50%" height="50%" fill="blue"/>
  </svg>
  <svg width="0" height="20"><rect width="100" height="80"/></svg>
  <svg viewBox="0 0 10 8">
    <rect x="80%" y="75%" width="1" height="1" fill="green"/>
  </svg>
  <rect x="50%" y="75%" width="5" height="5"/>
</svg>"#;
    let limits = SvgLimits::default();
    let (scene, _) = parse_svg(svg, &limits).unwrap();
    let img = render(&scene, 1.0, &limits, None).unwrap();

    for (y, color) in [(0, [255, 0, 0, 255]), (30, [0, 0, 255, 255])] {
        assert_eq!(img.pixel(19, y + 9), Some(color));
        assert_eq!(img.pixel(20, y + 9), Some([0, 0, 0, 0]));
        assert_eq!(img.pixel(19, y + 10), Some([0, 0, 0, 0]));
    }
    assert_eq!(img.pixel(85, 65), Some([0, 128, 0, 255]));
    assert_eq!(img.pixel(52, 62), Some([0, 0, 0, 255]));
}

#[test]
fn fill_rules_distinguish_nonzero_and_evenodd() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40">
  <path fill-rule="nonzero" fill="#ff0000"
        d="M5 5 H35 V35 H5 Z M12 12 H28 V28 H12 Z"/>
  <path fill-rule="evenodd" fill="#0000ff"
        d="M45 5 H75 V35 H45 Z M52 12 H68 V28 H52 Z"/>
</svg>"##;

    let (scene, _) = parse_svg(svg, &SvgLimits::default()).unwrap();
    let img = render(&scene, 1.0, &SvgLimits::default(), None).unwrap();
    // NonZero with same-direction nested square: center is filled red.
    assert_eq!(img.pixel(20, 20), Some([255, 0, 0, 255]));
    // EvenOdd with same-direction nested square: center is a transparent hole, border is blue!
    assert_eq!(img.pixel(48, 20), Some([0, 0, 255, 255]));
    assert_eq!(img.pixel(60, 20), Some([0, 0, 0, 0]));
}

#[test]
fn reused_gradient_resolves_percentages_in_each_viewport() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="30">
  <defs><linearGradient id="g" gradientUnits="userSpaceOnUse" x2="100%">
    <stop stop-color="black"/><stop offset="1" stop-color="white"/>
  </linearGradient></defs>
  <rect width="100" height="10" fill="url(#g)"/>
  <svg y="10" width="20" height="10">
    <rect width="20" height="10" fill="url(#g)"/>
  </svg>
  <rect y="20" width="100" height="10" fill="url(#g)"/>
</svg>"##;
    let limits = SvgLimits::default();
    let (scene, _) = parse_svg(svg, &limits).unwrap();
    let img = render(&scene, 1.0, &limits, None).unwrap();
    assert_eq!(img.pixel(9, 15), Some([121, 121, 121, 255]));
    assert_eq!(img.pixel(9, 5), Some([24, 24, 24, 255]));
    assert_eq!(img.pixel(9, 25), img.pixel(9, 5));
}

#[test]
fn gradients_clip_paths_styles_and_transforms_render_accurately() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
  <style>
    rect { fill: #00ff00; }
    .special { fill: #ff00ff; }
  </style>
  <defs>
    <linearGradient id="lg" x1="0%" y1="0%" x2="100%" y2="0%">
      <stop offset="0%" stop-color="#ff0000"/>
      <stop offset="100%" stop-color="#0000ff"/>
    </linearGradient>
    <radialGradient id="rg" cx="50%" cy="50%" r="50%">
      <stop offset="0%" stop-color="#ffffff"/>
      <stop offset="100%" stop-color="#000000"/>
    </radialGradient>
    <clipPath id="clip">
      <rect x="10" y="55" width="30" height="30"/>
    </clipPath>
    <rect id="reusable" x="0" y="0" width="16" height="16" class="special"/>
  </defs>
  <rect x="0" y="0" width="100" height="25" fill="url(#lg)" style="fill: url(#lg)"/>
  <circle cx="75" cy="70" r="20" fill="url(#rg)"/>
  <g clip-path="url(#clip)">
    <rect x="0" y="50" width="50" height="50" style="fill: #00aa00"/>
  </g>
  <use href="#reusable" x="5" y="30"/>
  <rect x="30" y="30" width="15" height="15" display="none" fill="#123456"/>
  <g visibility="hidden">
    <rect x="50" y="30" width="15" height="15" style="fill: #654321"/>
    <rect x="70" y="30" width="15" height="15" visibility="visible" fill="#224466"/>
    <rect x="88" y="30" width="10" height="15" visibility="visible" style="fill: #224466"/>
  </g>
</svg>"##;

    let limits = SvgLimits::default();
    let (scene, unsup) = parse_svg(svg, &limits).unwrap();
    assert!(unsup.is_empty());
    let img = render(&scene, 1.0, &limits, None).unwrap();

    // Linear gradient: left side mostly red, right side mostly blue, middle purple.
    let left = img.pixel(2, 12).unwrap();
    let mid = img.pixel(50, 12).unwrap();
    let right = img.pixel(97, 12).unwrap();
    assert!(left[0] > 230 && left[2] < 25, "left={left:?}");
    assert!(
        (i16::from(mid[0]) - i16::from(mid[2])).abs() < 20,
        "mid={mid:?}"
    );
    assert!(right[2] > 230 && right[0] < 25, "right={right:?}");

    // Radial gradient: center bright, edge dark.
    let center = img.pixel(75, 70).unwrap();
    let edge = img.pixel(93, 70).unwrap();
    assert!(
        center[0] > 220 && edge[0] < 40,
        "center={center:?} edge={edge:?}"
    );

    // ClipPath: inside [10..40, 55..85] is green; outside is transparent!
    assert_eq!(img.pixel(20, 70), Some([0, 0xaa, 0, 255]));
    assert_eq!(img.pixel(5, 70), Some([0, 0, 0, 0]));
    assert_eq!(img.pixel(45, 70), Some([0, 0, 0, 0]));

    // `<use>` + `.special` CSS class rule.
    assert_eq!(img.pixel(12, 38), Some([255, 0, 255, 255]));

    // `display="none"` skipped; `visibility="hidden"` skipped; nested `visibility="visible"` painted.
    // CSS cascade: `<style> rect { fill: #00ff00 }` overrides presentation attr `fill="#224466"`,
    // while inline `style="fill: #224466"` overrides `<style>`.
    assert_eq!(img.pixel(37, 37), Some([0, 0, 0, 0]));
    assert_eq!(img.pixel(57, 37), Some([0, 0, 0, 0]));
    assert_eq!(img.pixel(77, 37), Some([0, 255, 0, 255]));
    assert_eq!(img.pixel(93, 37), Some([0x22, 0x44, 0x66, 255]));
}

#[test]
fn stroked_dashes_and_alpha_blending_work_correctly() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40">
  <rect x="0" y="0" width="40" height="40" fill="#ff0000"/>
  <rect x="0" y="0" width="40" height="40" fill="#0000ff" fill-opacity="0.5"/>
  <line x1="45" y1="20" x2="77" y2="20" stroke="#000000" stroke-width="6"
        stroke-dasharray="8 8" stroke-dashoffset="0"/>
</svg>"##;

    let (scene, _) = parse_svg(svg, &SvgLimits::default()).unwrap();
    let img = render(&scene, 1.0, &SvgLimits::default(), None).unwrap();

    // 50% blue over opaque red => ~(128, 0, 128, 255).
    let blended = img.pixel(20, 20).unwrap();
    assert!((i16::from(blended[0]) - 128).abs() <= 2, "{blended:?}");
    assert_eq!(blended[1], 0);
    assert!((i16::from(blended[2]) - 128).abs() <= 2, "{blended:?}");
    assert_eq!(blended[3], 255);

    // Dashed line: x=49 in dash [45..53], x=57 in gap [53..61], x=65 in dash [61..69].
    assert_eq!(img.pixel(49, 20), Some([0, 0, 0, 255]), "first dash");
    assert_eq!(img.pixel(57, 20), Some([0, 0, 0, 0]), "gap");
    assert_eq!(img.pixel(65, 20), Some([0, 0, 0, 255]), "second dash");
}

#[test]
fn unsupported_features_are_recorded_without_failing() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="60">
  <style>@font-face { font-family: Custom; src: url(a.woff2); }</style>
  <defs>
    <filter id="f"><feGaussianBlur stdDeviation="2"/></filter>
    <mask id="m"><rect width="60" height="60" fill="white"/></mask>
    <pattern id="p" width="10" height="10"><circle cx="5" cy="5" r="3"/></pattern>
  </defs>
  <foreignObject x="0" y="0" width="20" height="20"><div/></foreignObject>
  <image href="https://example.com/photo.png" width="20" height="20"/>
  <rect x="10" y="10" width="40" height="40" filter="url(#f)" mask="url(#m)" fill="url(#p) #00cc44"/>
</svg>"##;

    let (scene, unsupported) = parse_svg(svg, &SvgLimits::default()).unwrap();
    let names: Vec<&str> = unsupported.iter().map(|u| u.feature.as_str()).collect();
    for expected in [
        "@font-face",
        "filter",
        "mask",
        "pattern",
        "foreignObject",
        "image",
    ] {
        assert!(
            names.contains(&expected),
            "missing unsupported feature {expected}: {names:?}"
        );
    }
    // Fallback color `#00cc44` after `url(#p)` still renders cleanly!
    let img = render(&scene, 1.0, &SvgLimits::default(), None).unwrap();
    assert_eq!(img.pixel(30, 30), Some([0x00, 0xcc, 0x44, 255]));
}

#[test]
fn rejects_use_cycles_billion_laughs_and_resource_limits() {
    let limits = SvgLimits::default();

    // Direct self-cycle.
    let direct = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">
      <g id="loop"><use href="#loop"/></g>
      <use href="#loop"/>
    </svg>"##;
    assert!(matches!(
        parse_svg(direct, &limits),
        Err(VectorError::UseCycle(_))
    ));

    // Indirect cycle a -> b -> a.
    let indirect = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">
      <defs>
        <g id="a"><use href="#b"/></g>
        <g id="b"><use href="#a"/></g>
      </defs>
      <use href="#a"/>
    </svg>"##;
    assert!(matches!(
        parse_svg(indirect, &limits),
        Err(VectorError::UseCycle(_))
    ));

    // Exponential billion-laughs `<use>` DAG bomb (2^14 = 16,384 expansions > 1,024 limit).
    let mut bomb = String::from(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><rect id="g0" width="1" height="1"/>"##,
    );
    for i in 1..=14 {
        bomb.push_str(&format!(
            r##"<g id="g{i}"><use href="#g{}"/><use href="#g{}"/></g>"##,
            i - 1,
            i - 1
        ));
    }
    bomb.push_str(r##"</defs><use href="#g14"/></svg>"##);
    assert_eq!(
        parse_svg(bomb.as_bytes(), &limits),
        Err(VectorError::LimitExceeded("max_use_expansions"))
    );

    // Byte limit.
    let tiny = SvgLimits {
        max_bytes: 10,
        ..SvgLimits::default()
    };
    assert_eq!(
        parse_svg(b"<svg width='1' height='1'/>", &tiny),
        Err(VectorError::LimitExceeded("max_bytes"))
    );

    // Depth limit.
    let deep = format!("<svg>{}{}</svg>", "<g>".repeat(80), "</g>".repeat(80));
    assert_eq!(
        parse_svg(deep.as_bytes(), &limits),
        Err(VectorError::LimitExceeded("max_depth"))
    );

    // Raster dimension limit.
    let huge = br##"<svg xmlns="http://www.w3.org/2000/svg" width="5000" height="10"/>"##;
    let (scene, _) = parse_svg(huge, &limits).unwrap();
    assert_eq!(
        render(&scene, 1.0, &limits, None),
        Err(VectorError::LimitExceeded("max_raster_dim"))
    );
}

#[test]
fn pdf_emitter_emits_valid_operators_clips_gradients_and_text_hook() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50" viewBox="0 0 100 50">
  <defs>
    <clipPath id="c"><rect x="5" y="5" width="90" height="40"/></clipPath>
    <linearGradient id="g"><stop offset="0" stop-color="#ff0000"/><stop offset="1" stop-color="#0000ff"/></linearGradient>
  </defs>
  <path d="M10 10 Q30 0 50 10 L50 40 Z" fill="#112233" stroke="#445566" stroke-width="2"
        stroke-linecap="round" stroke-linejoin="bevel" stroke-dasharray="4 2" clip-path="url(#c)"/>
  <rect x="60" y="10" width="30" height="30" fill="url(#g)"/>
  <text x="50" y="25" font-size="12" text-anchor="middle" fill="#000000">Hello</text>
</svg>"##;

    let (scene, _) = parse_svg(svg, &SvgLimits::default()).unwrap();

    // 1. Default fallback text emitter (None) emits vector strokes for text.
    let mut pdf_fallback = String::new();
    emit_pdf(&scene, &mut pdf_fallback, None);
    assert!(pdf_fallback.starts_with("q\n1 0 0 -1 0 50 cm\n"));
    assert!(pdf_fallback.ends_with("Q\n"));
    assert!(pdf_fallback.contains("W n\n"), "clip path");
    assert!(pdf_fallback.contains(" c\n"), "quad elevated to cubic");
    assert!(
        pdf_fallback.contains("1 J\n2 j\n"),
        "round cap + bevel join"
    );
    assert!(pdf_fallback.contains("[4 2] 0 d\n"), "dash array");
    assert!(pdf_fallback.contains("B\n"), "combined fill+stroke");
    assert!(pdf_fallback.contains("S\n"), "fallback stroked text");

    // 2. Custom PdfTextEmitter receives TextItem and writes native BT..ET block.
    struct MockPdfText {
        seen: Vec<String>,
    }
    impl PdfTextEmitter for MockPdfText {
        fn emit_text(&mut self, item: &TextItem, out: &mut String) -> bool {
            self.seen.push(item.text.clone());
            out.push_str("BT /F1 12 Tf (Hello) Tj ET\n");
            true
        }
    }
    let mut mock = MockPdfText { seen: Vec::new() };
    let mut pdf_native = String::new();
    emit_pdf(&scene, &mut pdf_native, Some(&mut mock));
    assert_eq!(mock.seen, vec!["Hello"]);
    assert!(pdf_native.contains("BT /F1 12 Tf (Hello) Tj ET\n"));
}

#[test]
fn text_rasterizes_with_builtin_fallback_and_custom_outliner() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="40">
  <text x="60" y="26" font-size="18" text-anchor="middle" fill="#111111">HI</text>
</svg>"##;

    // 1. Built-in ASCII vector stroke fallback produces non-blank dark pixels.
    let (png, w, h, _) = svg_to_png(svg, 1.0, &SvgLimits::default()).unwrap();
    let (_, _, pixels) = decode_and_verify_png(&png);
    let opaque_count = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] > 128)
        .count();
    assert_eq!((w, h), (120, 40));
    assert!(
        opaque_count > 30,
        "expected visible fallback text pixels, got {opaque_count}"
    );

    // 2. Custom GlyphOutliner fills a solid block where the text sits.
    struct BoxOutliner;
    impl GlyphOutliner for BoxOutliner {
        fn outline_text(&self, item: &TextItem, sink: &mut Vec<PathSeg>) -> bool {
            sink.extend_from_slice(&[
                PathSeg::MoveTo(item.x - 10.0, item.y - 10.0),
                PathSeg::LineTo(item.x + 10.0, item.y - 10.0),
                PathSeg::LineTo(item.x + 10.0, item.y),
                PathSeg::LineTo(item.x - 10.0, item.y),
                PathSeg::Close,
            ]);
            true
        }
    }
    let (png2, _, _, _) =
        svg_to_png_with_outliner(svg, 1.0, &SvgLimits::default(), Some(&BoxOutliner)).unwrap();
    let (w2, h2, px2) = decode_and_verify_png(&png2);
    let img2 = Rgba8 {
        width: w2,
        height: h2,
        data: px2,
    };
    assert_eq!(img2.pixel(60, 21), Some([0x11, 0x11, 0x11, 255]));
}

#[test]
fn png_encoder_round_trips_exact_rgba_pixels() {
    let mut data = Vec::with_capacity(16 * 12 * 4);
    for y in 0..12u8 {
        for x in 0..16u8 {
            data.extend_from_slice(&[x * 16, y * 20, x.wrapping_add(y) * 9, 255 - x * 10]);
        }
    }
    let img = Rgba8 {
        width: 16,
        height: 12,
        data: data.clone(),
    };
    let encoded = encode_png(&img).unwrap();
    let (w, h, decoded) = decode_and_verify_png(&encoded);
    assert_eq!((w, h), (16, 12));
    assert_eq!(decoded, data);
}

#[test]
fn renders_weavon_diagram_svg_with_markers_and_negative_viewbox() {
    let diagram_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="-16 -16 220 96" width="220" height="96" role="img" aria-label="Flowchart" font-family="sans-serif" font-size="14">
<defs>
<marker id="rd-12345678-arrow" viewBox="0 0 10 10" refX="10" refY="5" markerWidth="8" markerHeight="8" orient="auto-start-reverse"><path d="M0 0 L10 5 L0 10 z" fill="#333333"/></marker>
</defs>
<rect x="0" y="0" width="72" height="44" rx="6" fill="#eef2ff" stroke="#333333"/>
<text x="36" y="22" text-anchor="middle" dominant-baseline="central"><tspan x="36" dy="0">Start</tspan></text>
<path d="M72 22 L120 22" fill="none" stroke="#333333" stroke-width="1.5" marker-end="url(#rd-12345678-arrow)"/>
<rect x="120" y="0" width="68" height="44" fill="#eef2ff" stroke="#333333"/>
<text x="154" y="22" text-anchor="middle" dominant-baseline="central">End</text>
</svg>"##;

    let limits = SvgLimits::default();
    let (scene, unsup) = parse_svg(diagram_svg, &limits).unwrap();
    assert!(unsup.is_empty(), "{unsup:?}");
    let mut pdf = String::new();
    emit_pdf(&scene, &mut pdf, None);
    assert!(pdf.contains("16 16 cm") || pdf.contains("1 0 0 1 16 16 cm"));

    let (png, w, h, _) = svg_to_png(diagram_svg, 1.0, &limits).unwrap();
    assert_eq!((w, h), (220, 96));
    let (dw, dh, px) = decode_and_verify_png(&png);
    let img = Rgba8 {
        width: dw,
        height: dh,
        data: px,
    };
    // Node box interior (shifted by +16, +16 from viewBox) should be #eef2ff.
    assert_eq!(img.pixel(22, 22), Some([0xee, 0xf2, 0xff, 255]));
    // Arrowhead tip near (120 + 16 - 4, 22 + 16) = (132, 38) should be #333333.
    assert_eq!(img.pixel(132, 38), Some([0x33, 0x33, 0x33, 255]));
}

#[test]
fn scene_image_item_blits_into_raster_output() {
    let scene = Scene {
        width: 20.0,
        height: 20.0,
        view_box: None,
        items: vec![
            Item::Image {
                x: 4.0,
                y: 4.0,
                width: 8.0,
                height: 8.0,
                rgba_width: 1,
                rgba_height: 1,
                rgba: vec![0x12, 0x34, 0x56, 0xff],
                transform: Transform::identity(),
                opacity: 1.0,
            },
            Item::Text(TextItem {
                text: "A".to_owned(),
                x: 15.0,
                y: 16.0,
                font_family: "sans-serif".to_owned(),
                font_size: 10.0,
                bold: true,
                italic: true,
                anchor: TextAnchor::Middle,
                fill: Some(Fill {
                    paint: Paint::Solid(Color::BLACK),
                    rule: FillRule::NonZero,
                    opacity: 1.0,
                }),
                stroke: Some(Stroke {
                    cap: LineCap::Square,
                    join: LineJoin::Miter,
                    ..Stroke::default()
                }),
                transform: Transform::identity(),
            }),
        ],
    };
    let img = render(&scene, 1.0, &SvgLimits::default(), None).unwrap();
    assert_eq!(img.pixel(8, 8), Some([0x12, 0x34, 0x56, 255]));
    assert_eq!(img.pixel(0, 0), Some([0, 0, 0, 0]));
}

#[test]
fn advanced_gradients_obb_clip_and_caps_joins_render_cleanly() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80">
  <defs>
    <linearGradient id="base">
      <stop offset="0%" stop-color="#ff0000"/>
      <stop offset="100%" stop-color="#0000ff"/>
    </linearGradient>
    <linearGradient id="reflected" href="#base" x1="0" y1="0" x2="20" y2="0"
                    gradientUnits="userSpaceOnUse" spreadMethod="reflect"/>
    <radialGradient id="focal" cx="50%" cy="50%" r="50%" fx="25%" fy="50%" spreadMethod="repeat">
      <stop offset="0%" stop-color="#ffffff"/>
      <stop offset="100%" stop-color="#00aa00"/>
    </radialGradient>
    <clipPath id="obb" clipPathUnits="objectBoundingBox">
      <rect x="0.25" y="0.25" width="0.5" height="0.5"/>
    </clipPath>
  </defs>
  <rect x="0" y="0" width="60" height="20" fill="url(#reflected)"/>
  <circle cx="90" cy="25" r="20" fill="url(#focal)"/>
  <rect x="0" y="30" width="40" height="40" fill="#ff8800" clip-path="url(#obb)"/>
  <path d="M50 55 L65 40 L80 55" fill="none" stroke="#111" stroke-width="6"
        stroke-linecap="square" stroke-linejoin="miter" stroke-miterlimit="1.2"/>
  <path d="M88 55 L100 42 L112 55" fill="none" stroke="#222" stroke-width="6"
        stroke-linecap="round" stroke-linejoin="round"/>
</svg>"##;

    let limits = SvgLimits::default();
    let (scene, unsup) = parse_svg(svg, &limits).unwrap();
    assert!(unsup.is_empty());

    let mut pdf = String::new();
    emit_pdf(&scene, &mut pdf, None);
    assert!(pdf.contains("W n\n"));
    assert!(pdf.contains("2 J\n"));
    assert!(pdf.contains("1 J\n1 j\n"));

    let img = render(&scene, 1.0, &limits, None).unwrap();
    // Reflected gradient: x=2 red, x=20 blue, x=39 red again!
    let p_start = img.pixel(1, 10).unwrap();
    let p_turn = img.pixel(20, 10).unwrap();
    let p_back = img.pixel(39, 10).unwrap();
    assert!(p_start[0] > 220, "p_start={p_start:?}");
    assert!(p_turn[2] > 220, "p_turn={p_turn:?}");
    assert!(p_back[0] > 220, "p_back={p_back:?}");

    // Focal radial gradient: bright near focal point (80, 25), greener near right edge (108, 25).
    let p_focal = img.pixel(80, 25).unwrap();
    let p_outer = img.pixel(108, 25).unwrap();
    assert!(
        p_focal[0] > p_outer[0] + 100,
        "focal={p_focal:?} outer={p_outer:?}"
    );

    // objectBoundingBox clipPath on [0..40, 30..70] keeps [10..30, 40..60] only.
    assert_eq!(img.pixel(20, 50), Some([0xff, 0x88, 0x00, 255]));
    assert_eq!(img.pixel(5, 50), Some([0, 0, 0, 0]));
}

#[test]
fn zero_length_dash_and_huge_coords_terminate_fast() {
    let limits = SvgLimits::default();

    // Blocker B2 adversarial SVG: huge line + zero-length dash + tiny gap.
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="40">
  <line x1="0" y1="20" x2="1e15" y2="20" stroke="#000000" stroke-width="2" stroke-dasharray="0 0.001"/>
  <line x1="0" y1="10" x2="1e15" y2="10" stroke="#ff0000" stroke-width="4" stroke-dasharray="8 8"/>
  <line x1="0" y1="30" x2="80" y2="30" stroke="#00aa00" stroke-width="2" stroke-dasharray="-5 5"/>
  <line x1="0" y1="36" x2="80" y2="36" stroke="#0000ff" stroke-width="2" stroke-dasharray="0 0"/>
</svg>"##;

    let started = std::time::Instant::now();
    let (scene, _) = parse_svg(svg, &limits).unwrap();
    let img = render(&scene, 1.0, &limits, None).unwrap();
    assert!(
        started.elapsed().as_secs() < 2,
        "dash rendering took {:?}",
        started.elapsed()
    );
    // Visible portion of the clipped huge dashed red line renders dashes and gaps accurately.
    assert_eq!(img.pixel(4, 10), Some([255, 0, 0, 255]), "first red dash");
    assert_eq!(img.pixel(12, 10), Some([0, 0, 0, 0]), "first red gap");
    assert_eq!(img.pixel(20, 10), Some([255, 0, 0, 255]), "second red dash");
    // Negative and zero-cycle dash arrays are ignored (rendered as solid lines).
    assert_eq!(img.pixel(40, 30), Some([0, 0xaa, 0, 255]));
    assert_eq!(img.pixel(40, 36), Some([0, 0, 255, 255]));

    // Direct Scene API with non-finite dash values and huge coordinates must also terminate fast.
    let hostile_scene = Scene {
        width: 64.0,
        height: 64.0,
        view_box: None,
        items: vec![Item::Path {
            segs: vec![PathSeg::MoveTo(-1e15, 32.0), PathSeg::LineTo(1e15, 32.0)],
            fill: None,
            stroke: Some(Stroke {
                paint: Paint::Solid(Color::BLACK),
                width: 2.0,
                dash_array: vec![0.0, 1e-9],
                dash_offset: f64::NAN,
                ..Stroke::default()
            }),
            transform: Transform::identity(),
            clip: None,
            opacity: 1.0,
        }],
    };
    let started = std::time::Instant::now();
    render(&hostile_scene, 1.0, &limits, None).unwrap();
    assert!(started.elapsed().as_secs() < 2);
}

#[test]
fn rejects_use_text_fanout_dos_before_allocation() {
    let limits = SvgLimits::default();

    // 200 <text> elements inside <g id="t">, expanded 300 times = 60,000 > MAX_SCENE_ITEMS (50,000).
    let mut fanout = String::from(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><g id="t">"##,
    );
    for _ in 0..200 {
        fanout.push_str(r##"<text x="1" y="1"><tspan>hi</tspan></text>"##);
    }
    fanout.push_str("</g></defs>");
    for _ in 0..300 {
        fanout.push_str(r##"<use href="#t"/>"##);
    }
    fanout.push_str("</svg>");
    assert_eq!(
        parse_svg(fanout.as_bytes(), &limits),
        Err(VectorError::LimitExceeded("max_scene_items"))
    );

    // Text-byte amplification via <use>: 100 KB text expanded 100 times = 10 MB > 4 MiB cap.
    let big_text = "A".repeat(100_000);
    let mut text_amp = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><text id="b">{big_text}</text></defs>"##
    );
    for _ in 0..100 {
        text_amp.push_str(r##"<use href="#b"/>"##);
    }
    text_amp.push_str("</svg>");
    assert_eq!(
        parse_svg(text_amp.as_bytes(), &limits),
        Err(VectorError::LimitExceeded("max_text_bytes"))
    );
}

#[test]
fn rejects_huge_cubic_curve_explosion_via_point_budget() {
    let limits = SvgLimits::default();

    // 500 extreme cubic curves spanning the viewport would subdivide into ~512,000 points
    // without MAX_TOTAL_FLATTENED_POINTS (250,000).
    let mut d = String::from("M0 10 ");
    for i in 0..500 {
        let y = 10 + (i % 60);
        d.push_str(&format!("C 1000000 {y} -1000000 {} 90 {} ", y + 20, y + 5));
    }
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><path d="{d}" fill="#000"/></svg>"##
    );
    let (scene, _) = parse_svg(svg.as_bytes(), &limits).unwrap();
    let started = std::time::Instant::now();
    let res = render(&scene, 1.0, &limits, None);
    assert_eq!(res, Err(VectorError::LimitExceeded("max_flattened_points")));
    assert!(started.elapsed().as_secs() < 2);
}

#[test]
fn decreasing_gradient_offsets_keep_the_color_transition_in_place() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="5" height="1">
  <defs><linearGradient id="g">
    <stop offset="50%" stop-color="red"/>
    <stop offset="25%" stop-color="blue"/>
    <stop offset="100%" stop-color="blue"/>
  </linearGradient></defs>
  <rect width="5" height="1" fill="url(#g)"/>
</svg>"##;
    let limits = SvgLimits::default();
    let (scene, _) = parse_svg(svg, &limits).unwrap();
    let img = render(&scene, 1.0, &limits, None).unwrap();
    assert_eq!(img.pixel(1, 0), Some([255, 0, 0, 255]));
    assert_eq!(img.pixel(2, 0), Some([0, 0, 255, 255]));
    assert_eq!(img.pixel(3, 0), Some([0, 0, 255, 255]));
}

#[test]
fn caps_gradient_stops_at_parse_time_and_binary_searches_in_raster() {
    let limits = SvgLimits::default();

    // 1. Parse-time cap on a 40,000-stop SVG gradient.
    let mut svg = String::from(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40"><defs><linearGradient id="g">"##,
    );
    for i in 0..40_000 {
        let pct = (i as f64 / 39_999.0) * 100.0;
        svg.push_str(&format!(
            r##"<stop offset="{pct:.4}%" stop-color="#ff0000"/>"##
        ));
    }
    svg.push_str(
        r##"</linearGradient></defs><rect width="80" height="40" fill="url(#g)"/></svg>"##,
    );
    let started = std::time::Instant::now();
    let (scene, _) = parse_svg(svg.as_bytes(), &limits).unwrap();
    let Item::Path {
        fill: Some(Fill {
            paint: Paint::LinearGradient(grad),
            ..
        }),
        ..
    } = &scene.items[0]
    else {
        panic!("expected linear gradient item");
    };
    assert!(
        grad.stops.len() <= crate::svg::MAX_GRADIENT_STOPS,
        "got {} stops",
        grad.stops.len()
    );
    render(&scene, 1.0, &limits, None).unwrap();
    assert!(started.elapsed().as_secs() < 2);

    // 2. Direct Scene with 40,000 stops: binary search renders quickly and accurately.
    let stops: Vec<GradientStop> = (0..40_000)
        .map(|i| {
            let f = i as f64 / 39_999.0;
            GradientStop {
                offset: f,
                color: Color::rgb(
                    (f * 255.0).round() as u8,
                    0,
                    ((1.0 - f) * 255.0).round() as u8,
                ),
            }
        })
        .collect();
    let direct = Scene {
        width: 100.0,
        height: 40.0,
        view_box: None,
        items: vec![Item::Path {
            segs: vec![
                PathSeg::MoveTo(0.0, 0.0),
                PathSeg::LineTo(100.0, 0.0),
                PathSeg::LineTo(100.0, 40.0),
                PathSeg::LineTo(0.0, 40.0),
                PathSeg::Close,
            ],
            fill: Some(Fill {
                paint: Paint::LinearGradient(LinearGradient {
                    x1: 0.0,
                    y1: 0.0,
                    x2: 1.0,
                    y2: 0.0,
                    units: GradientUnits::ObjectBoundingBox,
                    spread: SpreadMethod::Pad,
                    transform: Transform::identity(),
                    stops,
                }),
                rule: FillRule::NonZero,
                opacity: 1.0,
            }),
            stroke: None,
            transform: Transform::identity(),
            clip: None,
            opacity: 1.0,
        }],
    };
    let started = std::time::Instant::now();
    let img = render(&direct, 1.0, &limits, None).unwrap();
    assert!(started.elapsed().as_secs() < 2);
    let left = img.pixel(1, 20).unwrap();
    let right = img.pixel(98, 20).unwrap();
    assert!(left[2] > 240 && left[0] < 15, "left={left:?}");
    assert!(right[0] > 240 && right[2] < 15, "right={right:?}");
}

#[test]
fn inherited_clip_is_shared_and_clip_mask_buffer_is_reused() {
    let mut svg = String::from(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40"><defs><clipPath id="c"><rect x="10" y="10" width="60" height="20"/></clipPath></defs><g clip-path="url(#c)">"##,
    );
    for i in 0..50 {
        svg.push_str(&format!(
            r##"<rect x="{}" y="0" width="4" height="40" fill="#1188cc"/>"##,
            i * 2
        ));
    }
    svg.push_str("</g></svg>");

    let (scene, _) = parse_svg(svg.as_bytes(), &SvgLimits::default()).unwrap();
    assert_eq!(scene.items.len(), 50);
    let Item::Path {
        clip: Some(first_clip),
        ..
    } = &scene.items[0]
    else {
        panic!("expected clipped first item");
    };
    for item in &scene.items[1..] {
        let Item::Path { clip: Some(c), .. } = item else {
            panic!("expected clipped item");
        };
        assert!(
            std::sync::Arc::ptr_eq(first_clip, c),
            "inherited clip must be shared via Arc without cloning per child"
        );
    }

    let img = render(&scene, 1.0, &SvgLimits::default(), None).unwrap();
    assert_eq!(img.pixel(20, 20), Some([0x11, 0x88, 0xcc, 255]));
    assert_eq!(img.pixel(20, 2), Some([0, 0, 0, 0]));
    assert_eq!(img.pixel(2, 20), Some([0, 0, 0, 0]));
}

#[test]
fn pdf_emitter_union_clip_finite_nums_singular_cm_and_extgstate() {
    // 1. Disjoint <clipPath> children must emit ONE compound path before a single `W n` (UNION).
    let clip_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="40">
  <defs>
    <clipPath id="two">
      <rect x="5" y="5" width="20" height="30"/>
      <rect x="75" y="5" width="20" height="30"/>
    </clipPath>
  </defs>
  <rect x="0" y="0" width="100" height="40" fill="#ff0000" clip-path="url(#two)"/>
</svg>"##;
    let (clip_scene, _) = parse_svg(clip_svg, &SvgLimits::default()).unwrap();
    let mut clip_pdf = String::new();
    emit_pdf(&clip_scene, &mut clip_pdf, None);
    assert_eq!(
        clip_pdf.matches("W n\n").count(),
        1,
        "two disjoint clip rects must share ONE compound W n: {clip_pdf}"
    );
    let wn_pos = clip_pdf.find("W n\n").unwrap();
    let before_wn = &clip_pdf[..wn_pos];
    assert!(
        before_wn.contains("5 5 m\n") && before_wn.contains("75 5 m\n"),
        "both disjoint clip subpaths must precede W n: {before_wn}"
    );
    // Rasterizer also preserves union of both disjoint clip rects.
    let clip_img = render(&clip_scene, 1.0, &SvgLimits::default(), None).unwrap();
    assert_eq!(clip_img.pixel(15, 20), Some([255, 0, 0, 255]));
    assert_eq!(clip_img.pixel(50, 20), Some([0, 0, 0, 0]));
    assert_eq!(clip_img.pixel(85, 20), Some([255, 0, 0, 255]));

    // 2. Extreme coordinates / NaN / infinity never emit `inf` or `NaN` in PDF streams.
    let extreme_scene = Scene {
        width: 100.0,
        height: 100.0,
        view_box: None,
        items: vec![
            Item::Path {
                segs: vec![
                    PathSeg::MoveTo(1.0e308, -1.0e308),
                    PathSeg::LineTo(f64::INFINITY, f64::NAN),
                    PathSeg::LineTo(10.0, 20.0),
                    PathSeg::Close,
                ],
                fill: Some(Fill::default()),
                stroke: None,
                transform: Transform::identity(),
                clip: None,
                opacity: 1.0,
            },
            // 3. Singular zero-determinant transforms (`scale(0)`, `scale(1e-7)`) are culled.
            Item::Path {
                segs: vec![
                    PathSeg::MoveTo(0.0, 0.0),
                    PathSeg::LineTo(10.0, 0.0),
                    PathSeg::LineTo(10.0, 10.0),
                    PathSeg::Close,
                ],
                fill: Some(Fill::default()),
                stroke: None,
                transform: Transform::scale(0.0, 0.0),
                clip: None,
                opacity: 1.0,
            },
            Item::Path {
                segs: vec![
                    PathSeg::MoveTo(0.0, 0.0),
                    PathSeg::LineTo(10.0, 0.0),
                    PathSeg::LineTo(10.0, 10.0),
                    PathSeg::Close,
                ],
                fill: Some(Fill::default()),
                stroke: None,
                transform: Transform::scale(1e-7, 1e-7),
                clip: None,
                opacity: 1.0,
            },
        ],
    };
    let mut extreme_pdf = String::new();
    emit_pdf(&extreme_scene, &mut extreme_pdf, None);
    let lower = extreme_pdf.to_ascii_lowercase();
    assert!(!lower.contains("inf"), "PDF emitted inf: {extreme_pdf}");
    assert!(!lower.contains("nan"), "PDF emitted NaN: {extreme_pdf}");
    assert!(
        !extreme_pdf.contains("0 0 0 0 0 0 cm"),
        "PDF emitted singular cm: {extreme_pdf}"
    );

    // 4. `emit_pdf_with_gstates` emits `/GSn gs` for non-opaque alpha while `emit_pdf` stays compatible.
    let alpha_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="40">
  <rect x="0" y="0" width="20" height="20" fill="#ff0000" fill-opacity="0.5"/>
  <rect x="25" y="0" width="20" height="20" fill="#00ff00" fill-opacity="0.5"/>
  <rect x="50" y="0" width="20" height="20" fill="#0000ff" stroke="#111111" stroke-width="2"
        opacity="0.5" fill-opacity="0.8" stroke-opacity="0.5"/>
</svg>"##;
    let (alpha_scene, _) = parse_svg(alpha_svg, &SvgLimits::default()).unwrap();

    let mut legacy_pdf = String::new();
    emit_pdf(&alpha_scene, &mut legacy_pdf, None);
    assert!(
        !legacy_pdf.contains(" gs\n"),
        "legacy emit_pdf must not emit /GSn gs: {legacy_pdf}"
    );

    let mut gs_pdf = String::new();
    let gstates = emit_pdf_with_gstates(&alpha_scene, &mut gs_pdf, None);
    assert_eq!(
        gstates,
        vec![
            PdfExtGState {
                name: "GS1".to_owned(),
                fill_alpha: 0.5,
                stroke_alpha: 1.0,
            },
            PdfExtGState {
                name: "GS2".to_owned(),
                fill_alpha: 0.4,
                stroke_alpha: 0.25,
            },
        ]
    );
    assert_eq!(gs_pdf.matches("/GS1 gs\n").count(), 2, "{gs_pdf}");
    assert_eq!(gs_pdf.matches("/GS2 gs\n").count(), 1, "{gs_pdf}");
}

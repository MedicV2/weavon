use weavon_pages::Color;

use super::{font, only_page, pdf, run, stream};

#[test]
fn fill_and_stroke_text_with_a_clear_fill_shows_its_stroke() {
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /Contents 5 0 R /Resources << /Font << /F1 4 0 R >> \
          /ExtGState << /Clear << /ca 0 /CA 1 >> >> >> >>"
            .to_vec(),
        font().into_bytes(),
        stream(
            "",
            b"/Clear gs 1 0 0 RG BT /F1 10 Tf\n\
              2 Tr 100 600 Td (Outlined) Tj\n\
              6 Tr 0 -20 Td (Clipped) Tj\n\
              0 Tr 0 -20 Td (Filled) Tj ET",
        ),
    ];
    let page = only_page(&pdf(&objects));
    let red = Color::Rgba {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    };
    for text in ["Outlined", "Clipped"] {
        let shown = run(&page, text);
        assert!(!shown.is_invisible(), "{shown:?}");
        assert_eq!((shown.color, shown.opacity), (red, 1.0), "{text}");
    }
    assert!(run(&page, "Filled").is_invisible());
}

#[test]
fn a_separation_colour_is_its_tint_in_the_alternate_space() {
    let spaces = "/Cyan [/Separation /Cyan /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                  /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1 >>] \
                  /Sampled [/Separation /Sampled /DeviceGray 6 0 R] \
                  /Stitched [/Separation /Stitched /DeviceRGB << /FunctionType 3 /Domain [0 1] \
                  /Functions [<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [0 0 0] /N 1 >> \
                  << /FunctionType 2 /Domain [0 1] /C0 [0 0 1] /C1 [1 0 1] /N 1 >>] \
                  /Bounds [0.5] /Encode [0 1 0 1] >>] \
                  /Calculated [/Separation /Calculated /DeviceRGB 7 0 R] \
                  /Profiled [/Separation /Profiled [/ICCBased 8 0 R] << /FunctionType 2 \
                  /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] \
                  /Calibrated [/Separation /Calibrated [/CalRGB << /WhitePoint [0.9505 1 1.089] >>] \
                  << /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [0 1 0] /N 1 >>] \
                  /Broken [/Separation /Broken /DeviceRGB << /FunctionType 9 /Domain [0 1] >>]";
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /Contents 5 0 R /Resources << /Font << /F1 4 0 R >> \
             /ColorSpace << {spaces} >> >> >>"
        )
        .into_bytes(),
        font().into_bytes(),
        stream(
            "",
            b"BT /F1 10 Tf /Cyan cs 100 700 Td (Initial) Tj\n\
              /Cyan cs 1 scn 0 -20 Td (Cyan) Tj\n\
              /Sampled cs 0.5 scn 0 -20 Td (Sampled) Tj\n\
              /Stitched cs 0.75 scn 0 -20 Td (Stitched) Tj\n\
              /Calculated cs 1 scn 0 -20 Td (Calculated) Tj\n\
              /Calculated cs 0.2 scn 0 -20 Td (Light) Tj\n\
              /Profiled cs 1 scn 0 -20 Td (Profiled) Tj\n\
              /Calibrated cs 1 scn 0 -20 Td (Calibrated) Tj\n\
              /Broken cs 0.25 scn 0 -20 Td (Broken) Tj ET",
        ),
        stream(
            "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [2] /BitsPerSample 8",
            &[255, 0],
        ),
        stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1]",
            b"{ dup 0.5 gt { 0.5 mul 1 exch 0 } { pop 0 0 1 } ifelse }",
        ),
        stream("/N 4", b""),
    ];
    let page = only_page(&pdf(&objects));
    let rgb = |r, g, b| Color::Rgba { r, g, b, a: 255 };
    let cmyk = |c, m, y, k| Color::Cmyk { c, m, y, k };
    let expected = [
        ("Initial", cmyk(255, 0, 0, 0)),
        ("Cyan", cmyk(255, 0, 0, 0)),
        ("Sampled", Color::Gray { level: 128 }),
        ("Stitched", rgb(128, 0, 255)),
        ("Calculated", rgb(255, 128, 0)),
        ("Light", rgb(0, 0, 255)),
        ("Profiled", cmyk(0, 255, 0, 0)),
        ("Calibrated", rgb(0, 255, 0)),
        ("Broken", Color::Gray { level: 191 }),
    ];
    for (text, color) in expected {
        assert_eq!(run(&page, text).color, color, "{text}");
    }
}

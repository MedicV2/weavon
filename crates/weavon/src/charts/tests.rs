use weavon_ast::{Attr, Block, Pandoc};
use weavon_core::{Context, PureHost};

use super::*;

fn assert_svg(svg: &str) {
    assert!(
        svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\""),
        "{svg}"
    );
    assert!(svg.contains(" role=\"img\""));
    assert!(svg.ends_with("</svg>"));
    assert!(
        !svg.contains("\n\n"),
        "a blank line ends a Markdown HTML block"
    );
    assert!(!svg.contains("NaN") && !svg.contains("inf"), "{svg}");
    for tag in ["svg", "text"] {
        let open =
            svg.matches(&format!("<{tag} ")).count() + svg.matches(&format!("<{tag}>")).count();
        let close = svg.matches(&format!("</{tag}>")).count();
        assert_eq!(open, close, "<{tag}> in {svg}");
    }
}

fn render_inline(spec: &str) -> String {
    let mut ctx = Context::pure();
    render_chart_svg(spec, &ChartOptions::default(), &mut ctx)
        .unwrap_or_else(|err| panic!("chart failed: {err}"))
}

fn code_block(class: &str, text: &str) -> Block {
    Block::code_block(
        Attr {
            id: Default::default(),
            classes: vec![class.into()],
            attributes: Vec::new(),
        },
        text.into(),
    )
}

#[cfg(feature = "format-markdown")]
#[test]
fn bar_chart_multi_series_legend_and_negative_values() {
    let spec = r#"
type: bar
title: Quarterly Net Income
x_label: Quarter
y_label: USD (M)
labels: [Q1, Q2, Q3, Q4]
series:
  - name: "2025"
    values: [12, -5, 18, 24]
  - name: "2026"
    values: [16, 4, -8, 31]
"#;
    let svg = render_inline(spec);
    assert_svg(&svg);
    for expected in [
        "Quarterly Net Income",
        "Quarter",
        "USD (M)",
        ">Q1<",
        ">Q4<",
        ">2025<",
        ">2026<",
        ">0<",
        "#0072B2",
        "#E69F00",
    ] {
        assert!(svg.contains(expected), "{expected}: {svg}");
    }
    // 8 bars + backdrop + 2 legend swatches = at least 11 rects.
    assert!(svg.matches("<rect ").count() >= 11, "{svg}");
}

#[test]
fn line_chart_multi_series_markers_and_json_spec() {
    let spec = r#"{
        "type": "line",
        "title": "Latency",
        "x_label": "Build",
        "y_label": "ms",
        "labels": ["v1", "v2", "v3", "v4"],
        "series": [
            {"name": "p50", "values": [12.5, 11.0, 9.8, 8.4]},
            {"name": "p99", "values": [48.2, 44.0, 39.5, 31.0]}
        ]
    }"#;
    let svg = render_inline(spec);
    assert_svg(&svg);
    assert!(svg.contains("Latency"));
    assert!(svg.contains(">p50<"));
    assert!(svg.contains(">p99<"));
    assert_eq!(svg.matches("<path d=\"M").count(), 2, "{svg}");
    // 8 data markers + 2 legend dots.
    assert_eq!(svg.matches("<circle ").count(), 10, "{svg}");
}

#[cfg(feature = "format-markdown")]
#[test]
fn scatter_plot_numeric_axes_and_multiple_series() {
    let spec = r#"
type: scatter
title: Height vs Weight
x_label: Height (cm)
y_label: Weight (kg)
series:
  - name: Group A
    points: [[160, 58], [170, 68], [180, 77]]
  - name: Group B
    points:
      - { x: 165, y: 63 }
      - { x: 175, y: 74 }
"#;
    let svg = render_inline(spec);
    assert_svg(&svg);
    assert!(svg.contains("Height vs Weight"));
    assert!(svg.contains(">Group A<"));
    assert!(svg.contains(">Group B<"));
    // 5 scatter points + 2 legend dots.
    assert_eq!(svg.matches("<circle ").count(), 7, "{svg}");
}

#[cfg(feature = "format-markdown")]
#[test]
fn area_chart_fills_translucent_polygons_under_lines() {
    let spec = r#"
type: area
title: Active Users
labels: [Jan, Feb, Mar, Apr]
series:
  - name: Free
    values: [120, 180, 240, 310]
  - name: Pro
    values: [40, 65, 95, 140]
"#;
    let svg = render_inline(spec);
    assert_svg(&svg);
    assert!(svg.contains("Active Users"));
    assert_eq!(svg.matches("fill-opacity=\"0.22\"").count(), 2, "{svg}");
    assert_eq!(svg.matches("stroke-width=\"2.2\"").count(), 2, "{svg}");
}

#[cfg(feature = "format-markdown")]
#[test]
fn data_map_and_row_object_shorthands_work() {
    let map_svg = render_inline(
        r#"
type: bar
title: Languages
data:
  Rust: 42
  Python: 35
  Go: 21
"#,
    );
    assert_svg(&map_svg);
    assert!(map_svg.contains(">Rust<"));
    assert!(map_svg.contains(">Python<"));

    let rows_svg = render_inline(
        r#"
type: line
x: month
y: [rev, cost]
data:
  - { month: Jan, rev: 100, cost: 60 }
  - { month: Feb, rev: 130, cost: 72 }
"#,
    );
    assert_svg(&rows_svg);
    assert!(rows_svg.contains(">Jan<"));
    assert!(rows_svg.contains(">rev<"));
    assert!(rows_svg.contains(">cost<"));
}

#[cfg(feature = "format-markdown")]
#[test]
fn malicious_color_and_xss_labels_are_sanitized() {
    let spec = r##"
type: bar
title: "<script>alert(1)</script> {expr}"
labels: ["A & B", "<img src=x>"]
series:
  - name: "S1"
    color: "#ff0000\" onload=\"alert(1)"
    values: [10, 20]
"##;
    let svg = render_inline(spec);
    assert_svg(&svg);
    assert!(!svg.contains("<script>"));
    assert!(!svg.contains("onload="));
    assert!(svg.contains("&lt;script&gt;alert(1)&lt;/script&gt; &#123;expr&#125;"));
    // Invalid color falls back to safe palette color.
    assert!(svg.contains("#0072B2"));
}

#[test]
fn nice_step_uses_1_2_5_multiples() {
    assert_eq!(render::nice_step(0.13), 0.2);
    assert_eq!(render::nice_step(3.1), 5.0);
    assert_eq!(render::nice_step(18.0), 20.0);
    assert_eq!(render::nice_step(72.0), 100.0);
}

#[cfg(feature = "format-office")]
#[test]
fn external_csv_source_renders_and_sandbox_blocks_it() {
    let csv = b"Quarter,North,South\nQ1,12,8\nQ2,19,14\nQ3,25,17\n";
    let mut host = PureHost::default();
    host.files.insert("data.csv".into(), csv.to_vec());
    let mut ctx = Context::new(Box::new(host));

    let spec = "type: bar\ntitle: Regional Sales\nsource: data.csv\n";
    let svg = render_chart_svg(spec, &ChartOptions::default(), &mut ctx).unwrap();
    assert_svg(&svg);
    assert!(svg.contains("Regional Sales"));
    assert!(svg.contains(">Q1<"));
    assert!(svg.contains(">North<"));
    assert!(svg.contains(">South<"));

    // Sandboxed host MUST reject external `source:` cleanly.
    let mut inner = PureHost::sandboxed();
    inner.files.insert("data.csv".into(), csv.to_vec());
    let mut sandbox_ctx = Context::new(Box::new(inner));
    let err = render_chart_svg(spec, &ChartOptions::default(), &mut sandbox_ctx).unwrap_err();
    assert!(err.contains("sandbox"), "{err}");

    // Path traversal outside root is rejected.
    let mut trav_host = PureHost::default();
    trav_host.files.insert("secret.csv".into(), csv.to_vec());
    let mut trav_ctx = Context::new(Box::new(trav_host));
    let opts = ChartOptions {
        base_dir: Some("docs".to_owned()),
        ..ChartOptions::default()
    };
    let err =
        render_chart_svg("type: bar\nsource: ../secret.csv\n", &opts, &mut trav_ctx).unwrap_err();
    assert!(err.contains("outside the allowed root"), "{err}");
}

#[cfg(feature = "format-office")]
#[test]
fn external_csv_and_json_sources_in_utf16_and_windows_1252_keep_their_labels() {
    let utf16 = |text: &str| {
        let mut bytes = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes
    };
    let warning = &["W_NOT_UTF8_ENCODED"][..];
    for (name, bytes, codes) in [
        (
            "utf16.csv",
            utf16("Name,Sales\nZo\u{eb}\u{2019}s,12\n"),
            &[][..],
        ),
        ("cp.csv", b"Name,Sales\nZo\xEB\x92s,12\n".to_vec(), warning),
        (
            "utf16.json",
            utf16("[{\"Name\":\"Zo\u{eb}\u{2019}s\",\"Sales\":12}]"),
            &[][..],
        ),
        (
            "cp.json",
            b"[{\"Name\":\"Zo\xEB\x92s\",\"Sales\":12}]".to_vec(),
            warning,
        ),
    ] {
        let mut host = PureHost::default();
        host.files.insert(name.into(), bytes);
        let mut ctx = Context::new(Box::new(host));
        let spec = format!("type: bar\nsource: {name}\n");
        let svg = render_chart_svg(&spec, &ChartOptions::default(), &mut ctx).unwrap();
        assert_svg(&svg);
        assert!(svg.contains(">Zo\u{eb}\u{2019}s<"), "{name}: {svg}");
        let found: Vec<&str> = ctx.diagnostics().iter().map(|d| d.code.as_str()).collect();
        assert_eq!(found, codes, "{name}");
    }
}

#[test]
fn each_chart_warning_points_at_its_own_block() {
    let drawn = "title: Sales\ntype: bar\nlabels: [A]\nseries:\n  - name: S\n    values: [3]\n";
    let broken = "title: Sales\ntype: pie\ndata: [1, 2, 3]\n";
    let source =
        format!("```chart\n{drawn}```\n\n```chart\n{broken}```\n\n```chart\n{broken}```\n");
    let mut doc = Pandoc {
        meta: Default::default(),
        blocks: vec![
            code_block("chart", drawn),
            code_block("chart", broken),
            code_block("chart", broken),
        ],
    };
    let mut ctx = Context::pure();
    ctx.source_map_mut().add_file("charts.md", source.as_str());
    expand_charts(&mut doc, &ChartOptions::default(), &mut ctx).unwrap();
    let starts: Vec<Option<u32>> = ctx
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.primary.map(|span| span.start))
        .collect();
    let blocks: Vec<Option<u32>> = source
        .match_indices("```chart\n")
        .skip(1)
        .map(|(fence, open)| u32::try_from(fence + open.len()).ok())
        .collect();
    assert_eq!(starts, blocks);
}

#[test]
fn a_chart_source_that_breaks_its_encoding_gives_only_the_chart_warning() {
    let mut host = PureHost::default();
    host.files
        .insert("bad.csv".into(), b"\xFF\xFEh\x00i".to_vec());
    let mut ctx = Context::new(Box::new(host));
    let mut doc = Pandoc {
        meta: Default::default(),
        blocks: vec![code_block("chart", "type: bar\nsource: bad.csv\n")],
    };
    expand_charts(&mut doc, &ChartOptions::default(), &mut ctx).unwrap();
    let found: Vec<&str> = ctx.diagnostics().iter().map(|d| d.code.as_str()).collect();
    assert_eq!(found, ["W_CHART_UNSUPPORTED"]);
    let message = &ctx.diagnostics()[0].message;
    assert!(
        message.contains("bad.csv': the UTF-16LE text ends inside a character at byte offset 4"),
        "{message}"
    );
}

#[cfg(feature = "format-office")]
#[test]
fn external_xlsx_source_supports_sheet_and_range() {
    let xlsx = minimal_xlsx();
    let mut host = PureHost::default();
    host.files.insert("metrics.xlsx".into(), xlsx);
    let mut ctx = Context::new(Box::new(host));

    let spec =
        "type: line\ntitle: Excel Trend\nsource: metrics.xlsx\nsheet: Metrics\nrange: A1:C4\n";
    let svg = render_chart_svg(spec, &ChartOptions::default(), &mut ctx).unwrap();
    assert_svg(&svg);
    assert!(svg.contains("Excel Trend"));
    assert!(svg.contains(">Alpha<"));
    assert!(svg.contains(">Q1<"));
    assert!(svg.contains(">Q2<"));
}

#[cfg(feature = "format-markdown")]
#[test]
fn expand_charts_handles_valid_invalid_and_media_bag_outputs() {
    use weavon_ast::Inline;

    let valid = code_block(
        "chart",
        "type: bar\nlabels: [A, B]\nseries:\n  - name: S\n    values: [3, 7]\n",
    );
    let alt_class = code_block(
        "weavon-chart",
        "type: scatter\nseries:\n  - name: P\n    points: [[1, 2], [3, 4]]\n",
    );
    let broken = code_block("chart", "type: pie\ndata: [1, 2, 3]\n");
    let empty = code_block("chart", "   \n");
    let normal = code_block("rust", "fn main() {}");

    let mut doc = Pandoc {
        meta: Default::default(),
        blocks: vec![
            valid,
            alt_class,
            broken.clone(),
            empty.clone(),
            normal.clone(),
        ],
    };
    let mut ctx = Context::pure();
    let options = ChartOptions {
        output: DiagramOutput::MediaBagSvg,
        ..ChartOptions::default()
    };
    let stats = expand_charts(&mut doc, &options, &mut ctx).unwrap();
    assert_eq!(
        stats,
        ChartStats {
            rendered: 2,
            unsupported: 2
        }
    );
    // First two became Para(Image("media/chart-*.svg")) and populated context.media.
    for idx in [0, 1] {
        let Block::Para(inlines) = &doc.blocks[idx] else {
            panic!("expected Para at {idx}, got {:?}", doc.blocks[idx]);
        };
        let Inline::Image(img) = &inlines[0] else {
            panic!("expected Image at {idx}");
        };
        assert!(img.2.url.starts_with("media/chart-"), "{}", img.2.url);
        let item = ctx.media.get(img.2.url.as_str()).unwrap();
        assert_eq!(item.mime_type, "image/svg+xml");
        assert!(item.contents.starts_with(b"<svg "));
    }
    // Invalid/empty code blocks stay untouched and emit warnings.
    assert_eq!(doc.blocks[2], broken);
    assert_eq!(doc.blocks[3], empty);
    assert_eq!(doc.blocks[4], normal);
    let codes: Vec<&str> = ctx.diagnostics().iter().map(|d| d.code.as_str()).collect();
    assert_eq!(codes, ["W_CHART_UNSUPPORTED", "W_CHART_UNSUPPORTED"]);
}

#[cfg(feature = "format-markdown")]
#[test]
fn series_and_row_limits_prevent_dos() {
    let opts = ChartOptions {
        max_series: 2,
        max_rows: 3,
        ..ChartOptions::default()
    };
    let mut ctx = Context::pure();
    let err = render_chart_svg(
        "type: bar\nlabels: [a, b, c, d]\nseries:\n  - values: [1, 2, 3, 4]\n",
        &opts,
        &mut ctx,
    )
    .unwrap_err();
    assert!(err.contains("limit"), "{err}");

    let err = render_chart_svg(
        "type: line\nseries:\n  - values: [1]\n  - values: [2]\n  - values: [3]\n",
        &opts,
        &mut ctx,
    )
    .unwrap_err();
    assert!(err.contains("series limit"), "{err}");
}

#[test]
fn root_confinement_fails_closed_on_canonicalize_errors() {
    use std::io;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use weavon_ast::Text;
    use weavon_core::{Host, PathKind};

    struct CanonFailHost {
        fail_root: bool,
        read_called: Arc<AtomicBool>,
    }

    impl Host for CanonFailHost {
        fn working_directory(&mut self) -> io::Result<Text> {
            Ok(Text::from("/workspace"))
        }
        fn canonical_path(&mut self, path: &str) -> io::Result<Text> {
            if self.fail_root || path.ends_with("data.csv") {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 path"));
            }
            Ok(Text::from(path))
        }
        fn path_kind(&mut self, _path: &str, _follow_links: bool) -> io::Result<PathKind> {
            Ok(PathKind::File)
        }
        fn is_regular_file(&mut self, _path: &str) -> io::Result<bool> {
            Ok(true)
        }
        fn read_file(&mut self, _path: &str) -> io::Result<Vec<u8>> {
            self.read_called.store(true, Ordering::SeqCst);
            Ok(b"A,B\n1,2\n".to_vec())
        }
    }

    for fail_root in [false, true] {
        let read_called = Arc::new(AtomicBool::new(false));
        let host = CanonFailHost {
            fail_root,
            read_called: Arc::clone(&read_called),
        };
        let mut ctx = Context::new(Box::new(host));
        let opts = ChartOptions {
            root: Some("/workspace".to_owned()),
            base_dir: Some("/workspace".to_owned()),
            ..ChartOptions::default()
        };
        let err = render_chart_svg("type: bar\nsource: data.csv\n", &opts, &mut ctx).unwrap_err();
        assert!(
            err.contains("cannot resolve"),
            "fail_root={fail_root}: {err}"
        );
        assert!(
            !read_called.load(Ordering::SeqCst),
            "fail_root={fail_root}: read must never be invoked when canonicalization fails"
        );
    }
}

#[test]
fn special_files_are_rejected_before_reading() {
    use std::io;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use weavon_core::{Host, PathKind};

    struct SpecialFileHost {
        read_called: Arc<AtomicBool>,
    }

    impl Host for SpecialFileHost {
        fn path_kind(&mut self, _path: &str, _follow_links: bool) -> io::Result<PathKind> {
            Ok(PathKind::File)
        }
        fn is_regular_file(&mut self, _path: &str) -> io::Result<bool> {
            Ok(false)
        }
        fn read_file(&mut self, _path: &str) -> io::Result<Vec<u8>> {
            self.read_called.store(true, Ordering::SeqCst);
            Ok(b"A,B\n1,2\n".to_vec())
        }
    }

    let read_called = Arc::new(AtomicBool::new(false));
    let mut ctx = Context::new(Box::new(SpecialFileHost {
        read_called: Arc::clone(&read_called),
    }));
    let err = render_chart_svg(
        "type: bar\nsource: pipe.csv\n",
        &ChartOptions::default(),
        &mut ctx,
    )
    .unwrap_err();
    assert!(err.contains("not a regular file"), "{err}");
    assert!(!read_called.load(Ordering::SeqCst));
}

#[cfg(unix)]
#[test]
fn real_unix_fifo_is_rejected_without_blocking() {
    let name = format!("weavon-chart-fifo-{}", std::process::id());
    let Some((dir, fifo)) = [std::env::temp_dir(), std::path::PathBuf::from("/tmp")]
        .into_iter()
        .find_map(|base| {
            let d = base.join(&name);
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).ok()?;
            let p = d.join("stream.csv");
            let status = std::process::Command::new("mkfifo")
                .arg(&p)
                .stderr(std::process::Stdio::null())
                .status()
                .ok()?;
            if status.success() {
                Some((d, p))
            } else {
                let _ = std::fs::remove_dir_all(&d);
                None
            }
        })
    else {
        return;
    };

    let start = std::time::Instant::now();
    let mut ctx = Context::new(Box::new(weavon_core::NativeHost));
    let opts = ChartOptions {
        base_dir: Some(dir.to_string_lossy().into_owned()),
        root: Some(dir.to_string_lossy().into_owned()),
        ..ChartOptions::default()
    };
    let err = render_chart_svg("type: bar\nsource: stream.csv\n", &opts, &mut ctx).unwrap_err();
    let _ = std::fs::remove_file(&fifo);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(err.contains("not a regular file"), "{err}");
    if std::env::var_os("WEAVON_TIMING").is_some() {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "FIFO check must not block"
        );
    }
}

#[test]
fn sparse_json_column_count_is_bounded() {
    let mut json = String::from("[");
    for i in 0..400 {
        if i > 0 {
            json.push(',');
        }
        json.push_str(&format!("{{\"k{i}\":{i}}}"));
    }
    json.push(']');

    let mut host = PureHost::default();
    host.files.insert("sparse.json".into(), json.into_bytes());
    let mut ctx = Context::new(Box::new(host));
    let err = render_chart_svg(
        "type: bar\nsource: sparse.json\n",
        &ChartOptions::default(),
        &mut ctx,
    )
    .unwrap_err();
    assert!(err.contains("column limit"), "{err}");
}

#[cfg(feature = "format-markdown")]
#[test]
fn extreme_floats_tiny_ticks_and_non_finite_scatter_x_are_handled() {
    // Overflowing span [-1e308, 1e308] fails cleanly rather than emitting NaN/Inf.
    let mut ctx = Context::pure();
    let err = render_chart_svg(
        "type: line\nseries:\n  - name: Extreme\n    values: [-1e308, 1e308]\n",
        &ChartOptions::default(),
        &mut ctx,
    )
    .unwrap_err();
    assert!(err.contains("finite"), "{err}");

    // Tiny distinct intervals format distinctly (scientific notation, not repeated "0").
    let tiny_svg = render_inline(
        "type: line\nlabels: [A, B, C]\nseries:\n  - name: Micro\n    values: [1e-6, 2e-6, 3e-6]\n",
    );
    assert_svg(&tiny_svg);
    assert!(tiny_svg.contains("e-6<"), "{tiny_svg}");

    // Non-finite X values in scatter plots are skipped cleanly.
    let chart = ResolvedChart {
        kind: ChartKind::Scatter,
        title: Some("Clean Scatter".to_owned()),
        x_label: None,
        y_label: None,
        width: 640.0,
        height: 380.0,
        show_grid: true,
        show_legend: Some(false),
        labels: Vec::new(),
        series: vec![Series {
            name: "Pts".to_owned(),
            color: None,
            points: vec![
                (1.0, 2.0),
                (f64::NAN, 5.0),
                (f64::INFINITY, 6.0),
                (3.0, 4.0),
            ],
        }],
    };
    let scatter_svg = render::render_chart(&chart).unwrap();
    assert_svg(&scatter_svg);
    assert_eq!(scatter_svg.matches("<circle ").count(), 2, "{scatter_svg}");
}

#[cfg(feature = "format-markdown")]
#[test]
fn bar_chart_pair_inputs_render_all_bars_inside_plot() {
    for spec in [
        "type: bar\ndata: [[1, 10], [2, 20], [3, 30]]\n",
        "type: bar\nseries:\n  - name: S\n    values: [[1, 10], [2, 20], [3, 30]]\n",
    ] {
        let svg = render_inline(spec);
        assert_svg(&svg);
        for lbl in [">1<", ">2<", ">3<"] {
            assert!(svg.contains(lbl), "{lbl}: {svg}");
        }
        // Extract all bar rects (skip white backdrop which starts at x="0").
        let bar_xs: Vec<f64> = svg
            .lines()
            .filter(|line| line.starts_with("<rect ") && !line.contains("fill=\"#ffffff\""))
            .map(|line| {
                let start = line.find("x=\"").unwrap() + 3;
                let end = line[start..].find('"').unwrap() + start;
                line[start..end].parse::<f64>().unwrap()
            })
            .collect();
        assert_eq!(bar_xs.len(), 3, "{svg}");
        for &bx in &bar_xs {
            assert!(
                (40.0..616.0).contains(&bx),
                "bar x={bx} outside plot area in {svg}"
            );
        }
    }
}

#[cfg(feature = "format-office")]
#[test]
fn csv_tsv_and_json_row_limits_are_consistent_with_and_without_headers() {
    let csv_no_hdr = b"A,10\nB,20\nC,30\nD,40\n";
    let tsv_no_hdr = b"A\t10\nB\t20\nC\t30\nD\t40\n";
    let json_arr_no_hdr = br#"[["A",10],["B",20],["C",30],["D",40]]"#;
    let json_obj = br#"[{"x":"A","y":10},{"x":"B","y":20},{"x":"C","y":30},{"x":"D","y":40}]"#;

    let count_bars = |svg: &str| {
        svg.lines()
            .filter(|l| l.starts_with("<rect ") && !l.contains("fill=\"#ffffff\""))
            .count()
    };

    for (name, bytes, header) in [
        ("h.csv", csv_no_hdr.as_slice(), false),
        ("h.tsv", tsv_no_hdr.as_slice(), false),
        ("arr.json", json_arr_no_hdr.as_slice(), false),
        ("obj.json", json_obj.as_slice(), true),
    ] {
        let mut host = PureHost::default();
        host.files.insert(name.into(), bytes.to_vec());
        let mut ctx = Context::new(Box::new(host));

        // limit: 0 must reject with no data rows.
        let spec0 = format!("type: bar\nsource: {name}\nheader: {header}\nlimit: 0\n");
        let err = render_chart_svg(&spec0, &ChartOptions::default(), &mut ctx).unwrap_err();
        assert!(err.contains("no data rows"), "{name}: {err}");

        // limit: 2 must render exactly 2 bars (not 3!).
        let spec2 = format!("type: bar\nsource: {name}\nheader: {header}\nlimit: 2\n");
        let svg = render_chart_svg(&spec2, &ChartOptions::default(), &mut ctx).unwrap();
        assert_svg(&svg);
        assert_eq!(count_bars(&svg), 2, "{name}: {svg}");
        assert!(svg.contains(">A<") && svg.contains(">B<"), "{name}: {svg}");
        assert!(!svg.contains(">C<"), "{name}: {svg}");
    }
}

#[test]
fn svg_text_strips_xml_forbidden_noncharacters_in_charts() {
    let svg = render_inline(
        r#"{"type":"bar","title":"Safe\uFFFE\uFFFFTitle","labels":["A\uFFFE"],"series":[{"name":"S","values":[5]}]}"#,
    );
    assert_svg(&svg);
    assert!(
        !svg.contains('\u{FFFE}') && !svg.contains('\u{FFFF}'),
        "{svg}"
    );
    assert!(svg.contains("SafeTitle"), "{svg}");
}

#[cfg(feature = "format-office")]
fn minimal_xlsx() -> Vec<u8> {
    const RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const S: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

    let root_rels = format!(
        r#"<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{R}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
    );
    let workbook = format!(
        r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="Metrics" r:id="rId1"/></sheets></workbook>"#
    );
    let wb_rels = format!(
        r#"<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{R}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#
    );
    let sheet1 = format!(
        r#"<worksheet xmlns="{S}"><sheetData>
        <row><c r="A1" t="inlineStr"><is><t>Item</t></is></c><c r="B1" t="inlineStr"><is><t>Q1</t></is></c><c r="C1" t="inlineStr"><is><t>Q2</t></is></c></row>
        <row><c r="A2" t="inlineStr"><is><t>Alpha</t></is></c><c r="B2"><v>10</v></c><c r="C2"><v>20</v></c></row>
        <row><c r="A3" t="inlineStr"><is><t>Beta</t></is></c><c r="B3"><v>35</v></c><c r="C3"><v>45</v></c></row>
        <row><c r="A4" t="inlineStr"><is><t>Gamma</t></is></c><c r="B4"><v>25</v></c><c r="C4"><v>60</v></c></row>
        </sheetData></worksheet>"#
    );
    stored_zip(&[
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet1.as_bytes()),
    ])
}

#[cfg(feature = "format-office")]
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[cfg(feature = "format-office")]
fn stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for &(name, data) in entries {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let len = data.len() as u32;
        let name_bytes = name.as_bytes();
        let name_len = name_bytes.len() as u16;
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

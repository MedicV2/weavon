use super::*;

#[test]
fn style_statements_color_the_nodes_and_edges() {
    let svg = render(
        "mermaid",
        "flowchart LR\n  a --> b\n  classDef hot fill:#ff0000,stroke:blue,stroke-width:3,stroke-dasharray:4 2,color:white,font-weight:bold,font-style:italic,font-size:16,opacity:0.5\n  class a hot\n  linkStyle 0 stroke:orange,stroke-width:2,opacity:0.4\n",
    );
    assert_svg(&svg);
    for expected in [
        "fill=\"#ff0000\"",
        "stroke=\"blue\"",
        "stroke-width=\"3\"",
        "stroke-dasharray=\"4 2\"",
        "fill=\"white\"",
        "font-weight=\"bold\"",
        "font-style=\"italic\"",
        "font-size=\"16\"",
        "opacity=\"0.5\"",
        "stroke=\"orange\"",
        "stroke-width=\"2\"",
        "opacity=\"0.4\"",
    ] {
        assert!(svg.contains(expected), "{expected}: {svg}");
    }

    let svg = render(
        "mermaid",
        "flowchart LR\n  a --> b\n  style a fill:url(javascript:alert(1))\n",
    );
    assert_svg(&svg);
    assert!(!svg.contains("javascript"), "{svg}");
}

#[test]
fn a_styled_drawing_passes_the_cache_check() {
    for source in [
        "flowchart LR\n  a --> b\n  style a opacity:0.5\n",
        "flowchart LR\n  a --> b\n  linkStyle 0 stroke:orange,opacity:0.4\n",
    ] {
        let svg = render("mermaid", source);
        assert_svg(&svg);
        let ids = diagram_ids("mermaid", source, &DiagramOptions::default());
        assert!(is_safe_svg(&svg, &ids), "{svg}");

        let mut context = Context::new(Box::new(PureHost::default()));
        let (stats, first) = expand_one(source, "cache", &mut context);
        assert_eq!((stats.rendered, stats.cache_hits), (1, 0));
        let (stats, again) = expand_one(source, "cache", &mut context);
        assert_eq!((stats.rendered, stats.cache_hits), (0, 1), "{source}");
        assert_eq!(again.blocks, first.blocks);
    }
}

#[test]
fn style_numbers_are_written_in_canonical_form() {
    let svg = render(
        "mermaid",
        "flowchart LR\n  a --> b\n  style a opacity:-0,stroke-width:+2,stroke-dasharray:+4 02,font-size:0px\n",
    );
    assert_svg(&svg);
    for expected in [
        "opacity=\"0\"",
        "stroke-width=\"2\"",
        "stroke-dasharray=\"4 2\"",
    ] {
        assert!(svg.contains(expected), "{expected}: {svg}");
    }
    for unexpected in ["\"-0\"", "\"+2\"", "\"+4 02\"", "font-size=\"0\""] {
        assert!(!svg.contains(unexpected), "{unexpected}: {svg}");
    }
}

#[test]
fn a_dashed_rectangle_with_a_dash_array_has_one_dash_attribute() {
    let mut drawing = svg::Svg::new("00000000", theme::Theme::mermaid_default());
    let paint = svg::Paint {
        dasharray: Some("4 2"),
        ..svg::Paint::default()
    };
    drawing.rect_painted(0.0, 0.0, 10.0, 10.0, 0.0, "none", paint, true);
    let out = drawing.finish("x").unwrap();
    assert_eq!(out.matches("stroke-dasharray=").count(), 1, "{out}");
    assert!(out.contains("stroke-dasharray=\"4 2\""), "{out}");
}

#[test]
fn a_long_style_name_is_ignored() {
    let long = "c".repeat(65);
    let svg = render(
        "mermaid",
        &format!(
            "flowchart LR\n  a --> b\n  classDef {long} fill:#123456\n  class a {long}\n  b:::{long}\n"
        ),
    );
    assert_svg(&svg);
    assert!(!svg.contains("#123456"), "{svg}");
}

#[test]
fn a_node_keeps_at_most_32_distinct_classes() {
    let mut source = String::from("flowchart LR\n  a --> b\n");
    for index in 0..40 {
        source.push_str(&format!("  classDef c{index} fill:#0100{index:02}\n"));
    }
    for index in 0..40 {
        source.push_str(&format!("  class a c{index}\n"));
    }
    for _ in 0..40 {
        source.push_str("  class b c1\n");
    }
    source.push_str("  class b c2\n  class b c1\n");
    let svg = render("mermaid", &source);
    assert_svg(&svg);
    assert!(svg.contains("fill=\"#010031\""), "{svg}");
    assert!(!svg.contains("fill=\"#010039\""), "{svg}");
    assert!(svg.contains("fill=\"#010001\""), "{svg}");
    assert!(!svg.contains("fill=\"#010002\""), "{svg}");
}

#[test]
fn the_style_map_keeps_at_most_1024_class_names() {
    let mut source = String::from("flowchart LR\n  a --> b\n");
    for index in 0..1100 {
        source.push_str(&format!("  classDef c{index} fill:#123456\n"));
    }
    source.push_str("  class a c1099\n  class b c0\n");
    let svg = render("mermaid", &source);
    assert_svg(&svg);
    assert_eq!(svg.matches("fill=\"#123456\"").count(), 1, "{svg}");
}

#[test]
fn tiny_d2_dimensions_keep_the_rectangle_visible() {
    for dimension in ["width", "height"] {
        let svg = render("d2", &format!("a.{dimension}: 0.001\na"));
        let rect = svg
            .split_once("<rect ")
            .unwrap()
            .1
            .split_once('>')
            .unwrap()
            .0;
        assert!(rect.contains(&format!(" {dimension}=\"1\"")), "{rect}");
    }
}

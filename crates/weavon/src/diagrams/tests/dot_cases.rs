use super::*;

#[test]
fn dot_plus_joins_only_strings() {
    let svg = render("dot", "digraph { a + b \"c\" ; \"d\" + \"e\" }");
    for text in [">b<", ">c<", ">de<"] {
        assert!(svg.contains(text), "{text}: {svg}");
    }
    assert!(!svg.contains(">bc<"), "{svg}");
}

#[test]
fn dot_strict_merges_a_repeated_edge() {
    let plain = render("dot", "digraph { a -> b; a -> b }");
    assert_eq!(plain.matches("marker-end=").count(), 2, "{plain}");
    let strict = render("dot", "strict digraph { a -> b; a -> b }");
    assert_eq!(strict.matches("marker-end=").count(), 1, "{strict}");
}

#[test]
fn dot_strict_merges_both_directions_of_an_undirected_pair() {
    let svg = render("dot", "strict graph { a -- b; b -- a [label=\"y\"] }");
    assert_eq!(svg.matches("marker-end=").count(), 0, "{svg}");
    assert_eq!(svg.matches("<path d=").count(), 1, "{svg}");
    assert!(svg.contains(">y<"), "{svg}");
}

#[test]
fn dot_strict_applies_the_attributes_of_a_repeated_edge() {
    let svg = render("dot", "strict digraph { a -> b; a -> b [label=\"x\"] }");
    assert_eq!(svg.matches("marker-end=").count(), 1, "{svg}");
    assert!(svg.contains(">x<"), "{svg}");

    let svg = render(
        "dot",
        "strict digraph { a -> b [label=\"x\"]; a -> b [style=dashed, dir=both] }",
    );
    assert!(svg.contains(">x<"), "{svg}");
    assert!(svg.contains("stroke-dasharray"), "{svg}");
    assert_eq!(svg.matches("marker-start=").count(), 1, "{svg}");
}

#[test]
fn dot_strict_merges_a_long_run_of_repeated_edges() {
    let start = std::time::Instant::now();
    let mut source = String::from("strict digraph {\n");
    for i in 0..1022 {
        source.push_str(&format!("n{} -> m{}\n", i / 32, i % 32));
    }
    source.push_str("a->b");
    while source.len() < 250 << 10 {
        source.push_str("->a->b");
    }
    source.push('}');
    let svg = render("dot", &source);
    assert_eq!(svg.matches("marker-end=").count(), 1024);
    if std::env::var_os("WEAVON_TIMING").is_some() {
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
    }
}

#[test]
fn dot_root_label_names_the_graph() {
    let labelled = render("dot", "digraph { label=\"My graph\"; a -> b }");
    assert!(labelled.contains("aria-label=\"My graph\""), "{labelled}");
    let attributed = render("dot", "digraph { graph [label=\"Attr graph\"]; a -> b }");
    assert!(
        attributed.contains("aria-label=\"Attr graph\""),
        "{attributed}"
    );
}

#[test]
fn dot_root_label_has_the_label_limit_and_one_line() {
    let options = DiagramOptions::default();
    let long = "A".repeat(600);
    for source in [
        format!("digraph {{ label=\"{long}\"; a -> b }}"),
        format!("digraph {{ graph [label=\"{long}\"]; a -> b }}"),
    ] {
        let error = render_diagram_svg("dot", &source, &options).err();
        assert!(
            error.as_deref().is_some_and(|e| e.contains("label limit")),
            "{error:?}"
        );
    }
    let source = "digraph { label=\"a<b & \\\"c\\\"\\nd\"; a }";
    let svg = render("dot", source);
    assert!(
        svg.contains("aria-label=\"a&lt;b &amp; &quot;c&quot; d\""),
        "{svg}"
    );
    assert!(is_safe_svg(&svg, &cache_key("dot", source, &options)[..8]));
}

#[test]
fn dot_html_br_breaks_a_line_and_other_tags_do_not() {
    for tag in ["<brown>", "<bravo/>", "</brown>", "<b>"] {
        let svg = render("dot", &format!("digraph {{ a [label=<one{tag}two>] }}"));
        assert!(svg.contains(">onetwo<"), "{tag}: {svg}");
    }
    for tag in ["<br>", "<BR/>", "</br>", "<br align=\"center\">"] {
        let svg = render("dot", &format!("digraph {{ a [label=<one{tag}two>] }}"));
        assert!(
            svg.contains(">one</tspan>") && svg.contains(">two</tspan>"),
            "{tag}: {svg}"
        );
    }
}

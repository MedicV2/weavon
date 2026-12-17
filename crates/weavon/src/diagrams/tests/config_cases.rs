use super::*;

#[test]
fn mermaid_config_sets_sequence_options() {
    let plain = render("mermaid", "sequenceDiagram\n A->>B: hi\n");
    let mirrored = render(
        "mermaid",
        "---\nconfig:\n  sequence:\n    mirrorActors: false\n---\nsequenceDiagram\n A->>B: hi\n",
    );
    assert_svg(&mirrored);
    assert_eq!(plain.matches(">A<").count(), 2, "{plain}");
    assert_eq!(mirrored.matches(">A<").count(), 1, "{mirrored}");

    let numbered = render(
        "mermaid",
        "%%{init: {\"sequence\": {\"showSequenceNumbers\": true}}}%%\nsequenceDiagram\n A->>B: hi\n",
    );
    assert_svg(&numbered);
    assert!(numbered.contains(">1. hi<"), "{numbered}");
}

#[test]
fn mermaid_theme_names_select_the_palette() {
    let plain = render("mermaid", "flowchart TD\n A --> B\n");
    let dark = render(
        "mermaid",
        "%%{init: {\"theme\": \"dark\"}}%%\nflowchart TD\n A --> B\n",
    );
    assert_svg(&dark);
    assert!(dark.contains("#1f2020"), "{dark}");
    assert!(!plain.contains("#1f2020"), "{plain}");

    // The front matter form works too.
    let forest = render(
        "mermaid",
        "---\nconfig:\n  theme: forest\n---\nflowchart TD\n A --> B\n",
    );
    assert_svg(&forest);
    assert!(forest.contains("#cde498"), "{forest}");

    // The Gantt roles follow the theme.
    let gantt = render(
        "mermaid",
        "%%{init: {\"theme\": \"dark\"}}%%\ngantt\n dateFormat YYYY-MM-DD\n section S\n A : 2024-01-01, 3d\n",
    );
    assert_svg(&gantt);
    assert!(gantt.contains("#b4ac76"), "{gantt}");

    // An unknown name keeps the default theme.
    let bogus = render(
        "mermaid",
        "%%{init: {\"theme\": \"bogus\"}}%%\nflowchart TD\n A --> B\n",
    );
    assert_svg(&bogus);
    assert!(!bogus.contains("#1f2020"), "{bogus}");
}

const DARK_FILL: &str = "#1f2020";
const FOREST_FILL: &str = "#cde498";

fn render_safe(source: &str) -> String {
    let svg = render("mermaid", source);
    assert_svg(&svg);
    let ids = diagram_ids("mermaid", source, &DiagramOptions::default());
    assert!(is_safe_svg(&svg, &ids), "{svg}");
    svg
}

#[test]
fn init_directives_stay_within_the_entry_limit() {
    let mut source = String::new();
    for directive in 0..128 {
        let keys: Vec<String> = (0..16)
            .map(|key| format!("\"k{}\": 1", directive * 16 + key))
            .collect();
        source.push_str(&format!("%%{{init: {{{}}}}}%%\n", keys.join(", ")));
    }
    source.push_str("flowchart TD\n  A --> B\n");
    let config = source::MermaidSource::parse(&source).unwrap().config;
    assert_eq!(config.text("k0"), Some("1"));
    assert_eq!(config.text("k255"), Some("1"));
    assert_eq!(config.text("k256"), None);
    render_safe(&source);
}

#[test]
fn front_matter_with_lists_or_indented_keys_renders() {
    for source in [
        "---\ntags:\n  - docs\n---\nflowchart TD\n  A --> B\n",
        "---\ntags:\n- docs\n- name: a\n  note: b\n---\nflowchart TD\n  A --> B\n",
        "---\n  title: Hi\n---\nflowchart TD\n  A --> B\n",
        "---\ndescription: |\n  two lines\n  of text\n---\nflowchart TD\n  A --> B\n",
    ] {
        render_safe(source);
    }
    for source in [
        "---\ntags:\n  - docs\nconfig:\n  theme: forest\n---\nflowchart TD\n  A --> B\n",
        "---\n  title: Hi\n  config:\n    theme: forest\n---\nflowchart TD\n  A --> B\n",
    ] {
        assert!(render_safe(source).contains(FOREST_FILL), "{source}");
    }
}

#[test]
fn a_duplicate_key_takes_the_last_value() {
    let source = "%%{init: {\"sequence\": {\"mirrorActors\": true, \"mirrorActors\": false}}}%%\nsequenceDiagram\n  A->>B: hi\n";
    let config = source::MermaidSource::parse(source).unwrap().config;
    assert_eq!(config.boolean("sequence.mirrorActors"), Some(false));
    for source in [
        "%%{init: {\"theme\": \"dark\", \"theme\": \"forest\"}}%%\nflowchart TD\n  A --> B\n",
        "---\nconfig:\n  theme: dark\n  theme: forest\n---\nflowchart TD\n  A --> B\n",
    ] {
        let svg = render_safe(source);
        assert!(svg.contains(FOREST_FILL), "{source}: {svg}");
        assert!(!svg.contains(DARK_FILL), "{source}: {svg}");
    }
}

#[test]
fn init_directives_with_arrays_escapes_or_spaces_apply() {
    for source in [
        "%%{init: {\"arr\": [1, [2, \"]\"], {\"a\": 3}], \"theme\": \"dark\"}}%%\nflowchart TD\n  A --> B\n",
        "%%{init: {\"fontFamily\": \"\\\"Sans\\\"\", \"theme\": \"dark\"}}%%\nflowchart TD\n  A --> B\n",
        "%%{init: {'label': 'it''s', 'theme': 'dark'}}%%\nflowchart TD\n  A --> B\n",
        "%%{ init : {\"theme\": \"dark\"} }%%\nflowchart TD\n  A --> B\n",
    ] {
        assert!(render_safe(source).contains(DARK_FILL), "{source}");
    }
    let source = "%%{init: {\"fontFamily\": \"\\\"Sans\\\" \\\\ \\u00e9\\uD83D\\uDE00\\n\", \"arr\": [1]}}%%\nflowchart TD\n  A --> B\n";
    let config = source::MermaidSource::parse(source).unwrap().config;
    assert_eq!(
        config.text("fontFamily"),
        Some("\"Sans\" \\ \u{e9}\u{1f600}\n")
    );
    assert_eq!(config.text("arr"), None);
}

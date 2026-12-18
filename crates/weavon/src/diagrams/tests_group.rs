use super::tests::{
    Rect, arrow_segments, assert_clean_layout, assert_svg, crosses, rects, render, text_number,
    text_y,
};
use super::{DiagramOptions, cache_key, is_safe_svg};

fn render_groups(source: &str, group_count: usize) -> (String, Vec<Rect>) {
    let svg = render("mermaid", source);
    assert_svg(&svg);
    let key = cache_key("mermaid", source, &DiagramOptions::default());
    assert!(is_safe_svg(&svg, &key[..8]), "{svg}");
    let groups = assert_clean_layout(&svg, group_count);
    (svg, groups)
}

fn label_inside(svg: &str, group: &Rect, label: &str) -> bool {
    let (x, y) = (text_number(svg, label, "x"), text_y(svg, label));
    group.0 <= x && x <= group.2 && group.1 <= y && y <= group.3
}

fn crossed(svg: &str, (x0, y0, x1, y1): Rect) -> bool {
    let (x0, y0, x1, y1) = (x0 + 1.0, y0 + 1.0, x1 - 1.0, y1 - 1.0);
    let sides = [
        ((x0, y0), (x1, y0)),
        ((x1, y0), (x1, y1)),
        ((x1, y1), (x0, y1)),
        ((x0, y1), (x0, y0)),
    ];
    arrow_segments(svg)
        .into_iter()
        .any(|segment| sides.iter().any(|&side| crosses(segment, side)))
}

#[test]
fn an_edge_to_a_subgraph_links_the_group() {
    let svg = render(
        "mermaid",
        "flowchart TD\n\
         Hub[Hub]\n\
         subgraph A [First group]\n\
           A1 --> A2\n\
         end\n\
         subgraph B [Second group]\n\
           B1\n\
         end\n\
         Hub --> A\n\
         Hub --> B\n\
         A2 --> Hub\n",
    );
    assert_svg(&svg);
    for title in ["First group", "Second group"] {
        assert!(svg.contains(title), "{title}: {svg}");
    }
    assert!(!svg.contains(">A<"), "{svg}");
    assert!(!svg.contains(">B<"), "{svg}");
}

#[test]
fn a_subgraph_id_wins_over_a_node_id() {
    let svg = render(
        "mermaid",
        "flowchart TD\n  X[Before]\n  subgraph X [Named group]\n    A\n  end\n  X --> C\n",
    );
    assert_svg(&svg);
    assert!(svg.contains("Named group"), "{svg}");
    assert!(!svg.contains("Before"), "{svg}");
}

#[test]
fn a_subgraph_is_named_before_it_is_declared() {
    let svg = render(
        "mermaid",
        "flowchart TD\n  A --> Later\n  subgraph Later [Declared after]\n    B\n  end\n",
    );
    assert_svg(&svg);
    assert!(svg.contains("Declared after"), "{svg}");
    assert!(!svg.contains(">Later<"), "{svg}");
}

#[test]
fn a_group_after_a_named_group_keeps_its_own_members() {
    let (svg, groups) = render_groups(
        "flowchart TD\n  subgraph G0\n    A --> B\n  end\n  X\n  \
         subgraph G1\n    C --> D\n  end\n  X --> G0\n",
        2,
    );
    for (group, inside, outside) in [
        (groups[0], ["A", "B"], ["C", "D", "X"]),
        (groups[1], ["C", "D"], ["A", "B", "X"]),
    ] {
        for label in inside {
            assert!(
                label_inside(&svg, &group, label),
                "{label} outside {group:?}\n{svg}"
            );
        }
        for label in outside {
            assert!(
                !label_inside(&svg, &group, label),
                "{label} inside {group:?}\n{svg}"
            );
        }
    }
}

#[test]
fn a_group_around_a_named_group_holds_its_box() {
    let (svg, groups) = render_groups(
        "flowchart TD\n  subgraph Outer\n    subgraph Inner\n      A --> B\n    end\n    \
         C\n  end\n  X --> Inner\n",
        2,
    );
    let (outer, inner) = (groups[0], groups[1]);
    for label in ["A", "B", "C"] {
        assert!(
            label_inside(&svg, &outer, label),
            "{label} outside {outer:?}\n{svg}"
        );
    }
    for label in ["A", "B"] {
        assert!(
            label_inside(&svg, &inner, label),
            "{label} outside {inner:?}\n{svg}"
        );
    }
    assert!(
        !label_inside(&svg, &inner, "C"),
        "C inside {inner:?}\n{svg}"
    );
    assert!(
        !label_inside(&svg, &outer, "X"),
        "X inside {outer:?}\n{svg}"
    );
}

#[test]
fn an_edge_inside_a_named_group_goes_around_a_node() {
    let label = "a very long label for the middle node";
    for direction in ["TD", "LR"] {
        let (svg, _) = render_groups(
            &format!(
                "flowchart {direction}\n  subgraph G0\n    A --> B[{label}]\n    B --> C\n    \
                 A --> C\n  end\n  X --> G0\n"
            ),
            1,
        );
        let middle = rects(&svg)
            .1
            .into_iter()
            .find(|node| label_inside(&svg, node, label))
            .unwrap_or_else(|| panic!("no box holds {label}\n{svg}"));
        assert!(!crossed(&svg, middle), "{direction}: {middle:?}\n{svg}");
    }
}

use weavon_ast::{Attr, Block, Inline, Pandoc};
use weavon_core::{Context, PureHost};

use super::svg::{FONT_SIZE, LINE_HEIGHT, text_width};
use super::*;

fn render(kind: &str, source: &str) -> String {
    render_diagram_svg(kind, source, &DiagramOptions::default())
        .unwrap_or_else(|message| panic!("{kind} failed: {message}"))
}

/// Checks the frame of an SVG document and that the tags are balanced.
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
    for tag in ["svg", "text", "tspan", "defs"] {
        let open =
            svg.matches(&format!("<{tag} ")).count() + svg.matches(&format!("<{tag}>")).count();
        let close = svg.matches(&format!("</{tag}>")).count();
        assert_eq!(open, close, "<{tag}> in {svg}");
    }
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

#[test]
fn flowchart_top_down_draws_each_shape_and_edge_label() {
    let svg = render(
        "mermaid",
        "flowchart TD\n\
         A[Box] --> B(Rounded)\n\
         B --> C([Stadium])\n\
         C -->|yes| D{Diamond}\n\
         D -- no --> E((Circle))\n\
         E -.-> F[(Database)]\n\
         F ==> G[\"Label with [chars]\"]\n\
         G --- A2\n",
    );
    assert_svg(&svg);
    for label in [
        "Box",
        "Rounded",
        "Stadium",
        "Diamond",
        "Circle",
        "Database",
        "Label with [chars]",
        ">yes<",
        ">no<",
    ] {
        assert!(svg.contains(label), "{label}: {svg}");
    }
    assert!(svg.contains("-arrow\" viewBox="));
    assert!(svg.contains("marker-end=\"url(#rd-"));
    assert!(svg.contains("<polygon"), "diamond");
    assert!(svg.contains("<ellipse"), "circle");
    assert!(svg.contains("stroke-dasharray=\"5 4\""), "dotted edge");
    assert!(svg.contains("stroke-width=\"3\""), "thick edge");
    // `---` has no arrowhead: 7 edges, 6 arrowheads.
    assert_eq!(svg.matches("marker-end=").count(), 6);
}

#[test]
fn flowchart_cross_and_circle_arrowheads_use_their_marker() {
    let svg = render("mermaid", "flowchart LR\n A --x B\n B --o C\n");
    assert_svg(&svg);
    assert!(svg.contains("-cross\""), "{svg}");
    assert!(svg.contains("-circle\""), "{svg}");
    assert!(svg.contains("marker-end=\"url(#rd-"), "{svg}");
}

#[test]
fn flowchart_directions_change_the_axis() {
    let down = render("mermaid", "graph TD\nA --> B");
    let right = render("mermaid", "graph LR\nA --> B");
    let view = |svg: &str| -> (f64, f64) {
        let start = svg.find("viewBox=\"").unwrap() + 9;
        let parts: Vec<f64> = svg[start..]
            .split('"')
            .next()
            .unwrap()
            .split(' ')
            .map(|p| p.parse().unwrap())
            .collect();
        (parts[2], parts[3])
    };
    let (down_w, down_h) = view(&down);
    let (right_w, right_h) = view(&right);
    assert!(down_h > down_w, "{down}");
    assert!(right_w > right_h, "{right}");
    for direction in ["TB", "BT", "RL"] {
        assert_svg(&render(
            "mermaid",
            &format!("flowchart {direction}\nA --> B --> C"),
        ));
    }
    assert!(
        render_diagram_svg("mermaid", "flowchart XY\nA-->B", &DiagramOptions::default()).is_err()
    );
}

#[test]
fn flowchart_chains_lists_and_subgraphs() {
    let svg = render(
        "mermaid",
        "flowchart LR\n\
         %% a comment\n\
         subgraph one [First group]\n\
           a1 --> a2\n\
         end\n\
         subgraph two\n\
           b1 & b2 --> b3\n\
         end\n\
         a2 --> b1 --> c; c --> d\n\
         classDef warm fill:#f96\n\
         class a1 warm\n",
    );
    assert_svg(&svg);
    assert!(svg.contains("First group"));
    assert!(svg.contains(">two<"));
    // Two group boxes with dashed borders.
    assert_eq!(svg.matches("stroke-dasharray=\"4 3\"").count(), 2);
    // a1→a2, b1→b3, b2→b3, a2→b1, b1→c, c→d.
    assert_eq!(svg.matches("marker-end=").count(), 6);
    let error = render_diagram_svg(
        "mermaid",
        "flowchart TD\nsubgraph x\nA-->B",
        &DiagramOptions::default(),
    )
    .unwrap_err();
    assert!(error.contains("no 'end'"), "{error}");
}

type Rect = (f64, f64, f64, f64);

fn number_attr(tag: &str, name: &str) -> Option<f64> {
    let start = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    let rest = &tag[start..];
    rest[..rest.find('"')?].parse().ok()
}

fn rect_tags(svg: &str) -> impl Iterator<Item = (&str, Rect)> {
    svg.split("<rect").skip(1).filter_map(|part| {
        let tag = &part[..part.find("/>")?];
        let (x, y) = (number_attr(tag, "x")?, number_attr(tag, "y")?);
        let (width, height) = (number_attr(tag, "width")?, number_attr(tag, "height")?);
        Some((tag, (x, y, x + width, y + height)))
    })
}

/// The rectangles of an SVG document as `(x0, y0, x1, y1)`: the dashed group
/// boxes, and the other rectangles, which are the box nodes.
fn rects(svg: &str) -> (Vec<Rect>, Vec<Rect>) {
    let (mut groups, mut nodes) = (Vec::new(), Vec::new());
    for (tag, rect) in rect_tags(svg) {
        if tag.contains("stroke-dasharray=\"4 3\"") {
            groups.push(rect);
        } else {
            nodes.push(rect);
        }
    }
    (groups, nodes)
}

fn filled_rect(svg: &str, fill: &str) -> (usize, Rect) {
    let fill = format!(" fill=\"{fill}\"");
    rect_tags(svg)
        .enumerate()
        .find_map(|(index, (tag, rect))| tag.contains(&fill).then_some((index, rect)))
        .unwrap_or_else(|| panic!("no rectangle with{fill}\n{svg}"))
}

fn text_number(svg: &str, content: &str, name: &str) -> f64 {
    svg.find(&format!(">{content}</text>"))
        .and_then(|end| svg[..end].rfind("<text").map(|start| &svg[start..end]))
        .and_then(|tag| number_attr(tag, name))
        .unwrap_or_else(|| panic!("no text {content} with {name}\n{svg}"))
}

fn text_y(svg: &str, content: &str) -> f64 {
    text_number(svg, content, "y")
}

fn overlap(a: &Rect, b: &Rect) -> bool {
    a.2.min(b.2) > a.0.max(b.0) && a.3.min(b.3) > a.1.max(b.1)
}

fn inside(a: &Rect, b: &Rect) -> bool {
    a.0 >= b.0 && a.1 >= b.1 && a.2 <= b.2 && a.3 <= b.3
}

/// Checks that no node overlaps another node, and that each node and each
/// group box is inside a group box or apart from it. Returns the group boxes.
fn assert_clean_layout(svg: &str, group_count: usize) -> Vec<Rect> {
    let (groups, nodes) = rects(svg);
    assert_eq!(groups.len(), group_count, "{svg}");
    for (index, node) in nodes.iter().enumerate() {
        for other in &nodes[index + 1..] {
            assert!(
                !overlap(node, other),
                "nodes overlap: {node:?} and {other:?}\n{svg}"
            );
        }
        for group in &groups {
            assert!(
                inside(node, group) || !overlap(node, group),
                "node {node:?} overlaps group {group:?}\n{svg}"
            );
        }
    }
    for (index, group) in groups.iter().enumerate() {
        for other in &groups[index + 1..] {
            assert!(
                inside(group, other) || inside(other, group) || !overlap(group, other),
                "group boxes overlap: {group:?} and {other:?}\n{svg}"
            );
        }
    }
    groups
}

/// Three sibling groups. The label of `B` makes the first group wider and
/// taller than its place in the rank of `A`.
const SIBLINGS: &str = "subgraph one [First]\n\
     A[short] --> B[this is an extremely long label<br/>that makes the group very wide<br/>and also very tall<br/>in each direction]\n\
     end\n\
     subgraph two [Second]\n\
     C[short] --> D[short]\n\
     end\n\
     subgraph three [Third]\n\
     E[short] --> F[short]\n\
     end\n";

#[test]
fn sibling_subgraphs_and_free_nodes_do_not_overlap() {
    for direction in ["TD", "BT", "LR", "RL"] {
        let svg = render(
            "mermaid",
            &format!("flowchart {direction}\n{SIBLINGS}P[free] --> Q[free]\n"),
        );
        assert_clean_layout(&svg, 3);
    }
}

#[test]
fn nested_sibling_subgraphs_do_not_overlap() {
    for direction in ["TD", "LR"] {
        let svg = render(
            "mermaid",
            &format!("flowchart {direction}\nsubgraph outer [Outer]\n{SIBLINGS}end\n"),
        );
        assert_clean_layout(&svg, 4);
    }
}

#[test]
fn stacked_groups_stay_in_one_column() {
    let mermaid = render(
        "mermaid",
        "flowchart TD\nsubgraph one\nA --> B\nend\nsubgraph two\nC --> D\nend\nB --> C\n",
    );
    let dot = render(
        "dot",
        "digraph { subgraph cluster_one { A -> B } subgraph cluster_two { C -> D } B -> C }",
    );
    for svg in [mermaid, dot] {
        let groups = assert_clean_layout(&svg, 2);
        let (first, second) = (groups[0], groups[1]);
        assert!(
            first.0 < second.2 && second.0 < first.2,
            "the stacked groups are not in one column: {groups:?}\n{svg}"
        );
    }
}

#[test]
fn cyclic_graphs_end_and_draw_each_edge() {
    let svg = render(
        "mermaid",
        "graph TD\nA --> B\nB --> C\nC --> A\nC --> C\nB --> A",
    );
    assert_svg(&svg);
    assert_eq!(svg.matches("marker-end=").count(), 5);
    let svg = render("dot", "digraph { a -> b -> c -> a; b -> b }");
    assert_svg(&svg);
}

#[test]
fn sequence_autonumber_reads_its_arguments() {
    let svg = render(
        "mermaid",
        "sequenceDiagram\n A->>B: one\n autonumber 10 5\n A->>B: two\n A->>B: three\n autonumber off\n A->>B: four\n",
    );
    assert!(svg.contains(">10. two<"), "{svg}");
    assert!(svg.contains(">15. three<"), "{svg}");
    assert!(svg.contains(">four<"), "{svg}");
    assert!(!svg.contains("16. four"), "{svg}");
}

#[test]
fn sequence_rect_reads_its_color() {
    let svg = render(
        "mermaid",
        "sequenceDiagram\n rect rgb(191, 223, 255)\n A->>B: hi\n end\n",
    );
    assert!(svg.contains("#bfdfff"), "{svg}");
}

#[test]
fn sequence_box_draws_its_title_and_color() {
    let svg = render(
        "mermaid",
        "sequenceDiagram\n box rgb(255, 0, 0) Group\n A->>B: hi\n end\n",
    );
    assert!(svg.contains(">Group<"), "{svg}");
    assert!(svg.contains("#ff0000"), "{svg}");
}

#[test]
fn sequence_autonumber_stops_at_the_largest_number() {
    let max = usize::MAX;
    let svg = render(
        "mermaid",
        &format!("sequenceDiagram\n autonumber {max} 1\n A->>B: hi\n A->>B: again\n"),
    );
    assert!(svg.contains(&format!(">{max}. hi<")), "{svg}");
    assert!(svg.contains(&format!(">{max}. again<")), "{svg}");
}

#[test]
fn sequence_autonumber_resumes_after_a_repeated_off() {
    let svg = render(
        "mermaid",
        "sequenceDiagram\n autonumber 10 5\n A->>B: a\n autonumber off\n autonumber off\n autonumber resume\n A->>B: b\n",
    );
    assert!(svg.contains(">10. a<"), "{svg}");
    assert!(svg.contains(">15. b<"), "{svg}");
}

#[test]
fn sequence_box_reads_one_word_as_a_title_or_a_color() {
    let svg = render(
        "mermaid",
        "sequenceDiagram\n box Frontend\n A->>B: hi\n end\n",
    );
    assert!(svg.contains(">Frontend<"), "{svg}");

    let svg = render(
        "mermaid",
        "sequenceDiagram\n box #abcdef\n A->>B: hi\n end\n",
    );
    filled_rect(&svg, "#abcdef");
    assert!(!svg.contains(">#abcdef<"), "{svg}");
}

#[test]
fn sequence_nested_boxes_draw_each_band_inside_the_last() {
    let svg = render(
        "mermaid",
        "sequenceDiagram\n box #ff0000 Outer\n box #00ff00 Inner\n A->>B: hi\n end\n A->>B: after\n end\n",
    );
    assert_svg(&svg);
    let (outer_index, outer) = filled_rect(&svg, "#ff0000");
    let (inner_index, inner) = filled_rect(&svg, "#00ff00");
    assert!(outer_index < inner_index, "{svg}");
    assert!(
        inner.0 > outer.0 && inner.2 < outer.2 && inner.1 > outer.1,
        "{outer:?} {inner:?}\n{svg}"
    );
    let after = text_y(&svg, "after");
    assert!(inner.3 < after && after < outer.3, "{svg}");
    let (outer_title, inner_title) = (text_y(&svg, "Outer"), text_y(&svg, "Inner"));
    assert!(inner_title - outer_title >= LINE_HEIGHT, "{svg}");
    assert!(text_y(&svg, "hi") - inner_title >= LINE_HEIGHT, "{svg}");
}

#[test]
fn sequence_end_in_a_box_closes_the_inner_frame() {
    let svg = render(
        "mermaid",
        "sequenceDiagram\n box #ff0000 Group\n alt x\n A->>B: in\n end\n A->>B: after\n end\n",
    );
    let (_, band) = filled_rect(&svg, "#ff0000");
    assert!(band.3 > text_y(&svg, "after"), "{svg}");
}

#[test]
fn sequence_end_in_a_frame_closes_the_inner_box() {
    let svg = render(
        "mermaid",
        "sequenceDiagram\n alt x\n box #ff0000 Group\n A->>B: in\n end\n A->>B: after\n end\n",
    );
    let (_, band) = filled_rect(&svg, "#ff0000");
    assert!(band.3 < text_y(&svg, "after"), "{svg}");
}

#[test]
fn sequence_activation_bars_are_drawn() {
    let count = |svg: &str| svg.matches(" width=\"8\"").count();
    let plain = render("mermaid", "sequenceDiagram\n A->>B: hi\n");
    assert_eq!(count(&plain), 0, "{plain}");

    let shorthand = render("mermaid", "sequenceDiagram\n A->>+B: hi\n B-->>-A: ok\n");
    assert!(count(&shorthand) >= 1, "{shorthand}");

    // Nested activations get one bar each.
    let nested = render(
        "mermaid",
        "sequenceDiagram\n A->>+B: hi\n A->>+B: again\n B-->>-A: ok\n B-->>-A: done\n",
    );
    assert!(count(&nested) >= 2, "{nested}");

    let explicit = render(
        "mermaid",
        "sequenceDiagram\n A->>B: hi\n activate B\n B->>A: ok\n deactivate B\n",
    );
    assert!(count(&explicit) >= 1, "{explicit}");

    // An unclosed activation ends at the bottom of the drawing.
    let unclosed = render("mermaid", "sequenceDiagram\n A->>+B: hi\n");
    assert!(count(&unclosed) >= 1, "{unclosed}");
}

#[test]
fn sequence_diagrams_draw_participants_messages_notes_and_frames() {
    let svg = render(
        "mermaid",
        "sequenceDiagram\n\
         participant A as Alice\n\
         actor B as Bob\n\
         A->>B: Hello Bob\n\
         B-->>A: Hi Alice\n\
         A->B: plain\n\
         A-->B: dashed\n\
         A-xB: lost\n\
         A-)B: async\n\
         B->>B: think\n\
         Note over A,B: shared note\n\
         Note left of A: left\n\
         Note right of B: right\n\
         alt is sick\n\
           B->>A: Not so good\n\
         else is well\n\
           B->>A: Fine\n\
         end\n\
         loop Every minute\n\
           A->>+B: ping\n\
         end\n",
    );
    assert_svg(&svg);
    for text in [
        "Alice",
        "Bob",
        "Hello Bob",
        "Hi Alice",
        "think",
        "shared note",
        ">alt<",
        "[is sick]",
        "[is well]",
        ">loop<",
        "[Every minute]",
    ] {
        assert!(svg.contains(text), "{text}: {svg}");
    }
    assert!(svg.contains("-arrow\" viewBox="));
    assert!(svg.contains("-cross\" viewBox="));
    assert!(svg.contains("-arrow-open\" viewBox="));
    // Each participant has a box (or figure) at the top and the bottom:
    // Alice has 2 boxes, Bob 2 stick-figure heads.
    assert_eq!(svg.matches("<ellipse").count(), 2);
    // The lifelines are dashed.
    assert!(svg.matches("stroke-dasharray=\"4 4\"").count() >= 2);
    // A self-message is a path with 4 points.
    assert!(svg.contains(" L"), "{svg}");
    let error = render_diagram_svg(
        "mermaid",
        "sequenceDiagram\nloop x\nA->>B: y",
        &DiagramOptions::default(),
    )
    .unwrap_err();
    assert!(error.contains("no 'end'"), "{error}");
}

#[test]
fn graphviz_dot_reads_rankdir_shapes_and_labels() {
    let svg = render(
        "dot",
        "digraph G {\n\
           rankdir=LR;\n\
           node [shape=box];\n\
           start [label=\"Start here\", shape=circle];\n\
           check [shape=diamond, label=\"OK?\"];\n\
           done [shape=ellipse];\n\
           start -> check -> done [label=\"next\"];\n\
           check -> start [style=dashed];\n\
           subgraph cluster_0 { label=\"Group\"; x; y }\n\
           // a comment\n\
         }",
    );
    assert_svg(&svg);
    for text in ["Start here", "OK?", ">done<", ">next<", "Group"] {
        assert!(svg.contains(text), "{text}: {svg}");
    }
    assert!(svg.contains("<polygon"));
    assert!(svg.contains("<ellipse"));
    assert!(svg.contains("stroke-dasharray=\"5 4\""));
    let undirected = render("graphviz", "graph { a -- b -- c }");
    assert_svg(&undirected);
    assert!(!undirected.contains("marker-end"));
    assert!(render_diagram_svg("dot", "flowchart { }", &DiagramOptions::default()).is_err());
}

#[test]
fn d2_reads_connections_labels_and_direction() {
    let svg = render(
        "d2",
        "direction: right\n\
         # a comment\n\
         server: Web Server\n\
         db.shape: cylinder\n\
         server -> db: queries\n\
         client <-> server\n\
         cloud: Cloud {\n\
           a -> b\n\
         }\n\
         x -> y -> z: chain\n",
    );
    assert_svg(&svg);
    for text in ["Web Server", ">queries<", ">client<", ">Cloud<", ">chain<"] {
        assert!(svg.contains(text), "{text}: {svg}");
    }
    assert!(svg.contains("marker-start=\"url(#rd-"), "<->");
    assert!(svg.contains("<path d=\"M"), "cylinder");
}

#[test]
fn d2_container_direction_is_not_a_node() {
    let svg = render("d2", "outer: {\n  direction: right\n  a -> b\n}\n");
    assert_svg(&svg);
    assert!(svg.contains(">outer<"), "{svg}");
    assert!(!svg.contains(">direction<"), "{svg}");
    assert!(!svg.contains(">right<"), "{svg}");
}

#[test]
fn class_note_is_drawn_next_to_its_class() {
    let svg = render(
        "mermaid",
        "classDiagram\n  class A\n  note for A \"a note\"\n",
    );
    assert_svg(&svg);
    assert!(svg.contains(">a note<"), "{svg}");
    assert!(svg.contains("#fff5ad"), "{svg}");
    let early = render(
        "mermaid",
        "classDiagram\n  note for B \"early\"\n  class B\n",
    );
    assert_svg(&early);
    assert!(early.contains(">early<"), "{early}");
    let spaced = render("mermaid", "classDiagram\n  class A\n  note for\tA \"hi\"\n");
    assert_svg(&spaced);
    assert!(spaced.contains(">hi<"), "{spaced}");
    let floating = render(
        "mermaid",
        "classDiagram\n  class A\n  note \"General note\"\n",
    );
    assert_svg(&floating);
    assert!(floating.contains(">General note<"), "{floating}");
    assert!(floating.contains(">A<"), "{floating}");
    let err = render_diagram_svg(
        "mermaid",
        "classDiagram\n  class A\n  note A \"x\"\n",
        &DiagramOptions::default(),
    )
    .unwrap_err();
    assert!(err.contains("note"), "{err}");
}

#[test]
fn titles_are_drawn_in_sequence_state_and_er() {
    for source in [
        "sequenceDiagram\n title My Title\n A->>B: hi\n",
        "stateDiagram-v2\n title My Title\n A --> B\n",
        "erDiagram\n title My Title\n A ||--o{ B : has\n",
    ] {
        let svg = render("mermaid", source);
        assert_svg(&svg);
        assert!(svg.contains(">My Title<"), "{source}: {svg}");
        assert!(svg.contains("aria-label=\"My Title\""), "{source}: {svg}");
    }
    // Mermaid 12.4.1 does not draw the title of a class diagram.
    let svg = render("mermaid", "classDiagram\n title My Title\n class A\n");
    assert_svg(&svg);
    assert!(!svg.contains("My Title"), "{svg}");
}

#[test]
fn d2_reads_node_width_and_height() {
    for source in [
        "a\na.width: 120\na.height: 60\n",
        "a: {\n  width: 120\n  height: 60\n}\n",
        "a -> b\na.width: 120\na.height: 60\n",
    ] {
        let svg = render("d2", source);
        assert_svg(&svg);
        assert!(
            svg.contains("width=\"120\" height=\"60\""),
            "{source}: {svg}"
        );
    }

    // A percentage and a non-positive size are not usable sizes.
    let plain = render("d2", "a\n");
    for source in [
        "a\na.width: 50%\na.height: 0\n",
        "a.width: 50%\na.height: 0\na\n",
    ] {
        assert_eq!(render("d2", source), plain, "{source}");
    }
}

#[test]
fn labels_are_escaped_for_xml() {
    let svg = render(
        "mermaid",
        "flowchart TD\nA[\"<script>alert('x') & {y}</script>\"] --> B",
    );
    assert!(!svg.contains("<script>"), "{svg}");
    assert!(svg.contains("&lt;script&gt;alert(&#39;x&#39;) &amp; &#123;y&#125;&lt;/script&gt;"));
    let svg = render("dot", "digraph { a [label=\"\\\"q\\\" <b>\"] }");
    assert!(svg.contains("&quot;q&quot; &lt;b&gt;"), "{svg}");
    let svg = render(
        "mermaid",
        "sequenceDiagram\nA->>B: <img src=x onerror=alert(1)>",
    );
    assert!(!svg.contains("<img"), "{svg}");
}

#[test]
fn size_limits_stop_large_diagrams() {
    let options = DiagramOptions {
        max_nodes: 3,
        max_edges: 2,
        ..DiagramOptions::default()
    };
    let error = render_diagram_svg("mermaid", "graph TD\nA-->B\nC-->D", &options).unwrap_err();
    assert!(error.contains("node limit"), "{error}");
    let error =
        render_diagram_svg("mermaid", "graph TD\nA-->B\nB-->C\nC-->A", &options).unwrap_err();
    assert!(error.contains("edge limit"), "{error}");
    let error =
        render_diagram_svg("dot", "digraph { a -> b; b -> c; c -> a }", &options).unwrap_err();
    assert!(error.contains("edge limit"), "{error}");
    let error = render_diagram_svg(
        "mermaid",
        "sequenceDiagram\nA->>B: 1\nB->>A: 2\nA->>B: 3",
        &options,
    )
    .unwrap_err();
    assert!(error.contains("edge limit"), "{error}");
    let error = render_diagram_svg("d2", "a -> b\nc -> d", &options).unwrap_err();
    assert!(error.contains("node limit"), "{error}");
    let error = render_diagram_svg(
        "mermaid",
        "stateDiagram-v2\nA\nnote right of A : 1\nnote left of A\n2\nend note\nnote right of A : 3",
        &options,
    )
    .unwrap_err();
    assert!(error.contains("edge limit"), "{error}");
    for note in ["note for A \"x\"\n", "note \"x\"\n"] {
        let source = format!("classDiagram\nclass A\n{}", note.repeat(10_000));
        let error = render_diagram_svg("mermaid", &source, &DiagramOptions::default()).unwrap_err();
        assert!(error.contains("node limit"), "{error}");
    }
}

#[test]
fn the_output_is_deterministic() {
    let source = "flowchart LR\nA-->B\nB-->C\nA-->C\nC-->D{x}\nD-->|y|A";
    assert_eq!(render("mermaid", source), render("mermaid", source));
    assert_eq!(
        cache_key("mermaid", source, &DiagramOptions::default()).len(),
        64
    );
    assert_ne!(
        cache_key("mermaid", source, &DiagramOptions::default()),
        cache_key("dot", source, &DiagramOptions::default())
    );
    assert_eq!(base64(b"Man"), "TWFu");
    assert_eq!(base64(b"Ma"), "TWE=");
    assert_eq!(base64(b"M"), "TQ==");
    assert_eq!(svg::num(-0.04), "0");
    assert_eq!(svg::num(12.25), "12.3");
    assert_eq!(svg::num(3.0), "3");
}

#[test]
fn unsupported_diagrams_warn_and_keep_the_code_block() {
    let mindmap = code_block("mermaid", "mindmap\n  root((Plan))\n    Child");
    let pikchr = code_block("pikchr", "box \"x\"");
    let mut doc = Pandoc {
        meta: Default::default(),
        blocks: vec![mindmap.clone(), pikchr.clone()],
    };
    let mut context = Context::pure();
    let stats = expand_diagrams(&mut doc, &DiagramOptions::default(), &mut context).unwrap();
    assert_eq!(
        stats,
        DiagramStats {
            rendered: 0,
            cache_hits: 0,
            unsupported: 2
        }
    );
    assert_eq!(doc.blocks, vec![mindmap, pikchr]);
    let codes: Vec<&str> = context
        .diagnostics()
        .iter()
        .map(|d| d.code.as_str())
        .collect();
    assert_eq!(codes, ["W_DIAGRAM_UNSUPPORTED", "W_DIAGRAM_UNSUPPORTED"]);
    assert!(context.diagnostics()[0].message.contains("'mindmap'"));
}

#[test]
fn expansion_gives_inline_svg_or_a_data_uri_image() {
    let mut block = code_block("mermaid", "graph TD\nA-->B");
    if let Block::CodeBlock(b) = &mut block {
        let (attr, _) = &mut **b;
        attr.id = "fig-flow".into();
        attr.attributes.push(("alt".into(), "The flow".into()));
    }
    let mut doc = Pandoc {
        meta: Default::default(),
        blocks: vec![block.clone(), code_block("python", "print(1)")],
    };
    let mut inline = doc.clone();
    let mut context = Context::pure();
    expand_diagrams(&mut inline, &DiagramOptions::default(), &mut context).unwrap();
    let Block::Div(b) = &inline.blocks[0] else {
        panic!("{:?}", inline.blocks[0]);
    };
    let (attr, children) = &**b;
    assert_eq!(attr.id, "fig-flow");
    assert!(
        matches!(&children[0], Block::RawBlock(b) if b.0.as_str() == "html" && b.1.starts_with("<svg"))
    );
    assert_eq!(inline.blocks[1], code_block("python", "print(1)"));
    let options = DiagramOptions {
        output: DiagramOutput::DataUriImage,
        ..DiagramOptions::default()
    };
    expand_diagrams(&mut doc, &options, &mut context).unwrap();
    let Block::Para(inlines) = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks[0]);
    };
    let Inline::Image(b) = &inlines[0] else {
        panic!("{inlines:?}");
    };
    let (attr, alt, target) = &**b;
    assert_eq!(attr.id, "fig-flow");
    assert_eq!(
        alt,
        &vec![
            Inline::Str("The".into()),
            Inline::Space,
            Inline::Str("flow".into())
        ]
    );
    assert!(target.url.starts_with("data:image/svg+xml;base64,PHN2Zy"));
    assert_eq!(
        DiagramOutput::for_writer("html5"),
        Some(DiagramOutput::InlineSvg)
    );
    assert_eq!(
        DiagramOutput::for_writer("gfm"),
        Some(DiagramOutput::InlineSvg)
    );
    for writer in ["docx", "epub", "epub2", "epub3", "odt", "pptx"] {
        assert_eq!(
            DiagramOutput::for_writer(writer),
            Some(DiagramOutput::MediaBagSvg),
            "{writer}"
        );
    }
    // A text writer does not embed the media bag, so it keeps a data URI.
    for writer in [
        "latex", "beamer", "typst", "rst", "org", "asciidoc", "context",
    ] {
        assert_eq!(
            DiagramOutput::for_writer(writer),
            Some(DiagramOutput::DataUriImage),
            "{writer}"
        );
    }
    // A key with a multibyte character at byte 12 does not panic.
    assert_eq!(
        media_path("abcdefghijk\u{e9}xyz"),
        "media/diagram-abcdefghijk\u{e9}.svg"
    );
    for writer in ["revealjs", "slidy", "dzslides", "slideous", "s5", "hugo-md"] {
        assert_eq!(
            DiagramOutput::for_writer(writer),
            Some(DiagramOutput::InlineSvg),
            "{writer}"
        );
    }
    assert_eq!(
        DiagramOutput::for_writer("rtf"),
        Some(DiagramOutput::DataUriImage)
    );
    assert_eq!(DiagramOutput::for_writer("llm-markdown"), None);
}

#[test]
fn the_cache_counts_hits_in_memory_and_on_disk() {
    let blocks = vec![
        code_block("mermaid", "graph TD\nA-->B"),
        code_block("mermaid", "graph TD\nA-->B"),
    ];
    let mut doc = Pandoc {
        meta: Default::default(),
        blocks: blocks.clone(),
    };
    let mut context = Context::new(Box::new(PureHost::default()));
    let options = DiagramOptions {
        cache_dir: Some("cache".to_owned()),
        ..DiagramOptions::default()
    };
    let stats = expand_diagrams(&mut doc, &options, &mut context).unwrap();
    assert_eq!((stats.rendered, stats.cache_hits), (1, 1));
    let key = cache_key("mermaid", "graph TD\nA-->B", &options);
    let path = format!("cache/{key}.svg");
    let cached = context.host().read_file(&path).unwrap();
    assert!(cached.starts_with(b"<svg "));
    // A second run reads the file from the cache folder.
    let mut again = Pandoc {
        meta: Default::default(),
        blocks: blocks[..1].to_vec(),
    };
    let stats = expand_diagrams(&mut again, &options, &mut context).unwrap();
    assert_eq!((stats.rendered, stats.cache_hits), (0, 1));
    assert_eq!(again.blocks[0], doc.blocks[0]);
    // A damaged cache file does not count.
    context.host().write_file(&path, b"junk").unwrap();
    let mut third = Pandoc {
        meta: Default::default(),
        blocks: blocks[..1].to_vec(),
    };
    let stats = expand_diagrams(&mut third, &options, &mut context).unwrap();
    assert_eq!((stats.rendered, stats.cache_hits), (1, 0));
    // Sandbox mode does not use the cache folder.
    let mut sandboxed = Context::new(Box::new(PureHost::sandboxed()));
    let mut fourth = Pandoc {
        meta: Default::default(),
        blocks: blocks[..1].to_vec(),
    };
    expand_diagrams(&mut fourth, &options, &mut sandboxed).unwrap();
    assert!(sandboxed.host().read_file(&path).is_err());
}

#[test]
fn a_cancelled_conversion_stops_the_step() {
    let mut doc = Pandoc {
        meta: Default::default(),
        blocks: vec![code_block("mermaid", "graph TD\nA-->B")],
    };
    let mut context = Context::pure();
    let token = weavon_core::CancelToken::new();
    token.cancel();
    context.set_cancel_token(Some(token));
    assert!(expand_diagrams(&mut doc, &DiagramOptions::default(), &mut context).is_err());
}

#[test]
fn groups_take_nodes_that_were_defined_before() {
    let svg = render(
        "mermaid",
        "flowchart TD\nA --> B\nA --> C\nsubgraph store [Store]\n  B\n  C\nend",
    );
    assert!(svg.contains("Store"), "{svg}");
    assert_eq!(svg.matches("stroke-dasharray=\"4 3\"").count(), 1, "{svg}");
    let svg = render(
        "dot",
        "digraph { a -> b -> c; subgraph cluster_x { label=\"Cluster\"; b; c } }",
    );
    assert!(svg.contains("Cluster"), "{svg}");
    assert_eq!(svg.matches("stroke-dasharray=\"4 3\"").count(), 1, "{svg}");
    // A subgraph that is not a cluster draws no box.
    let svg = render("dot", "digraph { subgraph s { a; b } a -> b }");
    assert!(!svg.contains("stroke-dasharray=\"4 3\""), "{svg}");
}

#[test]
fn d2_reads_non_ascii_keys() {
    let svg = render("d2", "é -> b\n東京 -> 大阪: 線\n\"ü\" -> ö\n");
    assert_svg(&svg);
    for text in [">é<", ">東京<", ">大阪<", ">線<", ">ü<", ">ö<"] {
        assert!(svg.contains(text), "{text}: {svg}");
    }
}

/// Renders one diagram through [`expand_diagrams`] with a cache folder.
fn expand_one(source: &str, cache_dir: &str, context: &mut Context) -> (DiagramStats, Pandoc) {
    let mut doc = Pandoc {
        meta: Default::default(),
        blocks: vec![code_block("mermaid", source)],
    };
    let options = DiagramOptions {
        cache_dir: Some(cache_dir.to_owned()),
        ..DiagramOptions::default()
    };
    let stats = expand_diagrams(&mut doc, &options, context).unwrap();
    (stats, doc)
}

#[test]
fn the_cache_accepts_each_drawing_and_refuses_unsafe_files() {
    let options = DiagramOptions::default();
    for (kind, source) in [
        (
            "mermaid",
            "flowchart LR\nsubgraph s [Group]\nA -->|yes| B\nend\nB -.-> C((C))",
        ),
        (
            "mermaid",
            "sequenceDiagram\nactor A\nA->>B: hi\nB--xA: no\nA-)B: open\nNote over A,B: n\nalt x\nA->>A: self\nelse y\nB->>A: z\nend\nrect rgb(0,0,0)\nA->>B: r\nend",
        ),
        (
            "mermaid",
            "classDiagram\nA <|-- B\nnote for A \"<b>n</b>\"\nnote \"free\"",
        ),
        (
            "dot",
            "digraph { subgraph cluster_a { label=\"G\"; a -> b } b -> c [label=\"l\"] }",
        ),
        (
            "d2",
            "c: Cloud {\n  a -> b: x\n}\ndb.shape: cylinder\nc.a -> db",
        ),
    ] {
        let svg = render(kind, source);
        let key = cache_key(kind, source, &options);
        assert!(is_safe_svg(&svg, &key[..8]), "{kind}: {svg}");
        // The drawing of another key does not pass.
        assert!(
            !is_safe_svg(&svg, "00000000") || !svg.contains("<marker"),
            "{kind}"
        );
    }
    let start = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1 1\"";
    for bad in [
        format!("{start}><script>alert(1)</script></svg>"),
        format!("{start} onload=\"alert(1)\"></svg>"),
        format!("{start}><foreignObject></foreignObject></svg>"),
        format!("{start}><a href=\"javascript:x\"><text>x</text></a></svg>"),
        format!("{start}><text>a</text>\n\n<text>b</text></svg>"),
        format!("{start}><!-- x --></svg>"),
        format!("{start}><text style=\"x\">a</text></svg>"),
        "<svg ><script/></svg>".to_owned(),
    ] {
        assert!(!is_safe_svg(&bad, "00000000"), "{bad}");
    }
    // A tampered cache file does not count, and the renderer runs again.
    let source = "graph TD\nA-->B";
    let key = cache_key("mermaid", source, &options);
    let path = format!("cache/{key}.svg");
    let mut context = Context::new(Box::new(PureHost::default()));
    context
        .host()
        .write_file(
            &path,
            format!("{start}><script>alert(1)</script></svg>").as_bytes(),
        )
        .unwrap();
    let (stats, doc) = expand_one(source, "cache", &mut context);
    assert_eq!((stats.rendered, stats.cache_hits), (1, 0));
    assert!(!format!("{doc:?}").contains("<script"));
    // The renderer replaced the file through a new file and a rename.
    let cached = context.host().read_file(&path).unwrap();
    assert!(is_safe_svg(
        std::str::from_utf8(&cached).unwrap(),
        &key[..8]
    ));
    assert_eq!(
        context.host().list_directory("cache").unwrap(),
        [format!("{key}.svg")]
    );
    // A cache file over the input limit does not count.
    let mut small = Context::new(Box::new(PureHost::default()));
    small.host().write_file(&path, &cached).unwrap();
    small.limits.max_input_size = 16;
    let (stats, _) = expand_one(source, "cache", &mut small);
    assert_eq!((stats.rendered, stats.cache_hits), (1, 0));
    for (dir, safe) in [
        ("/", false),
        ("//", false),
        ("C:/", false),
        ("", false),
        ("a\nb", false),
        ("cache", true),
        ("cache/", true),
        ("/tmp/cache", true),
    ] {
        assert_eq!(safe_cache_dir(dir), safe, "{dir:?}");
    }
}

#[cfg(unix)]
#[test]
fn the_cache_refuses_symbolic_links() {
    let dir = std::env::temp_dir().join(format!("weavon-diagram-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cache = dir.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let source = "graph TD\nA-->B";
    let key = cache_key("mermaid", source, &DiagramOptions::default());
    // A link at the cache file to a valid drawing: no read and no write
    // through the link.
    let target = dir.join("target.svg");
    let drawing = render("mermaid", source);
    std::fs::write(&target, &drawing).unwrap();
    std::os::unix::fs::symlink(&target, cache.join(format!("{key}.svg"))).unwrap();
    let mut context = Context::new(Box::new(weavon_core::NativeHost));
    let cache_text = cache.to_str().unwrap().to_owned();
    let (stats, _) = expand_one(source, &cache_text, &mut context);
    assert_eq!((stats.rendered, stats.cache_hits), (1, 0));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), drawing);
    assert!(
        context
            .diagnostics()
            .iter()
            .any(|d| d.code == "W_DIAGRAM_CACHE"),
        "{:?}",
        context.diagnostics()
    );
    // A link at the cache folder: no write into the folder that it names.
    let real = dir.join("real");
    std::fs::create_dir_all(&real).unwrap();
    let linked = dir.join("linked");
    std::os::unix::fs::symlink(&real, &linked).unwrap();
    let mut context = Context::new(Box::new(weavon_core::NativeHost));
    let (stats, _) = expand_one(source, linked.to_str().unwrap(), &mut context);
    assert_eq!(stats.rendered, 1);
    assert_eq!(std::fs::read_dir(&real).unwrap().count(), 0);
    // A plain folder gets one file and no left-over temporary file.
    let plain = dir.join("plain");
    let mut context = Context::new(Box::new(weavon_core::NativeHost));
    let (stats, _) = expand_one(source, plain.to_str().unwrap(), &mut context);
    assert_eq!(stats.rendered, 1);
    let names: Vec<String> = std::fs::read_dir(&plain)
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| !name.starts_with("._"))
        .collect();
    assert_eq!(names, [format!("{key}.svg")]);
    let mut context = Context::new(Box::new(weavon_core::NativeHost));
    let (stats, _) = expand_one(source, plain.to_str().unwrap(), &mut context);
    assert_eq!((stats.rendered, stats.cache_hits), (0, 1));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn entity_codes_take_linear_time() {
    let start = std::time::Instant::now();
    let source = format!("flowchart TD\nA[{}]", "#".repeat(100_000));
    let error = render_diagram_svg("mermaid", &source, &DiagramOptions::default()).unwrap_err();
    assert!(error.contains("label limit"), "{error}");
    if std::env::var_os("WEAVON_TIMING").is_some() {
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
    }
}

#[test]
fn diagram_limits_stop_hostile_sources() {
    let options = DiagramOptions::default();
    let fails = |kind: &str, source: &str, needle: &str| {
        let start = std::time::Instant::now();
        let error = render_diagram_svg(kind, source, &options).unwrap_err();
        assert!(error.contains(needle), "{needle}: {error}");
        if std::env::var_os("WEAVON_TIMING").is_some() {
            assert!(
                start.elapsed() < std::time::Duration::from_secs(5),
                "{needle}"
            );
        }
    };
    // The source limit.
    fails("dot", &"x".repeat(MAX_SOURCE + 1), "source limit");
    // A D2 node with 10,000 dots.
    fails(
        "d2",
        &format!("a{} -> c", ".b".repeat(10_000)),
        "group limit",
    );
    // 5,000 sequence notes count against the edge limit.
    let notes = format!(
        "sequenceDiagram\nparticipant A\n{}",
        "Note over A: n\n".repeat(5_000)
    );
    fails("mermaid", &notes, "edge limit");
    let notes = format!(
        "stateDiagram-v2\nA\n{}",
        "note right of A : x\n".repeat(10_000)
    );
    fails("mermaid", &notes, "edge limit");
    // Deeply nested and many frames.
    let nested = format!(
        "sequenceDiagram\nA->>B: x\n{}{}",
        "loop x\n".repeat(20),
        "end\n".repeat(20)
    );
    fails("mermaid", &nested, "group limit");
    let many = format!(
        "sequenceDiagram\nA->>B: x\n{}",
        "loop x\nA->>B: y\nend\n".repeat(65)
    );
    fails("mermaid", &many, "group limit");
    // Mermaid and DOT groups.
    let subgraphs = format!("flowchart TD\n{}", "subgraph s\nA\nend\n".repeat(65));
    fails("mermaid", &subgraphs, "group limit");
    let deep = format!(
        "flowchart TD\n{}A\n{}",
        "subgraph s\n".repeat(17),
        "end\n".repeat(17)
    );
    fails("mermaid", &deep, "group limit");
    let clusters: String = (0..65)
        .map(|i| format!("subgraph cluster_{i} {{ n{i} }}\n"))
        .collect();
    fails("dot", &format!("digraph {{\n{clusters}}}"), "group limit");
    // Labels.
    fails(
        "mermaid",
        &format!("flowchart TD\nA[{}]", "x".repeat(600)),
        "label limit",
    );
    fails(
        "mermaid",
        &format!("flowchart TD\nA[{}]", "a<br>".repeat(17)),
        "label limit",
    );
    fails(
        "mermaid",
        &format!("sequenceDiagram\nA->>B: {}", "x".repeat(600)),
        "label limit",
    );
    // A chain of 256 nodes with 769 edges over all ranks.
    let mut chain: String = (0..255).map(|i| format!("n{i} -> n{};\n", i + 1)).collect();
    chain.push_str(&"n0 -> n255;\n".repeat(769));
    fails("dot", &format!("digraph {{\n{chain}}}"), "bend points");
    // A drawing over the size limit.
    let tall: String = (0..200).map(|i| format!("n{i} -> n{};\n", i + 1)).collect();
    fails("dot", &format!("digraph {{\n{tall}}}"), "size limit");
    // 15 nested frames in a narrow diagram keep a positive width.
    let narrow = format!(
        "sequenceDiagram\nparticipant A\n{}A->>A: x\n{}",
        "loop x\n".repeat(15),
        "end\n".repeat(15)
    );
    let svg = render("mermaid", &narrow);
    assert_svg(&svg);
    assert!(!svg.contains("width=\"-"), "{svg}");
    assert_eq!(svg::num(f64::NAN), "0");
    assert_eq!(svg::num(f64::INFINITY), "0");
}

#[test]
fn marker_ids_are_unique_for_each_drawing() {
    let options = DiagramOptions::default();
    let ids: Vec<String> = ["graph TD\nA-->B", "graph TD\nC-->D"]
        .iter()
        .map(|source| {
            let svg = render("mermaid", source);
            let id = format!("rd-{}-arrow", &cache_key("mermaid", source, &options)[..8]);
            assert!(svg.contains(&format!("<marker id=\"{id}\"")), "{svg}");
            assert!(svg.contains(&format!("url(#{id})")), "{svg}");
            id
        })
        .collect();
    assert_ne!(ids[0], ids[1]);
}

#[test]
fn d2_dotted_paths_draw_their_container() {
    let svg = render("d2", "cloud.a -> cloud.b\n");
    assert!(svg.contains(">cloud<"), "{svg}");
    assert_eq!(svg.matches("stroke-dasharray=\"4 3\"").count(), 1, "{svg}");
}

#[test]
fn mermaid_edge_labels_and_subgraph_titles() {
    let svg = render(
        "mermaid",
        "flowchart TD\nA -->|x; y| B\nA -- \"a #amp; b\" --> C\nsubgraph s[Array[]]\nD\nend\nsubgraph \"Quote\"\"\nE\nend",
    );
    for text in [">x; y<", ">a &amp; b<", ">Array[]<", ">Quote&quot;<"] {
        assert!(svg.contains(text), "{text}: {svg}");
    }
}

#[test]
fn dot_plus_joins_only_strings() {
    let svg = render("dot", "digraph { a + b \"c\" ; \"d\" + \"e\" }");
    for text in [">b<", ">c<", ">de<"] {
        assert!(svg.contains(text), "{text}: {svg}");
    }
    assert!(!svg.contains(">bc<"), "{svg}");
}

#[test]
fn flowchart_shapes_have_their_own_outline() {
    let svg = render(
        "mermaid",
        "flowchart LR\n A{{hex}} --> B[[sub]]\n B --> C[/para/]\n",
    );
    assert_svg(&svg);
    for label in [">hex<", ">sub<", ">para<"] {
        assert!(svg.contains(label), "{label}: {svg}");
    }
    // The hexagon and the parallelogram are polygons, and the
    // subroutine has two inner lines.
    assert!(svg.matches("<polygon ").count() >= 2, "{svg}");
    assert!(svg.matches("<line ").count() >= 2, "{svg}");
}

#[test]
fn multiline_group_titles_keep_a_space() {
    let svg = render(
        "dot",
        "digraph { subgraph cluster_a { label=\"Line 1\\nLine 2\"; a } }",
    );
    assert!(svg.contains(">Line 1 Line 2<"), "{svg}");
}

#[test]
fn media_bag_output_stores_the_drawing_and_refers_to_it() {
    let source = "graph TD\nA-->B";
    let mut block = code_block("mermaid", source);
    if let Block::CodeBlock(b) = &mut block {
        let (attr, _) = &mut **b;
        attr.attributes.push(("alt".into(), "Flow".into()));
    }
    let mut doc = Pandoc {
        meta: Default::default(),
        blocks: vec![block.clone(), block],
    };
    let options = DiagramOptions {
        output: DiagramOutput::MediaBagSvg,
        ..DiagramOptions::default()
    };
    let mut context = Context::pure();
    let stats = expand_diagrams(&mut doc, &options, &mut context).unwrap();
    assert_eq!((stats.rendered, stats.cache_hits), (1, 1));
    let path = media_path(&cache_key("mermaid", source, &options));
    let hex = path
        .strip_prefix("media/diagram-")
        .and_then(|rest| rest.strip_suffix(".svg"))
        .unwrap();
    assert_eq!(hex.len(), 12);
    assert!(hex.chars().all(|c| c.is_ascii_hexdigit()));
    let item = context.media.get(&path).unwrap();
    assert_eq!(item.mime_type, "image/svg+xml");
    let svg = std::str::from_utf8(&item.contents).unwrap();
    assert_svg(svg);
    assert_eq!(svg, render("mermaid", source));
    assert_eq!(context.media.len(), 1);
    let expected = Block::Para(vec![Inline::image(
        Attr::default(),
        vec![Inline::Str("Flow".into())],
        Target {
            url: path.as_str().into(),
            title: Default::default(),
        },
    )]);
    assert_eq!(doc.blocks, vec![expected.clone(), expected]);
}

#[test]
fn er_diagram_draws_entities_attributes_and_crows_foot_markers() {
    let source = "\
erDiagram
    CUSTOMER {
        int id PK
        string name
        string email UK
    }
    ORDER {
        int id PK
        int customer_id FK
        decimal total
    }
    LINE_ITEM {
        int id PK
        int order_id FK
        int qty
    }
    CUSTOMER ||--o{ ORDER : places
    ORDER ||--|{ LINE_ITEM : contains
    CUSTOMER }o..o{ ADDRESS : \"ships to\"
";
    let svg = render("mermaid", source);
    assert_svg(&svg);
    let key = cache_key("mermaid", source, &DiagramOptions::default());
    assert!(
        is_safe_svg(&svg, &key[..8]),
        "ER SVG must pass cache validator"
    );
    for expected in [
        ">CUSTOMER<",
        ">ORDER<",
        ">LINE_ITEM<",
        ">ADDRESS<",
        ">PK<",
        ">FK<",
        ">UK<",
        ">places<",
        ">contains<",
        ">ships to<",
        "-er-one\"",
        "-er-zero-many\"",
        "-er-one-many\"",
        "stroke-dasharray=\"5 4\"",
    ] {
        assert!(svg.contains(expected), "{expected}: {svg}");
    }
    // Unclosed entity block gives clean error.
    let err = render_diagram_svg(
        "mermaid",
        "erDiagram\nUSER {\n  int id PK\n",
        &DiagramOptions::default(),
    )
    .unwrap_err();
    assert!(err.contains("closing '}'"), "{err}");
}

#[test]
fn er_attribute_comments_and_class_underline_are_drawn() {
    let svg = render(
        "mermaid",
        "erDiagram\n    CUSTOMER {\n        string name PK \"unique key\"\n    }\n",
    );
    assert_svg(&svg);
    assert!(svg.contains(">unique key<"), "{svg}");

    let plain = render(
        "mermaid",
        "classDiagram\n    class A {\n        +x()\n    }\n",
    );
    let underlined = render(
        "mermaid",
        "classDiagram\n    class A {\n        +x()$\n    }\n",
    );
    assert_svg(&underlined);
    assert!(underlined.contains(">+x()<"), "{underlined}");
    assert!(
        underlined.matches("<line ").count() > plain.matches("<line ").count(),
        "{underlined}"
    );
}

#[test]
fn er_comment_without_a_key_column_stays_inside_the_entity_box() {
    let svg = render(
        "mermaid",
        "erDiagram\n    CUSTOMER {\n        string email \"contact\"\n    }\n",
    );
    let (_, entity) = rect_tags(&svg)
        .next()
        .unwrap_or_else(|| panic!("no entity box\n{svg}"));
    let left_padding = text_number(&svg, "string", "x") - entity.0;
    let scale = text_number(&svg, "contact", "font-size") / FONT_SIZE;
    let comment_end = text_number(&svg, "contact", "x") + text_width("contact") * scale;
    let right_padding = entity.2 - comment_end;
    assert!(
        right_padding > left_padding - 0.5,
        "right padding {right_padding}, left padding {left_padding}\n{svg}"
    );
}

#[test]
fn er_attribute_comment_obeys_the_label_limit() {
    let source = format!(
        "erDiagram\n    A {{\n        int id \"{}\"\n    }}\n",
        "\u{200B}".repeat(250 * 1024 / 3)
    );
    let error = render_diagram_svg("mermaid", &source, &DiagramOptions::default())
        .map(|svg| svg.len())
        .unwrap_err();
    assert!(error.contains("label limit"), "{error}");
}

#[test]
fn class_diagram_draws_compartments_annotations_and_uml_relations() {
    let source = "\
classDiagram
    class Animal {
        <<abstract>>
        +String name
        -int age
        #eat(food) void
        +speak()* String
    }
    class Dog {
        +String breed
        +speak() String
    }
    <<interface>> Walkable
    class Owner {
        +List~Dog~ pets
    }
    Animal <|-- Dog : extends
    Walkable <|.. Dog : implements
    Owner *-- Dog : owns
    Owner o-- Collar : keeps
    Dog --> Treat : likes
    Owner ..> VetService : calls
";
    let svg = render("mermaid", source);
    assert_svg(&svg);
    let key = cache_key("mermaid", source, &DiagramOptions::default());
    assert!(
        is_safe_svg(&svg, &key[..8]),
        "Class SVG must pass cache validator"
    );
    for expected in [
        ">Animal<",
        ">Dog<",
        ">Walkable<",
        ">Owner<",
        "\u{00AB}abstract\u{00BB}",
        "\u{00AB}interface\u{00BB}",
        "+String name",
        "+speak() String",
        "+List&lt;Dog&gt; pets",
        ">extends<",
        ">owns<",
        "-inherit\"",
        "-compose\"",
        "-agg\"",
        "-arrow-open\"",
    ] {
        assert!(svg.contains(expected), "{expected}: {svg}");
    }
}

#[test]
fn state_diagram_draws_pseudo_states_descriptions_and_composite_boxes() {
    let source = "\
stateDiagram-v2
    [*] --> Idle
    Idle --> Active : start
    Active : Handling traffic
    state Active {
        [*] --> Running
        Running --> Paused : pause
        Paused --> Running : resume
        Running --> [*]
    }
    Active --> Stopped : shutdown
    Stopped --> [*]
";
    let svg = render("mermaid", source);
    assert_svg(&svg);
    let key = cache_key("mermaid", source, &DiagramOptions::default());
    assert!(
        is_safe_svg(&svg, &key[..8]),
        "State SVG must pass cache validator"
    );
    for expected in [
        ">Idle<",
        ">Active<",
        ">Running<",
        ">Paused<",
        ">Stopped<",
        ">start<",
        ">pause<",
        ">resume<",
        ">shutdown<",
        "<circle ",
    ] {
        assert!(svg.contains(expected), "{expected}: {svg}");
    }
    // Unclosed composite state returns clean error.
    let err = render_diagram_svg(
        "mermaid",
        "stateDiagram-v2\nstate Open {\n  A --> B\n",
        &DiagramOptions::default(),
    )
    .unwrap_err();
    assert!(err.contains("closing '}'"), "{err}");
}

#[test]
fn state_diagram_draws_choice_fork_and_composite_descriptions() {
    let svg = render(
        "mermaid",
        "stateDiagram-v2\n\
         [*] --> Check\n\
         state Check <<choice>>\n\
         Check --> Split\n\
         state Split <<fork>>\n\
         Split --> Left\n\
         Split --> Right\n\
         state Diff {\n\
           A --> B\n\
         }\n\
         Diff : compared versions\n",
    );
    assert_svg(&svg);
    assert!(svg.contains("<polygon "), "{svg}");
    assert!(svg.contains("Diff: compared versions"), "{svg}");
}

#[test]
fn state_notes_and_concurrent_regions_are_drawn() {
    let svg = render(
        "mermaid",
        "stateDiagram-v2\n\
         [*] --> A\n\
         note right of A : inline note\n\
         note left of A\n\
           block note\n\
         end note\n\
         state Work {\n\
           X --> Y\n\
           --\n\
           P --> Q\n\
         }\n",
    );
    assert_svg(&svg);
    assert!(svg.contains(">inline note<"), "{svg}");
    assert!(svg.contains(">block note<"), "{svg}");
    assert!(svg.contains("stroke-dasharray=\"4 4\""), "{svg}");
}

type Segment = ((f64, f64), (f64, f64));

fn dividers(svg: &str) -> Vec<Segment> {
    svg.split("<line")
        .skip(1)
        .filter_map(|part| {
            let tag = &part[..part.find("/>")?];
            if !tag.contains("stroke-dasharray=\"4 4\"") {
                return None;
            }
            Some((
                (number_attr(tag, "x1")?, number_attr(tag, "y1")?),
                (number_attr(tag, "x2")?, number_attr(tag, "y2")?),
            ))
        })
        .collect()
}

fn arrow_segments(svg: &str) -> Vec<Segment> {
    let body = svg.split_once("</defs>").map_or(svg, |(_, body)| body);
    let mut segments = Vec::new();
    for part in body.split("<path d=\"").skip(1) {
        let numbers: Vec<f64> = part[..part.find('"').unwrap_or(0)]
            .split(['M', 'L', ' '])
            .filter(|token| !token.is_empty())
            .map(|token| token.parse().unwrap())
            .collect();
        let points: Vec<(f64, f64)> = numbers.chunks(2).map(|p| (p[0], p[1])).collect();
        segments.extend(points.windows(2).map(|pair| (pair[0], pair[1])));
    }
    segments
}

fn text_point(svg: &str, content: &str) -> (f64, f64) {
    let end = svg
        .find(&format!(">{content}</text>"))
        .unwrap_or_else(|| panic!("no text {content}\n{svg}"));
    let start = svg[..end].rfind("<text").unwrap();
    let tag = &svg[start..end];
    (
        number_attr(tag, "x").unwrap(),
        number_attr(tag, "y").unwrap(),
    )
}

fn side(segment: Segment, point: (f64, f64)) -> f64 {
    let ((x1, y1), (x2, y2)) = segment;
    ((x2 - x1) * (point.1 - y1) - (y2 - y1) * (point.0 - x1)).signum()
}

fn crosses(a: Segment, b: Segment) -> bool {
    side(a, b.0) * side(a, b.1) <= 0.0 && side(b, a.0) * side(b, a.1) <= 0.0
}

#[test]
fn state_concurrent_regions_are_apart_and_the_divider_crosses_no_arrow() {
    for direction in ["TB", "BT", "LR", "RL"] {
        let svg = render(
            "mermaid",
            &format!(
                "stateDiagram-v2\n\
                 direction {direction}\n\
                 [*] --> Work\n\
                 state Work {{\n\
                   [*] --> X\n\
                   X --> Y : go\n\
                   Y --> [*]\n\
                   --\n\
                   [*] --> P\n\
                   P --> Q : go\n\
                   Q --> [*]\n\
                 }}\n\
                 Work --> [*]\n"
            ),
        );
        assert_svg(&svg);
        let [divider] = dividers(&svg)[..] else {
            panic!("{direction}: one divider\n{svg}");
        };
        let first = side(divider, text_point(&svg, "X"));
        let second = side(divider, text_point(&svg, "P"));
        assert!(first != 0.0 && first == -second, "{direction}\n{svg}");
        assert_eq!(side(divider, text_point(&svg, "Y")), first, "{direction}");
        assert_eq!(side(divider, text_point(&svg, "Q")), second, "{direction}");
        for arrow in arrow_segments(&svg) {
            assert!(
                !crosses(divider, arrow),
                "{direction}: {arrow:?} crosses {divider:?}\n{svg}"
            );
        }
        // The diagram and each region have their own start state (one
        // circle) and end state (two circles).
        assert_eq!(svg.matches("<circle ").count(), 3 * 3, "{direction}");
    }
}

#[test]
fn state_repeated_dividers_draw_one_line_and_many_regions_stop() {
    let svg = render(
        "mermaid",
        &format!(
            "stateDiagram-v2\nstate W {{\n--\nA\n{}B\n--\n}}\n",
            "--\n".repeat(50_000)
        ),
    );
    assert_svg(&svg);
    assert_eq!(dividers(&svg).len(), 1, "{svg}");

    let regions: Vec<String> = (0..=graph::MAX_GROUPS + 1)
        .map(|i| format!("S{i}"))
        .collect();
    let error = render_diagram_svg(
        "mermaid",
        &format!(
            "stateDiagram-v2\nstate W {{\n{}\n}}\n",
            regions.join("\n--\n")
        ),
        &DiagramOptions::default(),
    )
    .unwrap_err();
    assert!(error.contains("group limit"), "{error}");
}

#[test]
fn state_note_over_skips_its_block() {
    let svg = render(
        "mermaid",
        "stateDiagram-v2\n A\n note over A\n body\n end note\n",
    );
    assert_svg(&svg);
    assert!(svg.contains(">A<"), "{svg}");
    assert!(!svg.contains("body"), "{svg}");
}

#[test]
fn state_choice_on_a_composite_keeps_its_children() {
    let svg = render(
        "mermaid",
        "stateDiagram-v2\n state S {\n A --> B\n }\n state S <<choice>>\n",
    );
    assert_svg(&svg);
    for expected in [">S<", ">A<", ">B<"] {
        assert!(svg.contains(expected), "{expected}: {svg}");
    }
    assert!(!svg.contains("<polygon "), "{svg}");
}

#[test]
fn gantt_chart_draws_sections_bars_dependencies_and_milestones() {
    let source = "\
gantt
    title Release Schedule
    dateFormat YYYY-MM-DD
    section Design
    Spec review :done, spec1, 2026-01-01, 5d
    Architecture :active, arch1, after spec1, 1w
    section Build
    Core engine :crit, dev1, after arch1, 10d
    v0.3.0 Launch :milestone, m1, after dev1, 0d
";
    let svg = render("mermaid", source);
    assert_svg(&svg);
    let key = cache_key("mermaid", source, &DiagramOptions::default());
    assert!(
        is_safe_svg(&svg, &key[..8]),
        "Gantt SVG must pass cache validator"
    );
    for expected in [
        "Release Schedule",
        ">Design<",
        ">Build<",
        ">Spec review<",
        ">Architecture<",
        ">Core engine<",
        ">v0.3.0 Launch<",
        "#94a3b8",
        "#2563eb",
        "#dc2626",
        "<polygon ",
    ] {
        assert!(svg.contains(expected), "{expected}: {svg}");
    }
    // Empty Gantt chart fails cleanly.
    assert!(
        render_diagram_svg(
            "mermaid",
            "gantt\n  title Empty\n",
            &DiagramOptions::default()
        )
        .is_err()
    );
}

#[test]
fn gantt_unicode_task_ids_and_extreme_durations_are_safe() {
    // Multibyte UTF-8 task IDs must never panic in duration parsing.
    let unicode_gantt = "\
gantt
    dateFormat YYYY-MM-DD
    設計 :done, 開発, 2026-01-01, 5d
    検証 :active, テスト, after 開発, 3d
    出荷 :milestone, 🚀, after テスト, 0d
";
    let svg = render("mermaid", unicode_gantt);
    assert_svg(&svg);
    assert!(svg.contains(">設計<") && svg.contains(">検証<"), "{svg}");

    // Extreme durations must be rejected cleanly (no NaN/Inf or i64 overflow panic).
    for extreme in [
        "gantt\n  dateFormat YYYY-MM-DD\n  Huge : 2026-01-01, 1e308y\n",
        "gantt\n  dateFormat YYYY-MM-DD\n  Huge : 2026-01-01, 999999999d\n",
        "gantt\n  Huge : 1e309d\n",
    ] {
        let err = render_diagram_svg("mermaid", extreme, &DiagramOptions::default()).unwrap_err();
        assert!(
            err.contains("limit") || err.contains("range"),
            "{extreme} -> {err}"
        );
    }
}

#[test]
fn gantt_rejects_metadata_that_the_oracle_rejects() {
    // A second duration and an invalid time of day are errors in Mermaid
    // 12.4.1, so Weavon must not drop them silently.
    for source in [
        "gantt\n  dateFormat YYYY-MM-DD\n  A : 2024-01-01, 3d, 5d\n",
        "gantt\n  dateFormat YYYY-MM-DD\n  A : 2024-01-01 25:99, 3d\n",
        "gantt\n  dateFormat YYYY-MM-DD\n  A : 2024-01-01 10:xx, 3d\n",
    ] {
        let err = render_diagram_svg("mermaid", source, &DiagramOptions::default()).unwrap_err();
        assert!(!err.is_empty(), "{source}");
    }

    // An end before the start is not clamped to a different timeline.
    let source = "gantt\n  dateFormat YYYY-MM-DD\n  A : 2024-01-05, 2024-01-01\n";
    let err = render_diagram_svg("mermaid", source, &DiagramOptions::default()).unwrap_err();
    assert!(err.contains("ends before it starts"), "{err}");

    // A valid time of day still renders.
    let svg = render(
        "mermaid",
        "gantt\n  dateFormat YYYY-MM-DD\n  A : 2024-01-01 10:30, 3d\n",
    );
    assert_svg(&svg);
}

#[test]
fn svg_escape_strips_xml_1_0_forbidden_characters() {
    let escaped = svg::escape("ok\u{FFFE}\u{FFFF}\x00\x08\x0B\x0C\x1F\t!");
    assert_eq!(escaped, "ok\t!");
    let svg = render("mermaid", "flowchart TD\nA[Hi\u{FFFE}There\u{FFFF}]-->B");
    assert_svg(&svg);
    assert!(
        !svg.contains('\u{FFFE}') && !svg.contains('\u{FFFF}'),
        "{svg}"
    );
    assert!(svg.contains(">HiThere<"), "{svg}");
}

#[test]
fn class_unclosed_namespace_and_state_unclosed_note_return_errors() {
    let ns_err = render_diagram_svg(
        "mermaid",
        "classDiagram\nnamespace Core {\n  class Engine\n",
        &DiagramOptions::default(),
    )
    .unwrap_err();
    assert!(ns_err.contains("closing '}'"), "{ns_err}");

    let note_err = render_diagram_svg(
        "mermaid",
        "stateDiagram-v2\n  A --> B\n  note right of A\n    Unclosed note body\n",
        &DiagramOptions::default(),
    )
    .unwrap_err();
    assert!(note_err.contains("end note"), "{note_err}");

    // Properly closed namespace and note still render cleanly.
    let closed_ns = render(
        "mermaid",
        "classDiagram\nnamespace Core {\n  class Engine\n}\n",
    );
    assert_svg(&closed_ns);
    assert!(closed_ns.contains(">Core<") && closed_ns.contains(">Engine<"));

    let closed_note = render(
        "mermaid",
        "stateDiagram-v2\n  A --> B\n  note right of A\n    Closed note\n  end note\n",
    );
    assert_svg(&closed_note);
    assert!(closed_note.contains(">A<") && closed_note.contains(">B<"));
}

#[test]
fn single_line_semicolon_flowchart_and_graph_headers_render_nodes() {
    for source in [
        "graph TD; A-->B",
        "flowchart TD; A-->B;",
        "graph LR; A[Start]-->B[Mid]; B-->C[End]",
        "graph; A-->B",
    ] {
        let svg = render("mermaid", source);
        assert_svg(&svg);
        assert!(
            !svg.contains("width=\"32\""),
            "{source} rendered empty: {svg}"
        );
        assert!(svg.contains(">A<") || svg.contains(">Start<"), "{svg}");
        assert!(svg.contains(">B<") || svg.contains(">Mid<"), "{svg}");
    }
    let chained = render("mermaid", "graph TD; A-->B; B-->C");
    assert!(chained.contains(">A<") && chained.contains(">B<") && chained.contains(">C<"));
}

#[test]
fn gantt_first_date_label_starts_to_the_right_of_column_border() {
    let source = "\
gantt
    dateFormat YYYY-MM-DD
    section Release
    Prep :a1, 2026-12-01, 5d
    Ship :after a1, 3d
";
    let svg = render("mermaid", source);
    assert_svg(&svg);
    assert!(svg.contains(">Dec 01<"), "{svg}");
    let label_tag = svg
        .split('<')
        .find(|tag| tag.contains(">Dec 01"))
        .expect("Dec 01 label element");
    assert!(
        label_tag.contains("text-anchor=\"start\""),
        "first date label should be start-aligned clear of column border: {label_tag}"
    );
}

/// The rectangles of an SVG document with the fill color `fill`. With
/// `rounded`, only rectangles that have an `rx` attribute; without it,
/// only rectangles that have none.
fn filled_boxes(svg: &str, fill: &str, rounded: Option<bool>) -> Vec<Rect> {
    let mut boxes = Vec::new();
    let wanted = format!("fill=\"{fill}\"");
    for part in svg.split("<rect").skip(1) {
        let Some(end) = part.find("/>") else {
            continue;
        };
        let tag = &part[..end];
        if !tag.contains(&wanted) {
            continue;
        }
        if let Some(want) = rounded
            && tag.contains("rx=\"") != want
        {
            continue;
        }
        let attr = |name: &str| -> Option<f64> {
            let start = tag.find(&format!(" {name}=\""))? + name.len() + 3;
            let rest = &tag[start..];
            rest[..rest.find('"')?].parse().ok()
        };
        if let (Some(x), Some(y), Some(width), Some(height)) =
            (attr("x"), attr("y"), attr("width"), attr("height"))
        {
            boxes.push((x, y, x + width, y + height));
        }
    }
    boxes
}

/// Checks that the edge label boxes of a drawing overlap neither each
/// other nor a node box.
fn assert_labels_apart(svg: &str) {
    let theme = super::theme::Theme::mermaid_default();
    let labels = filled_boxes(svg, theme.background, Some(true));
    assert!(labels.len() >= 3, "too few labels: {svg}");
    for (index, a) in labels.iter().enumerate() {
        for b in &labels[index + 1..] {
            assert!(
                !overlap(a, b),
                "edge label boxes overlap: {a:?} and {b:?}\n{svg}"
            );
        }
        for node in filled_boxes(svg, theme.node_fill, Some(false)) {
            assert!(
                !overlap(a, &node),
                "edge label {a:?} covers node {node:?}\n{svg}"
            );
        }
    }
}

#[test]
fn each_diagram_language_uses_its_own_theme() {
    let mermaid = render("mermaid", "flowchart LR\n  a --> b\n");
    assert!(mermaid.contains("#28253D"), "{mermaid}");
    assert!(!mermaid.contains("#eef2ff"), "{mermaid}");

    let dot = render("dot", "digraph { a -> b }");
    assert!(dot.contains("#eef2ff"), "{dot}");
    assert!(dot.contains("#333333"), "{dot}");

    let d2 = render("d2", "a -> b\n");
    assert!(d2.contains("#eef2ff"), "{d2}");
}

#[test]
fn edge_labels_do_not_overlap() {
    // Three edges fan out from one node with the same long label.
    let fan = "Local[.git] ===|git worktree add| MainWT\n\
               Local ===|git worktree add| LinkedWT1\n\
               Local ===|git worktree add| LinkedWT2\n";
    // Parallel edges have exactly the same line.
    let parallel = "A -->|one| B\nA -->|two| B\nA -->|three| B\n";
    for direction in ["TD", "BT", "LR", "RL"] {
        assert_labels_apart(&render("mermaid", &format!("flowchart {direction}\n{fan}")));
        assert_labels_apart(&render(
            "mermaid",
            &format!("flowchart {direction}\n{parallel}"),
        ));
    }
    assert_labels_apart(&render(
        "dot",
        "digraph { a -> b [label=\"one\"]; a -> b [label=\"two\"]; a -> b [label=\"three\"] }",
    ));
}

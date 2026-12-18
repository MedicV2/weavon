use super::*;

#[test]
fn an_expired_deadline_stops_a_render() {
    let source = "flowchart TD\nA --> B";
    let options = DiagramOptions::default();
    let budget = budget::ending_at(budget::past());
    let error = render_diagram_svg_until("mermaid", source, &options, &budget).unwrap_err();
    assert!(
        matches!(error, RenderError::Stopped(Stop::Timeout)),
        "{error:?}"
    );
    assert_svg(&render("mermaid", source));
}

#[test]
fn a_deadline_that_has_not_passed_keeps_the_output() {
    let source = "sequenceDiagram\nA->>B: hi\nB-->>A: there";
    let options = DiagramOptions::default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3600);
    let budget = budget::ending_at(deadline);
    assert_eq!(
        render_diagram_svg_until("mermaid", source, &options, &budget).unwrap(),
        render("mermaid", source)
    );
    let budget = budget::ending_at(deadline);
    let error =
        render_diagram_svg_until("mermaid", "mindmap\n root", &options, &budget).unwrap_err();
    assert!(matches!(error, RenderError::Unsupported(_)), "{error:?}");
}

#[test]
fn an_expired_deadline_stops_the_expansion() {
    let mut doc = Pandoc {
        meta: Default::default(),
        blocks: vec![code_block("mermaid", "graph TD\nA-->B")],
    };
    let mut context = Context::pure();
    context.set_deadline(Some(budget::past()));
    let error = expand_diagrams(&mut doc, &DiagramOptions::default(), &mut context).unwrap_err();
    assert_eq!(error, weavon_core::Error::Timeout);
    assert!(
        context.diagnostics().is_empty(),
        "{:?}",
        context.diagnostics()
    );
}

#[test]
fn the_layout_checks_the_budget() {
    let budget = budget::ending_at(budget::past());
    let Err(error) = graph::compute_layout(
        graph::Direction::TopBottom,
        &[(40.0, 20.0)],
        &[],
        &[],
        false,
        graph::Limits::new(10, 10),
        &budget,
    ) else {
        panic!("the layout ignores an expired budget");
    };
    assert!(error.to_string().contains("deadline"), "{error}");
}

struct CancelAtCacheLookup {
    token: weavon_core::CancelToken,
    cached: Option<String>,
}

impl weavon_core::Host for CancelAtCacheLookup {
    fn is_regular_file(&mut self, _path: &str) -> std::io::Result<bool> {
        self.token.cancel();
        Ok(self.cached.is_some())
    }

    fn read_file_limited(&mut self, _: &str, _: usize) -> std::io::Result<Vec<u8>> {
        Ok(self.cached.take().unwrap().into_bytes())
    }
}

#[test]
fn a_cancel_after_the_block_check_stops_the_expansion() {
    assert_cancelled_at_lookup("graph TD\nA-->B", None);
}

#[test]
fn cancellation_stops_a_cache_hit() {
    let source = "graph TD\nA-->B";
    assert_cancelled_at_lookup(source, Some(render("mermaid", source)));
}

#[test]
fn cancellation_precedes_the_source_limit() {
    assert_cancelled_at_lookup(&"A".repeat(MAX_SOURCE + 1), None);
}

fn assert_cancelled_at_lookup(source: &str, cached: Option<String>) {
    let token = weavon_core::CancelToken::new();
    let mut context = Context::new(Box::new(CancelAtCacheLookup {
        token: token.clone(),
        cached,
    }));
    context.set_cancel_token(Some(token));
    let options = DiagramOptions {
        cache_dir: Some("cache".into()),
        ..DiagramOptions::default()
    };
    let mut doc = Pandoc {
        meta: Default::default(),
        blocks: vec![code_block("mermaid", source)],
    };
    let result = expand_diagrams(&mut doc, &options, &mut context);
    assert_eq!(result.map(|_| ()), Err(weavon_core::Error::Cancelled));
    assert!(context.diagnostics().is_empty());
    assert!(matches!(doc.blocks[..], [Block::CodeBlock(_)]), "{doc:?}");
}

#[test]
fn an_expired_budget_stops_the_parsers() {
    type Parse<'a> = Box<dyn Fn(&Budget) -> std::result::Result<(), String> + 'a>;
    let limits = graph::Limits::new(256, 1024);
    let statements = 2 * budget::CHECK_EVERY;
    let body: Vec<(usize, &str)> = (0..statements).map(|index| (index + 2, "A")).collect();
    let dot = format!("digraph {{{}}}", "A;".repeat(statements));
    let d2 = "A\n".repeat(statements);
    let parsers: [Parse<'_>; 3] = [
        Box::new(|budget| {
            mermaid::parse_flowchart(1, "flowchart TD", &body, limits, budget)
                .map(|_| ())
                .map_err(|error| error.to_string())
        }),
        Box::new(|budget| {
            dot::parse_dot(&dot, limits, budget)
                .map(|_| ())
                .map_err(|error| error.to_string())
        }),
        Box::new(|budget| {
            d2::parse_d2(&d2, limits, budget)
                .map(|_| ())
                .map_err(|error| error.to_string())
        }),
    ];
    for parse in &parsers {
        assert_eq!(parse(&Budget::none()), Ok(()));
        assert_eq!(
            parse(&budget::ending_at(budget::past())),
            Err(weavon_core::Error::Timeout.to_string())
        );
    }
}

#[test]
fn dot_checks_the_budget_inside_one_statement() {
    let limits = graph::Limits::new(10, 10);
    for (edges, attributes) in [(4000, 2000), (4000, 0), (1, 2000), (40, 40)] {
        let source = format!(
            "strict digraph {{a{} [{}]}}",
            "->a".repeat(edges),
            "x=y,".repeat(attributes)
        );
        let budget = budget::ending_at(budget::past());
        let result = dot::parse_dot(&source, limits, &budget);
        assert_eq!(
            result.map(|_| ()).map_err(|e| e.to_string()),
            Err(weavon_core::Error::Timeout.to_string()),
            "{edges} edges and {attributes} attributes"
        );
    }
}

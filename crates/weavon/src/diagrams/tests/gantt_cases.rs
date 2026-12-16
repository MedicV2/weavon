use super::*;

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
fn gantt_date_format_sets_the_field_order() {
    let expected = render(
        "mermaid",
        "gantt\n  dateFormat YYYY-MM-DD\n  A : 2024-03-05, 1d\n",
    );
    for source in [
        "gantt\n  dateFormat DD.MM.YYYY\n  A : 05.03.2024, 1d\n",
        "gantt\n  dateFormat YYYY.MM.DD\n  A : 2024.03.05, 1d\n",
        "gantt\n  dateFormat MM/DD/YYYY\n  A : 03/05/2024, 1d\n",
        "gantt\n  dateFormat YYYY-MM-DD HH:mm\n  A : 2024-03-05 00:00, 1d\n",
        "gantt\n  dateFormat YYYY-MM-DDTHH:mm\n  A : 2024-03-05T00:00, 1d\n",
        "gantt\n  dateFormat YYYY-MM-DD HH:mm:ss\n  A : 2024-03-05 00:00:00, 1d\n",
        "gantt\n  dateFormat YYYY-MM-DDTHH:mm:ss\n  A : 2024-03-05T00:00:00, 1d\n",
    ] {
        assert_eq!(render("mermaid", source), expected, "{source}");
    }
}

#[test]
fn gantt_reads_a_task_id_without_a_four_digit_year_as_an_id() {
    let expected = render(
        "mermaid",
        "gantt\n  dateFormat YYYY-MM-DD\n  A : a1, 2024-01-01, 5d\n  B : after a1, 2d\n",
    );
    for source in [
        "gantt\n  dateFormat YYYY-MM-DD\n  A : 1.2.3, 2024-01-01, 5d\n  B : after 1.2.3, 2d\n",
        "gantt\n  dateFormat YYYY-MM-DD\n  A : 1-2-3, 2024-01-01, 5d\n  B : after 1-2-3, 2d\n",
        "gantt\n  dateFormat DD.MM.YYYY\n  A : 1.2.3, 01.01.2024, 5d\n  B : after 1.2.3, 2d\n",
    ] {
        assert_eq!(render("mermaid", source), expected, "{source}");
    }
}

#[test]
fn gantt_rejects_an_unsupported_date_format() {
    for source in [
        "gantt\n  dateFormat YY-MM-DD\n  A : 24-03-05, 1d\n",
        "gantt\n  dateFormat DD MMM YYYY\n  A : 05 Mar 2024, 1d\n",
        "gantt\n  dateFormat YYYY-MM-YYYY\n  A : 2024-03-05, 1d\n",
    ] {
        let err = render_diagram_svg("mermaid", source, &DiagramOptions::default()).unwrap_err();
        assert!(err.contains("dateFormat"), "{source}: {err}");
    }
}

#[test]
fn gantt_axis_format_expands_the_date_specifiers() {
    let svg = render(
        "mermaid",
        "gantt\n  dateFormat YYYY-MM-DD\n  axisFormat %e|%A|%j|%U|%W|%H\n  A : 2024-01-01, 1d\n",
    );
    assert_svg(&svg);
    assert!(svg.contains(" 1|Monday|001|00|01|00"), "{svg}");

    let source = "gantt\n  dateFormat YYYY-MM-DD\n  axisFormat <%d>&\n  A : 2024-01-01, 1d\n";
    let svg = render("mermaid", source);
    let key = cache_key("mermaid", source, &DiagramOptions::default());
    assert!(is_safe_svg(&svg, &key[..8]), "{svg}");
    assert!(svg.contains("&lt;01&gt;&amp;"), "{svg}");
}

#[test]
fn gantt_axis_formatter_writes_a_percent_for_a_double_percent() {
    assert_eq!(gantt::format_axis_day("%%|%e", 0), "%| 1");
}

#[test]
fn gantt_axis_formatter_writes_each_specifier_at_midnight() {
    let monday_2024_01_01 = 19_723;
    let format =
        "%a|%A|%b|%B|%c|%d|%e|%f|%H|%I|%j|%k|%l|%L|%m|%M|%p|%q|%Q|%s|%S|%u|%U|%w|%W|%x|%X|%y|%Y|%Z";
    assert_eq!(
        gantt::format_axis_day(format, monday_2024_01_01),
        "Mon|Monday|Jan|January|1/1/2024, 12:00:00 AM|01| 1|000000|00|12|001| 0|12|000|01|00|AM|1|\
         1704067200000|1704067200|00|1|00|1|01|1/1/2024|12:00:00 AM|24|2024|%Z"
    );
}

#[test]
fn gantt_rejects_an_axis_format_over_the_label_limit() {
    for axis_format in ["%c".repeat(300), "\u{200B}".repeat(600)] {
        let source = format!(
            "gantt\n  dateFormat YYYY-MM-DD\n  axisFormat {axis_format}\n  A : 2024-01-01, 30d\n"
        );
        let err = render_diagram_svg("mermaid", &source, &DiagramOptions::default()).err();
        assert!(
            err.as_deref()
                .is_some_and(|err| err.contains("label limit")),
            "{err:?}"
        );
    }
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

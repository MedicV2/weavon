use super::*;

#[test]
fn links_render_as_osc8() {
    let doc = literal("see") + space() + link("https://a.b", bold(literal("here")));
    assert_eq!(
        doc.render_ansi(None),
        "see \u{1b}[1m\u{1b}[23m\u{1b}[39m\u{1b}[49m\u{1b}[24m\u{1b}[29m\
         \u{1b}]8;;https://a.b\u{1b}\\here\u{1b}[0m\u{1b}]8;;\u{1b}\\"
    );
    assert_eq!(doc.render(None), "see here");
    let nested = link("x", literal("a") + link("y", literal("b")) + literal("c"));
    assert_eq!(
        nested.render_ansi(None),
        "\u{1b}]8;;x\u{1b}\\abc\u{1b}[0m\u{1b}]8;;\u{1b}\\"
    );
    let after = link("x", literal("a") + link("y", literal("b"))) + literal("c");
    assert_eq!(
        after.render_ansi(None),
        "\u{1b}]8;;x\u{1b}\\ab\u{1b}]8;;\u{1b}\\c\u{1b}[0m\u{1b}]8;;\u{1b}\\"
    );
    let filled = link("x", vfill("|")) + lblock(1, literal("a"));
    assert_eq!(
        filled.render_ansi(None),
        "\u{1b}]8;;x\u{1b}\\|\u{1b}]8;;\u{1b}\\a\u{1b}[0m\u{1b}]8;;\u{1b}\\"
    );
    assert!(!link("x", empty()).is_empty());
    assert_eq!(
        link("x", empty()).render_ansi(None),
        "\u{1b}[0m\u{1b}]8;;\u{1b}\\"
    );
}

#[test]
fn literal_parts_is_literal_of_the_joined_text() {
    let long = "x".repeat(crate::text::INLINE_BYTES - 1);
    let cases: [&[&str]; 9] = [
        &[],
        &["", ""],
        &["<", "p", ">"],
        &[&long, "a"],
        &[&long, "ab"],
        &["</", "\u{e9}\u{fc}", ">"],
        &["a\nb", "c"],
        &["\n"],
        &["x ", " y"],
    ];
    for parts in cases {
        let joined = Doc::literal_parts(parts);
        let expected = literal(parts.concat());
        assert_eq!(joined, expected, "{parts:?}");
        assert_eq!(
            joined.render(Some(3)),
            expected.render(Some(3)),
            "{parts:?}"
        );
    }
}

#[test]
fn small_constructors() {
    assert_eq!(char('x'), literal("x"));
    assert_eq!(text("a b"), literal("a b"));
    assert_eq!(Doc::from("a"), literal("a"));
    assert_eq!(Doc::from(String::from("a")), literal("a"));
    let summed: Doc = ["a", "b"].into_iter().map(literal).sum();
    assert_eq!(summed.render(None), "ab");
    let mut doc = literal("a");
    doc += literal("b") + (literal("c") + literal("d"));
    assert_eq!(doc.render(None), "abcd");
    assert_eq!((space() + literal("a")).render(None), "a");
    assert!(before_non_blank(empty()).render(None).is_empty());
    assert!(!before_non_blank(empty()).is_empty());
    assert!(!after_break("").is_empty());
    assert_eq!(empty().height(), 1);
    assert_eq!(literal("a\nb\n").height(), 3);
    assert_eq!(real_length("\u{FE0F}\u{200D}"), 0);
    assert_eq!(char_width('\u{1F3FB}'), 2);
    assert_eq!(char_width('\u{200D}'), 0);
    assert_eq!(char_width('\u{FE0F}'), 0);
}

/// Expected values from `pandoc.template` with the `uppercase` and
/// `lowercase` pipes in <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
#[test]
fn map_text_keeps_stored_widths() {
    let upper = |d: &Doc| d.map_text(&|s| s.to_uppercase());
    let lower = |d: &Doc| d.map_text(&|s| s.chars().flat_map(char::to_lowercase).collect());
    let sharp = literal("ßßßß")
        .spaced(literal("ßßßß"))
        .spaced(literal("ab"));
    assert_eq!(upper(&sharp).render(Some(9)), "SSSSSSSS SSSSSSSS\nAB");
    assert_eq!(upper(&sharp).render(None), "SSSSSSSS SSSSSSSS AB");
    let blocks = literal("[")
        + literal("ß")
        + lblock(3, literal("aß") + cr() + literal("Bc"))
        + vfill("ß|")
        + literal("]");
    assert_eq!(upper(&blocks).render(None), "[SSASSSS|\n  BC SS|]");
    let kept = prefixed("P> ", literal("AB").spaced(literal("CD")))
        + cr()
        + after_break("X")
        + literal("EF");
    assert_eq!(lower(&kept).render(Some(4)), "P> ab\nP> cd\nXef");
    let nested =
        bold(literal("ÀÉ")) + flush(literal("ÖÜ")) + before_non_blank(literal("QQ")) + literal("Z");
    assert_eq!(lower(&nested).render(None), "àéöüqqz");
    let block_prefix = lblock(6, prefixed("p> ", literal("ab") + cr() + literal("cd")));
    assert_eq!(upper(&block_prefix).render(None), "P> AB\nP> CD");
    let linked = link("http://x.y/Z", literal("a"));
    assert_eq!(
        upper(&linked).render_ansi(None),
        "\u{1b}]8;;http://x.y/Z\u{1b}\\A\u{1b}[0m\u{1b}]8;;\u{1b}\\"
    );
    assert_eq!(
        upper(&(literal("a") + space() + blankline())).render(None),
        "A\n"
    );
}

/// Expected values from `pandoc.template` (`$x$|`) in <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
#[test]
fn remove_final_newline_drops_one_break() {
    let apply = |d: Doc| (remove_final_newline(d) + literal("|")).render(None);
    assert_eq!(apply(literal("ab") + cr()), "ab|");
    assert_eq!(apply(literal("ab\n")), "ab|");
    assert_eq!(apply(literal("ab") + blankline()), "ab\n\n|");
    assert_eq!(apply(cr()), "|");
    assert_eq!(apply(literal("\n")), "|");
    assert_eq!(apply(literal("a") + cr() + cr()), "a\n|");
    assert_eq!(remove_final_newline(literal("a") + cr()), literal("a"));
    assert_eq!(remove_final_newline(literal("ab")), literal("ab"));
    assert_eq!(remove_final_newline(nest(2, cr())), nest(2, cr()));
}

#[test]
fn render_stops_at_an_expired_deadline() {
    let doc = literal("one") + space() + literal("two");
    assert_eq!(
        doc.render_limited_until(Some(4), 128, Some(std::time::Instant::now())),
        None
    );
    assert_eq!(
        doc.render_limited_until(Some(4), 128, None).as_deref(),
        Some("one\ntwo")
    );
}

fn stop_on_check(call: usize) -> (Option<Stop>, std::sync::Arc<AtomicUsize>) {
    let checks = std::sync::Arc::new(AtomicUsize::new(0));
    let seen = std::sync::Arc::clone(&checks);
    let stop = Stop::new(move || seen.fetch_add(1, Ordering::Relaxed) + 1 >= call);
    (Some(stop), checks)
}

#[test]
fn a_stop_ends_each_layout_at_the_check_that_returns_true() {
    let words = || (0..4_000).map(|i| literal(format!("w{i}")));
    let doc = hsep(words());
    let tape = doc_to_tape(&doc).expect("the document has a tape");
    let plain = doc.render(Some(40));
    let ansi = doc.render_ansi(Some(40));
    let parts = words().fold(Doc::default(), |doc, word| doc + word + space());
    let streamed = parts.render(Some(40));
    let stream = |stop| {
        let mut stream = Stream::limited(Some(40), usize::MAX).with_stop(stop);
        for word in words() {
            stream.push(word + space());
        }
        stream.finish_limited()
    };
    let sink = |stop| {
        let mut sink = Sink::with_stop(Some(40), usize::MAX, stop);
        sink.append(&tape);
        sink.finish()
    };
    type Layout<'a> = &'a dyn Fn(Option<Stop>) -> Option<String>;
    let layouts: [(&str, Layout, &str); 5] = [
        (
            "doc",
            &|stop| doc.render_limited_with_stop(Some(40), usize::MAX, stop),
            &plain,
        ),
        (
            "ansi",
            &|stop| doc.render_ansi_limited_with_stop(Some(40), usize::MAX, stop),
            &ansi,
        ),
        (
            "tape",
            &|stop| tape.render_limited_with_stop(Some(40), usize::MAX, stop),
            &plain,
        ),
        ("sink", &sink, &plain),
        ("stream", &stream, &streamed),
    ];
    for (name, layout, whole) in layouts {
        let (never, checks) = stop_on_check(usize::MAX);
        assert_eq!(layout(never).as_deref(), Some(whole), "{name}");
        assert!(
            checks.load(Ordering::Relaxed) > 3,
            "{name} checks the stop again"
        );
        for call in [1, 3] {
            let (stop, checks) = stop_on_check(call);
            assert_eq!(layout(stop), None, "{name} stops at check {call}");
            assert_eq!(
                checks.load(Ordering::Relaxed),
                call,
                "{name} ends at check {call}"
            );
        }
        assert_eq!(
            layout(None).as_deref(),
            Some(whole),
            "{name} without a stop"
        );
    }
}

#[test]
fn render_limit_counts_the_prefix_of_each_line() {
    let doc = nest(8, literal("a\nb"));
    assert_eq!(
        doc.render_limited(19).as_deref(),
        Some("        a\n        b")
    );
    assert_eq!(doc.render_limited(18), None);
}

#[test]
fn limited_wrapping_counts_each_repeated_indent() {
    let doc = nest(64, literal("a").spaced(literal("b")).spaced(literal("c")));
    assert!(doc.render_limited(128).is_some());
    assert_eq!(doc.render_limited_width(Some(1), 128), None);
    assert_eq!(doc.render_ansi_limited(Some(1), 128), None);
    for block in [lblock_limited, cblock_limited, rblock_limited] {
        assert!(block(1, &doc, 128).is_none());
    }
    for width in [None, Some(1)] {
        let plain = doc.render(width);
        let ansi = doc.render_ansi(width);
        assert_eq!(doc.render_limited_width(width, plain.len()), Some(plain));
        assert_eq!(doc.render_ansi_limited(width, ansi.len()), Some(ansi));
    }
}

#[test]
fn limited_block_counts_line_attributes() {
    let doc = literal("ab");
    let limit = 2 * (std::mem::size_of::<BlockLine>() + std::mem::size_of::<render::Attr>());
    assert!(lblock_limited(1, &doc, limit - 1).is_none());
    assert_eq!(lblock_limited(1, &doc, limit).unwrap().render(None), "a\nb");
}

#[test]
fn limited_ansi_counts_style_and_link_sequences() {
    let doc = bold(literal("a")) + link("https://example.com", literal("b"));
    let ansi = doc.render_ansi(None);
    assert_eq!(doc.render_ansi_limited(None, ansi.len() - 1), None);
    assert_eq!(doc.render_ansi_limited(None, ansi.len()), Some(ansi));
}

#[test]
fn limited_render_bounds_blank_lines_and_repeated_borders() {
    let lines = literal("a") + blanklines(10_000) + literal("b");
    assert_eq!(lines.render_limited(100), None);
    let doc = lblock(1, literal("a\nb\nc")) + vfill("0123456789");
    assert_eq!(doc.render_limited(30), None);
    assert_eq!(doc.render_limited(35), Some(doc.render(None)));
}

#[test]
fn nesting_empty_does_not_allocate_the_indent() {
    assert!(nest(isize::MAX.unsigned_abs(), empty()).is_empty());
    assert!(hang(usize::MAX, empty(), empty()).is_empty());
}

/// Expected values from `pandoc.layout` in <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
#[test]
fn zero_width_blocks_align_at_the_requested_width() {
    for block in [lblock, cblock, rblock] {
        let doc = block(0, literal("\na"));
        assert_eq!(doc.render(None), "a");
        let queries = (
            doc.offset(),
            doc.min_offset(),
            doc.height(),
            doc.update_column(0),
        );
        assert_eq!(queries, (1, 1, 1, 1));
        assert_eq!(block(0, literal("a\nbb")).render(None), "a\nb\nb");
    }
}

/// Expected values match `pandoc.layout` in <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> for the same 10000
/// levels without overflowing the call stack.
#[test]
fn deep_nesting_uses_no_call_stack() {
    let mut doc = literal("x") + cr() + literal("y") + space();
    for i in 1..=10_000 {
        doc = match i % 4 {
            0 => bold(doc),
            1 => prefixed("", doc),
            2 => flush(doc),
            _ => before_non_blank(doc) + literal("z"),
        };
    }
    let rendered = doc.render(None);
    assert_eq!(rendered.len(), 2503);
    assert!(rendered.starts_with("x\nyzzz"));
    assert_eq!(
        (doc.offset(), doc.min_offset(), doc.update_column(0)),
        (2502, 2500, 2502)
    );
    assert!(chomp(doc.clone()).render(None).ends_with("zzzzz"));
    assert!(
        nowrap(doc.clone())
            .render(Some(3))
            .starts_with("x\ny zzzzzzzz")
    );
    assert_eq!(doc.map_text(&|s| s.to_uppercase()).render(None).len(), 2503);
    assert_eq!(doc.clone(), doc);
    assert_ne!(doc.clone() + literal("q"), doc);
    assert!(doc.render_ansi(Some(5)).contains("\u{1b}[1m"));
    drop(doc);
    let mut prefixes = literal("x");
    for _ in 0..10_000 {
        prefixes = prefixed("", prefixes);
    }
    assert_eq!(prefixes.render(None), "x");
    let mut chain = literal("a");
    for _ in 0..10_000 {
        chain = prefixed("", chain + blankline());
    }
    assert_eq!(chomp(chain).render(None), "a");
}

#[test]
fn chomp_trailing_reports_the_widest_whitespace() {
    let cases = [
        (literal("a"), Trailing::Nothing),
        (literal("a") + space(), Trailing::Space),
        (literal("a") + cr(), Trailing::Break),
        (literal("a") + cr() + space(), Trailing::Break),
        (prefixed("> ", literal("a") + blankline()), Trailing::Break),
        (space(), Trailing::Space),
    ];
    for (doc, expected) in cases {
        let (chomped, trailing) = chomp_trailing(doc.clone());
        assert_eq!(trailing, expected);
        assert_eq!(chomped.render(None), chomp(doc).render(None));
    }
}

#[test]
fn strip_suffix_removes_text_from_the_last_item() {
    let (doc, found) = strip_suffix(literal("a") + literal(" +"), " +");
    assert!(found);
    assert_eq!(doc.render(None), "a");
    let (doc, found) = strip_suffix(literal("a +"), " +");
    assert!(found);
    assert_eq!(doc.render(None), "a");
    let (doc, found) = strip_suffix(literal("a +") + literal("b"), " +");
    assert!(!found);
    assert_eq!(doc.render(None), "a +b");
}

#[test]
fn strip_prefix_removes_text_from_the_first_item() {
    let (doc, found) = strip_prefix(literal(" +") + cr() + literal("a"), " +");
    assert!(found);
    assert_eq!(doc.render(None), "a");
    let (doc, found) = strip_prefix(literal(" +b") + literal("a"), " +");
    assert!(found);
    assert_eq!(doc.render(None), "ba");
    let (doc, found) = strip_prefix(literal("a") + literal(" +"), " +");
    assert!(!found);
    assert_eq!(doc.render(None), "a +");
}

/// Expected values match `pandoc.layout`.
#[test]
fn rblock_zero_width_drops_empty_line() {
    assert_eq!(rblock(0, literal("x\n\ny")).render(None), "x\ny");
    assert_eq!(rblock(0, literal("x\n\ny")).height(), 2);
}

/// Expected values match `pandoc.layout`, where `Int` arithmetic wraps.
#[test]
fn large_arguments_do_not_panic() {
    assert!(hang(usize::MAX, empty(), empty()).is_empty());
    let max = isize::MAX.unsigned_abs();
    assert!(nest(max, nest(max, empty())).is_empty());
    let d = literal("a") + blanklines(usize::MAX) + literal("b");
    assert_eq!(d.render(Some(72)), "ab");
    let wide = lblock(max, literal("")) + lblock(max, literal("")) + literal("c");
    assert_eq!(wide.render(None), "c");
    assert_eq!(wide.offset(), 0);
}

/// The shortcut and table values come from the width sweep of the oracle and
/// from the `doclayout` table.
#[test]
fn character_predicates_and_length_forms() {
    assert!(is_skin_tone_modifier('\u{1F3FB}') && is_skin_tone_modifier('\u{1F3FF}'));
    assert!(!is_skin_tone_modifier('\u{1F3FA}') && !is_skin_tone_modifier('\u{1F400}'));
    assert!(is_emoji_variation('\u{FE0E}') && is_emoji_variation('\u{FE0F}'));
    assert!(!is_emoji_variation('\u{FE0D}') && !is_emoji_variation('\u{FE10}'));
    assert!(is_zwj('\u{200D}') && !is_zwj('\u{200C}'));
    assert_eq!(real_length_narrow_context("a\u{9C5}"), 2);
    assert_eq!(real_length_narrow_context_no_shortcut("a\u{9C5}"), 1);
    assert_eq!(
        real_length_narrow_context_no_shortcut("日本\u{1F44B}\u{1F3FD}"),
        6
    );
}

/// A before-non-blank item at the end of nested content has no
/// follower in `doclayout`, so the offset does not count it. Expected
/// values from `pandoc.layout`.
#[test]
fn offset_ignores_before_non_blank_at_end_of_nested_content() {
    let inner = || literal("a") + before_non_blank(literal("xx"));
    let styled = bold(inner()) + literal("b");
    assert_eq!((styled.offset(), styled.update_column(0)), (2, 2));
    let prefix = prefixed("> ", inner()) + literal("b");
    assert_eq!((prefix.offset(), prefix.update_column(0)), (4, 4));
    let flushed = flush(inner()) + literal("b");
    assert_eq!((flushed.offset(), flushed.update_column(0)), (2, 2));
}

/// I-LAYOUT-04. Expected values from `pandoc.layout` in
/// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
#[test]
fn columns_wrap_as_in_pandoc() {
    let max = isize::MAX.unsigned_abs();
    let doc = lblock(max, literal("")) + lblock(max, literal("")) + literal("c");
    let queries = (
        doc.offset(),
        doc.min_offset(),
        doc.height(),
        doc.update_column_signed(0),
        doc.update_column(0),
    );
    assert_eq!(queries, (0, 0, 1, -1, 0));
    assert_eq!(
        literal("abc").update_column_signed(isize::MAX),
        isize::MIN + 2
    );
    assert_eq!(literal("abc").update_column_signed(-10), -7);
    assert_eq!(nest(2, literal("abc")).update_column_signed(-10), 5);
    assert_eq!(
        cblock(max, literal("ab")).update_column_signed(5),
        isize::MIN + 4
    );
    assert_eq!(rblock(usize::MAX, literal("a")).offset(), max);
}

/// I-LAYOUT-05. Rendered lengths from `pandoc.layout` in
/// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
#[test]
fn blocks_pad_their_lines_when_rendered() {
    let wide = 100_000;
    for (doc, spaces) in [
        (rblock(wide, literal("a")), wide - 1),
        (cblock(wide, literal("a")), (wide - 1) / 2),
    ] {
        assert!(doc.estimated_size() < 1_000, "{}", doc.estimated_size());
        assert_eq!(doc.render(None), format!("{}a", " ".repeat(spaces)));
        assert_eq!(doc.offset(), wide);
    }
}

/// Expected values from `pandoc.layout` in <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
#[test]
fn before_non_blank_looks_at_blocks_and_fills() {
    let after = |d: Doc| (before_non_blank(literal("x")) + d).render(None);
    assert_eq!(after(lblock(0, empty())), "x");
    assert_eq!(after(vfill("|")), "x|");
    assert_eq!(after(vfill("\t") + lblock(1, literal("a"))), "x\ta");
    assert_eq!(after(vfill(" ")), " ");
}

/// Skipped content is dropped without recursion. With 100,000 levels a
/// recursive drop overflows the stack of the test thread.
#[test]
fn skipped_deep_content_drops_without_recursion() {
    let mut deep = literal("x");
    for _ in 0..100_000 {
        deep = prefixed("", deep);
    }
    let doc = before_non_blank(deep) + literal(" y");
    assert_eq!(doc.render(None), " y");
}

#[test]
fn offset_looks_into_flushed_concatenations() {
    let joined = before_non_blank(literal("xx")) + flush(literal("a") + literal("b"));
    assert_eq!((joined.offset(), joined.update_column(0)), (4, 4));
    let broken = before_non_blank(literal("xx")) + flush(cr() + literal("b"));
    assert_eq!(broken.offset(), 1);
}

/// Scaling check (row I-HTML-28). Each builder makes a document
/// with `n` levels or items and returns the step count of its
/// concatenations. With 4 times the levels, a linear cost gives 4 times
/// the steps and a quadratic cost gives 16 times the steps.
fn assert_linear(name: &str, build: fn(usize) -> Doc) {
    let mut counts = [0; 2];
    for (count, n) in counts.iter_mut().zip([4_000, 16_000]) {
        *count = steps::of(|| drop(build(n)));
    }
    assert!(counts[0] > 0, "{name}: no steps");
    assert!(
        counts[1] <= counts[0] * 5,
        "{name}: {} steps at 4,000 and {} steps at 16,000",
        counts[0],
        counts[1]
    );
}

#[test]
fn concatenation_steps_are_linear() {
    assert_linear("wrap with +", |n| {
        let mut doc = literal("x");
        for _ in 0..n {
            doc = literal("<div>") + literal("\n") + doc + literal("\n</div>");
        }
        doc
    });
    assert_linear("wrap with +=", |n| {
        let mut doc = literal("x");
        for _ in 0..n {
            let mut outer = literal("<div>");
            outer += literal("\n");
            outer += doc;
            outer += literal("\n</div>");
            doc = outer;
        }
        doc
    });
    assert_linear("grow on the left", |n| {
        let mut doc = literal("x");
        for _ in 0..n {
            doc = literal("a") + space() + doc;
        }
        doc
    });
    assert_linear("grow on the right", |n| {
        let mut doc = literal("x");
        for _ in 0..n {
            doc = doc + space() + literal("a");
        }
        doc
    });
}

#[test]
fn concatenation_of_two_large_documents_is_constant() {
    let large = |n: usize| hsep((0..n).map(|_| literal("a")));
    let join = |n: usize| {
        let (a, b) = (large(n), large(n));
        let mut joined = empty();
        steps::of(|| joined = a + b)
    };
    assert_eq!(join(4_000), join(16_000));
    let mut a = large(16_000);
    let (b, c) = (large(16_000), large(1));
    assert_eq!(steps::of(|| a += b), steps::of(|| a += c));
    assert_eq!(a.render(None).len(), 63_999);
}

/// Runs `f` on a thread with a 2 MB stack.
fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    let thread = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(f)
        .unwrap_or_else(|e| panic!("spawn: {e}"));
    assert!(thread.join().is_ok(), "the thread failed");
}

/// Rule 21b: 100,000 appends on each side. Each operation of the crate
/// runs on a 2 MB stack, and the drop at the end too.
#[test]
fn long_chains_use_no_call_stack() {
    for left in [false, true] {
        on_small_stack(move || {
            let mut doc = literal("x");
            for _ in 0..100_000 {
                doc = if left {
                    literal("a") + space() + doc
                } else {
                    doc + space() + literal("a")
                };
            }
            let (first, last) = if left { ("a a", "a x") } else { ("x a", "a a") };
            let rendered = doc.render(None);
            assert!(rendered.starts_with(first) && rendered.ends_with(last));
            assert!(doc.render_ansi(Some(10)).starts_with(&first[..2]));
            assert_eq!((doc.offset(), doc.min_offset()), (200_001, 1));
            assert_eq!((doc.update_column(2), doc.height()), (200_003, 1));
            assert!(!doc.is_empty());
            let copy = doc.clone();
            assert!(copy == doc);
            let debug = format!("{doc:?}");
            let end = format!("Doc(BreakingSpace), Doc(Text(1, {:?}))]))", &last[2..]);
            assert!(debug.ends_with(&end));
            assert_eq!(doc.map_text(&str::to_uppercase).offset(), 200_001);
            assert_eq!(nowrap(copy).render(Some(1)).len(), 200_001);
            assert_eq!(chomp(doc.clone() + cr()).offset(), 200_001);
            assert_eq!(nestle(cr() + doc.clone()).offset(), 200_001);
            assert_eq!(remove_final_newline(doc.clone() + cr()).offset(), 200_001);
            let wrapped = (0..100_000).fold(literal("x"), |d, _| {
                before_non_blank(literal("<")) + d + flush(literal(">"))
            });
            assert_eq!(wrapped.offset(), 200_001);
            assert!(wrapped.clone() == wrapped);
        });
    }
}

/// `==` and `Debug` see the sequence of items, not the shape of the
/// tree, as the flat concatenation of the earlier version did.
#[test]
fn equality_and_debug_ignore_the_grouping() {
    let (a, b, c) = (|| literal("a"), || space(), || prefixed("> ", literal("c")));
    assert_eq!((a() + b()) + c(), a() + (b() + c()));
    assert_eq!(
        format!("{:?}", (a() + b()) + c()),
        format!("{:?}", a() + (b() + c()))
    );
    assert_eq!(empty(), empty());
    assert_ne!(a(), empty());
    assert_ne!(empty(), a());
    assert_ne!(a() + b(), a());
    assert_ne!(a(), a() + b());
    assert_ne!(a(), b());
    assert_ne!(prefixed("> ", a()), prefixed(">", a()));
    assert_ne!(link("x", a()), link("y", a()));
    assert_ne!(bold(a()), italic(a()));
    assert_ne!(flush(a()), before_non_blank(a()));
    assert_ne!(flush(a()) + b(), flush(a() + b()));
    assert_eq!(flush(a()), flush(a()));
    assert_eq!(before_non_blank(a()), before_non_blank(a()));
    assert_ne!(bold(a()), a());
}

/// `Debug` gives the text of the flat list that `main` gave. The
/// expected text was recorded from the crate on `main` (`8b43988`).
#[test]
fn debug_text_matches_main() {
    let cases = [
        (empty(), "Doc(Empty)", "Doc(\n    Empty,\n)"),
        (
            literal("a"),
            "Doc(Text(1, \"a\"))",
            "Doc(\n    Text(\n        1,\n        \"a\",\n    ),\n)",
        ),
        (
            literal("a") + space(),
            "Doc(Concat([Doc(Text(1, \"a\")), Doc(BreakingSpace)]))",
            "Doc(\n    Concat(\n        [\n            Doc(\n                Text(\n                    1,\n                    \"a\",\n                ),\n            ),\n            Doc(\n                BreakingSpace,\n            ),\n        ],\n    ),\n)",
        ),
        (
            prefixed("> ", literal("q") + cr() + literal("r")),
            "Doc(Prefixed(\"> \", Doc(Concat([Doc(Text(1, \"q\")), Doc(CarriageReturn), Doc(Text(1, \"r\"))]))))",
            "Doc(\n    Prefixed(\n        \"> \",\n        Doc(\n            Concat(\n                [\n                    Doc(\n                        Text(\n                            1,\n                            \"q\",\n                        ),\n                    ),\n                    Doc(\n                        CarriageReturn,\n                    ),\n                    Doc(\n                        Text(\n                            1,\n                            \"r\",\n                        ),\n                    ),\n                ],\n            ),\n        ),\n    ),\n)",
        ),
        (
            before_non_blank(literal("x")) + flush(literal("a") + literal("b")),
            "Doc(Concat([Doc(BeforeNonBlank(Doc(Text(1, \"x\")))), Doc(Flush(Doc(Concat([Doc(Text(1, \"a\")), Doc(Text(1, \"b\"))]))))]))",
            "Doc(\n    Concat(\n        [\n            Doc(\n                BeforeNonBlank(\n                    Doc(\n                        Text(\n                            1,\n                            \"x\",\n                        ),\n                    ),\n                ),\n            ),\n            Doc(\n                Flush(\n                    Doc(\n                        Concat(\n                            [\n                                Doc(\n                                    Text(\n                                        1,\n                                        \"a\",\n                                    ),\n                                ),\n                                Doc(\n                                    Text(\n                                        1,\n                                        \"b\",\n                                    ),\n                                ),\n                            ],\n                        ),\n                    ),\n                ),\n            ),\n        ],\n    ),\n)",
        ),
        (
            bold(literal("b")) + fg(Color::Red, italic(literal("i") + space())),
            "Doc(Concat([Doc(Styled(Bold, Doc(Text(1, \"b\")))), Doc(Styled(Foreground(Red), Doc(Styled(Italic, Doc(Concat([Doc(Text(1, \"i\")), Doc(BreakingSpace)]))))))]))",
            "Doc(\n    Concat(\n        [\n            Doc(\n                Styled(\n                    Bold,\n                    Doc(\n                        Text(\n                            1,\n                            \"b\",\n                        ),\n                    ),\n                ),\n            ),\n            Doc(\n                Styled(\n                    Foreground(\n                        Red,\n                    ),\n                    Doc(\n                        Styled(\n                            Italic,\n                            Doc(\n                                Concat(\n                                    [\n                                        Doc(\n                                            Text(\n                                                1,\n                                                \"i\",\n                                            ),\n                                        ),\n                                        Doc(\n                                            BreakingSpace,\n                                        ),\n                                    ],\n                                ),\n                            ),\n                        ),\n                    ),\n                ),\n            ),\n        ],\n    ),\n)",
        ),
        (
            link("t", empty()) + link("u", literal("v") + after_break(".")),
            "Doc(Concat([Doc(Linked(\"t\", Doc(Empty))), Doc(Linked(\"u\", Doc(Concat([Doc(Text(1, \"v\")), Doc(AfterBreak(\".\"))]))))]))",
            "Doc(\n    Concat(\n        [\n            Doc(\n                Linked(\n                    \"t\",\n                    Doc(\n                        Empty,\n                    ),\n                ),\n            ),\n            Doc(\n                Linked(\n                    \"u\",\n                    Doc(\n                        Concat(\n                            [\n                                Doc(\n                                    Text(\n                                        1,\n                                        \"v\",\n                                    ),\n                                ),\n                                Doc(\n                                    AfterBreak(\n                                        \".\",\n                                    ),\n                                ),\n                            ],\n                        ),\n                    ),\n                ),\n            ),\n        ],\n    ),\n)",
        ),
        (
            blanklines(3) + char('é') + text("t"),
            "Doc(Concat([Doc(BlankLines(3)), Doc(Text(1, \"é\")), Doc(Text(1, \"t\"))]))",
            "Doc(\n    Concat(\n        [\n            Doc(\n                BlankLines(\n                    3,\n                ),\n            ),\n            Doc(\n                Text(\n                    1,\n                    \"é\",\n                ),\n            ),\n            Doc(\n                Text(\n                    1,\n                    \"t\",\n                ),\n            ),\n        ],\n    ),\n)",
        ),
    ];
    for (doc, plain, alternate) in cases {
        assert_eq!(format!("{doc:?}"), plain);
        assert_eq!(format!("{doc:#?}"), alternate);
    }
    let (a, b, c) = (|| literal("a"), || space(), || prefixed("> ", literal("c")));
    assert_eq!(
        format!("{:#?}", (a() + b()) + c()),
        format!("{:#?}", a() + (b() + c()))
    );
}

struct Derived<'a>(&'a Doc);

struct Concat<'a>(Vec<Derived<'a>>);

struct Shelled<'a>(&'static str, Option<&'a dyn std::fmt::Debug>, Derived<'a>);

impl std::fmt::Debug for Derived<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut doc = f.debug_tuple("Doc");
        match &self.0.0 {
            Node::Concat(..) => {
                doc.field(&Concat(items(self.0).into_iter().map(Derived).collect()))
            }
            Node::Prefixed(prefix, inner) => {
                doc.field(&Shelled("Prefixed", Some(prefix), Derived(inner)))
            }
            Node::BeforeNonBlank(_, inner) => {
                doc.field(&Shelled("BeforeNonBlank", None, Derived(inner)))
            }
            Node::Flush(_, inner) => doc.field(&Shelled("Flush", None, Derived(inner))),
            Node::Styled(style, inner) => {
                doc.field(&Shelled("Styled", Some(style), Derived(inner)))
            }
            Node::Linked(target, inner) => {
                doc.field(&Shelled("Linked", Some(target), Derived(inner)))
            }
            node => doc.field(node),
        };
        doc.finish()
    }
}

impl std::fmt::Debug for Concat<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Concat").field(&self.0).finish()
    }
}

impl std::fmt::Debug for Shelled<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut shell = f.debug_tuple(self.0);
        if let Some(value) = self.1 {
            shell.field(value);
        }
        shell.field(&self.2).finish()
    }
}

/// I-LAYOUT-06.
#[test]
fn debug_text_keeps_the_flags_of_the_caller() {
    assert_eq!(format!("{:+?}", blanklines(0)), "Doc(BlankLines(+0))");
    assert_eq!(format!("{:x?}", blanklines(10)), "Doc(BlankLines(a))");
    assert_eq!(format!("{:3?}", literal("a")), "Doc(Text(  1, \"a\"))");
    let docs = [
        empty(),
        literal("a\nb") + space() + cr() + blankline(),
        blanklines(10) + after_break(".") + vfill("|"),
        char('é') + text("t"),
        lblock(3, bold(literal("a")) + link("t", literal("b"))),
        rblock(4, fg(Color::Red, literal("ab"))),
        cblock(5, literal("a") + cr() + bg(Color::Blue, literal("b"))) + lblock(0, empty()),
        prefixed("> ", literal("q") + cr() + nest(2, literal("r"))),
        before_non_blank(literal("x")) + flush(literal("a") + literal("b")),
        bold(literal("b")) + fg(Color::Red, italic(literal("i") + space())),
        link("t", empty()) + link("u", underlined(strikeout(literal("v")))),
    ];
    macro_rules! same {
        ($($spec:literal),*) => {
            for doc in &docs {
                $(assert_eq!(format!($spec, doc), format!($spec, Derived(doc)), "{}", $spec);)*
            }
        };
    }
    same!(
        "{:?}",
        "{:#?}",
        "{:+?}",
        "{:x?}",
        "{:#X?}",
        "{:5?}",
        "{:*^7?}",
        "{:+#08x?}",
        "{:.1?}"
    );
}

/// One step of a growing loop for each document shape of item 3 of the
/// brief `layout-perf-b`.
fn grow(shape: &str, i: usize, doc: Doc) -> Doc {
    let a = || literal("a");
    match shape {
        "left" => a() + space() + doc,
        "right" => doc + space() + a(),
        "wrap" => literal("<div>") + literal("\n") + doc + literal("\n</div>"),
        "before_non_blank" => before_non_blank(literal("x") + doc),
        "prefixed" => prefixed(">", a() + doc),
        "nest" => nest(2, a() + space() + doc),
        _ => match i % 5 {
            0 => bold(doc + a()),
            1 => flush(a() + doc),
            2 => link("t", doc) + a(),
            3 => before_non_blank(doc) + a(),
            _ => fg(Color::Red, cr() + doc),
        },
    }
}

/// Grows a document of each shape for `n` steps. Each step also runs
/// the operations that were constant work on `main`. At the end each
/// other operation runs one time.
fn exercise(shape: &str, n: usize) {
    let mut doc = literal("x");
    let other = literal("p") + literal("q") + literal("r");
    for i in 0..n {
        doc = grow(shape, i, doc);
        assert!(doc != empty() && empty() != doc && !doc.is_empty());
        assert!(doc != literal("z") && literal("z") != doc);
        assert!(i < 2 || doc != other);
    }
    let ends = before_non_blank(literal("<")) + doc + flush(literal(">"));
    let doc = ends;
    assert!(!doc.render(Some(20)).is_empty());
    assert!(!doc.render_ansi(None).is_empty());
    assert!(doc.offset() >= doc.min_offset() && doc.update_column(3) > 0);
    assert!(doc.height() > 0);
    let copy = doc.clone();
    assert!(copy == doc);
    assert!(!format!("{doc:?}").is_empty());
    assert!(!doc.map_text(&str::to_uppercase).is_empty());
    assert!(!nowrap(copy).is_empty());
    assert!(!chomp(doc.clone() + cr()).is_empty());
    assert!(!nestle(blankline() + doc.clone()).is_empty());
    assert!(!remove_final_newline(doc.clone() + cr()).is_empty());
    assert!(!lblock(10, doc.clone()).is_empty());
    assert!(!hsep([doc.clone(), doc.clone()]).is_empty());
    drop(doc);
}

/// Each operation runs on each shape; 4 times the steps of the loop must give
/// at most 5 times the count.
#[test]
fn each_operation_is_linear_on_each_shape() {
    let shapes = [
        "left",
        "right",
        "wrap",
        "before_non_blank",
        "prefixed",
        "nest",
        "wrappers",
    ];
    for shape in shapes {
        let counts = [1_000, 4_000].map(|n| steps::of(|| exercise(shape, n)));
        assert!(counts[0] > 1_000, "{shape}: {counts:?}");
        assert!(counts[1] <= counts[0] * 5, "{shape}: {counts:?}");
    }
}

/// Linear scaling checks for `d == empty()` in an append loop and nested
/// `before_non_blank` in front of a long concatenation, followed by `offset`,
/// `min_offset` and `update_column`.
#[test]
fn findings_of_round_one_are_linear() {
    let equality = |n: usize| {
        steps::of(|| {
            let mut d = literal("x");
            for _ in 0..n {
                d += literal("a");
                assert!(d != empty());
            }
        })
    };
    let nested = |n: usize| {
        steps::of(|| {
            let mut front = literal("<");
            let mut trail = literal("<");
            for _ in 0..n {
                front = before_non_blank(front);
                trail = before_non_blank(literal("x") + trail);
            }
            for d in [front, trail] {
                let d = d + hcat((0..n).map(|_| literal("a")));
                assert!(d.offset() >= n && d.min_offset() >= 1 && d.update_column(0) >= n);
            }
        })
    };
    for (name, count) in [
        ("equality", &equality as &dyn Fn(usize) -> usize),
        ("nested", &nested),
    ] {
        let counts = [4_000, 16_000].map(count);
        assert!(counts[1] <= counts[0] * 5, "{name}: {counts:?}");
    }
}

/// Rule 21b for the new code: 100,000 levels of each shape on a 2 MB
/// stack.
#[test]
fn each_shape_uses_no_call_stack() {
    for shape in ["before_non_blank", "wrappers", "wrap", "left"] {
        on_small_stack(move || exercise(shape, 100_000));
    }
}

#[test]
fn the_ascii_width_shortcut_agrees_with_the_state_machine() {
    let printable: Vec<char> = (b' '..=b'~').map(char::from).collect();
    for &a in &printable {
        for &b in &printable {
            let text: String = [a, b, a].iter().collect();
            assert_eq!(
                crate::width::str_length(&text),
                crate::width::chars_length(text.chars()),
                "{text:?}"
            );
        }
    }
}

#[test]
fn split_edges_peels_outer_spaces_and_breaks_in_linear_steps() {
    assert_eq!(split_edges(empty()), (empty(), empty(), empty()));
    assert_eq!(
        split_edges(space() + space()),
        (space() + space(), empty(), empty())
    );
    assert_eq!(
        split_edges(space() + cr() + literal("a") + literal("\\") + cr()),
        (space() + cr(), literal("a") + literal("\\"), cr())
    );
    // Literal spaces stay inside the middle document.
    assert_eq!(
        split_edges(literal(" a ")),
        (empty(), literal(" a "), empty())
    );
    // Repeated wrapping keeps linear step count.
    let mut doc = space() + literal("x") + space();
    let total = steps::of(|| {
        for _ in 0..4_000 {
            let (lead, mid, trail) = split_edges(std::mem::take(&mut doc));
            doc = lead + (literal("*") + mid + literal("*")) + trail;
        }
    });
    assert!(total < 100_000, "split_edges took {total} steps");
    let rendered = nowrap(doc).render(None);
    assert!(rendered.starts_with(" *") && rendered.ends_with("* "));
}

#[test]
fn break_and_space_helpers_work_and_scale_linearly() {
    assert!(!has_break(&empty()));
    assert!(!has_break(&(literal("a") + space() + literal("b"))));
    assert!(has_break(&cr()));
    assert!(has_break(&blankline()));
    assert!(has_break(&literal("a\nb")));
    assert!(has_break(&nest(2, cr())));

    let mmd = literal("<div>")
        + blankline()
        + blankline()
        + literal("</div>")
        + cr()
        + nest(2, literal("a") + blankline() + literal("b"));
    let dot = cr() + literal(".") + cr();
    let replaced = nest(2, replace_top_blanklines(mmd, &dot));
    assert_eq!(
        replaced.render(None),
        "  <div>\n  .\n  .\n  </div>\n    a\n\n    b"
    );

    let frozen = freeze_space_before(
        space() + space() + literal("10.") + space() + literal("-") + space(),
        |w| w == "10." || w == "-",
    );
    assert_eq!((literal("- ") + frozen).render(None), "-   10. -");
    let split_nodes = freeze_space_before(
        literal("aaaaaaaaaa")
            + space()
            + literal("word")
            + space()
            + literal("1")
            + literal(".")
            + space()
            + literal("x"),
        |w| w == "1.",
    );
    assert_eq!(split_nodes.render(Some(15)), "aaaaaaaaaa word\n1. x");
    let no_freeze_end = freeze_space_before(space() + literal("-"), |w| w == "-");
    assert_eq!(no_freeze_end.render(None), "-");

    let big = hcat((0..10_000).map(|_| space() + literal("-") + space()));
    let cost = steps::of(|| {
        let out = freeze_space_before(big, |w| w == "-");
        assert!(!out.is_empty());
    });
    assert!(cost < 200_000, "freeze_space_before took {cost} steps");
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap_or(0)
    }
}

fn random_doc(rng: &mut Rng, depth: usize) -> Doc {
    const WORDS: &[&str] = &["a", "word", "x y", " ", "a\nb", "x\n\n\n", "\n", "語", ""];
    let mut doc = Doc::default();
    for _ in 0..rng.below(6) {
        let deeper = depth < 3;
        doc += match rng.below(16) {
            0..=3 => literal(WORDS[rng.below(WORDS.len())]),
            4 | 5 => space(),
            6 => cr(),
            7 => blanklines(rng.below(3)),
            8 if deeper => nest(rng.below(3), random_doc(rng, depth + 1)),
            9 if deeper => prefixed("> ", random_doc(rng, depth + 1)),
            10 if deeper => flush(random_doc(rng, depth + 1)),
            11 if deeper => before_non_blank(random_doc(rng, depth + 1)),
            12 if deeper => lblock(rng.below(6), random_doc(rng, depth + 1)) + vfill("|"),
            13 if deeper => bold(random_doc(rng, depth + 1)),
            14 if deeper => link("t", random_doc(rng, depth + 1)),
            15 => after_break("."),
            _ => literal("w"),
        };
    }
    doc
}

#[test]
fn a_stream_of_parts_renders_as_the_joined_document() {
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    for _ in 0..20_000 {
        let width = [None, Some(1), Some(4), Some(10)][rng.below(4)];
        let parts: Vec<Doc> = (0..rng.below(6))
            .map(|_| match rng.below(4) {
                0 => [blankline(), cr(), space()][rng.below(3)].clone(),
                _ => random_doc(&mut rng, 0),
            })
            .collect();
        let mut stream = Stream::new(width);
        let mut chomped = Stream::new(width).chomped();
        let mut joined = Doc::default();
        for part in &parts {
            stream.push(part.clone());
            chomped.push(part.clone());
            joined += part.clone();
        }
        assert_eq!(Parts::is_empty(&stream), Parts::is_empty(&joined));
        assert_eq!(
            chomped.finish(),
            chomp(joined.clone()).render(width),
            "{parts:?}"
        );
        assert_eq!(stream.finish(), joined.render(width), "{parts:?}");
    }
}

#[test]
fn a_stream_longer_than_a_part_renders_as_the_joined_document() {
    let mut rng = Rng(0x0DDB_A11C_AFE5_EED5);
    for _ in 0..60 {
        let width = [None, Some(1), Some(4), Some(10)][rng.below(4)];
        let mut stream = Stream::new(width);
        let mut joined = Doc::default();
        while crate::item_count(&joined) < 3 * PART_ITEMS {
            let part = match rng.below(4) {
                0 => [blankline(), cr(), space()][rng.below(3)].clone(),
                _ => random_doc(&mut rng, 0),
            };
            stream.push(part.clone());
            joined += part;
        }
        assert_eq!(stream.finish(), joined.render(width));
    }
}

#[test]
fn a_body_streamed_into_a_split_document_renders_as_the_whole() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for round in 0..5_000 {
        let width = [None, Some(1), Some(4), Some(10)][rng.below(4)];
        let before = random_doc(&mut rng, 0);
        let after = random_doc(&mut rng, 0);
        let body = if round % 500 == 0 {
            hcat((0..3 * PART_ITEMS).map(|_| random_doc(&mut rng, 2)))
        } else {
            random_doc(&mut rng, 0)
        };
        let template = before.clone() + Doc::placeholder("<body>") + after.clone();
        let (head, tail) = template
            .split_at_placeholder()
            .expect("the placeholder is in place");
        let mut stream = Stream::new(width);
        stream.push(head);
        stream.push_items(body.clone());
        stream.push(tail);
        let whole = before.clone() + body + after.clone();
        assert_eq!(stream.finish(), whole.render(width), "{before:?} {after:?}");
    }
}

#[test]
fn a_split_needs_the_placeholder_in_place() {
    let hole = || Doc::placeholder("<b>");
    assert!(literal("<b>").split_at_placeholder().is_none());
    assert!(nest(2, hole()).split_at_placeholder().is_none());
    assert!(bold(hole()).split_at_placeholder().is_none());
    assert!((bold(hole()) + hole()).split_at_placeholder().is_none());
    let (head, tail) = (literal("<b>") + (cr() + hole()) + literal("c"))
        .split_at_placeholder()
        .expect("the placeholder is in place");
    assert_eq!((head + literal("B") + tail).render(None), "<b>\nBc");
}

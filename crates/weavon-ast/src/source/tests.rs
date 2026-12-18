use super::*;
use crate::{Attr, Target, Text};

fn lc(line: u32, col: u32) -> LineCol {
    LineCol { line, col }
}

fn span(start: u32, end: u32) -> SourceSpan {
    SourceSpan::new(start, end)
}

fn path(indices: &[u32]) -> NodePath {
    NodePath::from_indices(indices.iter().copied())
}

fn str_(text: &str) -> Inline {
    Inline::Str(Text::new(text))
}

#[test]
fn the_ast_types_keep_their_size() {
    // The side table must not change the tree types.
    assert_eq!(std::mem::size_of::<Block>(), 32);
    assert_eq!(std::mem::size_of::<Inline>(), 32);
}

#[test]
fn spans_check_their_text() {
    let text = "aç\nb";
    assert_eq!(span(0, 3).slice(text), Some("aç"));
    // Byte 2 is inside `ç`.
    assert!(!span(0, 2).is_valid_in(text));
    assert!(!span(0, 9).is_valid_in(text));
    assert_eq!(SourceSpan::new(5, 2), span(5, 5));
    assert!(span(1, 4).contains(4));
    assert!(span(1, 4).contains_span(span(2, 3)));
    assert_eq!(span(1, 4).cover(span(6, 7)), span(1, 7));
    assert_eq!(span(1, 4).shift(2), span(3, 6));
    assert_eq!(span(1, 4).to_string(), "1..4");
    assert_eq!(SourceSpan::from_range(2..5), Some(span(2, 5)));
}

#[test]
fn the_line_index_counts_characters_and_handles_crlf() {
    let text = "ab\r\nçd\n\n€x";
    let index = LineIndex::new(text);
    assert_eq!(index.line_count(), 4);
    assert_eq!(index.line_col(text, 0), Some(lc(1, 1)));
    assert_eq!(index.line_col(text, 2), Some(lc(1, 3)));
    // The `\r` is the last character of line 1.
    assert_eq!(index.line_col(text, 3), Some(lc(1, 4)));
    assert_eq!(index.line_col(text, 4), Some(lc(2, 1)));
    // `ç` has two bytes; byte 5 is inside it.
    assert_eq!(index.line_col(text, 5), Some(lc(2, 1)));
    assert_eq!(index.line_col(text, 6), Some(lc(2, 2)));
    assert_eq!(index.line_col(text, 8), Some(lc(3, 1)));
    assert_eq!(index.line_col(text, 9), Some(lc(4, 1)));
    // `€` has three bytes.
    assert_eq!(index.line_col(text, 12), Some(lc(4, 2)));
    assert_eq!(index.line_col(text, 13), Some(lc(4, 3)));
    assert_eq!(index.line_col(text, 14), None);
    assert_eq!(index.line_range(text, 0), Some(0..2));
    assert_eq!(index.line_range(text, 1), Some(4..7));
    assert_eq!(index.line_range(text, 2), Some(8..8));
    assert_eq!(index.line_range(text, 3), Some(9..13));
    assert_eq!(index.line_range(text, 4), None);
}

#[test]
fn lsp_positions_use_utf16_or_utf8_columns() {
    // `😀` is 4 bytes and 2 UTF-16 units.
    let text = "a😀b\r\nc";
    let index = LineIndex::new(text);
    let at = |line, character| LspPosition { line, character };
    assert_eq!(index.lsp_position(text, 5, ColumnUnit::Utf16), at(0, 3));
    assert_eq!(index.lsp_position(text, 5, ColumnUnit::Utf8), at(0, 5));
    // An offset inside the emoji counts as its start.
    assert_eq!(index.lsp_position(text, 3, ColumnUnit::Utf16), at(0, 1));
    assert_eq!(index.lsp_position(text, 8, ColumnUnit::Utf16), at(1, 0));
    assert_eq!(index.lsp_position(text, 99, ColumnUnit::Utf16), at(1, 1));
    assert_eq!(index.lsp_offset(text, at(0, 3), ColumnUnit::Utf16), 5);
    assert_eq!(index.lsp_offset(text, at(0, 5), ColumnUnit::Utf8), 5);
    // A column inside the emoji moves to the next character.
    assert_eq!(index.lsp_offset(text, at(0, 2), ColumnUnit::Utf16), 5);
    // A column after the end of the line stops before the `\r`.
    assert_eq!(index.lsp_offset(text, at(0, 40), ColumnUnit::Utf16), 6);
    assert_eq!(
        index.lsp_offset(text, at(9, 0), ColumnUnit::Utf16),
        text.len()
    );
}

fn long_lines() -> String {
    let line = |count: usize| "aé€😀".repeat(count);
    format!("{}\r\n{}\n\n{}x", line(300), line(1), line(777))
}

#[test]
fn columns_on_long_lines_count_from_the_line_start() {
    let text = long_lines();
    let index = LineIndex::new(&text);
    let expected = |offset: usize| {
        let mut at = offset.min(text.len());
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        let start = text[..at].rfind('\n').map_or(0, |newline| newline + 1);
        let line = text[..at].matches('\n').count() + 1;
        let prefix = &text[start..at];
        (
            lc(line as u32, prefix.chars().count() as u32 + 1),
            LspPosition {
                line: line as u32 - 1,
                character: prefix.encode_utf16().count() as u32,
            },
        )
    };
    let actual = |offset: usize| {
        (
            index.line_col(&text, offset as u32).unwrap(),
            index.lsp_position(&text, offset, ColumnUnit::Utf16),
        )
    };
    let ascending: Vec<_> = (0..=text.len()).map(actual).collect();
    let descending: Vec<_> = (0..=text.len()).rev().map(actual).collect();
    assert!(ascending.iter().eq(descending.iter().rev()));
    for (offset, columns) in ascending.into_iter().enumerate() {
        assert_eq!(columns, expected(offset), "offset {offset}");
    }
    assert_eq!(index.line_col(&text, text.len() as u32 + 1), None);
    assert_eq!(
        index.lsp_position(&text, text.len() + 9, ColumnUnit::Utf8),
        LspPosition {
            line: 3,
            character: (text.len() - text.rfind('\n').unwrap() - 1) as u32,
        }
    );
}

fn sample() -> Vec<Block> {
    vec![
        Block::header(1, Attr::default(), vec![str_("Title")]),
        Block::BulletList(vec![
            vec![Block::Plain(vec![str_("one")])],
            vec![Block::Plain(vec![Inline::Emph(vec![str_("two")])])],
        ]),
        Block::Para(vec![
            str_("see"),
            Inline::Space,
            Inline::Link(Box::new((
                Attr::default(),
                vec![str_("x")],
                Target::new("u", ""),
            ))),
        ]),
    ]
}

#[test]
fn paths_resolve_and_walk_in_document_order() {
    let blocks = sample();
    assert!(matches!(
        resolve(&blocks, &path(&[1, 1, 0, 0])),
        Some(NodeRef::Inline(Inline::Emph(_)))
    ));
    assert!(matches!(
        resolve(&blocks, &path(&[1, 1])),
        Some(NodeRef::Item(_))
    ));
    assert!(resolve(&blocks, &path(&[1, 2])).is_none());
    assert!(resolve(&blocks, &NodePath::root()).is_none());
    let mut seen = Vec::new();
    for_each_node(&blocks, &mut |path, node| {
        seen.push((path.to_string(), node.kind()));
        true
    });
    assert_eq!(seen.len(), 15);
    assert_eq!(seen[0], ("/0".to_owned(), NodeKind::Header));
    assert_eq!(seen[3], ("/1/0".to_owned(), NodeKind::Item));
    let mut sorted = seen.clone();
    sorted.sort_by_key(|(p, _)| {
        p.split('/')
            .filter(|s| !s.is_empty())
            .map(|s| s.parse::<u32>().unwrap_or(0))
            .collect::<Vec<_>>()
    });
    assert_eq!(seen, sorted);
    assert_eq!(path(&[1, 2]).parent(), Some(path(&[1])));
    assert!(path(&[1]).is_prefix_of(&path(&[1, 2])));
    assert_eq!(path(&[1]).child(4), path(&[1, 4]));
}

#[test]
fn the_recorder_nests_post_order_records_and_aligns_them() {
    // # Title\n\n- one\n- *two*\n\nsee [x](u)\n
    let blocks = sample();
    let mut recorder = SpanRecorder::new();
    recorder.record(NodeKind::Header, span(0, 7));
    recorder.record(NodeKind::Para, span(11, 14));
    recorder.record(NodeKind::Emph, span(17, 22));
    recorder.record(NodeKind::Para, span(17, 22));
    recorder.record(NodeKind::BulletList, span(9, 22));
    recorder.record(NodeKind::Link, span(28, 34));
    recorder.record(NodeKind::Para, span(24, 34));
    assert_eq!(recorder.len(), 7);
    let map = recorder.finish(&blocks);
    assert_eq!(map.get(&path(&[0])), Some(span(0, 7)));
    assert_eq!(map.get(&path(&[1])), Some(span(9, 22)));
    // The records have no items, so the paragraphs match the plain blocks
    // inside the items.
    assert_eq!(map.get(&path(&[1, 0, 0])), Some(span(11, 14)));
    assert_eq!(map.get(&path(&[1, 1, 0])), Some(span(17, 22)));
    assert_eq!(map.get(&path(&[1, 1, 0, 0])), Some(span(17, 22)));
    assert_eq!(map.get(&path(&[2, 2])), Some(span(28, 34)));
    assert_eq!(
        map.entry(&path(&[1, 1, 0])).map(|e| e.kind),
        Some(NodeKind::Plain)
    );
    assert_eq!(map.len(), 7);
    let (found, entry) = map.node_at(30).unwrap_or_else(|| unreachable!());
    assert_eq!(found, &path(&[2, 2]));
    assert_eq!(entry.kind, NodeKind::Link);
    assert_eq!(map.get_or_ancestor(&path(&[2, 0])), Some(span(24, 34)));
}

#[test]
fn the_recorder_accepts_containers_before_children() {
    let blocks = sample();
    let mut recorder = SpanRecorder::new();
    recorder.record(NodeKind::BulletList, span(9, 22));
    recorder.record(NodeKind::Item, span(9, 14));
    recorder.record(NodeKind::Para, span(11, 14));
    recorder.record(NodeKind::Item, span(15, 22));
    recorder.record(NodeKind::Para, span(17, 22));
    let map = recorder.finish(&blocks);
    // The header has no record, so the list matches block 1.
    assert_eq!(map.get(&path(&[1])), Some(span(9, 22)));
    assert_eq!(map.get(&path(&[1, 0])), Some(span(9, 14)));
    assert_eq!(map.get(&path(&[1, 1, 0])), Some(span(17, 22)));
}

#[test]
fn truncate_and_seal_control_the_records() {
    let mut recorder = SpanRecorder::new();
    recorder.record(NodeKind::Para, span(0, 3));
    let mark = recorder.mark();
    recorder.record(NodeKind::Para, span(4, 6));
    recorder.record(NodeKind::Table, span(4, 9));
    recorder.truncate(mark);
    assert_eq!(recorder.len(), 1);
    recorder.seal();
    // A sealed record does not go into a later record that holds it.
    recorder.record(NodeKind::Div, span(0, 9));
    let blocks = vec![
        Block::Para(vec![str_("a")]),
        Block::Div(Box::new((Attr::default(), Vec::new()))),
    ];
    let map = recorder.finish(&blocks);
    assert_eq!(map.get(&path(&[0])), Some(span(0, 3)));
    assert_eq!(map.get(&path(&[1])), Some(span(0, 9)));
}

#[test]
fn alignment_skips_records_of_dropped_nodes_and_unrecorded_nodes() {
    let blocks = vec![
        Block::HorizontalRule,
        Block::Para(vec![str_("a")]),
        Block::CodeBlock(Box::new((Attr::default(), Text::new("x")))),
    ];
    let mut recorder = SpanRecorder::new();
    recorder.record(NodeKind::Table, span(0, 2));
    recorder.record(NodeKind::Para, span(4, 5));
    recorder.record(NodeKind::CodeBlock, span(7, 12));
    let map = recorder.finish(&blocks);
    assert_eq!(map.len(), 2);
    assert_eq!(map.get(&path(&[1])), Some(span(4, 5)));
    assert_eq!(map.get(&path(&[2])), Some(span(7, 12)));
}

#[test]
fn retain_valid_drops_entries_of_a_changed_tree() {
    let mut blocks = sample();
    let mut map = SourceMap::new();
    map.insert(path(&[0]), NodeKind::Header, span(0, 7));
    map.insert(path(&[2]), NodeKind::Para, span(24, 34));
    map.insert(path(&[2, 2]), NodeKind::Link, span(28, 34));
    blocks.remove(0);
    // Block 2 does not exist now, and block 0 is a list.
    assert_eq!(map.retain_valid(&blocks), 3);
    assert!(map.is_empty());
}

/// Two paragraphs with the same emphasis, from the text `A *x*\n\nB *x*`.
fn twin_paragraphs() -> (Vec<Block>, SourceMap) {
    let para = |word: &str| {
        Block::Para(vec![
            str_(word),
            Inline::Space,
            Inline::Emph(vec![str_("x")]),
        ])
    };
    let mut map = SourceMap::new();
    map.insert(path(&[0]), NodeKind::Para, span(0, 5));
    map.insert(path(&[0, 2]), NodeKind::Emph, span(2, 5));
    map.insert(path(&[1]), NodeKind::Para, span(7, 12));
    map.insert(path(&[1, 2]), NodeKind::Emph, span(9, 12));
    (vec![para("A"), para("B")], map)
}

fn followed(map: &SourceMap, old: &[Block], new: &[Block]) -> Vec<(NodePath, SourceSpan)> {
    let mut map = map.clone();
    map.follow(old, new);
    map.iter()
        .map(|(path, entry)| (path.clone(), entry.span))
        .collect()
}

#[test]
fn follow_moves_the_entries_after_an_inserted_block() {
    let (old, map) = twin_paragraphs();
    let mut new = old.clone();
    new.insert(0, Block::Para(vec![str_("New")]));
    assert_eq!(
        followed(&map, &old, &new),
        [
            (path(&[1]), span(0, 5)),
            (path(&[1, 2]), span(2, 5)),
            (path(&[2]), span(7, 12)),
            (path(&[2, 2]), span(9, 12)),
        ]
    );
}

#[test]
fn follow_keeps_the_entries_of_a_changed_block_and_its_kept_children() {
    let (old, map) = twin_paragraphs();
    let mut new = old.clone();
    if let Block::Para(inlines) = &mut new[0] {
        inlines[0] = str_("Changed");
    }
    assert_eq!(
        followed(&map, &old, &new),
        [
            (path(&[0]), span(0, 5)),
            (path(&[0, 2]), span(2, 5)),
            (path(&[1]), span(7, 12)),
            (path(&[1, 2]), span(9, 12)),
        ]
    );
}

#[test]
fn follow_drops_the_entries_of_a_node_that_it_cannot_pair() {
    let (old, map) = twin_paragraphs();
    let second = [(path(&[0]), span(7, 12)), (path(&[0, 2]), span(9, 12))];
    // A removed block takes its entries with it.
    assert_eq!(followed(&map, &old, &old[1..]), second);
    // Of two blocks that change places, only one keeps its entries.
    assert_eq!(
        followed(&map, &old, &[old[1].clone(), old[0].clone()]),
        second
    );
    // A block of another kind and two merged blocks have no entry.
    let Block::Para(inlines) = &old[0] else {
        unreachable!("the sample starts with a paragraph")
    };
    let plain = [Block::Plain(inlines.clone()), old[1].clone()];
    assert_eq!(
        followed(&map, &old, &plain),
        [(path(&[1]), span(7, 12)), (path(&[1, 2]), span(9, 12))]
    );
    assert!(followed(&map, &old, &[Block::Para(vec![str_("Merged")])]).is_empty());
}

#[test]
fn a_check_that_turns_false_stops_the_follow() {
    let blocks: Vec<Block> = (0..600)
        .map(|index| Block::Para(vec![str_(&index.to_string())]))
        .collect();
    let mut map = SourceMap::new();
    for index in 0..600 {
        map.insert(path(&[index]), NodeKind::Para, span(index, index + 1));
    }
    let mut kept = map.clone();
    assert!(kept.follow_with_check(&blocks, &blocks, &mut || true));
    assert_eq!(kept, map);

    let mut calls = 0;
    let mut check = || {
        calls += 1;
        calls == 1
    };
    assert!(!map.follow_with_check(&blocks, &blocks, &mut check));
    assert!(map.is_empty());
}

#[test]
fn a_check_that_turns_false_stops_the_match_of_the_records() {
    let blocks: Vec<Block> = (0..600)
        .map(|index| Block::Para(vec![str_(&index.to_string())]))
        .collect();
    let recorder = || {
        let mut recorder = SpanRecorder::new();
        for index in 0..600 {
            recorder.record(NodeKind::Para, span(index * 2, index * 2 + 1));
        }
        recorder
    };
    let map = recorder().finish_with_check(&blocks, &mut || true).unwrap();
    assert_eq!(map.iter().count(), 600);

    let mut calls = 0;
    let mut check = || {
        calls += 1;
        calls == 1
    };
    assert_eq!(recorder().finish_with_check(&blocks, &mut check), None);
}

#[test]
fn invalid_spans_finds_spans_outside_the_text() {
    let mut map = SourceMap::new();
    map.insert(path(&[0]), NodeKind::Para, span(0, 2));
    map.insert(path(&[1]), NodeKind::Para, span(0, 1));
    map.insert(path(&[2]), NodeKind::Para, span(3, 9));
    assert_eq!(
        map.invalid_spans("çab"),
        vec![(path(&[1]), span(0, 1)), (path(&[2]), span(3, 9))]
    );
}

#[test]
fn tables_and_figures_number_the_caption_first() {
    let cell = |text: &str| crate::Cell {
        attr: Attr::default(),
        align: crate::Alignment::AlignDefault,
        row_span: 1,
        col_span: 1,
        content: vec![Block::Plain(vec![str_(text)])],
    };
    let row = |cells: Vec<crate::Cell>| crate::Row {
        attr: Attr::default(),
        cells,
    };
    let table = crate::Table {
        head: crate::TableHead {
            attr: Attr::default(),
            rows: vec![row(vec![cell("h")])],
        },
        bodies: vec![crate::TableBody {
            attr: Attr::default(),
            row_head_columns: 0,
            head: Vec::new(),
            body: vec![row(vec![cell("b")])],
        }],
        ..crate::Table::default()
    };
    let blocks = vec![Block::Table(Box::new(table))];
    assert!(matches!(
        resolve(&blocks, &path(&[0, 0])),
        Some(NodeRef::Caption(_))
    ));
    assert!(matches!(
        resolve(&blocks, &path(&[0, 2, 0, 0])),
        Some(NodeRef::Inline(Inline::Str(s))) if s == "b"
    ));
    let mut recorder = SpanRecorder::new();
    recorder.record(NodeKind::Plain, span(2, 3));
    recorder.record(NodeKind::Plain, span(10, 11));
    recorder.record(NodeKind::Table, span(0, 12));
    let map = recorder.finish(&blocks);
    assert_eq!(map.get(&path(&[0, 1, 0])), Some(span(2, 3)));
    assert_eq!(map.get(&path(&[0, 2, 0])), Some(span(10, 11)));
}

#[test]
fn record_nested_places_late_records_by_containment() {
    let blocks = sample();
    let mut recorder = SpanRecorder::new();
    recorder.record(NodeKind::Header, span(0, 7));
    recorder.record(NodeKind::Para, span(11, 14));
    recorder.record(NodeKind::Para, span(17, 22));
    recorder.record(NodeKind::BulletList, span(9, 22));
    recorder.record(NodeKind::Para, span(24, 34));
    // Inlines that a reader parses after all blocks, inner node first.
    recorder.record_nested(NodeKind::Link, span(28, 34));
    recorder.record_nested(NodeKind::Str, span(18, 21));
    recorder.record_nested(NodeKind::Emph, span(17, 22));
    let map = recorder.finish(&blocks);
    assert_eq!(map.get(&path(&[2, 2])), Some(span(28, 34)));
    assert_eq!(map.get(&path(&[1, 1, 0, 0])), Some(span(17, 22)));
    assert_eq!(map.get(&path(&[1, 1, 0, 0, 0])), Some(span(18, 21)));
}

#[test]
fn a_long_list_without_item_records_aligns_each_item() {
    // The reader records the plain block of each item, but no item. Each
    // plain block takes 10 bytes.
    let items = 2000u32;
    let blocks = vec![Block::BulletList(
        (0..items)
            .map(|_| vec![Block::Plain(vec![str_("x")])])
            .collect(),
    )];
    let mut recorder = SpanRecorder::new();
    for k in 0..items {
        recorder.record(NodeKind::Plain, span(k * 10, k * 10 + 9));
    }
    recorder.record(NodeKind::BulletList, span(0, items * 10));
    let map = recorder.finish(&blocks);
    assert_eq!(map.len(), items as usize + 1);
    assert_eq!(map.get(&path(&[0, 1999, 0])), Some(span(19990, 19999)));
}

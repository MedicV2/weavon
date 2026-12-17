use super::*;

#[test]
fn block_after_a_nested_list_belongs_to_its_last_item() -> Result<()> {
    // Returns the list depth of the first code block or quote, and the blocks
    // of the item that holds it.
    fn owner(blocks: &[Block], depth: usize) -> Option<(usize, &[Block])> {
        for block in blocks {
            if matches!(block, Block::CodeBlock(..) | Block::BlockQuote(_)) {
                return Some((depth, blocks));
            }
            let items = match block {
                Block::BulletList(items) => items,
                Block::OrderedList(list) => &list.1,
                _ => continue,
            };
            if let Some(found) = items.iter().find_map(|item| owner(item, depth + 1)) {
                return Some(found);
            }
        }
        None
    }
    let src = "#+begin_src\n{0}x\n{0}#+end_src";
    let block = |indent: &str| format!("{indent}{}", src.replace("{0}", indent));
    for (input, depth, first) in [
        (format!("- a\n  - b\n{}\n- d", block("  ")), 2, "b"),
        (format!("- a\n  - b\n\n{}\n- d", block("  ")), 2, "b"),
        (format!("- a\n  - b\n{}\n- d", block("   ")), 2, "b"),
        (format!("- a\n  - b\n{}\n- d", block(" ")), 1, "a"),
        (format!("- a\n  - b\n    - c\n{}", block("   ")), 3, "c"),
        (format!("- a\n  - b\n    - c\n{}", block(" ")), 1, "a"),
        (format!("- a\n  - b\n      - c\n{}", block("  ")), 2, "b"),
        (format!("1. a\n   - b\n{}\n2. d", block("   ")), 2, "b"),
        (format!("1. a\n   - b\n{}\n2. d", block("  ")), 1, "a"),
        (
            format!("- a\n  - b\n  #+name: n\n{}\n- d", block("  ")),
            2,
            "b",
        ),
        (
            "- a\n  1. b\n  #+begin_quote\n  q\n  #+end_quote\n- d".into(),
            2,
            "b",
        ),
        ("- a\n  - b\n  : x\n- d".into(), 1, "a"),
        (
            "- a\n  - b\n  c\n  #+begin_src\n  x\n  #+end_src".into(),
            1,
            "a",
        ),
    ] {
        let doc = read(&input, &mut Context::pure())?;
        let Some((found, item)) = owner(&doc.blocks, 0) else {
            return Err(Error::App(format!("No block in {input:?}.").into()));
        };
        assert_eq!(found, depth, "{input:?}: {:?}", doc.blocks);
        assert!(
            matches!(item.first(), Some(Block::Para(text) | Block::Plain(text)) if stringify(text) == first),
            "{input:?}: {:?}",
            doc.blocks
        );
        if depth > 1 {
            // A block directly after the item's paragraph makes the nested
            // list loose; a nested list in between keeps it tight.
            let has_nested = matches!(
                item.get(1),
                Some(Block::BulletList(_) | Block::OrderedList(_) | Block::DefinitionList(_))
            );
            assert!(
                matches!(item.first(), Some(Block::Para(_))) != has_nested,
                "{input:?}: {:?}",
                doc.blocks
            );
        }
    }
    let doc = read(
        "- a\n  - b\n  #+begin_src\n  x\n  #+end_src\n  - e\n- d",
        &mut Context::pure(),
    )?;
    assert!(
        matches!(
            doc.blocks.as_slice(),
            [Block::BulletList(items)]
                if matches!(items[0].as_slice(), [_, Block::BulletList(nested)]
                    if nested.len() == 2 && matches!(nested[0].as_slice(), [_, Block::CodeBlock(..)]))
        ),
        "{:?}",
        doc.blocks
    );
    Ok(())
}

#[test]
fn silent_block_after_nested_list_keeps_tightness() -> Result<()> {
    fn deepest_item_first(blocks: &[Block]) -> Option<&Block> {
        match blocks {
            [Block::BulletList(items), ..] => items.first().and_then(|item| {
                item.iter()
                    .find(|b| matches!(b, Block::BulletList(_) | Block::OrderedList(_)))
                    .and_then(|sub| deepest_item_first(std::slice::from_ref(sub)))
                    .or_else(|| item.first())
            }),
            [Block::OrderedList(list), ..] => list.1.first().and_then(|item| {
                item.iter()
                    .find(|b| matches!(b, Block::BulletList(_) | Block::OrderedList(_)))
                    .and_then(|sub| deepest_item_first(std::slice::from_ref(sub)))
                    .or_else(|| item.first())
            }),
            _ => None,
        }
    }
    for input in [
        "- a\n\n  - b\n\n  #+begin_comment\n  x\n  #+end_comment\n",
        "- a\n\n  - b\n\n  #+begin_abstract\n  x\n  #+end_abstract\n",
        "- a\n\n  - b\n\n  #+begin_src python :exports none\n  x\n  #+end_src\n",
        "- a\n\n  - b\n\n  #+begin_src python :exports results\n  x\n  #+end_src\n",
        "1. a\n\n   1. b\n\n   #+begin_comment\n   x\n   #+end_comment\n",
        "- [ ] a\n\n  - [X] b\n\n  #+begin_comment\n  x\n  #+end_comment\n",
        "- a\n\n  - b\n\n    - c\n\n    #+begin_comment\n    x\n    #+end_comment\n",
        "- a\r\n\r\n  - b\r\n\r\n  #+begin_comment\r\n  x\r\n  #+end_comment\r\n",
    ] {
        let doc = read(input, &mut Context::pure())?;
        assert!(
            matches!(deepest_item_first(&doc.blocks), Some(Block::Plain(_))),
            "{input:?}: {:?}",
            doc.blocks
        );
    }
    // A nested definition item with two paragraphs keeps its trailing Para
    // when a silent block follows after a blank line.
    let def_doc = read(
        "- a\n\n  - term :: p1\n\n    p2\n\n  #+begin_comment\n  x\n  #+end_comment\n",
        &mut Context::pure(),
    )?;
    assert!(
        matches!(
            def_doc.blocks.as_slice(),
            [Block::BulletList(items)]
                if matches!(
                    items[0].as_slice(),
                    [Block::Para(_), Block::DefinitionList(defs)]
                        if matches!(defs[0].1[0].as_slice(), [Block::Para(_), Block::Para(_)])
                )
        ),
        "{:?}",
        def_doc.blocks
    );
    // A silent block followed by another item in the same nested list keeps
    // both items in one loose list.
    let next_doc = read(
        "- a\n  - b\n\n  #+begin_comment\n  x\n  #+end_comment\n\n  - e\n",
        &mut Context::pure(),
    )?;
    assert!(
        matches!(
            next_doc.blocks.as_slice(),
            [Block::BulletList(items)]
                if matches!(
                    items[0].as_slice(),
                    [_, Block::BulletList(nested)]
                        if nested.len() == 2
                            && matches!(nested[0].as_slice(), [Block::Para(_)])
                            && matches!(nested[1].as_slice(), [Block::Para(_)])
                )
        ),
        "{:?}",
        next_doc.blocks
    );
    Ok(())
}

#[test]
fn table_line_after_a_nested_list_starts_a_paragraph() -> Result<()> {
    // Describes the blocks of the first item after its nested list. Whether
    // a paragraph is `Para` or `Plain` depends on list tightness, so both
    // read as `text`.
    fn after_nested(blocks: &[Block]) -> Vec<String> {
        let items = match blocks {
            [Block::BulletList(items), ..] => items,
            [Block::OrderedList(list), ..] => &list.1,
            [Block::BlockQuote(blocks)] => return after_nested(blocks),
            _ => return vec![format!("{blocks:?}")],
        };
        let item = items.first().map_or(&[][..], Vec::as_slice);
        let start = item
            .iter()
            .position(|block| {
                matches!(
                    block,
                    Block::BulletList(_) | Block::OrderedList(_) | Block::DefinitionList(_)
                )
            })
            .map_or(item.len(), |index| index + 1);
        item[start..]
            .iter()
            .map(|block| match block {
                Block::Para(text) | Block::Plain(text) => format!("text {}", stringify(text)),
                Block::Table(table) => format!("table {}", table.attr.id),
                Block::RawBlock(raw) => format!("raw {}", raw.1),
                Block::BulletList(_) => "list".into(),
                other => format!("{other:?}"),
            })
            .collect()
    }
    for (input, expected) in [
        ("- a\n  - b\n  | t |\n- d", &["text | t |"][..]),
        ("- a\n  - b\n\n  | t |\n- d", &["text | t |"]),
        (
            "- a\n  - b\n  | t |\n  | u |\n- d",
            &["text | t |", "table "],
        ),
        ("- a\n  - b\n  | t |\n  c\n- d", &["text | t | c"]),
        ("- a\n  - b\n  |t\n- d", &["text |t"]),
        ("- a\n  - b\n    - c\n  | t |\n- d", &["text | t |"]),
        ("1. a\n   - b\n   | t |\n2. d", &["text | t |"]),
        ("- a\n  1. b\n  | t |\n- d", &["text | t |"]),
        ("- a\n  - b :: c\n  | t |\n- d", &["text | t |"]),
        (
            "- a\n  - b\n  | t |\n  - c\n  | u |\n- d",
            &["text | t |", "list", "text | u |"],
        ),
        (
            "- a\n  - b\n  #+name: x\n  | t |\n- d",
            &["raw #+name: x", "table "],
        ),
        (
            "- a\n  - b\n  #+name: x\n  #+name: y\n  | t |\n- d",
            &["raw #+name: x", "table y"],
        ),
        (
            "- a\n  - b\n  #+name: x\n  c\n- d",
            &["raw #+name: x", "text c"],
        ),
        (
            "#+begin_quote\n- a\n  - b\n  | t |\n#+end_quote",
            &["text | t |"],
        ),
        // A paragraph, a fixed-width line or a rule in between, or a nested
        // list that is not in a bullet or ordered list item, keeps the table.
        ("- a\n  - b\n  c\n\n  | t |\n- d", &["text c", "table "]),
        (
            "- a\n  - b\n  : y\n  | t |\n- d",
            &[
                "CodeBlock((Attr { id: \"\", classes: [], attributes: [] }, \"y\\n\"))",
                "table ",
            ],
        ),
        (
            "- a\n  - b\n  -----\n  | t |\n- d",
            &["HorizontalRule", "table "],
        ),
    ] {
        let doc = read(input, &mut Context::pure())?;
        assert_eq!(after_nested(&doc.blocks), expected, "{input:?}");
    }
    let doc = read("- a :: x\n  - b\n  | t |\n- d", &mut Context::pure())?;
    assert!(
        matches!(
            doc.blocks.first(),
            Some(Block::DefinitionList(items))
                if matches!(items[0].1[0].as_slice(), [_, Block::BulletList(_), Block::Table(_)])
        ),
        "{:?}",
        doc.blocks
    );
    Ok(())
}

#[test]
fn footnote_referenced_in_list_keeps_table_after_definition_nested_list() -> Result<()> {
    for (input, expected_id) in [
        ("- a[fn:1]\n\n[fn:1] - k :: v\n\n  - b\n  | t |\n", ""),
        (
            "- a[fn:1]\n\n[fn:1] - k :: v\n\n  - b\n  #+name: x\n  | t |\n",
            "x",
        ),
    ] {
        let doc = read(input, &mut Context::pure())?;
        let Some(Block::BulletList(items)) = doc.blocks.first() else {
            return Err(Error::App(
                format!("Expected bullet list for {input:?}").into(),
            ));
        };
        let Some(Block::Plain(inlines) | Block::Para(inlines)) = items[0].first() else {
            return Err(Error::App(
                format!("Expected text in item for {input:?}").into(),
            ));
        };
        let Some(Inline::Note(note)) = inlines
            .iter()
            .find(|inline| matches!(inline, Inline::Note(_)))
        else {
            return Err(Error::App(
                format!("Expected footnote for {input:?}").into(),
            ));
        };
        assert!(
            matches!(
                note.as_slice(),
                [Block::DefinitionList(defs)]
                    if matches!(
                        defs[0].1[0].as_slice(),
                        [_, Block::BulletList(_), Block::Table(table)]
                            if table.attr.id == expected_id
                    )
            ),
            "{input:?}: {note:?}"
        );
    }
    Ok(())
}

#[test]
fn list_stays_tight_when_content_follows_a_nested_list() -> Result<()> {
    for (input, loose) in [
        ("- a\n  - b\n  c\n- d", false),
        ("- a\n  1. x\n  c\n- d", false),
        ("- a\n  - x :: y\n  c\n- d", false),
        ("- a\n  - b\n  c\nText", false),
        ("- \n  : x\n  c\n- d", false),
        ("- \n  : x\n\n  c\n- d", false),
        ("- \n  -----\n\n- d", false),
        ("- a\n  - b\n\n  -----\n- d", false),
        ("- a\n  # x\n- d\n- e", true),
        ("- a\n  -----\n- d", true),
        ("- a\n  : x\n\n  c\n- d", true),
        ("- a\n  #+begin_src\n  x\n  #+end_src\n  c\n- d", true),
        (
            "- a\n  - b\n  c\n  #+begin_src\n  x\n  #+end_src\n- d",
            true,
        ),
        ("- a\n  - b\n  c\n\n  e\n- d", true),
        ("- a\n  - b\n  c\n- d\n\n- e", true),
        ("- a\n  - b\n\n  c\n\n- d", true),
        ("1. a\n   - b\n   c\n2. d", false),
        ("1) a\n   1. x\n   c\n2) d", false),
        ("1. a\n   - b\n   c\n\n   e\n2. d", true),
        ("1. a\n   - b\n   c\n2. d\n\n3. e", true),
    ] {
        let doc = read(input, &mut Context::pure())?;
        let items = match doc.blocks.first() {
            Some(Block::BulletList(items)) => items,
            Some(Block::OrderedList(list)) => &list.1,
            _ => return Err(Error::App(format!("Expected a list for {input:?}.").into())),
        };
        let paragraphs = items
            .iter()
            .flatten()
            .filter(|block| matches!(block, Block::Para(_) | Block::Plain(_)))
            .collect::<Vec<_>>();
        assert!(!paragraphs.is_empty(), "{input:?}");
        assert!(
            paragraphs
                .iter()
                .all(|block| matches!(block, Block::Para(_)) == loose),
            "{input:?}: {:?}",
            doc.blocks
        );
    }
    Ok(())
}

#[test]
fn two_blank_lines_split_into_tight_lists() -> Result<()> {
    for (input, ordered, expected_lists, first_loose) in [
        ("- a\n\n- b", false, 1, true),
        ("- a\n\n\n- b", false, 2, false),
        ("- a\n- b\n\n\n- c", false, 2, false),
        ("1. a\n\n2. b", true, 1, true),
        ("1. a\n\n\n2. b", true, 2, false),
        ("1. a\n2. b\n\n\n3. c", true, 2, false),
    ] {
        let doc = read(input, &mut Context::pure())?;
        assert_eq!(
            doc.blocks.len(),
            expected_lists,
            "{input:?}: {:?}",
            doc.blocks
        );
        let items = match doc.blocks.first() {
            Some(Block::BulletList(items)) if !ordered => items,
            Some(Block::OrderedList(list)) if ordered => &list.1,
            other => {
                return Err(Error::App(
                    format!("Unexpected list for {input:?}: {other:?}").into(),
                ));
            }
        };
        let paragraphs = items
            .iter()
            .flatten()
            .filter(|block| matches!(block, Block::Para(_) | Block::Plain(_)))
            .collect::<Vec<_>>();
        assert!(!paragraphs.is_empty(), "{input:?}");
        assert!(
            paragraphs
                .iter()
                .all(|block| matches!(block, Block::Para(_)) == first_loose),
            "{input:?}: {:?}",
            doc.blocks
        );
    }
    Ok(())
}

#[test]
fn two_blank_lines_after_item_content_keep_the_item_open() -> Result<()> {
    // Writes blocks as `L[...]` (list items), `P`/`Pl` (Para/Plain with their
    // text), `C` (code), `Q` (quote), `D` (definition list) and `T` (table).
    fn shape(blocks: &[Block]) -> String {
        let items = |items: &[Vec<Block>]| {
            items
                .iter()
                .map(|item| format!("[{}]", shape(item)))
                .collect::<String>()
        };
        blocks
            .iter()
            .map(|block| match block {
                Block::Para(text) => format!("P {}", stringify(text)),
                Block::Plain(text) => format!("Pl {}", stringify(text)),
                Block::BulletList(list) => format!("L{}", items(list)),
                Block::OrderedList(list) => format!("L{}", items(&list.1)),
                Block::CodeBlock(..) => "C".to_owned(),
                Block::BlockQuote(_) => "Q".to_owned(),
                Block::DefinitionList(_) => "D".to_owned(),
                Block::Table(_) => "T".to_owned(),
                other => format!("{other:?}"),
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
    for (input, expected) in [
        ("- a\n  - b\n\n\n  c\n- d", "L[Pl a, L[Pl b], Pl c][Pl d]"),
        ("- a\n  - b\n\n\n\n  c\n- d", "L[Pl a, L[Pl b], Pl c][Pl d]"),
        (
            "1. a\n   1. b\n\n\n   c\n2. d",
            "L[Pl a, L[Pl b], Pl c][Pl d]",
        ),
        ("- a\n  - b\n\n\n- d", "L[Pl a, L[Pl b]][Pl d]"),
        (
            "- a\n  - b\n\n\n  - e\n- d",
            "L[Pl a, L[Pl b], L[Pl e]][Pl d]",
        ),
        ("- a\n  - b\n\n\n    c\n- d", "L[Pl a, L[Pl b], Pl c][Pl d]"),
        (
            "- a\n  - b\n    y\n\n\n    c\n- d",
            "L[Pl a, L[P b y, P c]][Pl d]",
        ),
        ("- a\n  - b :: z\n\n\n  c\n- d", "L[Pl a, D, Pl c][Pl d]"),
        ("- a\n  b\n\n\n  c\n- d", "L[P a b, P c][P d]"),
        ("- a\n  b\n\n\n- d", "L[P a b][P d]"),
        ("1. a\n   b\n\n\n2. d", "L[P a b][P d]"),
        ("- a\n  : fix\n\n\n  c\n- d", "L[P a, C, P c][P d]"),
        (
            "- a\n  #+begin_quote\n  q\n  #+end_quote\n\n\n  c\n- d",
            "L[P a, Q, P c][P d]",
        ),
        (
            "- a\n  - b\n\n\n  c\n\n\n  e\n- d",
            "L[P a, L[Pl b], P c, P e][P d]",
        ),
        // Two blank lines right after the marker line still end the list.
        ("- a\n\n\n  c\n- d", "L[Pl a], P c, L[Pl d]"),
        ("- a\n\n\n- d", "L[Pl a], L[Pl d]"),
        ("- a\n  b\n\n\nc", "L[Pl a b], P c"),
        ("- a\n  - b\n\n\nc", "L[Pl a, L[Pl b]], P c"),
        // Two blank lines end a nested list, so a table or block that follows
        // belongs to the item that holds that list.
        ("- a\n  - b\n\n\n  | x |", "L[Pl a, L[Pl b], T]"),
        (
            "- a\n  - b\n\n\n  #+name: n\n  | x |",
            "L[Pl a, L[Pl b], T]",
        ),
        (
            "- a\n  - b\n    - c\n\n\n  #+begin_quote\n  q\n  #+end_quote",
            "L[Pl a, L[Pl b, L[Pl c], Q]]",
        ),
        // An indented keyword takes its block into the item.
        (
            "- a\n  b\n\n\n  #+name: n\n#+begin_comment\nz\n#+end_comment",
            "L[Pl a b]",
        ),
        (
            "- a\n  #+name: n\n#+begin_quote\nz\n#+end_quote\n- d",
            "L[P a, Q][P d]",
        ),
    ] {
        let doc = read(input, &mut Context::pure())?;
        assert_eq!(shape(&doc.blocks), expected, "{input:?}");
    }
    Ok(())
}

#[test]
fn list_tightness_with_exported_results_and_silent_blocks() -> Result<()> {
    for (input, loose) in [
        (
            "- \n  #+begin_src python :exports results\n  1\n  #+end_src\n  #+results:\n  res\n\n- b",
            true,
        ),
        (
            "- \n  #+begin_src python :exports both\n  1\n  #+end_src\n  #+results:\n  res\n\n- b",
            true,
        ),
        (
            "- \n  #+begin_src python :exports results\n  1\n  #+end_src\n  #+results:\n  res\n- b",
            false,
        ),
        (
            "- a\n  #+begin_src python :exports none\n  x\n  #+end_src",
            false,
        ),
        (
            "- a\n  #+begin_src python :exports none\n  x\n  #+end_src\nText",
            false,
        ),
        (
            "- a\n  #+begin_src python :exports none\n  x\n  #+end_src\n- b",
            true,
        ),
        ("- a\n  #+begin_comment\n  x\n  #+end_comment", false),
        ("- a\n  #+begin_comment\n  x\n  #+end_comment\n- b", true),
    ] {
        let doc = read(input, &mut Context::pure())?;
        let Some(Block::BulletList(items)) = doc.blocks.first() else {
            return Err(Error::App(format!("Expected a list for {input:?}.").into()));
        };
        let paragraphs = items
            .iter()
            .flatten()
            .filter(|block| matches!(block, Block::Para(_) | Block::Plain(_)))
            .collect::<Vec<_>>();
        assert!(!paragraphs.is_empty(), "{input:?}");
        assert!(
            paragraphs
                .iter()
                .all(|block| matches!(block, Block::Para(_)) == loose),
            "{input:?}: {:?}",
            doc.blocks
        );
    }
    Ok(())
}

#[test]
fn checkbox_without_text_keeps_a_space() -> Result<()> {
    for (input, mark) in [
        ("- [ ]\n- d", "\u{2610}"),
        ("- [X]\n- d", "\u{2612}"),
        ("- [-]\n- d", "\u{2610}"),
        ("1. [ ]\n2. d", "\u{2610}"),
        ("1. [X]\n2. d", "\u{2612}"),
        ("1) [-]\n2) d", "\u{2610}"),
        ("- [ ]\n  : x\n- d", "\u{2610}"),
    ] {
        let doc = read(input, &mut Context::pure())?;
        let items = match doc.blocks.first() {
            Some(Block::BulletList(items)) => items,
            Some(Block::OrderedList(list)) => &list.1,
            _ => return Err(Error::App(format!("Expected a list for {input:?}.").into())),
        };
        assert!(
            matches!(
                items[0].first(),
                Some(Block::Para(text) | Block::Plain(text))
                    if matches!(text.as_slice(), [Inline::Str(s), Inline::Space] if s.as_str() == mark)
            ),
            "{input:?}: {:?}",
            doc.blocks
        );
    }
    Ok(())
}

#[test]
fn checkbox_without_text_round_trips_without_a_trailing_space() -> Result<()> {
    let mut options = WriterOptions::default();
    options.extensions = default_extensions("org");
    for (input, expected) in [
        ("- [ ]\n- [X]\n", "- [ ]\n- [X]\n"),
        ("- [ ] a\n- [X]\n", "- [ ] a\n- [X]\n"),
        ("1. [ ]\n2. d\n", "1. [ ]\n2. d\n"),
    ] {
        let mut context = Context::pure();
        let doc = read(input, &mut context)?;
        assert_eq!(write(&doc, &options, &mut context)?, expected, "{input:?}");
    }
    Ok(())
}

#[test]
fn definition_text_before_a_block_stays_a_paragraph() -> Result<()> {
    // Writes the blocks of each definition as `P`/`Pl` (Para/Plain) or `B`
    // for any other block.
    fn shape(blocks: &[Block]) -> String {
        let Some(Block::DefinitionList(items)) = blocks.first() else {
            return format!("{blocks:?}");
        };
        items
            .iter()
            .map(|(_, definitions)| {
                let blocks = definitions.iter().flatten().map(|block| match block {
                    Block::Para(_) => "P",
                    Block::Plain(_) => "Pl",
                    _ => "B",
                });
                format!("[{}]", blocks.collect::<Vec<_>>().join(" "))
            })
            .collect()
    }
    for (input, expected) in [
        (
            "- a :: b\n  #+begin_quote\n  q\n  #+end_quote\n- d :: e",
            "[P B][Pl]",
        ),
        ("- a :: b\n  #+begin_quote\n  q\n  #+end_quote", "[P B]"),
        ("- a :: b\n  : fix\n- d :: e", "[P B][Pl]"),
        ("- a :: b\n  : fix", "[P B]"),
        ("- a :: b\n  c\n  : fix\n- d :: e", "[P B][Pl]"),
        (
            "- a :: b\n  #+begin_src sh\n  x\n  #+end_src\n- d :: e",
            "[P B][Pl]",
        ),
        (
            "- a :: b\n  #+begin_example\n  q\n  #+end_example\n- d :: e",
            "[P B][Pl]",
        ),
        ("- a :: b\n  - n\n- d :: e", "[P B][Pl]"),
        ("- a :: b\n  - n\n  c\n- d :: e", "[P B Pl][Pl]"),
        ("- a :: b\n  | x |\n- d :: e", "[P B][Pl]"),
        ("- a :: b\n  -----\n- d :: e", "[P B][Pl]"),
        ("- a :: b\n  #+name: n\n- d :: e", "[P B][Pl]"),
        ("- a :: b\n  : x\n  c\n  : y\n- d :: e", "[P B P B][Pl]"),
        ("- a :: b\n  : x\n  c\n- d :: e", "[P B Pl][Pl]"),
        ("- a ::\n  b\n  : x\n- d :: e", "[P B][Pl]"),
        (
            "- a ::\n  #+begin_quote\n  q\n  #+end_quote\n- d :: e",
            "[B][Pl]",
        ),
        // A comment or a silent block between the text and the next item.
        ("- a :: b\n  c\n  # note\n- d :: e", "[P][Pl]"),
        (
            "- a :: b\n  #+begin_comment\n  q\n  #+end_comment\n- d :: e",
            "[P][Pl]",
        ),
        (
            "- a :: b\n  :PROPERTIES:\n  :k: v\n  :END:\n- d :: e",
            "[P][Pl]",
        ),
        // Without a next item the text stays plain.
        ("- a :: b\n  # note", "[Pl]"),
        ("- a :: b\n  #+begin_comment\n  q\n  #+end_comment", "[Pl]"),
        ("- a :: b\n  c\n- e :: f", "[Pl][Pl]"),
    ] {
        let doc = read(input, &mut Context::pure())?;
        assert_eq!(shape(&doc.blocks), expected, "{input:?}");
    }
    // Inside a list item, text that a list follows directly is plain. A blank
    // line or a comment before the list keeps the paragraph.
    for (input, expected) in [
        ("- o\n  - a :: b\n    - n\n  - d :: e", "[Pl B][Pl]"),
        ("1. o\n   - a :: b\n     1. n", "[Pl B]"),
        ("- o\n  - a :: b\n    - k :: v", "[Pl B]"),
        ("- o\n  - a :: b\n    : x\n    t\n    - n", "[P B Pl B]"),
        ("- o\n  - a :: b\n\n    - n\n  - d :: e", "[P B][Pl]"),
        ("- o\n  - a :: b\n    # c\n    - n\n  - d :: e", "[P B][Pl]"),
    ] {
        let doc = read(input, &mut Context::pure())?;
        let item = match doc.blocks.first() {
            Some(Block::BulletList(items)) => items.first(),
            Some(Block::OrderedList(list)) => list.1.first(),
            _ => None,
        };
        let nested = item.and_then(|item| item.get(1..)).unwrap_or_default();
        assert_eq!(shape(nested), expected, "{input:?}");
    }
    Ok(())
}

#[test]
fn checkbox_parses_without_trailing_space() -> Result<()> {
    for (input, mark, text) in [
        ("- [ ]a", "\u{2610}", "a"),
        ("- [X]b", "\u{2612}", "b"),
        ("- [-]c", "\u{2610}", "c"),
        ("1. [ ]a", "\u{2610}", "a"),
    ] {
        let doc = read(input, &mut Context::pure())?;
        let items = match doc.blocks.first() {
            Some(Block::BulletList(items)) => items,
            Some(Block::OrderedList(list)) => &list.1,
            other => {
                return Err(Error::App(
                    format!("Expected list for {input:?}, got {other:?}").into(),
                ));
            }
        };
        assert!(
            matches!(
                items[0].first(),
                Some(Block::Plain(inlines) | Block::Para(inlines))
                    if matches!(
                        inlines.as_slice(),
                        [Inline::Str(m), Inline::Space, Inline::Str(t)]
                            if m.as_str() == mark && t.as_str() == text
                    )
            ),
            "{input:?}: {:?}",
            doc.blocks
        );
    }
    Ok(())
}

#[test]
fn two_blank_lines_split_a_definition_list_into_plain_definitions() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            "- t :: a\n\n\n- u :: d",
            "[ DefinitionList [ ( [ Str \"t\" ] , [ [ Plain [ Str \"a\" ] ] ] ) ] , DefinitionList [ ( [ Str \"u\" ] , [ [ Plain [ Str \"d\" ] ] ] ) ] ]",
        ),
        (
            "- t :: a\n\n- u :: d",
            "[ DefinitionList [ ( [ Str \"t\" ] , [ [ Para [ Str \"a\" ] ] ] ) , ( [ Str \"u\" ] , [ [ Plain [ Str \"d\" ] ] ] ) ] ]",
        ),
    ])
}

#[test]
fn a_list_keeps_a_footnote_definition_open_after_two_blank_lines() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            "text[fn:1]\n\n[fn:1] n\n- a\n  b\n\n\n  c\n- d",
            "[ Para [ Str \"text\" , Note [ Para [ Str \"n\" ] , BulletList [ [ Para [ Str \"a\" , SoftBreak , Str \"b\" ] , Para [ Str \"c\" ] ] , [ Para [ Str \"d\" ] ] ] ] ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] - a\n\n\nq",
            "[ Para [ Str \"z\" , Note [ BulletList [ [ Plain [ Str \"a\" ] ] ] , Para [ Str \"q\" ] ] ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] - a\n\n\n  c\n\n\nd",
            "[ Para [ Str \"z\" , Note [ BulletList [ [ Plain [ Str \"a\" ] ] ] , Para [ Str \"c\" ] ] ] , Para [ Str \"d\" ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] - a\n\n\n\nq",
            "[ Para [ Str \"z\" , Note [ BulletList [ [ Plain [ Str \"a\" ] ] ] ] ] , Para [ Str \"q\" ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] - a\n  - k\n\n\n\nq",
            "[ Para [ Str \"z\" , Note [ BulletList [ [ Plain [ Str \"a\" ] , BulletList [ [ Plain [ Str \"k\" ] ] ] ] ] , Para [ Str \"q\" ] ] ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] - a\n  #+begin_quote\n  q\n  #+end_quote\n\n  c\n\n\nd",
            "[ Para [ Str \"z\" , Note [ BulletList [ [ Para [ Str \"a\" ] , BlockQuote [ Para [ Str \"q\" ] ] , Para [ Str \"c\" ] ] ] , Para [ Str \"d\" ] ] ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] - a\n#+begin_quote\nq\n#+end_quote\n\nw",
            "[ Para [ Str \"z\" , Note [ BulletList [ [ Plain [ Str \"a\" ] ] ] , BlockQuote [ Para [ Str \"q\" ] ] ] ] , Para [ Str \"w\" ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] n\n+---+\n| a |\n+---+\n\n\nq\n\n\nr",
            "[ Para [ Str \"z\" , Note [ Para [ Str \"n\" ] , Table ( \"\" , [] , [] ) (Caption Nothing []) [ ( AlignDefault , ColWidth 5.555555555555555e-2 ) ] (TableHead ( \"\" , [] , [] ) []) [ TableBody ( \"\" , [] , [] ) (RowHeadColumns 0) [] [ Row ( \"\" , [] , [] ) [ Cell ( \"\" , [] , [] ) AlignDefault (RowSpan 1) (ColSpan 1) [ Plain [ Str \"a\" ] ] ] ] ] (TableFoot ( \"\" , [] , [] ) []) , Para [ Str \"q\" ] ] ] , Para [ Str \"r\" ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] n\n\n\nq",
            "[ Para [ Str \"z\" , Note [ Para [ Str \"n\" ] ] ] , Para [ Str \"q\" ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] - a\n#+title: T\n- b",
            "[ Para [ Str \"z\" , Note [ BulletList [ [ Plain [ Str \"a\" ] ] ] , BulletList [ [ Plain [ Str \"b\" ] ] ] ] ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] - a\n  #+title: T\n\n\n  c",
            "[ Para [ Str \"z\" , Note [ BulletList [ [ Para [ Str \"a\" ] , Para [ Str \"c\" ] ] ] ] ] ]",
        ),
    ])
}

#[test]
fn the_last_definition_keeps_a_second_paragraph_after_a_block() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            "- a :: b\n  : x\n  c",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ Para [ Str \"b\" ] , CodeBlock ( \"\" , [] , [] ) \"x\\n\" , Para [ Str \"c\" ] ] ] ) ] ]",
        ),
        (
            "- a ::\n  : x\n  c",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ CodeBlock ( \"\" , [] , [] ) \"x\\n\" , Plain [ Str \"c\" ] ] ] ) ] ]",
        ),
        (
            "- a :: b\n  : x\n  c\n- d :: e",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ Para [ Str \"b\" ] , CodeBlock ( \"\" , [] , [] ) \"x\\n\" , Plain [ Str \"c\" ] ] ] ) , ( [ Str \"d\" ] , [ [ Plain [ Str \"e\" ] ] ] ) ] ]",
        ),
        (
            "- o\n  - a :: b\n    - n\n    c",
            "[ BulletList [ [ Plain [ Str \"o\" ] , DefinitionList [ ( [ Str \"a\" ] , [ [ Plain [ Str \"b\" ] , BulletList [ [ Plain [ Str \"n\" ] ] ] , Plain [ Str \"c\" ] ] ] ) ] ] ] ]",
        ),
    ])
}

#[test]
fn the_last_definition_keeps_a_second_paragraph_after_a_blank_line() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            "- a :: b\n\n  c",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ Para [ Str \"b\" ] , Para [ Str \"c\" ] ] ] ) ] ]",
        ),
        (
            "- a :: b\n\n  c\n- d :: e",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ Para [ Str \"b\" ] , Plain [ Str \"c\" ] ] ] ) , ( [ Str \"d\" ] , [ [ Plain [ Str \"e\" ] ] ] ) ] ]",
        ),
        (
            "- a ::\n\n  c\n\nz",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ Plain [ Str \"c\" ] ] ] ) ] , Para [ Str \"z\" ] ]",
        ),
        (
            "- a ::\n\n  c\n\n- d :: e",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ Para [ Str \"c\" ] ] ] ) , ( [ Str \"d\" ] , [ [ Plain [ Str \"e\" ] ] ] ) ] ]",
        ),
        (
            "- a :: b\n\n  c\ng",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ Para [ Str \"b\" ] , Plain [ Str \"c\" ] ] ] ) ] , Para [ Str \"g\" ] ]",
        ),
        (
            "- o\n  - a :: b\n\n    c\n- p",
            "[ BulletList [ [ Plain [ Str \"o\" ] , DefinitionList [ ( [ Str \"a\" ] , [ [ Para [ Str \"b\" ] , Plain [ Str \"c\" ] ] ] ) ] ] , [ Plain [ Str \"p\" ] ] ] ]",
        ),
        (
            "- o\n  - a :: b\n\n    c",
            "[ BulletList [ [ Plain [ Str \"o\" ] , DefinitionList [ ( [ Str \"a\" ] , [ [ Para [ Str \"b\" ] , Para [ Str \"c\" ] ] ] ) ] ] ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] - a :: b\n\n  c\n[fn:2] m",
            "[ Para [ Str \"z\" , Note [ DefinitionList [ ( [ Str \"a\" ] , [ [ Para [ Str \"b\" ] , Plain [ Str \"c\" ] ] ] ) ] ] ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] - a :: b\n\n  c\n\n[fn:2] m",
            "[ Para [ Str \"z\" , Note [ DefinitionList [ ( [ Str \"a\" ] , [ [ Para [ Str \"b\" ] , Para [ Str \"c\" ] ] ] ) ] ] ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] - a :: b\n\n  c\n#+title: T\nm",
            "[ Para [ Str \"z\" , Note [ DefinitionList [ ( [ Str \"a\" ] , [ [ Para [ Str \"b\" ] , Plain [ Str \"c\" ] ] ] ) ] , Para [ Str \"m\" ] ] ] ]",
        ),
    ])
}

#[test]
fn text_before_a_list_is_plain_in_a_block_in_a_list_item() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            "- o\n  #+begin_quote\n  t\n  - m\n  #+end_quote\n\n- p",
            "[ BulletList [ [ Para [ Str \"o\" ] , BlockQuote [ Plain [ Str \"t\" ] , BulletList [ [ Plain [ Str \"m\" ] ] ] ] ] , [ Para [ Str \"p\" ] ] ] ]",
        ),
        (
            "- o\n  :d:\n  t\n  - m\n  :end:",
            "[ BulletList [ [ Para [ Str \"o\" ] , Div ( \"\" , [ \"D\" , \"drawer\" ] , [] ) [ Plain [ Str \"t\" ] , BulletList [ [ Plain [ Str \"m\" ] ] ] ] ] ] ]",
        ),
        (
            "- o\n  #+begin_quote\n  #+begin_center\n  t\n  - m\n  u\n  - k\n  v\n  #+end_center\n  #+end_quote",
            "[ BulletList [ [ Para [ Str \"o\" ] , BlockQuote [ Div ( \"\" , [ \"center\" ] , [] ) [ Plain [ Str \"t\" ] , BulletList [ [ Plain [ Str \"m\" ] ] ] , Plain [ Str \"u\" ] , BulletList [ [ Plain [ Str \"k\" ] ] ] , Para [ Str \"v\" ] ] ] ] ] ]",
        ),
        (
            "- o\n  #+begin_quote\n  t\n\n  - m\n  #+end_quote",
            "[ BulletList [ [ Para [ Str \"o\" ] , BlockQuote [ Para [ Str \"t\" ] , BulletList [ [ Plain [ Str \"m\" ] ] ] ] ] ] ]",
        ),
        (
            "- o :: p\n  #+begin_quote\n  t\n  - m\n  #+end_quote",
            "[ DefinitionList [ ( [ Str \"o\" ] , [ [ Para [ Str \"p\" ] , BlockQuote [ Para [ Str \"t\" ] , BulletList [ [ Plain [ Str \"m\" ] ] ] ] ] ] ) ] ]",
        ),
        (
            "#+begin_quote\nt\n- m\n#+end_quote",
            "[ BlockQuote [ Para [ Str \"t\" ] , BulletList [ [ Plain [ Str \"m\" ] ] ] ] ]",
        ),
    ])
}

#[test]
fn the_text_after_a_definition_term_starts_a_block() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            "- a :: : x",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ CodeBlock ( \"\" , [] , [] ) \"x\\n\" ] ] ) ] ]",
        ),
        (
            "- a :: : x\n  c",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ CodeBlock ( \"\" , [] , [] ) \"x\\n\" , Plain [ Str \"c\" ] ] ] ) ] ]",
        ),
        (
            "- a :: #+begin_quote\n  q\n  #+end_quote",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ BlockQuote [ Para [ Str \"q\" ] ] ] ] ) ] ]",
        ),
        (
            "- a :: | x |",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ Table ( \"\" , [] , [] ) (Caption Nothing []) [ ( AlignDefault , ColWidthDefault ) ] (TableHead ( \"\" , [] , [] ) []) [ TableBody ( \"\" , [] , [] ) (RowHeadColumns 0) [] [ Row ( \"\" , [] , [] ) [ Cell ( \"\" , [] , [] ) AlignDefault (RowSpan 1) (ColSpan 1) [ Plain [ Str \"x\" ] ] ] ] ] (TableFoot ( \"\" , [] , [] ) []) ] ] ) ] ]",
        ),
        (
            "- a :: - b",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ BulletList [ [ Plain [ Str \"b\" ] ] ] ] ] ) ] ]",
        ),
        (
            "- a :: -----",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ HorizontalRule ] ] ) ] ]",
        ),
        (
            "- a :: #+key: v",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ RawBlock (Format \"org\") \"#+key: v\" ] ] ) ] ]",
        ),
        (
            "- a :: :d:\n  x\n  :end:",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ Div ( \"\" , [ \"D\" , \"drawer\" ] , [] ) [ Para [ Str \"x\" ] ] ] ] ) ] ]",
        ),
        (
            "- a :: \\begin{x}\n  y\n  \\end{x}",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ RawBlock (Format \"latex\") \"\\\\begin{x}\\n y\\n \\\\end{x}\\n\" ] ] ) ] ]",
        ),
        (
            "- a :: 1. b",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ OrderedList ( 1 , DefaultStyle , DefaultDelim ) [ [ Plain [ Str \"b\" ] ] ] ] ] ) ] ]",
        ),
        (
            "- a :: :",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ CodeBlock ( \"\" , [] , [] ) \"\\n\" ] ] ) ] ]",
        ),
        (
            "- a :: : x\n- b :: : y",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ CodeBlock ( \"\" , [] , [] ) \"x\\n\" ] ] ) , ( [ Str \"b\" ] , [ [ CodeBlock ( \"\" , [] , [] ) \"y\\n\" ] ] ) ] ]",
        ),
        (
            "- a :: : x\n\n  c",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ CodeBlock ( \"\" , [] , [] ) \"x\\n\" , Plain [ Str \"c\" ] ] ] ) ] ]",
        ),
    ])
}

#[test]
fn an_item_with_a_headline_as_its_text_has_no_content() -> Result<()> {
    assert_pandoc_blocks(&[
        ("- * b\n  c", "[ BulletList [ [] ] ]"),
        (
            "- a\n  - * b\n  - d",
            "[ BulletList [ [ Plain [ Str \"a\" ] , BulletList [ [] , [ Plain [ Str \"d\" ] ] ] ] ] ]",
        ),
        (
            "- a :: * b",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [] ] ) ] ]",
        ),
        (
            "- a :: * b\n  c\n- d :: e",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [] ] ) , ( [ Str \"d\" ] , [ [ Plain [ Str \"e\" ] ] ] ) ] ]",
        ),
        (
            "1. * b",
            "[ OrderedList ( 1 , DefaultStyle , DefaultDelim ) [ [] ] ]",
        ),
        (
            "- [ ] * b",
            "[ BulletList [ [ Plain [ Str \"\\9744\" , Space , Str \"*\" , Space , Str \"b\" ] ] ] ]",
        ),
        ("- ** b", "[ BulletList [ [] ] ]"),
    ])
}

#[test]
fn a_counter_cookie_is_digits_or_one_letter_and_a_bullet_item_drops_it() -> Result<()> {
    assert_pandoc_blocks(&[
        ("- [@3] a", "[ BulletList [ [ Plain [ Str \"a\" ] ] ] ]"),
        ("- [@3]", "[ BulletList [ [] ] ]"),
        (
            "- [@3] [ ] a",
            "[ BulletList [ [ Plain [ Str \"\\9744\" , Space , Str \"a\" ] ] ] ]",
        ),
        (
            "- [@3] a :: b",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ Plain [ Str \"b\" ] ] ] ) ] ]",
        ),
        (
            "- a\n- [@x] b",
            "[ BulletList [ [ Plain [ Str \"a\" ] ] , [ Plain [ Str \"b\" ] ] ] ]",
        ),
        (
            "1. [@x] a",
            "[ OrderedList ( 24 , DefaultStyle , DefaultDelim ) [ [ Plain [ Str \"a\" ] ] ] ]",
        ),
        (
            "1. [@A] a",
            "[ OrderedList ( 1 , DefaultStyle , DefaultDelim ) [ [ Plain [ Str \"a\" ] ] ] ]",
        ),
        (
            "1. [@99999999999999999999] a",
            "[ OrderedList ( 7766279631452241919 , DefaultStyle , DefaultDelim ) [ [ Plain [ Str \"a\" ] ] ] ]",
        ),
        (
            "1. [@ab] a",
            "[ OrderedList ( 1 , DefaultStyle , DefaultDelim ) [ [ Plain [ Str \"[@ab]\" , Space , Str \"a\" ] ] ] ]",
        ),
        (
            "- [@-1] a",
            "[ BulletList [ [ Plain [ Str \"[@-1]\" , Space , Str \"a\" ] ] ] ]",
        ),
    ])
}

use super::*;

#[test]
fn paragraphs_stop_at_grid_borders() -> Result<()> {
    let doc = read(
        "text\n+---+---+\n| a | b |\n+---+---+\n",
        &mut Context::pure(),
    )?;
    assert!(matches!(
        doc.blocks.as_slice(),
        [Block::Para(text), Block::Table(table)]
            if stringify(text) == "text" && table.col_specs.len() == 2
    ));
    let doc = read("text\n+-+x\n", &mut Context::pure())?;
    assert!(matches!(
        doc.blocks.as_slice(),
        [Block::Para(_), Block::Para(_)]
    ));
    let doc = read("text\n+=+\n", &mut Context::pure())?;
    assert!(matches!(doc.blocks.as_slice(), [Block::Para(_)]));
    Ok(())
}

#[test]
fn grid_cells_keep_a_leading_no_break_space_and_text() -> Result<()> {
    let doc = read("+---+\n|\u{a0}a |\n+---+\n", &mut Context::pure())?;
    let [Block::Table(table)] = doc.blocks.as_slice() else {
        panic!("Expected a table: {doc:?}");
    };
    let [Block::Plain(text)] = table.bodies[0].body[0].cells[0].content.as_slice() else {
        panic!("Expected one plain cell: {table:?}");
    };
    assert_eq!(stringify(text), "\u{a0}a");
    Ok(())
}

#[test]
fn table_caption_footnote_numbers_before_table_cell_footnotes() -> Result<()> {
    use weavon_ast::{
        Alignment, Attr, Caption, Cell, ColSpec, ColWidth, Row, Table, TableBody, TableFoot,
        TableHead,
    };

    let note = |text: &str| Inline::Note(vec![Block::Para(vec![Inline::Str(text.into())])]);
    let cell = |inlines| Cell {
        attr: Attr::default(),
        align: Alignment::AlignDefault,
        row_span: 1,
        col_span: 1,
        content: vec![Block::Plain(inlines)],
    };
    let table = Table {
        attr: Attr::default(),
        caption: Caption {
            short: None,
            long: vec![Block::Plain(vec![
                Inline::Str("Table".into()),
                Inline::Space,
                Inline::Str("caption".into()),
                note("cap note"),
            ])],
        },
        col_specs: vec![
            ColSpec {
                align: Alignment::AlignDefault,
                width: ColWidth::ColWidthDefault,
            },
            ColSpec {
                align: Alignment::AlignDefault,
                width: ColWidth::ColWidthDefault,
            },
        ],
        head: TableHead {
            attr: Attr::default(),
            rows: vec![Row {
                attr: Attr::default(),
                cells: vec![
                    cell(vec![Inline::Str("A".into())]),
                    cell(vec![Inline::Str("B".into())]),
                ],
            }],
        },
        bodies: vec![TableBody {
            attr: Attr::default(),
            row_head_columns: 0,
            head: Vec::new(),
            body: vec![Row {
                attr: Attr::default(),
                cells: vec![
                    cell(vec![Inline::Str("cell".into()), note("cell note")]),
                    cell(vec![Inline::Str("x".into())]),
                ],
            }],
        }],
        foot: TableFoot::default(),
    };
    let doc = Pandoc {
        meta: weavon_ast::Meta::default(),
        blocks: vec![Block::Table(Box::new(table))],
    };
    let mut options = WriterOptions::default();
    options.extensions = default_extensions("org");
    let output = write(&doc, &options, &mut Context::pure())?;
    assert_eq!(
        output,
        concat!(
            "| A          | B |\n",
            "|------------+---|\n",
            "| cell[fn:2] | x |\n",
            "#+caption: Table caption[fn:1]\n\n",
            "[fn:1] cap note\n\n",
            "[fn:2] cell note\n",
        )
    );
    Ok(())
}

#[test]
fn footnote_ends_after_begin_end_block_followed_by_blank_line() -> Result<()> {
    for (begin, body, end) in [
        ("#+BEGIN_EXAMPLE", "ex", "#+END_EXAMPLE"),
        ("#+BEGIN_SRC python", "x = 1", "#+END_SRC"),
        ("#+BEGIN_QUOTE", "q", "#+END_QUOTE"),
        ("#+BEGIN_CENTER", "c", "#+END_CENTER"),
    ] {
        let input =
            format!("Text [fn:1]\n\n[fn:1] footnote\n\n{begin}\n{body}\n{end}\n\nafter para\n");
        let doc = read(&input, &mut Context::pure())?;
        assert_eq!(doc.blocks.len(), 2, "for {begin}: {:?}", doc.blocks);
        assert!(
            matches!(&doc.blocks[1], Block::Para(inlines) if stringify(inlines) == "after para"),
            "after para should stay outside footnote for {begin}: {:?}",
            doc.blocks
        );
        let Block::Para(first) = &doc.blocks[0] else {
            return Err(weavon_core::Error::App("Expected first paragraph.".into()));
        };
        let Some(Inline::Note(note_blocks)) = first.last() else {
            return Err(weavon_core::Error::App("Expected note inline.".into()));
        };
        assert_eq!(note_blocks.len(), 2, "for {begin}: {note_blocks:?}");
    }

    // Without a blank line after #+END_EXAMPLE, following text stays in the footnote.
    let tight =
        "Text [fn:1]\n\n[fn:1] footnote\n\n#+BEGIN_EXAMPLE\nex\n#+END_EXAMPLE\nstill note\n";
    let doc = read(tight, &mut Context::pure())?;
    assert_eq!(doc.blocks.len(), 1, "{:?}", doc.blocks);

    // Multi-paragraph footnotes still span a single blank line and stop at two blank lines.
    let multi = "Text [fn:1]\n\n[fn:1] p1\n\np2\n\n\nafter para\n";
    let doc = read(multi, &mut Context::pure())?;
    assert_eq!(doc.blocks.len(), 2, "{:?}", doc.blocks);
    assert!(matches!(&doc.blocks[1], Block::Para(inlines) if stringify(inlines) == "after para"));
    Ok(())
}

#[test]
fn org_table_with_empty_header_row_omits_header_and_rule() -> weavon_core::Result<()> {
    use weavon_ast::{
        Alignment, Attr, Caption, Cell, ColSpec, ColWidth, Meta, Row, Table, TableBody, TableFoot,
        TableHead,
    };

    let empty_cell = || Cell {
        attr: Attr::default(),
        align: Alignment::AlignDefault,
        row_span: 1,
        col_span: 1,
        content: Vec::new(),
    };
    let text_cell = |t: &str| Cell {
        attr: Attr::default(),
        align: Alignment::AlignDefault,
        row_span: 1,
        col_span: 1,
        content: vec![Block::Plain(vec![Inline::Str(t.into())])],
    };
    let table = Table {
        attr: Attr::default(),
        caption: Caption::default(),
        col_specs: vec![
            ColSpec {
                align: Alignment::AlignDefault,
                width: ColWidth::ColWidthDefault,
            },
            ColSpec {
                align: Alignment::AlignDefault,
                width: ColWidth::ColWidthDefault,
            },
        ],
        head: TableHead {
            attr: Attr::default(),
            rows: vec![Row {
                attr: Attr::default(),
                cells: vec![empty_cell(), empty_cell()],
            }],
        },
        bodies: vec![TableBody {
            attr: Attr::default(),
            row_head_columns: 0,
            head: Vec::new(),
            body: vec![Row {
                attr: Attr::default(),
                cells: vec![text_cell("1"), text_cell("2")],
            }],
        }],
        foot: TableFoot::default(),
    };
    let doc = Pandoc {
        meta: Meta::default(),
        blocks: vec![Block::Table(Box::new(table))],
    };
    let out = crate::writer::write(&doc, &WriterOptions::default(), &mut Context::pure())?;
    assert_eq!(out, "| 1 | 2 |\n");
    Ok(())
}

#[test]
fn writer_emits_case_insensitive_special_div_blocks() -> Result<()> {
    use weavon_ast::{Attr, Meta};
    for (class, expected) in [
        ("NOTE", "#+begin_NOTE\nd\n#+end_NOTE\n"),
        ("Note", "#+begin_Note\nd\n#+end_Note\n"),
        ("TIP", "#+begin_TIP\nd\n#+end_TIP\n"),
        ("IMPORTANT", "#+begin_IMPORTANT\nd\n#+end_IMPORTANT\n"),
        ("CAUTION", "#+begin_CAUTION\nd\n#+end_CAUTION\n"),
        ("WARNING", "#+begin_WARNING\nd\n#+end_WARNING\n"),
        ("Center", "#+begin_Center\nd\n#+end_Center\n"),
        ("Quote", "#+begin_Quote\nd\n#+end_Quote\n"),
        ("CUSTOM", "d\n"),
    ] {
        let doc = Pandoc {
            meta: Meta::default(),
            blocks: vec![Block::div(
                Attr::new("", vec![class.into()], vec![]),
                vec![Block::Para(vec![Inline::Str("d".into())])],
            )],
        };
        let out = crate::writer::write(&doc, &WriterOptions::default(), &mut Context::pure())?;
        assert_eq!(out, expected, "{class}");
    }
    Ok(())
}

#[test]
fn results_marker_requires_no_leading_indent() -> Result<()> {
    let unindented = read(
        "#+begin_src python :exports results\n1\n#+end_src\n#+RESULTS:\n: 1\n",
        &mut Context::pure(),
    )?;
    assert!(
        matches!(unindented.blocks.as_slice(), [Block::CodeBlock(..)]),
        "{:?}",
        unindented.blocks
    );

    let indented = read(
        "  #+begin_src python :exports results\n  1\n  #+end_src\n  #+RESULTS:\n  : 1\n",
        &mut Context::pure(),
    )?;
    assert!(
        matches!(
            indented.blocks.as_slice(),
            [Block::RawBlock(raw), Block::CodeBlock(..)] if raw.1 == "#+RESULTS:"
        ),
        "{:?}",
        indented.blocks
    );

    let in_list = read(
        "- \n  #+begin_src python :exports results\n  1\n  #+end_src\n  #+RESULTS:\n  res\n",
        &mut Context::pure(),
    )?;
    assert!(
        matches!(
            in_list.blocks.as_slice(),
            [Block::BulletList(items)]
                if matches!(
                    items[0].as_slice(),
                    [Block::RawBlock(raw), Block::Plain(_) | Block::Para(_)] if raw.1 == "#+RESULTS:"
                )
        ),
        "{:?}",
        in_list.blocks
    );
    Ok(())
}

#[test]
fn a_latex_environment_starts_without_its_indentation() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            "- a :: b\n  \\begin{x}\n  y\n  \\end{x}",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ Para [ Str \"b\" ] , RawBlock (Format \"latex\") \"\\\\begin{x}\\n y\\n \\\\end{x}\\n\" ] ] ) ] ]",
        ),
        (
            "- a\n    \\begin{x}\n       y\n    \\end{x}",
            "[ BulletList [ [ Para [ Str \"a\" ] , RawBlock (Format \"latex\") \"\\\\begin{x}\\n      y\\n   \\\\end{x}\\n\" ] ] ]",
        ),
        (
            "    \\begin{x}\n    y\n    \\end{x}",
            "[ RawBlock (Format \"latex\") \"\\\\begin{x}\\n    y\\n    \\\\end{x}\\n\" ]",
        ),
    ])
}

#[test]
fn a_comment_after_a_results_keyword_is_not_a_result() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            "#+begin_src c\ns\n#+end_src\n#+RESULTS:\n# c\n: r",
            "[ CodeBlock ( \"\" , [ \"c\" ] , [] ) \"s\\n\" , CodeBlock ( \"\" , [] , [] ) \"r\\n\" ]",
        ),
        (
            "#+begin_src c\ns\n#+end_src\n#+RESULTS:\nr\n# c\nu",
            "[ CodeBlock ( \"\" , [ \"c\" ] , [] ) \"s\\n\" , Para [ Str \"u\" ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] #+begin_src c :exports both\n#+end_src\n#+RESULTS:\n#+title: T\n#+begin_src c :exports both\n#+end_src\n#+RESULTS:",
            "[ Para [ Str \"z\" , Note [ CodeBlock ( \"\" , [ \"c\" ] , [ ( \"exports\" , \"both\" ) ] ) \"\" , CodeBlock ( \"\" , [ \"c\" ] , [ ( \"exports\" , \"both\" ) ] ) \"\" ] ] ]",
        ),
    ])
}

#[test]
fn a_math_environment_in_a_paragraph_keeps_the_indentation_of_its_lines() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            "1. a\n   \\begin{equation}\n   y\n   \\end{equation}",
            "[ OrderedList ( 1 , DefaultStyle , DefaultDelim ) [ [ Plain [ Str \"a\" , SoftBreak , RawInline (Format \"latex\") \"\\\\begin{equation}\\n  y\\n  \\\\end{equation}\" ] ] ] ]",
        ),
        (
            "1. a\n   \\begin{equation}\n   y\n   \\end{equation}\n   c",
            "[ OrderedList ( 1 , DefaultStyle , DefaultDelim ) [ [ Plain [ Str \"a\" , SoftBreak , RawInline (Format \"latex\") \"\\\\begin{equation}\\n  y\\n  \\\\end{equation}\" , SoftBreak , Str \"c\" ] ] ] ]",
        ),
        (
            "1. a\n   \\begin{equation}\n   y\n   \\end{equation}\n- e :: f",
            "[ OrderedList ( 1 , DefaultStyle , DefaultDelim ) [ [ Plain [ Str \"a\" , SoftBreak , RawInline (Format \"latex\") \"\\\\begin{equation}\\n  y\\n  \\\\end{equation}\" ] ] ] , DefinitionList [ ( [ Str \"e\" ] , [ [ Plain [ Str \"f\" ] ] ] ) ] ]",
        ),
        (
            "- a\n  \\begin{equation}\n      y\n  \\end{equation}",
            "[ BulletList [ [ Plain [ Str \"a\" , SoftBreak , RawInline (Format \"latex\") \"\\\\begin{equation}\\n     y\\n \\\\end{equation}\" ] ] ] ]",
        ),
        (
            "a\n  \\begin{equation}\n  y\n  \\end{equation}",
            "[ Para [ Str \"a\" , SoftBreak , RawInline (Format \"latex\") \"\\\\begin{equation}\\n  y\\n  \\\\end{equation}\" ] ]",
        ),
        (
            "#+begin_quote\na\n  \\begin{equation}\n    y\n  \\end{equation}\n#+end_quote",
            "[ BlockQuote [ Para [ Str \"a\" , SoftBreak , RawInline (Format \"latex\") \"\\\\begin{equation}\\n    y\\n  \\\\end{equation}\" ] ] ]",
        ),
        (
            "- a\n  \\begin{equation}\n y\n  \\end{equation}",
            "[ BulletList [ [ Plain [ Str \"a\" , SoftBreak , RawInline (Format \"latex\") \"\\\\begin{equation}\\ny\\n \\\\end{equation}\" ] ] ] ]",
        ),
    ])
}

#[test]
fn a_block_body_loses_its_smallest_indentation() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            "#+begin_quote\n  \\begin{x}\n  y\n  \\end{x}\n#+end_quote",
            "[ BlockQuote [ RawBlock (Format \"latex\") \"\\\\begin{x}\\ny\\n\\\\end{x}\\n\" ] ]",
        ),
        (
            "#+begin_quote\n  \\begin{x}\n y\n      \\end{x}\n#+end_quote",
            "[ BlockQuote [ RawBlock (Format \"latex\") \"\\\\begin{x}\\ny\\n     \\\\end{x}\\n\" ] ]",
        ),
        (
            "#+begin_quote\n y\n    \\begin{x}\n    z\n    \\end{x}\n#+end_quote",
            "[ BlockQuote [ Para [ Str \"y\" ] , RawBlock (Format \"latex\") \"\\\\begin{x}\\n   z\\n   \\\\end{x}\\n\" ] ]",
        ),
        (
            "#+begin_center\n  \\begin{x}\n  y\n  \\end{x}\n#+end_center",
            "[ Div ( \"\" , [ \"center\" ] , [] ) [ RawBlock (Format \"latex\") \"\\\\begin{x}\\ny\\n\\\\end{x}\\n\" ] ]",
        ),
        (
            "#+begin_note\n  \\begin{x}\n  y\n  \\end{x}\n#+end_note",
            "[ Div ( \"\" , [ \"note\" ] , [] ) [ Div ( \"\" , [ \"title\" ] , [] ) [ Para [ Str \"Note\" ] ] , RawBlock (Format \"latex\") \"\\\\begin{x}\\ny\\n\\\\end{x}\\n\" ] ]",
        ),
        (
            "#+begin: x\n  \\begin{x}\n  y\n  \\end{x}\n#+end:",
            "[ Div ( \"\" , [ \"x\" ] , [] ) [ RawBlock (Format \"latex\") \"\\\\begin{x}\\ny\\n\\\\end{x}\\n\" ] ]",
        ),
        (
            "- a\n  #+begin_quote\n    \\begin{x}\n    y\n    \\end{x}\n  #+end_quote",
            "[ BulletList [ [ Para [ Str \"a\" ] , BlockQuote [ RawBlock (Format \"latex\") \"\\\\begin{x}\\ny\\n\\\\end{x}\\n\" ] ] ] ]",
        ),
        (
            ":d:\n  \\begin{x}\n  y\n  \\end{x}\n:end:",
            "[ Div ( \"\" , [ \"D\" , \"drawer\" ] , [] ) [ RawBlock (Format \"latex\") \"\\\\begin{x}\\n  y\\n  \\\\end{x}\\n\" ] ]",
        ),
    ])
}

#[test]
fn a_latex_environment_line_ends_a_paragraph_also_without_its_end() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            "a\n\\begin{x}\ny",
            "[ Para [ Str \"a\" ] , Para [ Str \"\\\\begin{x}\" , SoftBreak , Str \"y\" ] ]",
        ),
        (
            "a\n\\begin{x}",
            "[ Para [ Str \"a\" ] , Para [ Str \"\\\\begin{x}\" ] ]",
        ),
        (
            "a\n\\begin{x}\ny\n\\end{w}",
            "[ Para [ Str \"a\" ] , Para [ Str \"\\\\begin{x}\" , SoftBreak , Str \"y\" , SoftBreak , Str \"\\\\end{w}\" ] ]",
        ),
        (
            "- a\n  \\begin{x}\ny\n\\end{x}",
            "[ BulletList [ [ Para [ Str \"a\" ] , Para [ Str \"\\\\begin{x}\" ] ] ] , Para [ Str \"y\" , SoftBreak , Str \"\\\\end{x}\" ] ]",
        ),
        (
            "- a\n  \\begin{x}\n  y\n\\end{x}\nz",
            "[ BulletList [ [ Para [ Str \"a\" ] , Para [ Str \"\\\\begin{x}\" , SoftBreak , Str \"y\" ] ] ] , Para [ Str \"\\\\end{x}\" , SoftBreak , Str \"z\" ] ]",
        ),
        (
            "- a :: b\n  \\begin{x}\ny\n\\end{x}",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ Para [ Str \"b\" ] , Plain [ Str \"\\\\begin{x}\" ] ] ] ) ] , Para [ Str \"y\" , SoftBreak , Str \"\\\\end{x}\" ] ]",
        ),
        (
            "- o\n  - a\n    \\begin{x}\ny\n\\end{x}",
            "[ BulletList [ [ Plain [ Str \"o\" ] , BulletList [ [ Para [ Str \"a\" ] , Para [ Str \"\\\\begin{x}\" ] ] ] ] ] , Para [ Str \"y\" , SoftBreak , Str \"\\\\end{x}\" ] ]",
        ),
        (
            "#+begin_quote\na\n\\begin{x}\ny\n#+end_quote\n\\end{x}",
            "[ BlockQuote [ Para [ Str \"a\" ] , Para [ Str \"\\\\begin{x}\" , SoftBreak , Str \"y\" ] ] , Para [ Str \"\\\\end{x}\" ] ]",
        ),
        (
            "a\n\\begin{equation}\ny",
            "[ Para [ Str \"a\" , SoftBreak , Str \"\\\\begin{equation}\" , SoftBreak , Str \"y\" ] ]",
        ),
    ])
}

#[test]
fn keywords_before_an_image_line_apply_only_when_the_image_is_the_whole_paragraph() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            "#+caption: c\n[[./i.png]]\nc",
            "[ RawBlock (Format \"org\") \"#+caption: c\" , Para [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) , SoftBreak , Str \"c\" ] ]",
        ),
        (
            "#+caption: c\n#+name: n\n[[./i.png]]\nc",
            "[ RawBlock (Format \"org\") \"#+caption: c\" , RawBlock (Format \"org\") \"#+name: n\" , Para [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) , SoftBreak , Str \"c\" ] ]",
        ),
        (
            "#+caption: c\n[[./i.png]]\n[[./j.png]]",
            "[ RawBlock (Format \"org\") \"#+caption: c\" , Para [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) , SoftBreak , Image ( \"\" , [] , [] ) [] ( \"./j.png\" , \"\" ) ] ]",
        ),
        (
            "#+caption: c\n[[./i.png]]\n\nc",
            "[ Figure ( \"\" , [] , [] ) (Caption Nothing [ Plain [ Str \"c\" ] ]) [ Plain [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) ] ] , Para [ Str \"c\" ] ]",
        ),
        (
            "#+caption: c\n[[./i.png]]\n- a",
            "[ Figure ( \"\" , [] , [] ) (Caption Nothing [ Plain [ Str \"c\" ] ]) [ Plain [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) ] ] , BulletList [ [ Plain [ Str \"a\" ] ] ] ]",
        ),
        (
            "- a\n  #+caption: c\n  [[./i.png]]\n  c",
            "[ BulletList [ [ Para [ Str \"a\" ] , RawBlock (Format \"org\") \"#+caption: c\" , Para [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) , SoftBreak , Str \"c\" ] ] ] ]",
        ),
        (
            "- a :: b\n\n  #+caption: c\n  [[./i.png]]\n  c",
            "[ DefinitionList [ ( [ Str \"a\" ] , [ [ Para [ Str \"b\" ] , RawBlock (Format \"org\") \"#+caption: c\" , Para [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) , SoftBreak , Str \"c\" ] ] ] ) ] ]",
        ),
        (
            "1. a\n   #+caption: c\n   [[./i.png]]\n- e :: f",
            "[ OrderedList ( 1 , DefaultStyle , DefaultDelim ) [ [ Para [ Str \"a\" ] , RawBlock (Format \"org\") \"#+caption: c\" , Para [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) ] ] ] , DefinitionList [ ( [ Str \"e\" ] , [ [ Plain [ Str \"f\" ] ] ] ) ] ]",
        ),
    ])
}

#[test]
fn a_captioned_image_needs_a_blank_line_or_the_end_after_it_in_its_block() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            "- a\n  #+caption: c\n  [[./i.png]]\n- e",
            "[ BulletList [ [ Para [ Str \"a\" ] , RawBlock (Format \"org\") \"#+caption: c\" , Para [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) ] ] , [ Para [ Str \"e\" ] ] ] ]",
        ),
        (
            "- a\n  #+caption: c\n  [[./i.png]]\nc",
            "[ BulletList [ [ Para [ Str \"a\" ] , RawBlock (Format \"org\") \"#+caption: c\" , Para [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) ] ] ] , Para [ Str \"c\" ] ]",
        ),
        (
            "- a\n  #+caption: c\n  [[./i.png]]\n\n- e",
            "[ BulletList [ [ Para [ Str \"a\" ] , Figure ( \"\" , [] , [] ) (Caption Nothing [ Plain [ Str \"c\" ] ]) [ Plain [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) ] ] ] , [ Para [ Str \"e\" ] ] ] ]",
        ),
        (
            "- a\n  #+caption: c\n  [[./i.png]]\n  - n\n- e",
            "[ BulletList [ [ Para [ Str \"a\" ] , Figure ( \"\" , [] , [] ) (Caption Nothing [ Plain [ Str \"c\" ] ]) [ Plain [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) ] ] , BulletList [ [ Plain [ Str \"n\" ] ] ] ] , [ Para [ Str \"e\" ] ] ] ]",
        ),
        (
            "- o\n  - a\n    #+caption: c\n    [[./i.png]]\n  - e",
            "[ BulletList [ [ Plain [ Str \"o\" ] , BulletList [ [ Para [ Str \"a\" ] , RawBlock (Format \"org\") \"#+caption: c\" , Para [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) ] ] , [ Para [ Str \"e\" ] ] ] ] ] ]",
        ),
        (
            "x\n- a\n  #+caption: c\n  [[./i.png]]\n- e",
            "[ Para [ Str \"x\" ] , BulletList [ [ Para [ Str \"a\" ] , RawBlock (Format \"org\") \"#+caption: c\" , Para [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) ] ] , [ Para [ Str \"e\" ] ] ] ]",
        ),
        (
            "#+caption: c\n[[./i.png]]\n- a",
            "[ Figure ( \"\" , [] , [] ) (Caption Nothing [ Plain [ Str \"c\" ] ]) [ Plain [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) ] ] , BulletList [ [ Plain [ Str \"a\" ] ] ] ]",
        ),
    ])
}

#[test]
fn a_drawer_line_ends_a_paragraph_also_without_its_end() -> Result<()> {
    assert_pandoc_blocks(&[
        ("a\n:d:", "[ Para [ Str \"a\" ] , Para [ Str \":d:\" ] ]"),
        (
            "a\n:end:",
            "[ Para [ Str \"a\" ] , Para [ Str \":end:\" ] ]",
        ),
        (
            "a\n:d:\nb",
            "[ Para [ Str \"a\" ] , Para [ Str \":d:\" , SoftBreak , Str \"b\" ] ]",
        ),
        ("a\n :d:", "[ Para [ Str \"a\" ] , Para [ Str \":d:\" ] ]"),
        (
            "a\n:d: x",
            "[ Para [ Str \"a\" , SoftBreak , Str \":d:\" , Space , Str \"x\" ] ]",
        ),
        (
            "- a\n  :d:\n  b",
            "[ BulletList [ [ Para [ Str \"a\" ] , Para [ Str \":d:\" , SoftBreak , Str \"b\" ] ] ] ]",
        ),
        (
            "#+caption: c\n[[./i.png]]\n:d:",
            "[ Figure ( \"\" , [] , [] ) (Caption Nothing [ Plain [ Str \"c\" ] ]) [ Plain [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) ] ] , Para [ Str \":d:\" ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] n\n#+caption: c\n[[./i.png]]\n[fn:2] m",
            "[ Para [ Str \"z\" , Note [ Para [ Str \"n\" ] , Figure ( \"\" , [] , [] ) (Caption Nothing [ Plain [ Str \"c\" ] ]) [ Plain [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) ] ] ] ] ]",
        ),
    ])
}

#[test]
fn a_block_on_the_line_of_a_footnote_label_keeps_the_definition_open() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            "z[fn:1]\n\n[fn:1] #+begin_quote\nq\n\n\nr\n#+end_quote\ns",
            "[ Para [ Str \"z\" , Note [ BlockQuote [ Para [ Str \"q\" ] , Para [ Str \"r\" ] ] , Para [ Str \"s\" ] ] ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] #+begin_quote\nq\n\n\nr\n#+end_quote",
            "[ Para [ Str \"z\" , Note [ BlockQuote [ Para [ Str \"q\" ] , Para [ Str \"r\" ] ] ] ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] #+begin_src c\nq\n\n\nr\n#+end_src\ns",
            "[ Para [ Str \"z\" , Note [ CodeBlock ( \"\" , [ \"c\" ] , [] ) \"q\\n\\n\\nr\\n\" , Para [ Str \"s\" ] ] ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] :d:\nx\n\n\ny\n:end:\ns",
            "[ Para [ Str \"z\" , Note [ Div ( \"\" , [ \"D\" , \"drawer\" ] , [] ) [ Para [ Str \"x\" ] , Para [ Str \"y\" ] ] , Para [ Str \"s\" ] ] ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] \\begin{x}\nq\n\n\nr\n\\end{x}\ns",
            "[ Para [ Str \"z\" , Note [ RawBlock (Format \"latex\") \"\\\\begin{x}\\nq\\n\\n\\nr\\n\\\\end{x}\\n\" , Para [ Str \"s\" ] ] ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] #+begin_quote\nq\n#+end_quote\n\ns",
            "[ Para [ Str \"z\" , Note [ BlockQuote [ Para [ Str \"q\" ] ] ] ] , Para [ Str \"s\" ] ]",
        ),
        (
            "z[fn:1]\n\n[fn:1] #+begin_quote\nq\n#+end_quote\n\n\ns",
            "[ Para [ Str \"z\" , Note [ BlockQuote [ Para [ Str \"q\" ] ] ] ] , Para [ Str \"s\" ] ]",
        ),
    ])
}

#[test]
fn a_table_that_starts_a_block_body_in_a_bullet_item_is_text() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            "- o\n  #+begin_quote\n  | x |\n  - m\n  #+end_quote",
            "[ BulletList [ [ Para [ Str \"o\" ] , BlockQuote [ Plain [ Str \"|\" , Space , Str \"x\" , Space , Str \"|\" ] , BulletList [ [ Plain [ Str \"m\" ] ] ] ] ] ] ]",
        ),
        (
            "- o\n  #+begin_quote\n  | x |\n  #+end_quote",
            "[ BulletList [ [ Para [ Str \"o\" ] , BlockQuote [ Para [ Str \"|\" , Space , Str \"x\" , Space , Str \"|\" ] ] ] ] ]",
        ),
        (
            "- o\n  #+begin_quote\n  | x |\n  | y |\n  #+end_quote",
            "[ BulletList [ [ Para [ Str \"o\" ] , BlockQuote [ Para [ Str \"|\" , Space , Str \"x\" , Space , Str \"|\" ] , Table ( \"\" , [] , [] ) (Caption Nothing []) [ ( AlignDefault , ColWidthDefault ) ] (TableHead ( \"\" , [] , [] ) []) [ TableBody ( \"\" , [] , [] ) (RowHeadColumns 0) [] [ Row ( \"\" , [] , [] ) [ Cell ( \"\" , [] , [] ) AlignDefault (RowSpan 1) (ColSpan 1) [ Plain [ Str \"y\" ] ] ] ] ] (TableFoot ( \"\" , [] , [] ) []) ] ] ] ]",
        ),
        (
            "- o\n  #+begin_quote\n  | x |\n  y\n  #+end_quote",
            "[ BulletList [ [ Para [ Str \"o\" ] , BlockQuote [ Para [ Str \"|\" , Space , Str \"x\" , Space , Str \"|\" , SoftBreak , Str \"y\" ] ] ] ] ]",
        ),
        (
            "- o\n  #+begin_center\n  | x |\n  - m\n  #+end_center",
            "[ BulletList [ [ Para [ Str \"o\" ] , Div ( \"\" , [ \"center\" ] , [] ) [ Plain [ Str \"|\" , Space , Str \"x\" , Space , Str \"|\" ] , BulletList [ [ Plain [ Str \"m\" ] ] ] ] ] ] ]",
        ),
        (
            "- o\n  :d:\n  | x |\n  - m\n  :end:",
            "[ BulletList [ [ Para [ Str \"o\" ] , Div ( \"\" , [ \"D\" , \"drawer\" ] , [] ) [ Plain [ Str \"|\" , Space , Str \"x\" , Space , Str \"|\" ] , BulletList [ [ Plain [ Str \"m\" ] ] ] ] ] ] ]",
        ),
        (
            "1. o\n   #+begin_quote\n   | x |\n   #+end_quote",
            "[ OrderedList ( 1 , DefaultStyle , DefaultDelim ) [ [ Para [ Str \"o\" ] , BlockQuote [ Para [ Str \"|\" , Space , Str \"x\" , Space , Str \"|\" ] ] ] ] ]",
        ),
        (
            "- o\n  #+begin_quote\n  +---+\n  | x |\n  +---+\n  #+end_quote",
            "[ BulletList [ [ Para [ Str \"o\" ] , BlockQuote [ Para [ Strikeout [ Str \"\\8212\" ] ] , Table ( \"\" , [] , [] ) (Caption Nothing []) [ ( AlignDefault , ColWidthDefault ) ] (TableHead ( \"\" , [] , [] ) []) [ TableBody ( \"\" , [] , [] ) (RowHeadColumns 0) [] [ Row ( \"\" , [] , [] ) [ Cell ( \"\" , [] , [] ) AlignDefault (RowSpan 1) (ColSpan 1) [ Plain [ Str \"x\" ] ] ] ] ] (TableFoot ( \"\" , [] , [] ) []) , Para [ Strikeout [ Str \"\\8212\" ] ] ] ] ] ]",
        ),
        (
            "- o\n  #+begin_quote\n  #+caption: c\n  | x |\n  #+end_quote",
            "[ BulletList [ [ Para [ Str \"o\" ] , BlockQuote [ RawBlock (Format \"org\") \"#+caption: c\" , Table ( \"\" , [] , [] ) (Caption Nothing []) [ ( AlignDefault , ColWidthDefault ) ] (TableHead ( \"\" , [] , [] ) []) [ TableBody ( \"\" , [] , [] ) (RowHeadColumns 0) [] [ Row ( \"\" , [] , [] ) [ Cell ( \"\" , [] , [] ) AlignDefault (RowSpan 1) (ColSpan 1) [ Plain [ Str \"x\" ] ] ] ] ] (TableFoot ( \"\" , [] , [] ) []) ] ] ] ]",
        ),
        (
            "- o\n  #+begin_quote\n\n  | x |\n  #+end_quote",
            "[ BulletList [ [ Para [ Str \"o\" ] , BlockQuote [ Table ( \"\" , [] , [] ) (Caption Nothing []) [ ( AlignDefault , ColWidthDefault ) ] (TableHead ( \"\" , [] , [] ) []) [ TableBody ( \"\" , [] , [] ) (RowHeadColumns 0) [] [ Row ( \"\" , [] , [] ) [ Cell ( \"\" , [] , [] ) AlignDefault (RowSpan 1) (ColSpan 1) [ Plain [ Str \"x\" ] ] ] ] ] (TableFoot ( \"\" , [] , [] ) []) ] ] ] ]",
        ),
        (
            "- o\n  #+begin_quote\n  y\n  | x |\n  #+end_quote",
            "[ BulletList [ [ Para [ Str \"o\" ] , BlockQuote [ Para [ Str \"y\" ] , Table ( \"\" , [] , [] ) (Caption Nothing []) [ ( AlignDefault , ColWidthDefault ) ] (TableHead ( \"\" , [] , [] ) []) [ TableBody ( \"\" , [] , [] ) (RowHeadColumns 0) [] [ Row ( \"\" , [] , [] ) [ Cell ( \"\" , [] , [] ) AlignDefault (RowSpan 1) (ColSpan 1) [ Plain [ Str \"x\" ] ] ] ] ] (TableFoot ( \"\" , [] , [] ) []) ] ] ] ]",
        ),
        (
            "- o :: p\n  #+begin_quote\n  | x |\n  #+end_quote",
            "[ DefinitionList [ ( [ Str \"o\" ] , [ [ Para [ Str \"p\" ] , BlockQuote [ Table ( \"\" , [] , [] ) (Caption Nothing []) [ ( AlignDefault , ColWidthDefault ) ] (TableHead ( \"\" , [] , [] ) []) [ TableBody ( \"\" , [] , [] ) (RowHeadColumns 0) [] [ Row ( \"\" , [] , [] ) [ Cell ( \"\" , [] , [] ) AlignDefault (RowSpan 1) (ColSpan 1) [ Plain [ Str \"x\" ] ] ] ] ] (TableFoot ( \"\" , [] , [] ) []) ] ] ] ) ] ]",
        ),
        (
            "#+begin_quote\n| x |\n#+end_quote",
            "[ BlockQuote [ Table ( \"\" , [] , [] ) (Caption Nothing []) [ ( AlignDefault , ColWidthDefault ) ] (TableHead ( \"\" , [] , [] ) []) [ TableBody ( \"\" , [] , [] ) (RowHeadColumns 0) [] [ Row ( \"\" , [] , [] ) [ Cell ( \"\" , [] , [] ) AlignDefault (RowSpan 1) (ColSpan 1) [ Plain [ Str \"x\" ] ] ] ] ] (TableFoot ( \"\" , [] , [] ) []) ] ]",
        ),
    ])
}

#[test]
fn a_results_line_in_a_block_in_a_list_item_keeps_its_result() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            "- o\n  #+begin_quote\n  #+begin_src c :exports both\n  s\n  #+end_src\n  #+RESULTS:\n  t\n  - m\n  #+end_quote",
            "[ BulletList [ [ Para [ Str \"o\" ] , BlockQuote [ CodeBlock ( \"\" , [ \"c\" ] , [ ( \"exports\" , \"both\" ) ] ) \"s\\n\" , Plain [ Str \"t\" ] , BulletList [ [ Plain [ Str \"m\" ] ] ] ] ] ] ]",
        ),
        (
            "- o\n  #+begin_quote\n  #+begin_src c :exports both\n  s\n  #+end_src\n  #+RESULTS:\n  t\n  #+end_quote",
            "[ BulletList [ [ Para [ Str \"o\" ] , BlockQuote [ CodeBlock ( \"\" , [ \"c\" ] , [ ( \"exports\" , \"both\" ) ] ) \"s\\n\" , Para [ Str \"t\" ] ] ] ] ]",
        ),
        (
            "- o\n  #+begin_quote\n  #+begin_src c :exports both\n  s\n  #+end_src\n  #+RESULTS:\n  : r\n  - m\n  #+end_quote",
            "[ BulletList [ [ Para [ Str \"o\" ] , BlockQuote [ CodeBlock ( \"\" , [ \"c\" ] , [ ( \"exports\" , \"both\" ) ] ) \"s\\n\" , CodeBlock ( \"\" , [] , [] ) \"r\\n\" , BulletList [ [ Plain [ Str \"m\" ] ] ] ] ] ] ]",
        ),
        (
            "- o\n  #+begin_quote\n  #+begin_src c :exports both\n  s\n  #+end_src\n  #+RESULTS:\n  #+end_quote",
            "[ BulletList [ [ Para [ Str \"o\" ] , BlockQuote [ CodeBlock ( \"\" , [ \"c\" ] , [ ( \"exports\" , \"both\" ) ] ) \"s\\n\" ] ] ] ]",
        ),
        (
            "- o\n  #+begin_src c :exports both\n  s\n  #+end_src\n  #+RESULTS:\n  t\n  - m",
            "[ BulletList [ [ Para [ Str \"o\" ] , CodeBlock ( \"\" , [ \"c\" ] , [ ( \"exports\" , \"both\" ) ] ) \"s\\n\" , RawBlock (Format \"org\") \"#+RESULTS:\" , Para [ Str \"t\" ] , BulletList [ [ Plain [ Str \"m\" ] ] ] ] ] ]",
        ),
    ])
}

#[test]
fn the_name_of_an_image_paragraph_is_also_its_title() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            "#+name: n\n[[./i.png]]",
            "[ Para [ Image ( \"n\" , [] , [] ) [] ( \"./i.png\" , \"n\" ) ] ]",
        ),
        (
            "#+name: n\n#+attr_html: :width 5\n[[./i.png]]",
            "[ Para [ Image ( \"n\" , [] , [ ( \"width\" , \"5\" ) ] ) [] ( \"./i.png\" , \"n\" ) ] ]",
        ),
        (
            "#+name: n\n[[./i.png]]\n- a",
            "[ Para [ Image ( \"n\" , [] , [] ) [] ( \"./i.png\" , \"n\" ) ] , BulletList [ [ Plain [ Str \"a\" ] ] ] ]",
        ),
        (
            "#+attr_html: :width 5\n[[./i.png]]",
            "[ Para [ Image ( \"\" , [] , [ ( \"width\" , \"5\" ) ] ) [] ( \"./i.png\" , \"\" ) ] ]",
        ),
        (
            "#+name: n\n#+caption: c\n[[./i.png]]",
            "[ Figure ( \"n\" , [] , [] ) (Caption Nothing [ Plain [ Str \"c\" ] ]) [ Plain [ Image ( \"\" , [] , [] ) [] ( \"./i.png\" , \"\" ) ] ] ]",
        ),
    ])
}

#[test]
fn a_drawer_may_have_an_empty_name() -> Result<()> {
    assert_pandoc_blocks(&[
        ("a\n::", "[ Para [ Str \"a\" ] , Para [ Str \"::\" ] ]"),
        (
            "a\n::\nb",
            "[ Para [ Str \"a\" ] , Para [ Str \"::\" , SoftBreak , Str \"b\" ] ]",
        ),
        (
            "::\nx\n:end:",
            "[ Div ( \"\" , [ \"\" , \"drawer\" ] , [] ) [ Para [ Str \"x\" ] ] ]",
        ),
        (
            "a\n::\nx\n:end:",
            "[ Para [ Str \"a\" ] , Div ( \"\" , [ \"\" , \"drawer\" ] , [] ) [ Para [ Str \"x\" ] ] ]",
        ),
        (
            "- a\n  ::",
            "[ BulletList [ [ Para [ Str \"a\" ] , Para [ Str \"::\" ] ] ] ]",
        ),
        (
            "- a\n  ::\n  x\n  :end:",
            "[ BulletList [ [ Para [ Str \"a\" ] , Div ( \"\" , [ \"\" , \"drawer\" ] , [] ) [ Para [ Str \"x\" ] ] ] ] ]",
        ),
        ("a\n:::", "[ Para [ Str \"a\" , SoftBreak , Str \":::\" ] ]"),
        (
            "a\n::\n\nz",
            "[ Para [ Str \"a\" ] , Para [ Str \"::\" ] , Para [ Str \"z\" ] ]",
        ),
    ])
}

#[test]
fn a_drawer_line_named_end_opens_a_drawer_that_the_next_end_line_closes() -> Result<()> {
    let end_drawer = "Div ( \"\" , [ \"END\" , \"drawer\" ] , [] )";
    assert_pandoc_blocks(&[
        (
            ":END:\nx\n:END:",
            &format!("[ {end_drawer} [ Para [ Str \"x\" ] ] ]"),
        ),
        (":END:\n:END:", &format!("[ {end_drawer} [] ]")),
        (
            ":END:\nx\n:END:\ny\n:END:",
            &format!(
                "[ {end_drawer} [ Para [ Str \"x\" ] ] , Para [ Str \"y\" ] , Para [ Str \":END:\" ] ]"
            ),
        ),
        (
            "a\n:END:\nx\n:END:",
            &format!("[ Para [ Str \"a\" ] , {end_drawer} [ Para [ Str \"x\" ] ] ]"),
        ),
        (
            "- a\n  :END:\n  x\n  :END:",
            &format!(
                "[ BulletList [ [ Para [ Str \"a\" ] , {end_drawer} [ Para [ Str \"x\" ] ] ] ] ]"
            ),
        ),
        (
            ":END:\nx",
            "[ Para [ Str \":END:\" , SoftBreak , Str \"x\" ] ]",
        ),
    ])
}

#[test]
fn a_drawer_name_is_any_text_without_a_space_or_a_colon() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            ":a.b:\nx\n:END:",
            "[ Div ( \"\" , [ \"A.B\" , \"drawer\" ] , [] ) [ Para [ Str \"x\" ] ] ]",
        ),
        (
            ":a!b:\nx\n:end:",
            "[ Div ( \"\" , [ \"A!B\" , \"drawer\" ] , [] ) [ Para [ Str \"x\" ] ] ]",
        ),
        (
            ":a b:\nx\n:END:",
            "[ Para [ Str \":a\" , Space , Str \"b:\" , SoftBreak , Str \"x\" ] , Para [ Str \":END:\" ] ]",
        ),
        (
            ":a:b:\nx\n:END:",
            "[ Para [ Str \":a:b:\" , SoftBreak , Str \"x\" ] , Para [ Str \":END:\" ] ]",
        ),
    ])
}

#[test]
fn a_drawer_runs_past_a_headline_to_its_end_line() -> Result<()> {
    assert_pandoc_blocks(&[
        (
            ":foo:\nx\n* H\ny\n:END:\nz",
            "[ Div ( \"\" , [ \"FOO\" , \"drawer\" ] , [] ) [ Para [ Str \"x\" ] ] , Para [ Str \"z\" ] ]",
        ),
        (
            "* A\n:foo:\n* H\n:END:",
            "[ Header 1 ( \"a\" , [] , [] ) [ Str \"A\" ] , Div ( \"\" , [ \"FOO\" , \"drawer\" ] , [] ) [] ]",
        ),
        (
            ":foo:\nx\n* H",
            "[ Para [ Str \":foo:\" , SoftBreak , Str \"x\" ] , Header 1 ( \"h\" , [] , [] ) [ Str \"H\" ] ]",
        ),
    ])
}

#[test]
fn a_logbook_drawer_is_hidden_unless_the_drawer_option_names_it() -> Result<()> {
    let logbook = "[ Div ( \"\" , [ \"LOGBOOK\" , \"drawer\" ] , [] ) [ Para [ Str \"x\" ] ] ]";
    assert_pandoc_blocks(&[
        (":LOGBOOK:\nx\n:END:", "[]"),
        (
            "* H\n:logbook:\nx\n:end:",
            "[ Header 1 ( \"h\" , [] , [] ) [ Str \"H\" ] ]",
        ),
        ("#+options: d:t\n:LOGBOOK:\nx\n:END:", logbook),
        ("#+options: d:(not \"FOO\")\n:LOGBOOK:\nx\n:END:", logbook),
    ])
}

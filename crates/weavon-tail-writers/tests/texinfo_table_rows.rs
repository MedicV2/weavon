//! Checks the `@headitem` row and the blank lines of blocks in table cells
//! that the Texinfo writer writes, as Pandoc does.

use weavon_core::{Context, WriterOptions};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn write(blocks: &str) -> TestResult<String> {
    let json = format!(r#"{{"pandoc-api-version":[1,23,1,2],"meta":{{}},"blocks":[{blocks}]}}"#);
    let doc = weavon_ast::json::from_json(&json)?;
    let writer = weavon_tail_writers::writer("texinfo").ok_or("Missing writer.")?;
    let output = writer.write(&doc, &WriterOptions::default(), &mut Context::pure())?;
    let mut text = String::from_utf8(output.into_bytes())?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

fn plain(text: &str) -> String {
    format!(r#"{{"t":"Plain","c":[{{"t":"Str","c":"{text}"}}]}}"#)
}

fn row(cells: &[&str]) -> String {
    let cells: Vec<_> = cells
        .iter()
        .map(|blocks| format!(r#"[["",[],[]],{{"t":"AlignDefault"}},1,1,[{blocks}]]"#))
        .collect();
    format!(r#"[["",[],[]],[{}]]"#, cells.join(","))
}

type JsonCells<'a> = &'a [&'a str];

fn table(
    columns: usize,
    head: &[JsonCells],
    body_head: &[JsonCells],
    body: &[JsonCells],
) -> String {
    let rows = |rows: &[JsonCells]| {
        rows.iter()
            .map(|cells| row(cells))
            .collect::<Vec<_>>()
            .join(",")
    };
    let specs = vec![r#"[{"t":"AlignDefault"},{"t":"ColWidthDefault"}]"#; columns].join(",");
    format!(
        r#"{{"t":"Table","c":[["",[],[]],[null,[]],[{specs}],[["",[],[]],[{}]],[[["",[],[]],0,[{}],[{}]]],[["",[],[]],[]]]}}"#,
        rows(head),
        rows(body_head),
        rows(body),
    )
}

const TOP: &str = "@node Top\n@top Top\n\n";

#[test]
fn only_a_first_head_row_with_content_is_a_headitem_like_pandoc() -> TestResult {
    let (x, y, z) = (plain("x"), plain("y"), plain("z"));
    let cases = [
        (
            table(2, &[&["", ""]], &[], &[&[&x, &y]]),
            "@multitable {x} {y} \n@item \nx\n @tab y\n@end multitable\n",
        ),
        (
            table(2, &[&[]], &[], &[&[&x, &y]]),
            "@multitable {x} {y} \n@item \nx\n @tab y\n@end multitable\n",
        ),
        (
            table(2, &[&["", ""]], &[], &[]),
            "@multitable {} {} \n@end multitable\n",
        ),
        (
            table(2, &[&["", ""], &[&x, &y]], &[], &[&[&y, &z]]),
            "@multitable {y} {z} \n@item \nx\n @tab y\n@item \ny\n @tab z\n@end multitable\n",
        ),
        (
            table(2, &[&[&x, &y], &[&y, &z]], &[], &[&[&z, &x]]),
            "@multitable {z} {x} \n@headitem \nx\n @tab y\n@item \ny\n @tab z\n@item \nz\n @tab x\n@end multitable\n",
        ),
        (
            table(2, &[], &[&[&y, &z]], &[&[&x, &y]]),
            "@multitable {x} {y} \n@item \ny\n @tab z\n@item \nx\n @tab y\n@end multitable\n",
        ),
        (
            table(2, &[&[r#"{"t":"Plain","c":[]}"#, ""]], &[], &[&[&x, &y]]),
            "@multitable {x} {y} \n@headitem \n@item \nx\n @tab y\n@end multitable\n",
        ),
    ];
    for (blocks, expected) in cases {
        assert_eq!(write(&blocks)?, format!("{TOP}{expected}"), "{blocks}");
    }
    Ok(())
}

#[test]
fn a_cell_keeps_the_blank_line_after_a_nested_table_or_list_like_pandoc() -> TestResult {
    let (x, y, z) = (plain("x"), plain("y"), plain("z"));
    let inner = table(1, &[], &[], &[&[&x]]);
    let bullet = format!(r#"{{"t":"BulletList","c":[[{}]]}}"#, plain("a"));
    let code = r#"{"t":"CodeBlock","c":[["",[],[]],"c"]}"#;
    let end = r#"{"t":"Para","c":[{"t":"Str","c":"end"}]}"#;
    let nested = "@multitable {x} \n@item \nx\n@end multitable\n";
    let cases = [
        (
            format!("{},{end}", table(2, &[], &[], &[&[&inner, &z]])),
            format!("@multitable {{{nested}}} {{z}} \n@item \n{nested}\n @tab z\n@end multitable\n\nend\n"),
        ),
        (
            format!("{},{end}", table(2, &[], &[], &[&[&z, &inner]])),
            format!("@multitable {{z}} {{{nested}}} \n@item \nz\n @tab {nested}\n@end multitable\n\nend\n"),
        ),
        (
            table(1, &[], &[], &[&[&inner]]),
            format!("@multitable {{{nested}}} \n@item \n{nested}\n@end multitable\n"),
        ),
        (
            format!("{},{end}", table(2, &[], &[], &[&[&bullet, &z]])),
            "@multitable {@itemize\n@item\na\n@end itemize\n} {z} \n@item \n@itemize\n@item\na\n@end itemize\n\n @tab z\n@end multitable\n\nend\n".to_owned(),
        ),
        (
            table(2, &[&[code, &z]], &[], &[&[&x, &y]]),
            "@multitable {@verbatim\nc\n@end verbatim\n} {y} \n@headitem \n\n@verbatim\nc\n@end verbatim\n\n @tab z\n@item \nx\n @tab y\n@end multitable\n".to_owned(),
        ),
    ];
    for (blocks, expected) in cases {
        assert_eq!(write(&blocks)?, format!("{TOP}{expected}"), "{blocks}");
    }
    Ok(())
}

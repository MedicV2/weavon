use super::super::scan::scan_part;
use super::*;

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

struct Output<'a> {
    part: &'a [u8],
    bytes: Vec<u8>,
}

impl Sink for Output<'_> {
    fn copy(&mut self, range: Range<usize>) -> Result<(), DocxEditError> {
        self.bytes
            .extend_from_slice(self.part.get(range).unwrap_or_default());
        Ok(())
    }

    fn push(&mut self, bytes: &[u8]) -> Result<(), DocxEditError> {
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }

    fn check_fits(&self, _: usize) -> Result<(), DocxEditError> {
        Ok(())
    }
}

fn paragraphs(part: &str) -> Vec<Range<usize>> {
    scan_part(part.as_bytes())
        .unwrap()
        .paragraphs()
        .map(|node| node.range.clone())
        .collect()
}

fn read(part: &str) -> Runs {
    let ranges = paragraphs(part);
    let group = groups(&ranges).into_iter().next().unwrap();
    Runs::read(
        part.as_bytes(),
        "part.xml",
        &scan_part(part.as_bytes()).unwrap(),
        &group,
    )
    .unwrap()
}

fn group_ranges(ranges: &[Range<usize>]) -> Vec<Range<usize>> {
    groups(ranges)
        .into_iter()
        .map(|group| group.paragraphs)
        .collect()
}

fn replace(part: &str, at: usize, old: &str, new: &str) -> String {
    let runs = read(part);
    let cuts: Vec<_> = runs
        .text(at)
        .match_indices(old)
        .map(|(start, _)| runs.cut(at, start..start + old.len(), new).unwrap())
        .collect();
    let cuts = Cuts::from(cuts);
    let mut output = Output {
        part: part.as_bytes(),
        bytes: Vec::new(),
    };
    runs.write(part.as_bytes(), &cuts, &mut output).unwrap();
    let written = String::from_utf8(output.bytes).unwrap();
    let after = read(&written);
    let texts: Vec<_> = (0..paragraphs(&written).len())
        .map(|at| after.text(at).to_owned())
        .collect();
    assert_eq!(texts, runs.edited_texts(&cuts), "{written}");
    written
}

#[test]
fn a_paragraph_owns_the_text_around_a_text_box_and_not_the_text_in_it() {
    let part = format!(
        concat!(
            r#"<w:p xmlns:w="{}"><w:r><w:t>Before</w:t></w:r>"#,
            "<w:r><w:pict><w:txbxContent><w:p><w:r><w:t>Inner</w:t></w:r></w:p>",
            "<w:p/></w:txbxContent></w:pict></w:r><w:r><w:t>After</w:t></w:r></w:p>",
        ),
        W
    );
    let runs = read(&part);
    assert_eq!(
        [runs.text(0), runs.text(1), runs.text(2)],
        ["Before\nAfter", "Inner", ""]
    );
    let segments: Vec<_> = runs.segments(0).collect();
    assert_eq!(segments, [0..6, 7..12]);
    assert!(runs.position(0, 7) > runs.position(1, 0));
    assert!(runs.cut(0, 4..9, "").is_none());
    assert_eq!(group_ranges(&paragraphs(&part)), vec![0..3]);
    let written = replace(&part, 0, "After", "Later");
    assert!(written.contains("<w:t>Inner</w:t>"), "{written}");
    assert!(written.contains("<w:t>Later</w:t>"), "{written}");
}

#[test]
fn groups_split_at_each_outermost_paragraph() {
    assert_eq!(
        group_ranges(&[0..10, 2..5, 5..8, 10..12, 12..20, 13..14]),
        [0..3, 3..4, 4..6]
    );
}

#[test]
fn a_run_with_a_field_character_or_a_page_break_stays() {
    let field = format!(
        r#"<w:p xmlns:w="{W}"><w:r><w:fldChar w:fldCharType="begin"/><w:t>x</w:t></w:r></w:p>"#
    );
    assert_eq!(
        replace(&field, 0, "x", ""),
        format!(r#"<w:p xmlns:w="{W}"><w:r><w:fldChar w:fldCharType="begin"/></w:r></w:p>"#)
    );
    let page = format!(r#"<w:p xmlns:w="{W}"><w:r><w:t>x</w:t><w:br w:type="page"/></w:r></w:p>"#);
    assert_eq!(
        replace(&page, 0, "x", ""),
        format!(r#"<w:p xmlns:w="{W}"><w:r><w:br w:type="page"/></w:r></w:p>"#)
    );
    let plain =
        format!(r#"<w:p xmlns:w="{W}"><w:r><w:rPr><w:b/></w:rPr><w:t>x</w:t><w:br/></w:r></w:p>"#);
    assert_eq!(
        replace(&plain, 0, "x\n", ""),
        format!(r#"<w:p xmlns:w="{W}"></w:p>"#)
    );
}

#[test]
fn new_text_keeps_spaces_and_references_and_splits_at_tabs_and_breaks() {
    let part =
        format!(r#"<w:p xmlns:w="{W}"><w:r><w:t xml:space="default">a&#13;b</w:t></w:r></w:p>"#);
    assert_eq!(
        replace(&part, 0, "b", " c\td\ne "),
        format!(
            concat!(
                r#"<w:p xmlns:w="{}"><w:r><w:t xml:space="default">a&#13; c</w:t><w:tab/>"#,
                r#"<w:t xml:space="default">d</w:t><w:br/><w:t xml:space="preserve">e </w:t></w:r></w:p>"#
            ),
            W
        )
    );
    let tab = format!(r#"<w:p xmlns:w="{W}" xmlns:x="{W}"><x:r><x:tab/></x:r></w:p>"#);
    assert_eq!(
        replace(&tab, 0, "\t", " <&> "),
        format!(
            r#"<w:p xmlns:w="{W}" xmlns:x="{W}"><x:r><x:t xml:space="preserve"> &lt;&amp;&gt; </x:t></x:r></w:p>"#
        )
    );
}

struct Limited {
    left: usize,
    pushes: Vec<usize>,
    bytes: Vec<u8>,
}

impl Limited {
    fn new(left: usize) -> Self {
        Limited {
            left,
            pushes: Vec::new(),
            bytes: Vec::new(),
        }
    }
}

impl Sink for Limited {
    fn copy(&mut self, _: Range<usize>) -> Result<(), DocxEditError> {
        Ok(())
    }

    fn push(&mut self, bytes: &[u8]) -> Result<(), DocxEditError> {
        self.pushes.push(bytes.len());
        self.left = self
            .left
            .checked_sub(bytes.len())
            .ok_or_else(|| DocxEditError::verify(None, "the sink is full"))?;
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }

    fn check_fits(&self, len: usize) -> Result<(), DocxEditError> {
        if len <= self.left {
            Ok(())
        } else {
            Err(DocxEditError::verify(None, "the sink is full"))
        }
    }
}

#[test]
fn escaped_text_reaches_the_sink_in_bounded_pieces() {
    const MAX_PUSH: usize = 32 << 10;
    let mut sink = Limited::new(usize::MAX);
    let text = format!("{}\r{}", "&".repeat(10_000), "é".repeat(10_000));
    push_escaped(&mut sink, &text).unwrap();
    assert_eq!(
        String::from_utf8(sink.bytes).unwrap(),
        format!("{}&#13;{}", "&amp;".repeat(10_000), "é".repeat(10_000))
    );
    assert!(
        sink.pushes.iter().all(|&len| len <= MAX_PUSH),
        "{:?}",
        sink.pushes
    );
    let mut full = Limited::new(1_024);
    assert!(push_escaped(&mut full, &"&".repeat(1_000_000)).is_err());
    assert!(
        matches!(full.pushes.as_slice(), [len] if *len <= MAX_PUSH),
        "{:?}",
        full.pushes
    );
}

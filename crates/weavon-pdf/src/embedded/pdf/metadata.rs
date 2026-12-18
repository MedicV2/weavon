use super::*;

/// Returns a language tag with only letters, digits and hyphens, or `en`
/// for an empty tag.
pub(super) fn language_tag(lang: &str) -> String {
    let tag: String = lang
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(35)
        .collect();
    let tag = tag.trim_matches('-');
    if tag.is_empty() {
        "en".to_owned()
    } else {
        tag.to_owned()
    }
}

/// Escapes text for XML. Characters that XML 1.0 does not allow are
/// left out: control characters other than tab and line feed, and the
/// noncharacters U+FFFE and U+FFFF.
pub(super) fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if c.is_control() && !matches!(c, '\t' | '\n') => {}
            '\u{FFFE}' | '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
    out
}

/// Returns the XMP metadata packet. The date is the date of the
/// information dictionary, so both agree.
pub(super) fn xmp(info: &DocInfo, lang: &str, seconds: i64, profile: Profile) -> String {
    let (year, month, day, in_day) = date_parts(seconds);
    let date = format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        in_day / 3600,
        in_day % 3600 / 60,
        in_day % 60
    );
    let mut out = String::from(
        "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
         <rdf:Description rdf:about=\"\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
         xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" \
         xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\" \
         xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\" \
         xmlns:pdfuaid=\"http://www.aiim.org/pdfua/ns/id/\">\n\
         <dc:format>application/pdf</dc:format>\n",
    );
    if let Some(title) = &info.title {
        let _ = writeln!(
            out,
            "<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title>",
            xml_escape(title)
        );
    }
    if !info.authors.is_empty() {
        // One entry that equals the `/Author` entry, as PDF/A requires.
        let _ = writeln!(
            out,
            "<dc:creator><rdf:Seq><rdf:li>{}</rdf:li></rdf:Seq></dc:creator>",
            xml_escape(&info.authors.join(", "))
        );
    }
    let _ = write!(
        out,
        "<dc:language><rdf:Bag><rdf:li>{lang}</rdf:li></rdf:Bag></dc:language>\n\
         <xmp:CreateDate>{date}</xmp:CreateDate>\n\
         <xmp:ModifyDate>{date}</xmp:ModifyDate>\n\
         <xmp:MetadataDate>{date}</xmp:MetadataDate>\n\
         <xmp:CreatorTool>Weavon</xmp:CreatorTool>\n\
         <pdf:Producer>Weavon Embedded PDF Engine</pdf:Producer>\n"
    );
    if let Some(level) = profile.archive {
        let _ = writeln!(
            out,
            "<pdfaid:part>2</pdfaid:part>\n<pdfaid:conformance>{level}</pdfaid:conformance>"
        );
    }
    if profile.ua {
        out.push_str("<pdfuaid:part>1</pdfuaid:part>\n");
    }
    out.push_str("</rdf:Description>\n");
    if profile.archive.is_some() && profile.ua {
        // PDF/A-2 needs an extension schema for each property outside the
        // XMP specification, such as `pdfuaid:part`.
        out.push_str(crate::cold_tables::text(
            crate::cold_tables::PDFUA_EXTENSION,
        ));
    }
    out.push_str("</rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"r\"?>");
    out
}

/// A number with up to six decimals, for matrix entries.
pub(super) struct Real(pub(super) f64);

impl fmt::Display for Real {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = if self.0.is_finite() {
            self.0.clamp(-1e9, 1e9)
        } else {
            0.0
        };
        let text = format!("{value:.6}");
        let text = text.trim_end_matches('0').trim_end_matches('.');
        f.write_str(if text == "-0" || text.is_empty() {
            "0"
        } else {
            text
        })
    }
}

/// Writes the outline tree. Each heading is the child of the nearest
/// earlier heading with a lower level.
pub(super) fn write_outlines(
    file: &mut PdfFile,
    root: u32,
    ids: &[u32],
    outlines: &[Outline],
    dest: &dyn Fn(usize, f64, f64) -> String,
    context: &Context,
) -> Result<()> {
    let count = outlines.len();
    let mut parent: Vec<Option<usize>> = vec![None; count];
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut top: Vec<usize> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    let id_of = |idx: usize| ids.get(idx).copied().unwrap_or(0);
    for (index, outline) in outlines.iter().enumerate() {
        while stack
            .last()
            .is_some_and(|&open| outlines.get(open).is_some_and(|o| o.level >= outline.level))
        {
            stack.pop();
        }
        match stack.last() {
            Some(&open) => {
                if let Some(slot) = parent.get_mut(index) {
                    *slot = Some(open);
                }
                if let Some(list) = children.get_mut(open) {
                    list.push(index);
                }
            }
            None => top.push(index),
        }
        stack.push(index);
    }
    // Each item comes after its descendants in walk order, so one reverse
    // pass gives the descendant counts.
    let mut descendants = vec![0usize; count];
    for index in (0..count).rev() {
        if let Some(open) = parent.get(index).copied().flatten() {
            let add = descendants.get(index).copied().unwrap_or(0) + 1;
            if let Some(slot) = descendants.get_mut(open) {
                *slot += add;
            }
        }
    }
    let mut prev: Vec<Option<usize>> = vec![None; count];
    let mut next: Vec<Option<usize>> = vec![None; count];
    for list in children.iter().chain(std::iter::once(&top)) {
        for pair in list.windows(2) {
            if let [a, b] = *pair {
                if let Some(slot) = next.get_mut(a) {
                    *slot = Some(b);
                }
                if let Some(slot) = prev.get_mut(b) {
                    *slot = Some(a);
                }
            }
        }
    }
    for (index, outline) in outlines.iter().enumerate() {
        if index.is_multiple_of(4096) {
            context.check_deadline()?;
        }
        let mut body = weavon_ast::join_text!(
            "<< /Title ",
            text_string(&outline.title),
            " /Parent ",
            parent.get(index).copied().flatten().map_or(root, id_of),
            " 0 R"
        );
        if let Some(before) = prev.get(index).copied().flatten() {
            let _ = write!(body, " /Prev {} 0 R", id_of(before));
        }
        if let Some(after) = next.get(index).copied().flatten() {
            let _ = write!(body, " /Next {} 0 R", id_of(after));
        }
        if let Some(ch) = children.get(index)
            && let (Some(&first), Some(&last)) = (ch.first(), ch.last())
        {
            let _ = write!(
                body,
                " /First {} 0 R /Last {} 0 R /Count {}",
                id_of(first),
                id_of(last),
                descendants.get(index).copied().unwrap_or(0)
            );
        }
        let _ = write!(
            body,
            " /Dest {} >>",
            dest(outline.page, outline.x, outline.y)
        );
        file.object(id_of(index), &body)?;
    }
    let first = top.first().map_or(0, |&index| id_of(index));
    let last = top.last().map_or(0, |&index| id_of(index));
    file.object_fmt(
        root,
        format_args!("<< /Type /Outlines /First {first} 0 R /Last {last} 0 R /Count {count} >>"),
    )
}

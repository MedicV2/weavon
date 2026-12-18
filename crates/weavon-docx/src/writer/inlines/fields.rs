use super::*;

impl Renderer<'_> {
    /// Returns the instruction of a live Zotero citation field for a `Cite`.
    /// The `citationID` is the same for the same document, so that the
    /// output does not change from one run to the next.
    pub(super) fn citation_instruction(
        &mut self,
        citations: &[Citation],
        children: &[Inline],
    ) -> Result<String> {
        let texts: Vec<_> = citations
            .iter()
            .map(|citation| csl::CitationText {
                citation,
                prefix: stringify(&citation.prefix).into_string(),
                suffix: stringify(&citation.suffix).into_string(),
            })
            .collect();
        let display = stringify(children);
        self.citation_count += 1;
        let mut seed = self.citation_count.to_string();
        for citation in citations {
            seed.push('\n');
            seed.push_str(&citation.id);
        }
        let hash = weavon_archive::media::sha1_hex(seed.as_bytes());
        let citation_id = hash.get(..8).unwrap_or(&hash);
        csl::encode(
            citation_id,
            &texts,
            &display,
            &self.citation_items,
            self.budget.remaining().min(csl::MAX_INSTRUCTION_BYTES),
        )
        .ok_or_else(size_error)
    }

    /// Returns the live `REF` field of an internal link, with live fields
    /// on: a link to a numbered figure or table gives a field that shows
    /// the caption label (`Figure 1`), a link to a bookmarked equation
    /// gives a field to that bookmark, and a link to a heading with the
    /// heading text gives a `REF <bookmark> \h` field while a numbered
    /// section reference gives a `REF <bookmark> \r \h` field so Word `F9`
    /// refresh produces the section number instead of the full heading text.
    pub(super) fn cross_reference(&self, target: &Target, children: &[Inline]) -> Option<String> {
        if !self.live_citations {
            return None;
        }
        let id = target.url.strip_prefix('#')?;
        let (bookmark, section_number) = match self
            .cross_refs
            .iter()
            .find(|(k, _)| k == id)
            .map(|(_, v)| v)?
        {
            CrossRef::Caption => (self.bookmark_target(self.caption_bookmarks.get(id)?), false),
            CrossRef::Bookmark => (self.bookmark_target(id), false),
            CrossRef::Heading {
                text,
                number,
                raw_number,
            } => {
                let display = stringify(children);
                if *text == display {
                    (self.bookmark_target(id), false)
                } else if number
                    .as_deref()
                    .is_some_and(|num| is_section_ref(&display, num))
                    || raw_number
                        .as_deref()
                        .is_some_and(|num| is_section_ref(&display, num))
                {
                    (self.bookmark_target(id), true)
                } else {
                    return None;
                }
            }
        };
        let switches = if section_number { " \\r \\h" } else { " \\h" };
        Some(weavon_data::concat3("REF ", &bookmark, switches))
    }

    /// Returns `instruction` with the bookmark of a `REF` or `PAGEREF`
    /// field as the writer names it, so that the field and its target stay
    /// together when the writer gives the target a new name. A bookmark
    /// name in quotes, as in `REF "_Ref1" \h`, loses the quotes.
    pub(super) fn retarget(&self, instruction: &str) -> String {
        let Some((command, name, after)) = ref_target(instruction) else {
            return instruction.to_owned();
        };
        let mut out = weavon_data::concat3(command, " ", &(self.bookmark_target(name)));
        for word in after.split_whitespace() {
            out.push(' ');
            out.push_str(word);
        }
        out
    }

    pub(super) fn field_instruction(&self, attr: &Attr) -> Option<String> {
        let command = attr.get("field")?.to_ascii_uppercase();
        let target = attr.get("target")?;
        let target = match command.as_str() {
            "REF" | "PAGEREF" => self.bookmark_target(target.trim_start_matches('#')),
            "SEQ"
                if !target.is_empty()
                    && target.chars().all(|ch| ch.is_alphanumeric() || ch == '_') =>
            {
                target.to_owned()
            }
            _ => return None,
        };
        Some(weavon_data::concat3(&command, " ", &target))
    }

    pub(super) fn field(
        &mut self,
        out: &mut Xml,
        instruction: &str,
        children: &[Inline],
        run: Run<'_>,
        depth: usize,
    ) -> Result<()> {
        // In a tracked change, each part of the field is in the change
        // element, so that Word accepts or rejects the whole field. A
        // deletion gets `w:delInstrText`.
        self.tracked(out, |_, out| {
            out.raw(r#"<w:r><w:fldChar w:fldCharType="begin" /></w:r><w:r><w:instrText xml:space="preserve"> "#);
            out.escaped(instruction);
            out.raw(r#" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate" /></w:r>"#);
            Ok(())
        })?;
        let children = match children {
            [Inline::Link(link)] => link.1.as_slice(),
            [Inline::Cite(cite)] => cite.1.as_slice(),
            children => children,
        };
        self.inlines(out, children, run, depth)?;
        self.tracked(out, |_, out| {
            out.raw(r#"<w:r><w:fldChar w:fldCharType="end" /></w:r>"#);
            Ok(())
        })
    }
}

fn is_parenthesized_equation_label(tag: &str) -> bool {
    let Some(inner) = tag.strip_prefix('(').and_then(|s| s.strip_suffix(')')) else {
        return false;
    };
    if inner.is_empty() || inner.len() > 24 {
        return false;
    }
    let mut has_digit = false;
    let mut prev_sep = true;
    for ch in inner.chars() {
        if ch.is_ascii_digit() {
            has_digit = true;
            prev_sep = false;
        } else if ch.is_ascii_alphabetic() {
            prev_sep = false;
        } else if matches!(ch, '.' | '-') && !prev_sep {
            prev_sep = true;
        } else {
            return false;
        }
    }
    has_digit && !prev_sep
}

pub(in crate::writer) fn split_equation_number(
    tex: &str,
) -> Option<(&str, std::borrow::Cow<'_, str>)> {
    for sep in ["\\qquad", "\\quad"] {
        if let Some((body, tag)) = tex.rsplit_once(sep) {
            let tag = tag.trim();
            let body = body.trim_end();
            if !body.is_empty() && is_parenthesized_equation_label(tag) {
                return Some((body, std::borrow::Cow::Borrowed(tag)));
            }
        }
    }
    if let Some((body, rest)) = tex.rsplit_once("\\tag*{")
        && let Some(inner) = rest.trim_end().strip_suffix('}')
    {
        let body = body.trim_end();
        let inner = inner.trim();
        if !body.is_empty() && !inner.is_empty() {
            return Some((body, std::borrow::Cow::Borrowed(inner)));
        }
    }
    if let Some((body, rest)) = tex.rsplit_once("\\tag{")
        && let Some(inner) = rest.trim_end().strip_suffix('}')
    {
        let body = body.trim_end();
        let inner = inner.trim();
        if !body.is_empty() && !inner.is_empty() {
            return Some((
                body,
                std::borrow::Cow::Owned(weavon_ast::join_text!("(", inner, ")")),
            ));
        }
    }
    None
}

fn is_section_ref(display: &str, number: &str) -> bool {
    if display == number {
        return true;
    }
    let Some(prefix) = display.strip_suffix(number) else {
        return false;
    };
    if !prefix.ends_with(char::is_whitespace) {
        return false;
    }
    let word = prefix.trim();
    !word.is_empty() && !word.chars().any(char::is_whitespace)
}

/// Returns the command, the bookmark name with no quotes and the switches
/// of a `REF` or `PAGEREF` field instruction: `REF "_Ref1" \h` gives
/// `REF`, `_Ref1` and ` \h`.
pub(in crate::writer) fn ref_target(instruction: &str) -> Option<(&str, &str, &str)> {
    let (command, rest) = instruction.trim_start().split_once(char::is_whitespace)?;
    if !["REF", "PAGEREF"]
        .iter()
        .any(|kind| kind.eq_ignore_ascii_case(command))
    {
        return None;
    }
    let rest = rest.trim_start();
    let (name, after) = match rest.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"')?,
        None => rest.split_at(rest.find(char::is_whitespace).unwrap_or(rest.len())),
    };
    (!name.is_empty() && !name.starts_with('\\')).then_some((command, name, after))
}

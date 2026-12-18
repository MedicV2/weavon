use std::sync::Arc;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};

use crate::Result;
use weavon_ast::json::{JsonWriter, parse_value};
use weavon_ast::{Attr, Citation, Inline, MetaValue, Text};
use weavon_core::Error;

use super::Converter;
use super::formatting::{normalize_inline_list, tokenize_text_preserving_edges};
use super::runs::{RawInline, strip_hyperlink_underline};
use crate::csl;

fn has_any_field(items: &[RawInline]) -> bool {
    items.iter().any(|item| match item {
        RawInline::FldBegin
        | RawInline::FldSeparate
        | RawInline::FldEnd
        | RawInline::FldInstr(_) => true,
        RawInline::Tracked { items, .. } | RawInline::Link { items, .. } => has_any_field(items),
        _ => false,
    })
}

impl<'a, 'b> Converter<'a, 'b> {
    pub(super) fn resolve_fields(
        &mut self,
        items: Vec<RawInline>,
    ) -> Result<(Vec<RawInline>, SeqInfo)> {
        let mut seq = SeqInfo::default();
        let resolved = self.resolve_fields_inner(items, &mut seq, 0)?;
        Ok((resolved, seq))
    }

    fn resolve_fields_inner(
        &mut self,
        items: Vec<RawInline>,
        seq: &mut SeqInfo,
        field_depth: usize,
    ) -> Result<Vec<RawInline>> {
        let max_depth = self.context.limits.max_nesting_depth;
        if field_depth > max_depth {
            return Err(Error::Parse(
                weavon_ast::join_text!(
                    "DOCX field nesting exceeded limit of ",
                    max_depth,
                    " levels"
                )
                .into_text(),
            )
            .into());
        }
        // Without any fields anywhere in `items` (including inside links and
        // tracked spans), each item stays as it is.
        if !has_any_field(&items) {
            return Ok(items);
        }
        let mut out: Vec<RawInline> = Vec::with_capacity(items.len());
        let mut stack: Vec<ActiveFieldSlot> = Vec::new();
        let native = self.context.compat_mode().is_native();

        for item in items {
            match item {
                RawInline::FldBegin => {
                    if stack.len() >= max_depth {
                        return Err(Error::Parse(
                            weavon_ast::join_text!(
                                "DOCX field nesting exceeded limit of ",
                                max_depth,
                                " levels"
                            )
                            .into_text(),
                        )
                        .into());
                    }
                    stack.push(ActiveFieldSlot {
                        instr: String::new(),
                        in_result: false,
                        result: Vec::new(),
                        too_large: false,
                    });
                }
                RawInline::FldSeparate => {
                    if let Some(top) = stack.last_mut() {
                        top.in_result = true;
                    }
                }
                RawInline::FldInstr(text) => {
                    // Native mode keeps no instruction larger than the
                    // largest citation instruction, so that a very large
                    // field cannot use much memory. Such a field keeps its
                    // result.
                    if let Some(top) = stack.last_mut()
                        && !top.in_result
                        && !top.too_large
                    {
                        if native
                            && top.instr.len().saturating_add(text.len())
                                > csl::MAX_INSTRUCTION_BYTES
                        {
                            top.too_large = true;
                        } else {
                            top.instr.push_str(&text);
                        }
                    }
                }
                RawInline::FldEnd => {
                    if let Some(field) = stack.pop() {
                        let produced = if field.too_large {
                            field.result
                        } else {
                            self.finish_field(field.instr, field.result, seq)
                        };
                        if let Some(parent) = stack.last_mut() {
                            if parent.in_result {
                                parent.result.extend(produced);
                            }
                        } else {
                            out.extend(produced);
                        }
                    } else {
                        // Closing a field that started in an earlier paragraph (e.g. ZOTERO_BIBL).
                        seq.is_bibl_end = true;
                    }
                }
                RawInline::Tracked { class, info, items } => {
                    let inner = self.resolve_fields_inner(items, seq, field_depth + 1)?;
                    let wrapped = RawInline::Tracked {
                        class,
                        info,
                        items: inner,
                    };
                    push_field_item(&mut stack, &mut out, wrapped);
                }
                RawInline::Link {
                    target,
                    title,
                    items,
                } => {
                    let inner = self.resolve_fields_inner(items, seq, field_depth + 1)?;
                    let wrapped = RawInline::Link {
                        target,
                        title,
                        items: inner,
                    };
                    push_field_item(&mut stack, &mut out, wrapped);
                }
                other => {
                    push_field_item(&mut stack, &mut out, other);
                }
            }
        }
        for field in stack {
            let upper = field.instr.trim().to_ascii_uppercase();
            if self.citations_enabled()
                && (upper.starts_with("ADDIN ZOTERO_BIBL")
                    || upper.starts_with("ADDIN MENDELEY BIBLIOGRAPHY")
                    || upper.contains("CSL_BIBLIOGRAPHY"))
            {
                seq.is_bibl_start = true;
            } else {
                out.extend(field.result);
            }
        }
        Ok(out)
    }

    fn finish_field(
        &mut self,
        instr: String,
        mut result: Vec<RawInline>,
        seq: &mut SeqInfo,
    ) -> Vec<RawInline> {
        let trimmed = instr.trim();
        let upper = trimmed.to_ascii_uppercase();
        let native = self.context.compat_mode().is_native();

        // Native mode keeps each `REF`, `PAGEREF` and `SEQ` field as a
        // `word-field` span with its instruction, so that the DOCX writer
        // can write the live field again.
        if (self.shadow.is_some() || native)
            && matches!(
                upper.split_whitespace().next(),
                Some("SEQ" | "REF" | "PAGEREF")
            )
        {
            seq.has_any |= upper.starts_with("SEQ ");
            let mut display = if let Some(anchor) = parse_ref_instr(trimmed)
                && !upper.starts_with("SEQ ")
            {
                self.has_hash_links = true;
                vec![RawInline::Link {
                    target: format!("#{anchor}").into_text(),
                    title: Text::default(),
                    items: result,
                }]
            } else {
                result
            };
            let inlines = self.render_raw_inlines(&mut display);
            return vec![self.preserve_field(trimmed, inlines, false)];
        }

        if upper.starts_with("SEQ ") {
            seq.has_any = true;
            return result;
        }

        if upper.starts_with("XE ") {
            let args = split_field_args(trimmed.at(3..).trim());
            if let Some(entry) = args.first() {
                return vec![RawInline::Inline(Inline::span(
                    Attr::new(
                        "",
                        vec!["indexref".into_text()],
                        vec![("entry".into_text(), entry.clone())],
                    ),
                    Vec::new(),
                ))];
            }
            return Vec::new();
        }

        if upper.starts_with("HYPERLINK ") {
            if let Some((target, title)) = parse_hyperlink_instr(trimmed) {
                if target.starts_with('#') {
                    self.has_hash_links = true;
                }
                let stripped = strip_hyperlink_underline(result);
                return vec![RawInline::Link {
                    target,
                    title,
                    items: stripped,
                }];
            }
            return result;
        }

        if (upper.starts_with("PAGEREF ") || upper.starts_with("REF "))
            && let Some(anchor) = parse_ref_instr(trimmed)
        {
            self.has_hash_links = true;
            let mut target = Text::default();
            target.push('#');
            target.push_str(&anchor);
            return vec![RawInline::Link {
                target,
                title: Text::default(),
                items: result,
            }];
        }

        // Native mode reads Zotero and Mendeley citations also without the
        // `citations` extension, with the rules of `csl::Rules::Native`.
        let rules = if native {
            csl::Rules::Native
        } else {
            csl::Rules::Pandoc
        };
        if upper.starts_with("ADDIN ") {
            if self.citations_enabled()
                && (upper.starts_with("ADDIN ZOTERO_BIBL")
                    || upper.starts_with("ADDIN MENDELEY BIBLIOGRAPHY")
                    || upper.contains("CSL_BIBLIOGRAPHY"))
            {
                return Vec::new();
            }
            if (self.citations_enabled() || native || self.shadow.is_some())
                && let Some(cite) = self.parse_csl_citation(trimmed, &mut result, rules)
            {
                return vec![if self.shadow.is_some() {
                    self.preserve_field(trimmed, vec![cite], true)
                } else {
                    RawInline::Inline(cite)
                }];
            }
        }

        result
    }

    fn preserve_field(
        &mut self,
        instruction: &str,
        content: Vec<Inline>,
        zotero: bool,
    ) -> RawInline {
        let Some(shadow) = &mut self.shadow else {
            let attr = Attr::new(
                "",
                vec!["word-field".into_text()],
                vec![("instruction".into_text(), instruction.into_text())],
            );
            return RawInline::Inline(Inline::span(attr, content));
        };
        let fields = if zotero {
            &mut shadow.zotero_fields
        } else {
            &mut shadow.live_fields
        };
        let key = weavon_ast::join_text!(
            if zotero { "zotero" } else { "field" },
            "-",
            fields.len() + 1
        );
        fields.insert(key.as_str().into_text(), Arc::from(instruction));
        RawInline::Inline(Inline::span(
            crate::shadow::field_attr(&key, instruction),
            content,
        ))
    }

    /// Parses a Zotero or Mendeley citation field into a `Cite` with the
    /// visible field result as its content. Returns `None`, so that the
    /// result stays as plain text, when the field is not a citation or its
    /// JSON is not valid.
    fn parse_csl_citation(
        &mut self,
        instr: &str,
        result: &mut Vec<RawInline>,
        rules: csl::Rules,
    ) -> Option<Inline> {
        let max_depth = self.context.limits.max_nesting_depth;
        let items = csl::parse(instr, max_depth, rules)?;
        let mut citations = Vec::with_capacity(items.len());
        for item in items {
            if let Some(data) = &item.item_data {
                self.add_reference(&item.id, data, &item.uris);
            } else if matches!(rules, csl::Rules::Native)
                && item.uris.iter().any(|uri| !uri.starts_with(csl::LOCAL_URI))
            {
                self.add_uris_only_reference(&item.id, &item.uris);
            }
            let prefix = item
                .prefix
                .as_deref()
                .map(|s| normalize_inline_list(tokenize_text_preserving_edges(s)))
                .unwrap_or_default();
            let suffix = match rules {
                csl::Rules::Pandoc => pandoc_suffix(&item),
                csl::Rules::Native => native_suffix(&item),
            };
            citations.push(Citation {
                id: item.id,
                prefix,
                suffix,
                mode: item.mode,
                note_num: 0,
                hash: 0,
            });
        }
        let display_inlines = self.render_raw_inlines(result);
        Some(Inline::cite(citations, display_inlines))
    }

    /// Adds the `itemData` reference of a citation item to the `references`
    /// metadata. Pandoc keys each reference by the `id` of the item. The
    /// Zotero `uris` of the item (native mode only) go in the reference, so
    /// that the DOCX writer can write them again.
    fn add_reference(&mut self, id: &str, data: &str, uris: &[String]) {
        let max_depth = self.context.limits.max_nesting_depth;
        let Ok(tape) = parse_value(data, max_depth) else {
            return;
        };
        let mut writer = JsonWriter::new();
        writer.array(|w| {
            w.item(|w| {
                w.object(|w| {
                    w.field_str("id", id);
                    for (key, value) in tape.root().entries() {
                        if key != "id" {
                            w.field(key, |w| {
                                w.value(value);
                            });
                        }
                    }
                });
            });
        });
        if let Ok(refs) =
            weavon_citeproc::csljson::read_references(&writer.into_string(), max_depth)
        {
            for r in refs {
                let mut meta = weavon_citeproc::csljson::reference_to_meta(&r);
                if let MetaValue::MetaMap(map) = &mut meta
                    && !uris.is_empty()
                {
                    map.insert(
                        csl::URIS_KEY.into_text(),
                        MetaValue::MetaList(
                            uris.iter()
                                .map(|uri| MetaValue::MetaString(uri.as_str().into_text()))
                                .collect(),
                        ),
                    );
                }
                self.references.insert(text_from(&r.id), meta);
            }
        }
    }

    /// Preserves a citation item's Zotero `uris` in native mode even when
    /// `itemData` is absent, so live re-export keeps the original Zotero URI.
    fn add_uris_only_reference(&mut self, id: &str, uris: &[String]) {
        if self.references.contains_key(id) {
            return;
        }
        let mut map = std::collections::BTreeMap::new();
        map.insert("id".into_text(), MetaValue::MetaString(id.into_text()));
        map.insert(
            csl::URIS_KEY.into_text(),
            MetaValue::MetaList(
                uris.iter()
                    .map(|uri| MetaValue::MetaString(uri.as_str().into_text()))
                    .collect(),
            ),
        );
        self.references
            .insert(text_from(id), MetaValue::MetaMap(map));
    }
}

/// The suffix of a citation item as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> makes it: a comma, the
/// label, the locator and a space before the `suffix` text, for example
/// `, page 42 ` for the locator `42` with the label `page`.
fn pandoc_suffix(item: &csl::Item) -> Vec<Inline> {
    let mut inlines = Vec::new();
    if let Some(locator) = &item.locator {
        inlines.push(Inline::Str(",".into_text()));
        inlines.push(Inline::Space);
        if let Some(label) = &item.label {
            inlines.extend(tokenize_text_preserving_edges(label));
            inlines.push(Inline::Space);
        }
        inlines.extend(tokenize_text_preserving_edges(locator));
        inlines.push(Inline::Space);
    }
    if let Some(suffix) = &item.suffix {
        inlines.extend(tokenize_text_preserving_edges(suffix));
    }
    normalize_inline_list(inlines)
}

/// The suffix of a citation item in native mode: the locator with the short
/// label that Pandoc Markdown uses, then the `suffix` text as it is. For
/// example, the locator `42-45` with the label `page` and the suffix
/// `, and more` give `, pp. 42-45, and more`. The DOCX writer splits this
/// text into the same values again.
fn native_suffix(item: &csl::Item) -> Vec<Inline> {
    let mut text = String::new();
    if let Some(locator) = item
        .locator
        .as_deref()
        .filter(|locator| !locator.is_empty())
    {
        text.push_str(", ");
        if let Some(label) = item.label.as_deref().filter(|label| !label.is_empty()) {
            text.push_str(csl::short_label(label, locator));
            text.push(' ');
        }
        text.push_str(locator);
    }
    if let Some(suffix) = &item.suffix {
        text.push_str(suffix);
    }
    normalize_inline_list(tokenize_text_preserving_edges(&text))
}

#[derive(Default)]
pub(super) struct SeqInfo {
    pub(super) has_any: bool,
    pub(super) is_bibl_start: bool,
    pub(super) is_bibl_end: bool,
}

struct ActiveFieldSlot {
    instr: String,
    in_result: bool,
    result: Vec<RawInline>,
    /// Native mode: the instruction is larger than
    /// [`csl::MAX_INSTRUCTION_BYTES`], so `instr` has only its start.
    too_large: bool,
}

fn push_field_item(stack: &mut [ActiveFieldSlot], out: &mut Vec<RawInline>, item: RawInline) {
    if let Some(top) = stack.last_mut() {
        if top.in_result {
            top.result.push(item);
        }
    } else {
        out.push(item);
    }
}

/// Returns `true` for the field of a caption label: `SEQ Table` or
/// `SEQ Figure`. Pandoc keeps the label of another sequence, for example
/// `SEQ Figur`.
pub(super) fn is_caption_label(instr: &str) -> bool {
    let mut words = instr.split_whitespace();
    words
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case("SEQ"))
        && matches!(words.next(), Some("Table" | "Figure"))
}

fn parse_hyperlink_instr(instr: &str) -> Option<(Text, Text)> {
    let rest = instr.trim().at(9..).trim();
    let tokens = split_field_args(rest);
    let mut url: Option<Text> = None;
    let mut anchor: Option<Text> = None;
    let mut tooltip: Option<Text> = None;
    let mut i = 0usize;
    while i < tokens.len() {
        match tokens[i].as_str() {
            "\\l" => {
                if let Some(a) = tokens.get(i + 1) {
                    anchor = Some(a.clone());
                    i += 2;
                    continue;
                }
            }
            "\\o" => {
                if let Some(t) = tokens.get(i + 1) {
                    tooltip = Some(t.clone());
                    i += 2;
                    continue;
                }
            }
            s if s.starts_with('\\') => {
                i += 1;
                continue;
            }
            other => {
                if url.is_none() {
                    url = Some(text_from(other));
                }
            }
        }
        i += 1;
    }
    let target = match (url, anchor) {
        (Some(mut u), Some(a)) => {
            u.push('#');
            u.push_str(&a);
            u
        }
        (Some(u), None) => u,
        (None, Some(a)) => {
            let mut out = Text::default();
            out.push('#');
            out.push_str(&a);
            out
        }
        (None, None) => return None,
    };
    Some((target, tooltip.unwrap_or_default()))
}

fn parse_ref_instr(instr: &str) -> Option<Text> {
    let rest = instr.split_once(char::is_whitespace)?.1.trim();
    let tokens = split_field_args(rest);
    // Only emit a Link when the `\h` (create hyperlink) switch is present.
    if !tokens.iter().any(|t| t == "\\h") {
        return None;
    }
    tokens
        .into_iter()
        .find(|t| !t.is_empty() && !t.starts_with('\\'))
}

fn split_field_args(s: &str) -> Vec<Text> {
    let mut out = Vec::new();
    let mut chars = s.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if ch == '"' {
            chars.next();
            let mut arg = Text::default();
            while let Some(c) = chars.next() {
                if c == '"' {
                    break;
                }
                if c == '\\'
                    && let Some(&next) = chars.peek()
                    && (next == '"' || next == '\\')
                {
                    arg.push(next);
                    chars.next();
                    continue;
                }
                arg.push(c);
            }
            out.push(arg);
        } else {
            let mut arg = Text::default();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                arg.push(c);
                chars.next();
            }
            out.push(arg);
        }
    }
    out
}

use std::borrow::Cow;
use std::ops::Range;

use weavon_ast::{Attr, Inline, MathType, Text};
use weavon_core::{Error, Result, TrackChanges};

use super::parts::{NoteKind, PartScope, choose_alternate_content};
use super::{ChangeInfo, Converter, ParaExtra};
use crate::ns::DocxNs;
use crate::omml::omml_to_tex;
use crate::styles::{RunFlag, RunProps};
use crate::symbol::decode_symbol;
use crate::xml::{ElemRef, KnownTag};

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(super) enum RawInline {
    Run {
        props: RunProps,
        atoms: Range<usize>,
    },
    Inline(Inline),
    Tracked {
        class: &'static str,
        info: ChangeInfo,
        items: Vec<RawInline>,
    },
    Link {
        target: Text,
        title: Text,
        items: Vec<RawInline>,
    },
    FldBegin,
    FldSeparate,
    FldEnd,
    FldInstr(Text),
    FormatBarrier,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(super) enum RunAtom {
    Text(Range<usize>),
    Tab,
    LineBreak,
    /// An image or a drawing: rare, so the box keeps each atom small.
    Inline(Box<Inline>),
}

#[derive(Clone, Copy, Default)]
pub(super) struct RunMode {
    pub(super) deleted: bool,
    pub(super) link: bool,
}

impl<'a, 'b> Converter<'a, 'b> {
    pub(super) fn parse_inline_element(
        &mut self,
        el: ElemRef<'_>,
        scope: PartScope<'_>,
        mode: RunMode,
        out: &mut Vec<RawInline>,
        extra: &mut ParaExtra,
    ) -> Result<()> {
        if self.depth > self.context.limits.max_nesting_depth {
            return Err(Error::Parse(
                format!(
                    "DOCX nesting exceeded limit of {} levels",
                    self.context.limits.max_nesting_depth
                )
                .into(),
            ));
        }
        if self.in_expanded_note_or_comment() {
            self.charge_expanded_node()?;
        }

        let ns = scope.ns;
        if ns.in_w(el) {
            match el.known_tag() {
                KnownTag::R => self.parse_run(el, scope, mode, out, extra)?,
                KnownTag::Hyperlink => self.parse_hyperlink(el, scope, mode, out, extra)?,
                KnownTag::FldSimple => {
                    let instr = Text::new(ns.w_attr(el, "instr").unwrap_or(""));
                    let is_hl = instr.trim().to_ascii_uppercase().starts_with("HYPERLINK ");
                    out.push(RawInline::FldBegin);
                    out.push(RawInline::FldInstr(instr));
                    out.push(RawInline::FldSeparate);
                    let mode = RunMode {
                        link: mode.link || is_hl,
                        ..mode
                    };
                    self.parse_inline_children(el, scope, mode, out, extra)?;
                    out.push(RawInline::FldEnd);
                }
                KnownTag::BookmarkStart => {
                    if let Some(name) = ns.w_attr(el, "name")
                        && !name.is_empty()
                    {
                        if name.eq_ignore_ascii_case("_GoBack") {
                            out.push(RawInline::FormatBarrier);
                        } else {
                            self.has_anchors = true;
                            self.anchor_count += 1;
                            out.push(RawInline::Inline(Inline::span(
                                Attr::new(name, vec!["anchor".into()], vec![]),
                                Vec::new(),
                            )));
                        }
                    }
                }
                KnownTag::Ins | KnownTag::MoveTo => {
                    self.parse_inserted(el, scope, mode, out, extra)?;
                }
                KnownTag::Del | KnownTag::MoveFrom => {
                    self.parse_deleted(el, scope, mode, out, extra)?;
                }
                KnownTag::CommentRangeStart => {
                    if let Some(span) = self.comment_start(el, ns)? {
                        self.has_comments = true;
                        out.push(RawInline::Inline(span));
                    }
                }
                KnownTag::CommentRangeEnd => {
                    if let Some(span) = self.comment_end(el, ns) {
                        self.has_comments = true;
                        out.push(RawInline::Inline(span));
                    }
                }
                KnownTag::Sdt => self.parse_sdt_inline(el, scope, mode, out, extra)?,
                KnownTag::SmartTag | KnownTag::CustomXml => {
                    self.parse_inline_children(el, scope, mode, out, extra)?;
                }
                _ => {}
            }
        } else if el.known_tag() == KnownTag::OMath && ns.in_m(el) {
            let tex = omml_to_tex(el, ns, self.context.limits.max_nesting_depth);
            out.push(RawInline::Inline(Inline::Math(MathType::InlineMath, tex)));
        } else if el.known_tag() == KnownTag::OMathPara && ns.in_m(el) {
            for sub in el.elements() {
                if sub.known_tag() == KnownTag::OMath && ns.in_m(sub) {
                    let tex = omml_to_tex(sub, ns, self.context.limits.max_nesting_depth);
                    out.push(RawInline::Inline(Inline::Math(MathType::DisplayMath, tex)));
                }
            }
        } else if el.known_tag() == KnownTag::AlternateContent
            && ns.is_mc(el, "AlternateContent")
            && let Some(chosen) = choose_alternate_content(el, ns)
        {
            self.parse_inline_children(chosen, scope, mode, out, extra)?;
        }
        Ok(())
    }

    fn parse_inline_children(
        &mut self,
        parent: ElemRef<'_>,
        scope: PartScope<'_>,
        mode: RunMode,
        out: &mut Vec<RawInline>,
        extra: &mut ParaExtra,
    ) -> Result<()> {
        self.depth += 1;
        for c in parent.elements() {
            self.parse_inline_element(c, scope, mode, out, extra)?;
        }
        self.depth -= 1;
        Ok(())
    }

    fn parse_hyperlink(
        &mut self,
        el: ElemRef<'_>,
        scope: PartScope<'_>,
        mode: RunMode,
        out: &mut Vec<RawInline>,
        extra: &mut ParaExtra,
    ) -> Result<()> {
        let ns = scope.ns;
        let native = self.context.compat_mode().is_native();
        let rid = ns.r_attr(el, "id");
        let anchor = ns.w_attr(el, "anchor");
        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> drops a hyperlink with neither attribute.
        if !native && rid.is_none() && anchor.is_none() {
            return Ok(());
        }
        let base_url = match rid {
            Some(rid) => scope
                .rels
                .get(rid, scope.path, self.archive, self.context)?
                .map(|r| r.target),
            None => None,
        };
        let target = match (base_url, anchor) {
            (Some(u), Some(a)) if !a.is_empty() => {
                let mut out = Text::new(u);
                out.push('#');
                out.push_str(a);
                out
            }
            (Some(u), _) => Text::new(u),
            // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> keeps a link with an empty target when
            // the relationship is missing, and ignores the anchor.
            (None, _) if !native && rid.is_some() => Text::default(),
            (None, Some(a)) if !native || !a.is_empty() => {
                let mut out = Text::default();
                out.push('#');
                out.push_str(a);
                out
            }
            _ => Text::default(),
        };
        let title = Text::new(ns.w_attr(el, "tooltip").unwrap_or(""));
        let mut inner = Vec::with_capacity(1);
        let mode = RunMode { link: true, ..mode };
        self.parse_inline_children(el, scope, mode, &mut inner, extra)?;
        if native && target.is_empty() {
            out.extend(inner);
        } else {
            if target.starts_with('#') {
                self.has_hash_links = true;
            }
            out.push(RawInline::Link {
                target,
                title,
                items: inner,
            });
        }
        Ok(())
    }

    fn parse_inserted(
        &mut self,
        el: ElemRef<'_>,
        scope: PartScope<'_>,
        mode: RunMode,
        out: &mut Vec<RawInline>,
        extra: &mut ParaExtra,
    ) -> Result<()> {
        let mode = RunMode {
            deleted: false,
            ..mode
        };
        match self.options.track_changes {
            TrackChanges::RejectChanges => {}
            TrackChanges::AcceptChanges => {
                let mut inner = Vec::new();
                self.parse_inline_children(el, scope, mode, &mut inner, extra)?;
                let has_fld_begin = inner.iter().any(|r| matches!(r, RawInline::FldBegin));
                if has_fld_begin {
                    out.extend(inner);
                } else {
                    out.extend(
                        inner
                            .into_iter()
                            .filter(|r| !matches!(r, RawInline::FldInstr(_))),
                    );
                }
            }
            TrackChanges::AllChanges => {
                let info = parse_change_info(el, scope.ns);
                let mut inner = Vec::new();
                self.parse_inline_children(el, scope, mode, &mut inner, extra)?;
                self.has_tracked_changes = true;
                out.push(RawInline::Tracked {
                    class: "insertion",
                    info,
                    items: inner,
                });
            }
        }
        Ok(())
    }

    fn parse_deleted(
        &mut self,
        el: ElemRef<'_>,
        scope: PartScope<'_>,
        mode: RunMode,
        out: &mut Vec<RawInline>,
        extra: &mut ParaExtra,
    ) -> Result<()> {
        let mode = RunMode {
            deleted: true,
            ..mode
        };
        match self.options.track_changes {
            TrackChanges::AcceptChanges => {}
            TrackChanges::RejectChanges => {
                self.parse_inline_children(el, scope, mode, out, extra)?;
            }
            TrackChanges::AllChanges => {
                let info = parse_change_info(el, scope.ns);
                let mut inner = Vec::new();
                self.parse_inline_children(el, scope, mode, &mut inner, extra)?;
                self.has_tracked_changes = true;
                out.push(RawInline::Tracked {
                    class: "deletion",
                    info,
                    items: inner,
                });
            }
        }
        Ok(())
    }

    fn parse_sdt_inline(
        &mut self,
        el: ElemRef<'_>,
        scope: PartScope<'_>,
        mode: RunMode,
        out: &mut Vec<RawInline>,
        extra: &mut ParaExtra,
    ) -> Result<()> {
        let ns = scope.ns;
        let checkbox = ns
            .w_child_tag(el, KnownTag::SdtPr)
            .and_then(|pr| pr.elements().find(|&c| ns.is_w14(c, "checkbox")))
            .and_then(|cb| cb.elements().find(|&c| ns.is_w14(c, "checked")))
            .and_then(|ch| ch.attr_local("val"));
        if let Some(val) = checkbox {
            let sym = if matches!(val, "1" | "true") {
                "\u{2612}"
            } else {
                "\u{2610}"
            };
            let t_start = self.run_text_buf.len();
            self.run_text_buf.push_str(sym);
            let t_end = self.run_text_buf.len();
            let start = self.run_atoms.len();
            self.run_atoms.push(RunAtom::Text(t_start..t_end));
            out.push(RawInline::Run {
                props: RunProps::default(),
                atoms: start..self.run_atoms.len(),
            });
            return Ok(());
        }
        if let Some(content) = ns.w_child_tag(el, KnownTag::SdtContent) {
            self.parse_inline_children(content, scope, mode, out, extra)?;
        }
        Ok(())
    }

    fn parse_run(
        &mut self,
        el: ElemRef<'_>,
        scope: PartScope<'_>,
        mode: RunMode,
        out: &mut Vec<RawInline>,
        extra: &mut ParaExtra,
    ) -> Result<()> {
        let ns = scope.ns;
        let mut children = el.elements();
        let Some(first) = children.next() else {
            return Ok(());
        };
        if ns.is_w_tag(first, KnownTag::T) && children.next().is_none() {
            if self.in_expanded_note_or_comment() {
                self.charge_expanded_node()?;
            }
            let text = self.run_text(first)?;
            if !text.is_empty() {
                push_run_text(
                    &mut self.run_atoms,
                    &mut self.run_text_buf,
                    out,
                    &RunProps::default(),
                    &text,
                    None,
                );
            }
            return Ok(());
        }
        if ns.is_w_tag(first, KnownTag::RPr)
            && let Some(second) = children.next()
            && ns.is_w_tag(second, KnownTag::T)
            && children.next().is_none()
        {
            if self.in_expanded_note_or_comment() {
                self.charge_expanded_node()?;
            }
            let raw_text = self.run_text(second)?;
            if raw_text.is_empty() {
                return Ok(());
            }
            // In `SourceCode` paragraphs, `flatten_code_inlines` discards all
            // `RunProps` formatting; skip `StyleSheet` resolution unless non-ASCII
            // text contains PUA symbol codepoints needing the run's font name.
            if self.in_code_para
                && (raw_text.is_ascii()
                    || !raw_text
                        .chars()
                        .any(|c| (0xF000..=0xF0FF).contains(&u32::from(c))))
            {
                push_run_plain_str(
                    &mut self.run_atoms,
                    &mut self.run_text_buf,
                    out,
                    &RunProps::default(),
                    &raw_text,
                );
                return Ok(());
            }
            let props = self
                .styles
                .resolve_run_el(Some(first), ns, self.keep_styles(), mode.link);
            push_run_text(
                &mut self.run_atoms,
                &mut self.run_text_buf,
                out,
                &props,
                &raw_text,
                props.font(),
            );
            return Ok(());
        }

        // Pandoc reads a run that holds `mc:AlternateContent` as the
        // `mc:Fallback` of the first such element, one time: the other
        // children of the run and its properties do not count. Without that
        // fallback, the run is an ordinary run.
        let el = el
            .elements()
            .find(|&child| {
                child.known_tag() == KnownTag::AlternateContent
                    && ns.is_mc(child, "AlternateContent")
            })
            .and_then(|alternate| {
                alternate.elements().find(|&branch| {
                    branch.known_tag() == KnownTag::Fallback && ns.is_mc(branch, "Fallback")
                })
            })
            .unwrap_or(el);
        let props = self.styles.resolve_run_el(
            ns.w_child_tag(el, KnownTag::RPr),
            ns,
            self.keep_styles(),
            mode.link,
        );

        for child in el.elements() {
            if !ns.in_w(child) {
                continue;
            }
            let tag = child.known_tag();
            if tag == KnownTag::RPr {
                continue;
            }
            if self.in_expanded_note_or_comment() {
                self.charge_expanded_node()?;
            }
            self.push_run_child(child, scope, mode, &props, out, extra)?;
        }
        Ok(())
    }

    fn push_run_child(
        &mut self,
        child: ElemRef<'_>,
        scope: PartScope<'_>,
        mode: RunMode,
        props: &RunProps,
        out: &mut Vec<RawInline>,
        extra: &mut ParaExtra,
    ) -> Result<()> {
        let ns = scope.ns;
        match child.known_tag() {
            KnownTag::T => {
                let raw_text = self.run_text(child)?;
                if !raw_text.is_empty() {
                    push_run_text(
                        &mut self.run_atoms,
                        &mut self.run_text_buf,
                        out,
                        props,
                        &raw_text,
                        props.font(),
                    );
                }
            }
            KnownTag::DelText if mode.deleted => {
                let raw_text = self.run_text(child)?;
                if !raw_text.is_empty() {
                    push_run_text(
                        &mut self.run_atoms,
                        &mut self.run_text_buf,
                        out,
                        props,
                        &raw_text,
                        props.font(),
                    );
                }
            }
            KnownTag::Tab => {
                push_run_atom(&mut self.run_atoms, out, props, RunAtom::Tab);
            }
            KnownTag::Other
                if child.local() == "ptab" && self.context.compat_mode().is_native() =>
            {
                push_run_atom(&mut self.run_atoms, out, props, RunAtom::Tab);
            }
            KnownTag::Other
                if child.local() == "ruby" && self.context.compat_mode().is_native() =>
            {
                if let Some(base) = ns.w_child(child, "rubyBase") {
                    self.parse_inline_children(base, scope, mode, out, extra)?;
                }
            }
            KnownTag::Br | KnownTag::Cr => {
                push_run_atom(&mut self.run_atoms, out, props, RunAtom::LineBreak);
            }
            KnownTag::SoftHyphen => {
                push_run_plain_str(
                    &mut self.run_atoms,
                    &mut self.run_text_buf,
                    out,
                    props,
                    "\u{00AD}",
                );
            }
            KnownTag::NoBreakHyphen => {
                push_run_plain_str(
                    &mut self.run_atoms,
                    &mut self.run_text_buf,
                    out,
                    props,
                    "\u{2011}",
                );
            }
            KnownTag::Sym => {
                let font = ns.w_attr(child, "font");
                if let Some(hex) = ns.w_attr(child, "char")
                    && let Some(decoded) = decode_symbol(font, hex)
                {
                    push_run_plain_str(
                        &mut self.run_atoms,
                        &mut self.run_text_buf,
                        out,
                        props,
                        &decoded,
                    );
                }
            }
            KnownTag::FldChar => match ns.w_attr(child, "fldCharType") {
                Some("begin") => out.push(RawInline::FldBegin),
                Some("separate") => out.push(RawInline::FldSeparate),
                Some("end") => out.push(RawInline::FldEnd),
                _ => {}
            },
            KnownTag::InstrText => {
                let text = self.run_text(child)?;
                out.push(RawInline::FldInstr(Text::new(text.as_ref())));
            }
            KnownTag::DelInstrText
                if mode.deleted && self.options.track_changes != TrackChanges::AcceptChanges =>
            {
                let text = self.run_text(child)?;
                out.push(RawInline::FldInstr(Text::new(text.as_ref())));
            }
            KnownTag::FootnoteReference => {
                if let Some(id) = ns.w_attr(child, "id") {
                    let note = self.expand_note(NoteKind::Footnote, id)?;
                    out.push(RawInline::Inline(note));
                }
            }
            KnownTag::EndnoteReference => {
                if let Some(id) = ns.w_attr(child, "id") {
                    let note = self.expand_note(NoteKind::Endnote, id)?;
                    out.push(RawInline::Inline(note));
                }
            }
            KnownTag::Drawing => {
                let mut drawing_atoms = Vec::new();
                self.parse_drawing(child, scope, &mut drawing_atoms, extra)?;
                for atom in drawing_atoms {
                    push_run_atom(&mut self.run_atoms, out, props, atom);
                }
            }
            KnownTag::Pict | KnownTag::Object => {
                let mut pict_atoms = Vec::new();
                self.parse_vml_pict(child, scope, &mut pict_atoms, extra)?;
                for atom in pict_atoms {
                    push_run_atom(&mut self.run_atoms, out, props, atom);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn push_run_atom(
    atoms: &mut Vec<RunAtom>,
    out: &mut Vec<RawInline>,
    props: &RunProps,
    atom: RunAtom,
) {
    let start = atoms.len();
    atoms.push(atom);
    if let Some(RawInline::Run {
        props: previous,
        atoms: range,
    }) = out.last_mut()
        && *previous == *props
        && range.end == start
    {
        range.end += 1;
    } else {
        out.push(RawInline::Run {
            props: props.clone(),
            atoms: start..atoms.len(),
        });
    }
}

#[inline]
pub(super) fn push_run_plain_str(
    atoms: &mut Vec<RunAtom>,
    text_buf: &mut String,
    out: &mut Vec<RawInline>,
    props: &RunProps,
    text: &str,
) {
    if let Some(RawInline::Run {
        props: previous,
        atoms: range,
    }) = out.last()
        && *previous == *props
        && range.end == atoms.len()
        && let Some(RunAtom::Text(prev_range)) = atoms.last_mut()
        && prev_range.end == text_buf.len()
    {
        text_buf.push_str(text);
        prev_range.end = text_buf.len();
    } else {
        let start = text_buf.len();
        text_buf.push_str(text);
        let end = text_buf.len();
        push_run_atom(atoms, out, props, RunAtom::Text(start..end));
    }
}

#[inline]
fn push_run_text(
    atoms: &mut Vec<RunAtom>,
    text_buf: &mut String,
    out: &mut Vec<RawInline>,
    props: &RunProps,
    text: &str,
    font: Option<&str>,
) {
    if text.is_ascii()
        || !text
            .chars()
            .any(|c| (0xF000..=0xF0FF).contains(&u32::from(c)))
    {
        push_run_plain_str(atoms, text_buf, out, props, text);
        return;
    }
    let decoded = decode_pua_text(Cow::Borrowed(text), font);
    push_run_plain_str(atoms, text_buf, out, props, &decoded);
}

pub(super) fn strip_hyperlink_underline(mut items: Vec<RawInline>) -> Vec<RawInline> {
    for item in &mut items {
        if let RawInline::Run { props, .. } = item
            && props.is_hyperlink()
        {
            props.set(RunFlag::Underline, None);
        }
    }
    items
}

fn decode_pua_text(text: Cow<'_, str>, font: Option<&str>) -> Text {
    if text.is_ascii()
        || !text
            .chars()
            .any(|c| (0xF000..=0xF0FF).contains(&u32::from(c)))
    {
        return Text::new(text.as_ref());
    }
    let mut out = Text::with_capacity(text.len());
    for ch in text.chars() {
        let cp = u32::from(ch);
        if (0xF000..=0xF0FF).contains(&cp) {
            let f = font.or(Some("Symbol"));
            if let Some(s) = decode_symbol(f, &format!("{cp:X}")) {
                out.push_str(&s);
            } else if let Some(s) = decode_symbol(Some("Symbol"), &format!("{cp:X}")) {
                out.push_str(&s);
            } else {
                out.push(ch);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

pub(super) fn parse_change_info(el: ElemRef<'_>, ns: &DocxNs) -> ChangeInfo {
    ChangeInfo {
        author: weavon_ast::Text::new(ns.w_attr(el, "author").unwrap_or("")),
        date: weavon_ast::Text::new(ns.w_attr(el, "date").unwrap_or("")),
    }
}

pub(super) fn make_change_span(class: &str, info: &ChangeInfo, inner: Vec<Inline>) -> Inline {
    let mut kvs = Vec::new();
    if !info.author.is_empty() {
        kvs.push(("author".into(), info.author.clone()));
    }
    if !info.date.is_empty() {
        kvs.push(("date".into(), info.date.clone()));
    }
    Inline::span(Attr::new("", vec![class.into()], kvs), inner)
}

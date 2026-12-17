use std::ops::Range;

use weavon_ast::{Attr, Inline, Target, Text};

use super::Converter;
use super::runs::{RawInline, RunAtom, make_change_span};
use crate::styles::{RunFlag, RunProps, VertAlign};

impl<'a, 'b> Converter<'a, 'b> {
    pub(super) fn render_raw_inlines(&mut self, items: &mut Vec<RawInline>) -> Vec<Inline> {
        self.render_raw_inlines_tracked(items).0
    }

    pub(super) fn render_raw_inlines_tracked(
        &mut self,
        items: &mut Vec<RawInline>,
    ) -> (Vec<Inline>, bool) {
        let mut atoms = std::mem::take(&mut self.run_atoms);
        let text_buf = std::mem::take(&mut self.run_text_buf);
        let mut scratch = std::mem::take(&mut self.inline_scratch);
        scratch.clear();
        let res = self.render_items_into(items, &mut atoms, &text_buf, &mut scratch);
        scratch.clear();
        self.inline_scratch = scratch;
        self.run_text_buf = text_buf;
        self.run_atoms = atoms;
        res
    }

    fn render_items(
        &self,
        items: &mut Vec<RawInline>,
        atoms: &mut [RunAtom],
        text_buf: &str,
    ) -> (Vec<Inline>, bool) {
        let mut out = Vec::new();
        self.render_items_into(items, atoms, text_buf, &mut out)
    }

    fn render_items_into(
        &self,
        items: &mut Vec<RawInline>,
        atoms: &mut [RunAtom],
        text_buf: &str,
        out: &mut Vec<Inline>,
    ) -> (Vec<Inline>, bool) {
        let mut settled = Vec::new();
        let mut stable = 0;
        let mut has_fmt_or_special = false;
        let mut prev_was_code = false;
        let mut items = items.drain(..).peekable();
        while let Some(item) = items.next() {
            match item {
                RawInline::Run {
                    props,
                    atoms: range,
                } => {
                    if !props.has_formatting() {
                        let before = out.len();
                        if push_atom_range(atoms, text_buf, range, out, 0) {
                            has_fmt_or_special = true;
                        }
                        while matches!(
                            items.peek(),
                            Some(RawInline::Run { props: next, .. }) if *next == props
                        ) {
                            if let Some(RawInline::Run {
                                atoms: next_range, ..
                            }) = items.next()
                                && push_atom_range(atoms, text_buf, next_range, out, 0)
                            {
                                has_fmt_or_special = true;
                            }
                        }
                        if out.len() != before {
                            prev_was_code = false;
                        }
                    } else if props.is_code_char() {
                        let mut text = Text::default();
                        let mut trailing = Vec::new();
                        collect_code_atom_range(atoms, text_buf, range, &mut text, &mut trailing);
                        while matches!(
                            items.peek(),
                            Some(RawInline::Run { props: next, .. }) if *next == props
                        ) {
                            if let Some(RawInline::Run {
                                atoms: next_range, ..
                            }) = items.next()
                            {
                                collect_code_atom_range(
                                    atoms,
                                    text_buf,
                                    next_range,
                                    &mut text,
                                    &mut trailing,
                                );
                            }
                        }
                        if prev_was_code
                            || !trailing.is_empty()
                            || props.vert_align().is_some()
                            || props.is_on(RunFlag::Highlight)
                        {
                            has_fmt_or_special = true;
                        }
                        let before = out.len();
                        finish_code_run(&props, text, trailing, out);
                        if out.len() != before {
                            prev_was_code = true;
                        }
                    } else {
                        has_fmt_or_special = true;
                        prev_was_code = false;
                        let floor = out.len();
                        push_atom_range(atoms, text_buf, range, out, floor);
                        while matches!(
                            items.peek(),
                            Some(RawInline::Run { props: next, .. }) if *next == props
                        ) {
                            if let Some(RawInline::Run {
                                atoms: next_range, ..
                            }) = items.next()
                            {
                                push_atom_range(atoms, text_buf, next_range, out, floor);
                            }
                        }
                        if out.len() > floor && self.wraps_run(&props) {
                            self.wrap_rendered_run(&props, out, floor);
                        }
                    }
                }
                RawInline::Inline(inl) => {
                    has_fmt_or_special = true;
                    prev_was_code = false;
                    out.push(inl);
                }
                RawInline::Tracked {
                    class,
                    info,
                    mut items,
                } => {
                    has_fmt_or_special = true;
                    prev_was_code = false;
                    let (inner, _) = self.render_items(&mut items, atoms, text_buf);
                    out.push(make_change_span(class, &info, inner));
                }
                RawInline::Link {
                    target,
                    title,
                    mut items,
                } => {
                    let before = out.len();
                    let (inner, _) = self.render_items(&mut items, atoms, text_buf);
                    emit_wrapped_moving_spaces(inner, out, |core| {
                        Inline::link(
                            Attr::default(),
                            core,
                            Target::new(target.clone(), title.clone()),
                        )
                    });
                    if out.len() != before {
                        prev_was_code = false;
                    }
                }
                RawInline::FormatBarrier => {
                    has_fmt_or_special = true;
                    prev_was_code = false;
                    let mut pending = Vec::with_capacity(out.len());
                    pending.append(out);
                    settle(&mut settled, &mut stable, pending);
                }
                RawInline::FldBegin
                | RawInline::FldSeparate
                | RawInline::FldEnd
                | RawInline::FldInstr(_) => {}
            }
        }
        let combined = if settled.is_empty() {
            let mut exact = Vec::with_capacity(out.len());
            exact.append(out);
            exact
        } else {
            settled.append(out);
            settled
        };
        if !has_fmt_or_special {
            return (combined, false);
        }
        let merged_fmt = normalize_inline_list(combined);
        if lift_is_noop(&merged_fmt) {
            (merged_fmt, false)
        } else {
            (
                lift_edge_spaces_out_of_formatting_unchecked(merged_fmt),
                true,
            )
        }
    }

    /// Returns `true` if [`Converter::wrap_rendered_run`] puts the
    /// inlines of a run with `props` in formatting or a span.
    #[inline]
    fn wraps_run(&self, props: &RunProps) -> bool {
        props.is_code_char()
            || props.is_on(RunFlag::Underline)
            || props.is_on(RunFlag::Rtl)
            || props.vert_align().is_some()
            || props.is_strikeout()
            || props.is_on(RunFlag::SmallCaps)
            || props.is_on(RunFlag::Highlight)
            || props.is_on(RunFlag::Bold)
            || props.is_on(RunFlag::Italic)
            || (self.keep_styles()
                && props
                    .style_name()
                    .is_some_and(|name| !is_default_char_style(name)))
    }

    /// Wraps `out[floor..]` in <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->'s nesting order (innermost -> outermost),
    /// keeping spaces inside so adjacent runs sharing an outer wrapper merge cleanly
    /// before edge spaces are lifted out.
    fn wrap_rendered_run(&self, props: &RunProps, out: &mut Vec<Inline>, floor: usize) {
        let mut inlines: Vec<Inline> = out.drain(floor..).collect();
        let mut wrapped: Option<Inline> = None;

        macro_rules! wrap_with {
            ($ctor:expr) => {
                let inner = match wrapped.take() {
                    Some(w) => vec![w],
                    None => std::mem::take(&mut inlines),
                };
                wrapped = Some($ctor(inner));
            };
        }

        if props.is_on(RunFlag::Underline) {
            wrap_with!(Inline::Underline);
        }
        match props.vert_align() {
            Some(VertAlign::Superscript) => {
                wrap_with!(Inline::Superscript);
            }
            Some(VertAlign::Subscript) => {
                wrap_with!(Inline::Subscript);
            }
            _ => {}
        }
        if props.is_on(RunFlag::Rtl) {
            wrap_with!(|v| Inline::span(
                Attr::new("", vec![], vec![("dir".into(), "rtl".into())]),
                v
            ));
        }
        if props.is_strikeout() {
            wrap_with!(Inline::Strikeout);
        }
        if props.is_on(RunFlag::SmallCaps) {
            wrap_with!(Inline::SmallCaps);
        }
        if props.is_on(RunFlag::Highlight) {
            wrap_with!(|v| Inline::span(Attr::new("", vec!["mark".into()], vec![]), v));
        }
        if props.is_on(RunFlag::Bold) {
            wrap_with!(Inline::Strong);
        }
        if props.is_on(RunFlag::Italic) {
            wrap_with!(Inline::Emph);
        }
        if self.keep_styles()
            && let Some(style_name) = props.style_name()
            && !is_default_char_style(style_name)
        {
            wrap_with!(|v| Inline::span(
                Attr::new(
                    "",
                    vec![],
                    vec![("custom-style".into(), weavon_ast::Text::new(style_name))],
                ),
                v,
            ));
        }

        if let Some(w) = wrapped {
            out.push(w);
        } else {
            out.extend(inlines);
        }
    }

    #[cfg(test)]
    fn render_run_keeping_spaces(
        &self,
        props: &RunProps,
        atoms: impl IntoIterator<Item = RunAtom>,
        text_buf: &str,
        out: &mut Vec<Inline>,
    ) {
        let mut buf: Vec<RunAtom> = atoms.into_iter().collect();
        let range = 0..buf.len();
        if !props.has_formatting() {
            let floor = out.len();
            push_atom_range(&mut buf, text_buf, range, out, floor);
            return;
        }
        if props.is_code_char() {
            let mut text = Text::default();
            let mut trailing = Vec::new();
            collect_code_atom_range(&mut buf, text_buf, range, &mut text, &mut trailing);
            finish_code_run(props, text, trailing, out);
            return;
        }
        let floor = out.len();
        push_atom_range(&mut buf, text_buf, range, out, floor);
        if out.len() > floor && self.wraps_run(props) {
            self.wrap_rendered_run(props, out, floor);
        }
    }
}

#[inline(always)]
fn take_atom(atom: &mut RunAtom) -> RunAtom {
    std::mem::replace(atom, RunAtom::Tab)
}

fn collect_code_atom_range(
    atoms: &mut [RunAtom],
    text_buf: &str,
    range: Range<usize>,
    text: &mut Text,
    trailing: &mut Vec<Inline>,
) {
    for atom in &mut atoms[range] {
        match take_atom(atom) {
            RunAtom::Text(r) => text.push_str(&text_buf[r]),
            RunAtom::Tab => text.push('\t'),
            RunAtom::LineBreak => text.push('\n'),
            RunAtom::Inline(inl) => trailing.push(*inl),
        }
    }
}

fn finish_code_run(props: &RunProps, text: Text, trailing: Vec<Inline>, out: &mut Vec<Inline>) {
    let align = props.vert_align();
    let highlight = props.is_on(RunFlag::Highlight);
    if !matches!(align, Some(VertAlign::Superscript | VertAlign::Subscript)) && !highlight {
        if !text.is_empty() {
            out.push(Inline::code(Attr::default(), text));
        }
        out.extend(trailing);
        return;
    }
    let mut res = Vec::with_capacity(usize::from(!text.is_empty()) + trailing.len());
    if !text.is_empty() {
        res.push(Inline::code(Attr::default(), text));
    }
    res.extend(trailing);
    match align {
        Some(VertAlign::Superscript) => res = vec![Inline::Superscript(res)],
        Some(VertAlign::Subscript) => res = vec![Inline::Subscript(res)],
        _ => {}
    }
    if highlight {
        res = vec![Inline::span(
            Attr::new("", vec!["mark".into()], vec![]),
            res,
        )];
    }
    out.extend(res);
}

fn push_atom_range(
    atoms: &mut [RunAtom],
    text_buf: &str,
    range: Range<usize>,
    out: &mut Vec<Inline>,
    floor: usize,
) -> bool {
    let mut saw_inline = false;
    for atom in &mut atoms[range] {
        match take_atom(atom) {
            RunAtom::Text(r) => {
                let _ = push_text_tokens(&text_buf[r], out, floor);
            }
            RunAtom::Tab => push_merging_space_after(out, floor, Inline::Space),
            RunAtom::LineBreak => out.push(Inline::LineBreak),
            RunAtom::Inline(inline) => {
                saw_inline = true;
                push_normalized_after(out, floor, *inline);
            }
        }
    }
    saw_inline
}

pub(super) fn tokenize_plain_inlines(text: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    for (idx, word) in text.split_whitespace().enumerate() {
        if idx > 0 {
            out.push(Inline::Space);
        }
        out.push(Inline::Str(weavon_ast::Text::new(word)));
    }
    out
}

pub(super) fn tokenize_text_preserving_edges(text: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    push_text_tokens(text, &mut out, 0);
    out
}

/// Pushes the tokens of `tokenize_text_preserving_edges(text)` with
/// [`push_normalized_after`]. The result is the same: the normalization
/// merges adjacent spaces as the tokenizer does.
/// Returns `true` if at least one non-whitespace `Inline::Str` token was emitted.
#[inline]
pub(super) fn push_text_tokens(text: &str, out: &mut Vec<Inline>, floor: usize) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() == 1 && bytes[0] == b' ' {
        push_merging_space_after(out, floor, Inline::Space);
        return false;
    }
    let len = bytes.len();
    let mut i = 0;
    let mut pushed_word = false;
    let mut can_merge_prev_str = out.len() > floor && matches!(out.last(), Some(Inline::Str(_)));
    while i < len {
        let start = i;
        while i < len {
            let b = bytes[i];
            if b <= b' ' && matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                break;
            }
            i += 1;
        }
        if i > start {
            pushed_word = true;
            let word = &text[start..i];
            if can_merge_prev_str {
                can_merge_prev_str = false;
                if let Some(Inline::Str(prev)) = out.last_mut() {
                    prev.push_str(word);
                }
            } else {
                out.push(Inline::Str(Text::from(word)));
            }
            // Fast path: single ASCII space between two non-whitespace words.
            if i + 1 < len && bytes[i] == b' ' && bytes[i + 1] > b' ' {
                out.push(Inline::Space);
                i += 1;
                continue;
            }
        }
        can_merge_prev_str = false;
        if i < len {
            let ws_start = i;
            let mut is_soft = false;
            while i < len {
                let b = bytes[i];
                if b > b' ' {
                    break;
                }
                if b == b'\n' || b == b'\r' {
                    is_soft = true;
                } else if b != b' ' && b != b'\t' {
                    break;
                }
                i += 1;
            }
            let space = if is_soft {
                Inline::SoftBreak
            } else {
                Inline::Space
            };
            if ws_start == 0 {
                push_merging_space_after(out, floor, space);
            } else {
                out.push(space);
            }
        }
    }
    pushed_word
}

#[inline(always)]
pub(super) fn is_space(inline: &Inline) -> bool {
    matches!(inline, Inline::Space | Inline::SoftBreak)
}

/// Pushes `inline` and merges adjacent white space, as Pandoc does: a
/// `SoftBreak` takes the place of a `Space`.
#[inline(always)]
fn push_merging_space(out: &mut Vec<Inline>, inline: Inline) {
    push_merging_space_after(out, 0, inline);
}

/// As [`push_merging_space`] for the list `out[floor..]`.
#[inline(always)]
fn push_merging_space_after(out: &mut Vec<Inline>, floor: usize, inline: Inline) {
    if out.len() > floor
        && is_space(&inline)
        && let Some(last) = out.last_mut()
        && is_space(last)
    {
        if matches!(inline, Inline::SoftBreak) {
            *last = inline;
        }
        return;
    }
    out.push(inline);
}

pub(super) fn flatten_code_inlines(
    items: &[RawInline],
    atoms: &[RunAtom],
    text_buf: &str,
) -> Vec<Inline> {
    let mut text = Text::default();
    fn collect(items: &[RawInline], atoms: &[RunAtom], text_buf: &str, out: &mut Text) {
        for item in items {
            match item {
                RawInline::Run { atoms: range, .. } => {
                    for atom in &atoms[range.clone()] {
                        match atom {
                            RunAtom::Text(r) => out.push_str(&text_buf[r.clone()]),
                            RunAtom::Tab => out.push('\t'),
                            RunAtom::LineBreak => out.push('\n'),
                            RunAtom::Inline(_) => {}
                        }
                    }
                }
                RawInline::Tracked { items, .. } | RawInline::Link { items, .. } => {
                    collect(items, atoms, text_buf, out);
                }
                _ => {}
            }
        }
    }
    collect(items, atoms, text_buf, &mut text);
    if text.is_empty() {
        Vec::new()
    } else {
        vec![Inline::Str(text)]
    }
}

/// Normalizes an inline list by merging adjacent `Str`, collapsing `Space`,
/// and merging adjacent identical formatting wrappers (including across a
/// single `Space`, commuting nested single-child formatting wrappers when
/// both sides share an outer style).
pub(super) fn normalize_inline_list(inlines: Vec<Inline>) -> Vec<Inline> {
    #[cfg(test)]
    tests::WORK_ITEMS.with(|count| count.set(count.get() + inlines.len()));
    // A list with no merging neighbors is its own normal form.
    if !inlines.windows(2).any(|pair| merges(&pair[0], &pair[1])) {
        return inlines;
    }
    let mut out: Vec<Inline> = Vec::with_capacity(inlines.len());
    for inl in inlines {
        push_normalized_inline(&mut out, inl);
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FmtTag {
    Emph,
    Strong,
    Underline,
    Strikeout,
    SmallCaps,
    Superscript,
    Subscript,
    Mark,
}

fn formatted_parts(inline: &Inline) -> Option<(FmtTag, &[Inline])> {
    match inline {
        Inline::Emph(v) => Some((FmtTag::Emph, v)),
        Inline::Strong(v) => Some((FmtTag::Strong, v)),
        Inline::Underline(v) => Some((FmtTag::Underline, v)),
        Inline::Strikeout(v) => Some((FmtTag::Strikeout, v)),
        Inline::SmallCaps(v) => Some((FmtTag::SmallCaps, v)),
        Inline::Superscript(v) => Some((FmtTag::Superscript, v)),
        Inline::Subscript(v) => Some((FmtTag::Subscript, v)),
        Inline::Span(b)
            if b.0.id.is_empty()
                && b.0.attributes.is_empty()
                && b.0.classes.as_slice() == ["mark"] =>
        {
            Some((FmtTag::Mark, &b.1))
        }
        _ => None,
    }
}

fn formatted_parts_mut(inline: &mut Inline) -> Option<(FmtTag, &mut Vec<Inline>)> {
    match inline {
        Inline::Emph(v) => Some((FmtTag::Emph, v)),
        Inline::Strong(v) => Some((FmtTag::Strong, v)),
        Inline::Underline(v) => Some((FmtTag::Underline, v)),
        Inline::Strikeout(v) => Some((FmtTag::Strikeout, v)),
        Inline::SmallCaps(v) => Some((FmtTag::SmallCaps, v)),
        Inline::Superscript(v) => Some((FmtTag::Superscript, v)),
        Inline::Subscript(v) => Some((FmtTag::Subscript, v)),
        Inline::Span(b)
            if b.0.id.is_empty()
                && b.0.attributes.is_empty()
                && b.0.classes.as_slice() == ["mark"] =>
        {
            Some((FmtTag::Mark, &mut b.1))
        }
        _ => None,
    }
}

/// Returns `true` if [`push_normalized_inline`] changes `prev` when it
/// pushes `next` after it, instead of only pushing `next`.
#[inline]
fn merges(prev: &Inline, next: &Inline) -> bool {
    match (prev, next) {
        (Inline::Str(_), Inline::Str(_)) => true,
        (Inline::Str(_), _) | (_, Inline::Str(_)) => false,
        (Inline::Space | Inline::SoftBreak, Inline::Space | Inline::SoftBreak) => true,
        (Inline::Space | Inline::SoftBreak, _) | (_, Inline::Space | Inline::SoftBreak) => false,
        (Inline::Code(b1), Inline::Code(b2)) => b1.0 == b2.0,
        _ => merges_formatted(prev, next),
    }
}

fn merges_formatted(prev: &Inline, next: &Inline) -> bool {
    if let Some((tag_a, children_a)) = formatted_parts(prev)
        && let Some((tag_b, children_b)) = formatted_parts(next)
        && (tag_a == tag_b
            || can_peel_format_tag(children_b, tag_a)
            || can_peel_format_tag(children_a, tag_b))
    {
        return true;
    }
    false
}

/// Returns `true` if [`peel_format_tag`] gives `Some` for `children`.
fn can_peel_format_tag(children: &[Inline], target: FmtTag) -> bool {
    let [child] = children else {
        return false;
    };
    let Some((tag, inner)) = formatted_parts(child) else {
        return false;
    };
    tag == target || can_peel_format_tag(inner, target)
}

pub(super) fn push_normalized_inline(out: &mut Vec<Inline>, inl: Inline) {
    push_normalized_after(out, 0, inl);
}

/// As [`push_normalized_inline`] for the list `out[floor..]`: the items
/// before `floor` do not change.
fn push_normalized_after(out: &mut Vec<Inline>, floor: usize, mut inl: Inline) {
    let has_prev = out.len() > floor;
    // Merge in place to avoid repeated normalization of a growing run.
    if has_prev
        && let Some(prev) = out.last_mut()
        && let Some((tag_a, children_a)) = formatted_parts_mut(prev)
        && let Some((tag_b, children_b)) = formatted_parts_mut(&mut inl)
    {
        if tag_a == tag_b {
            for child in std::mem::take(children_b) {
                push_normalized_inline(children_a, child);
            }
            return;
        }
        if let Some(peeled_b) = peel_format_tag(tag_b, children_b, tag_a) {
            push_normalized_inline(children_a, peeled_b);
            return;
        }
        if let Some(peeled_a) = peel_format_tag(tag_a, children_a, tag_b) {
            out.pop();
            let mut combined = vec![peeled_a];
            for child in std::mem::take(children_b) {
                push_normalized_inline(&mut combined, child);
            }
            push_normalized_after(out, floor, rewrap_formatted(tag_b, combined));
            return;
        }
    }

    let last = if has_prev { out.last_mut() } else { None };
    match (last, inl) {
        (Some(Inline::Str(prev)), Inline::Str(next)) => prev.push_str(&next),
        (Some(Inline::Code(b1)), Inline::Code(b2)) if b1.0 == b2.0 => {
            b1.1.push_str(&b2.1);
        }
        (_, other) => push_merging_space_after(out, floor, other),
    }
}

/// Applies a `_GoBack` barrier to `settled` followed by `pending`, as
/// `lift_outer_edge_spaces(normalize_inline_list(..))` does for the whole
/// list, in time for the changed items only.
///
/// The items before `stable` do not change in a lift, and no two of them
/// merge. A lift of a later item can expose a formatting chain that merges
/// with a neighbor or that the next lift changes, so the next barrier
/// pushes and lifts the items from `stable` again.
fn settle(settled: &mut Vec<Inline>, stable: &mut usize, pending: Vec<Inline>) {
    let again = settled.split_off(*stable);
    // A push changes only the last items of `settled`. It appends a new item
    // or ends with its changed items, so the length shows the first change.
    let mut touched = settled.len();
    for inl in again.into_iter().chain(pending) {
        push_normalized_inline(settled, inl);
        touched = touched.min(settled.len().saturating_sub(1));
    }
    let changed = settled.split_off(touched);
    *stable = touched + changed.iter().take_while(|inl| is_lifted(inl)).count();
    for item in lift_outer_edge_spaces(changed) {
        push_merging_space(settled, item);
    }
}

/// Returns `true` if [`lift_outer_edge_spaces`] does not change `inl`.
fn is_lifted(inl: &Inline) -> bool {
    let Some((_, children)) = formatted_parts(inl) else {
        return true;
    };
    match children {
        [] => false,
        [only] if formatted_parts(only).is_some() => is_lifted(only),
        [first, ..] => !is_space(first) && !children.last().is_some_and(is_space),
    }
}

/// Lifts leading and trailing spaces only through outermost single-child
/// formatting chains (used at `_GoBack` barriers before subsequent runs merge).
fn lift_outer_edge_spaces(inlines: Vec<Inline>) -> Vec<Inline> {
    #[cfg(test)]
    tests::WORK_ITEMS.with(|count| count.set(count.get() + inlines.len()));
    fn lift_single_chain(mut inl: Inline) -> Vec<Inline> {
        let Some((tag, children)) = formatted_parts_mut(&mut inl) else {
            return vec![inl];
        };
        let inner = std::mem::take(children);
        let unwrapped = match <[Inline; 1]>::try_from(inner) {
            Ok([only]) => lift_single_chain(only),
            Err(many) => many,
        };
        wrap_moving_spaces(unwrapped, |core| rewrap_formatted(tag, core))
    }

    let mut out = Vec::with_capacity(inlines.len());
    for inl in inlines {
        for item in lift_single_chain(inl) {
            push_merging_space(&mut out, item);
        }
    }
    out
}

/// Moves leading and trailing spaces outside formatting. Keeps spaces inside
/// tracked changes.
fn lift_edge_spaces_out_of_formatting(inlines: Vec<Inline>) -> Vec<Inline> {
    if lift_is_noop(&inlines) {
        return inlines;
    }
    lift_edge_spaces_out_of_formatting_unchecked(inlines)
}

fn lift_edge_spaces_out_of_formatting_unchecked(inlines: Vec<Inline>) -> Vec<Inline> {
    let mut out = Vec::with_capacity(inlines.len());
    for mut inl in inlines {
        let lifted = if let Some((tag, children)) = formatted_parts_mut(&mut inl) {
            let inner = lift_edge_spaces_out_of_formatting(std::mem::take(children));
            wrap_moving_spaces(inner, |core| rewrap_formatted(tag, core))
        } else {
            match inl {
                Inline::Span(b) if b.0.get("custom-style").is_some() => {
                    let (attr, inner) = *b;
                    let inner = lift_edge_spaces_out_of_formatting(inner);
                    wrap_moving_spaces(inner, |core| Inline::span(attr, core))
                }
                other => {
                    push_merging_space(&mut out, other);
                    continue;
                }
            }
        };
        for item in lifted {
            push_merging_space(&mut out, item);
        }
    }
    out
}

/// Returns `true` if [`lift_edge_spaces_out_of_formatting`] gives `inlines`
/// unchanged: no two adjacent spaces, and each formatting (or custom style
/// span) has a list of children that is not empty, does not start or end
/// with a space, and does not change either.
fn lift_is_noop(inlines: &[Inline]) -> bool {
    let mut prev_space = false;
    for inl in inlines {
        match inl {
            Inline::Str(_) => {
                prev_space = false;
            }
            Inline::Space | Inline::SoftBreak => {
                if prev_space {
                    return false;
                }
                prev_space = true;
            }
            Inline::Emph(v)
            | Inline::Strong(v)
            | Inline::Underline(v)
            | Inline::Strikeout(v)
            | Inline::SmallCaps(v)
            | Inline::Superscript(v)
            | Inline::Subscript(v) => {
                prev_space = false;
                if !lift_children_ok(v) {
                    return false;
                }
            }
            Inline::Span(b)
                if (b.0.id.is_empty()
                    && b.0.attributes.is_empty()
                    && b.0.classes.as_slice() == ["mark"])
                    || b.0.get("custom-style").is_some() =>
            {
                prev_space = false;
                if !lift_children_ok(&b.1) {
                    return false;
                }
            }
            _ => {
                prev_space = false;
            }
        }
    }
    true
}

#[inline]
fn lift_children_ok(children: &[Inline]) -> bool {
    children.first().is_some_and(|first| !is_space(first))
        && children.last().is_some_and(|last| !is_space(last))
        && lift_is_noop(children)
}

fn rewrap_formatted(tag: FmtTag, inner: Vec<Inline>) -> Inline {
    match tag {
        FmtTag::Emph => Inline::Emph(inner),
        FmtTag::Strong => Inline::Strong(inner),
        FmtTag::Underline => Inline::Underline(inner),
        FmtTag::Strikeout => Inline::Strikeout(inner),
        FmtTag::SmallCaps => Inline::SmallCaps(inner),
        FmtTag::Superscript => Inline::Superscript(inner),
        FmtTag::Subscript => Inline::Subscript(inner),
        FmtTag::Mark => Inline::span(Attr::new("", vec!["mark".into()], vec![]), inner),
    }
}

fn peel_format_tag(outer: FmtTag, children: &[Inline], target: FmtTag) -> Option<Inline> {
    let [child] = children else {
        return None;
    };
    let (tag, inner) = formatted_parts(child)?;
    if tag == target {
        return Some(rewrap_formatted(outer, inner.to_vec()));
    }
    let deeper = peel_format_tag(tag, inner, target)?;
    Some(rewrap_formatted(outer, vec![deeper]))
}

#[inline]
pub(super) fn trim_para_edges_in_place(inlines: &mut Vec<Inline>) {
    if let Some(first) = inlines.first()
        && matches!(first, Inline::Space | Inline::SoftBreak | Inline::LineBreak)
    {
        let start = inlines
            .iter()
            .take_while(|i| matches!(i, Inline::Space | Inline::SoftBreak | Inline::LineBreak))
            .count();
        inlines.drain(..start);
    }
    while matches!(
        inlines.last(),
        Some(Inline::Space | Inline::SoftBreak | Inline::LineBreak)
    ) {
        inlines.pop();
    }
}

pub(super) fn trim_para_edges(mut inlines: Vec<Inline>) -> Vec<Inline> {
    trim_para_edges_in_place(&mut inlines);
    inlines
}

fn wrap_moving_spaces(
    mut inlines: Vec<Inline>,
    wrap: impl FnOnce(Vec<Inline>) -> Inline,
) -> Vec<Inline> {
    let mut out = Vec::new();
    let lead = inlines.iter().take_while(|i| is_space(i)).count();
    let leading: Vec<Inline> = inlines.drain(..lead).collect();
    let mut trailing = Vec::new();
    while inlines.last().is_some_and(is_space) {
        if let Some(sp) = inlines.pop() {
            trailing.push(sp);
        }
    }
    out.extend(leading);
    if !inlines.is_empty() {
        out.push(wrap(inlines));
    }
    out.extend(trailing);
    out
}

fn emit_wrapped_moving_spaces(
    mut inlines: Vec<Inline>,
    out: &mut Vec<Inline>,
    wrap: impl FnOnce(Vec<Inline>) -> Inline,
) {
    let lead = inlines.iter().take_while(|i| is_space(i)).count();
    if lead > 0 {
        for sp in inlines.drain(..lead) {
            push_merging_space(out, sp);
        }
    }
    let mut has_tail = false;
    let mut tail_soft = false;
    while inlines.last().is_some_and(is_space) {
        if let Some(sp) = inlines.pop() {
            has_tail = true;
            if matches!(sp, Inline::SoftBreak) {
                tail_soft = true;
            }
        }
    }
    if !inlines.is_empty() {
        out.push(wrap(inlines));
    }
    if has_tail {
        push_merging_space(
            out,
            if tail_soft {
                Inline::SoftBreak
            } else {
                Inline::Space
            },
        );
    }
}

fn is_default_char_style(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "default paragraph font" | "hyperlink" | "footnote reference" | "endnote reference"
    )
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::{BTreeMap, HashMap, HashSet};

    use weavon_archive::zip::{Archive, ArchiveLimits, ArchiveWriter};
    use weavon_ast::Text;
    use weavon_core::{Context, Extension, ReaderOptions};

    use super::super::parts::{CommentsPart, NotesPart};
    use super::super::{ChangeInfo, DEFAULT_PAGE_WIDTH};
    use super::*;
    use crate::numbering::Numbering;
    use crate::styles::StyleSheet;

    thread_local! {
        pub(super) static WORK_ITEMS: Cell<usize> = const { Cell::new(0) };
    }

    fn with_converter<R>(keep_styles: bool, f: impl FnOnce(&mut Converter<'_, '_>) -> R) -> R {
        let bytes = ArchiveWriter::new().finish().unwrap();
        let mut archive = super::super::PartSource::Zip(Box::new(
            Archive::open(&bytes, ArchiveLimits::default()).unwrap(),
        ));
        let mut context = Context::pure();
        let mut options = ReaderOptions::default();
        if keep_styles {
            options.extensions.enable(Extension::Styles);
        }
        let notes = NotesPart::default();
        let mut converter = Converter {
            shadow: None,
            archive: &mut archive,
            context: &mut context,
            options: &options,
            styles: &StyleSheet::default(),
            numbering: &Numbering::default(),
            footnotes: &notes,
            endnotes: &notes,
            comments: &CommentsPart::default(),
            active_notes: Default::default(),
            active_comments: HashSet::new(),
            expanded_nodes_used: 0,
            max_expanded_nodes: usize::MAX,
            expanded_text_bytes_used: 0,
            max_expanded_text_bytes: u64::MAX,
            media_cache: HashMap::new(),
            raw_scratch: Vec::new(),
            run_atoms: Vec::new(),
            run_text_buf: String::new(),
            inline_scratch: Vec::new(),
            table_cells_used: 0,
            depth: 0,
            page_width: DEFAULT_PAGE_WIDTH,
            references: BTreeMap::new(),
            loose_comments: None,
            has_anchors: false,
            anchor_count: 0,
            has_hash_links: false,
            heading_bookmarks: Vec::new(),
            has_notes: false,
            has_tracked_changes: false,
            has_comments: false,
            has_mergeable_para: false,
            moved_mark_text: Vec::new(),
            has_bibl: false,
            has_needs_normalize: false,
            has_meta_divs: false,
            has_headings: false,
            has_nested_headings: false,
            needs_post_trim: false,
            in_code_para: false,
        };
        f(&mut converter)
    }

    /// The `render_raw_inlines` before the incremental barrier: each barrier
    /// normalizes and lifts all of the output again.
    fn render_reference(
        conv: &Converter<'_, '_>,
        items: Vec<RawInline>,
        atoms: &[RunAtom],
        text_buf: &str,
    ) -> Vec<Inline> {
        let mut merged: Vec<RawInline> = Vec::with_capacity(items.len());
        let mut merged_atoms = Vec::new();
        for item in items {
            if let RawInline::Run {
                props,
                atoms: range,
            } = item
            {
                let start = merged_atoms.len();
                merged_atoms.extend_from_slice(&atoms[range]);
                if let Some(RawInline::Run {
                    props: prev,
                    atoms: prev_range,
                }) = merged.last_mut()
                    && *prev == props
                {
                    prev_range.end = merged_atoms.len();
                } else {
                    merged.push(RawInline::Run {
                        props,
                        atoms: start..merged_atoms.len(),
                    });
                }
            } else {
                merged.push(item);
            }
        }
        let mut out = Vec::new();
        for item in merged {
            match item {
                RawInline::Run {
                    props,
                    atoms: range,
                } => {
                    let mut run = Vec::new();
                    conv.render_run_keeping_spaces(
                        &props,
                        merged_atoms[range].iter().cloned(),
                        text_buf,
                        &mut run,
                    );
                    out.extend(run);
                }
                RawInline::Inline(inl) => out.push(inl),
                RawInline::Tracked { class, info, items } => {
                    let inner = render_reference(conv, items, atoms, text_buf);
                    out.push(make_change_span(class, &info, inner));
                }
                RawInline::Link {
                    target,
                    title,
                    items,
                } => {
                    let inner = render_reference(conv, items, atoms, text_buf);
                    emit_wrapped_moving_spaces(inner, &mut out, |core| {
                        Inline::link(
                            Attr::default(),
                            core,
                            Target::new(target.clone(), title.clone()),
                        )
                    });
                }
                RawInline::FormatBarrier => {
                    out = lift_outer_edge_spaces(normalize_inline_list(out));
                }
                RawInline::FldBegin
                | RawInline::FldSeparate
                | RawInline::FldEnd
                | RawInline::FldInstr(_) => {}
            }
        }
        lift_edge_spaces_out_of_formatting(normalize_inline_list(out))
    }

    struct Random(u64);

    impl Random {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }

        fn flag(&mut self) -> Option<bool> {
            (self.below(3) == 0).then_some(true)
        }

        fn props(&mut self) -> RunProps {
            RunProps::default()
                .with_flag(RunFlag::Bold, self.flag())
                .with_flag(RunFlag::Italic, self.flag())
                .with_flag(RunFlag::Underline, self.flag())
                .with_flag(RunFlag::Strike, self.flag())
                .with_flag(RunFlag::SmallCaps, self.flag())
                .with_flag(RunFlag::Highlight, self.flag())
                .with_align(match self.below(6) {
                    0 => Some(VertAlign::Superscript),
                    1 => Some(VertAlign::Subscript),
                    _ => None,
                })
                .with_style(
                    (self.below(6) == 0).then_some("Strong Text"),
                    if self.below(12) == 0 {
                        crate::styles::StyleNames::from(vec!["Verbatim Char".into()])
                    } else {
                        crate::styles::StyleNames::new()
                    },
                )
        }

        fn atom(&mut self, text_buf: &mut String) -> RunAtom {
            const TEXTS: [&str; 7] = ["a", "b c", " ", " d", "e ", "\n", "  f  "];
            match self.below(10) {
                0 => RunAtom::Tab,
                1 => RunAtom::LineBreak,
                _ => {
                    let s = TEXTS[self.below(TEXTS.len() as u64) as usize];
                    let start = text_buf.len();
                    text_buf.push_str(s);
                    RunAtom::Text(start..text_buf.len())
                }
            }
        }

        fn items(
            &mut self,
            depth: u32,
            atoms: &mut Vec<RunAtom>,
            text_buf: &mut String,
        ) -> Vec<RawInline> {
            let count = self.below(if depth == 0 { 14 } else { 5 });
            (0..count)
                .map(|_| self.item(depth, atoms, text_buf))
                .collect()
        }

        fn item(
            &mut self,
            depth: u32,
            atoms: &mut Vec<RunAtom>,
            text_buf: &mut String,
        ) -> RawInline {
            match self.below(20) {
                0..=8 => {
                    let props = self.props();
                    let start = atoms.len();
                    atoms.extend((0..=self.below(3)).map(|_| self.atom(text_buf)));
                    RawInline::Run {
                        props,
                        atoms: start..atoms.len(),
                    }
                }
                9..=15 => RawInline::FormatBarrier,
                16 => RawInline::Inline(Inline::Space),
                17 if depth == 0 => RawInline::Link {
                    target: "#t".into(),
                    title: Text::default(),
                    items: self.items(depth + 1, atoms, text_buf),
                },
                18 if depth == 0 => RawInline::Tracked {
                    class: "insertion",
                    info: ChangeInfo {
                        author: "A".into(),
                        date: Text::default(),
                    },
                    items: self.items(depth + 1, atoms, text_buf),
                },
                _ => RawInline::Inline(Inline::Str("g".into())),
            }
        }
    }

    fn run(
        props: RunProps,
        text: &str,
        atoms: &mut Vec<RunAtom>,
        text_buf: &mut String,
    ) -> RawInline {
        let start = atoms.len();
        let t_start = text_buf.len();
        text_buf.push_str(text);
        atoms.push(RunAtom::Text(t_start..text_buf.len()));
        RawInline::Run {
            props,
            atoms: start..atoms.len(),
        }
    }

    #[test]
    fn incremental_barriers_match_the_full_renormalization() {
        let underline = RunProps::default().with_flag(RunFlag::Underline, Some(true));
        let bold_underline = underline.clone().with_flag(RunFlag::Bold, Some(true));
        let italic_underline = underline.clone().with_flag(RunFlag::Italic, Some(true));
        let mut atoms = Vec::new();
        let mut text_buf = String::new();
        let initial = vec![
            run(bold_underline, "y", &mut atoms, &mut text_buf),
            run(italic_underline, "a", &mut atoms, &mut text_buf),
            RawInline::FormatBarrier,
            run(underline.clone(), "z ", &mut atoms, &mut text_buf),
            RawInline::FormatBarrier,
            run(underline, " w", &mut atoms, &mut text_buf),
        ];
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        let cases = std::iter::once((initial, atoms, text_buf)).chain((0..20_000).map(|_| {
            let mut atoms = Vec::new();
            let mut text_buf = String::new();
            let items = random.items(0, &mut atoms, &mut text_buf);
            (items, atoms, text_buf)
        }));
        for (index, (items, atoms, text_buf)) in cases.enumerate() {
            let keep_styles = index % 2 == 1;
            let (expected, actual) = with_converter(keep_styles, |conv| {
                (render_reference(conv, items.clone(), &atoms, &text_buf), {
                    conv.run_atoms = atoms;
                    conv.run_text_buf = text_buf;
                    conv.render_raw_inlines(&mut items.clone())
                })
            });
            assert_eq!(actual, expected, "case {index}: {items:?}");
        }
    }

    #[test]
    fn many_barriers_in_one_paragraph_take_linear_work() {
        const PAIRS: usize = 50_000;
        let bold = RunProps::default().with_flag(RunFlag::Bold, Some(true));
        let mut atoms = Vec::new();
        let mut text_buf = String::new();
        let mut items: Vec<RawInline> = (0..PAIRS)
            .flat_map(|index| {
                let props = if index % 2 == 0 {
                    bold.clone()
                } else {
                    RunProps::default()
                };
                [
                    run(props, "a ", &mut atoms, &mut text_buf),
                    RawInline::FormatBarrier,
                ]
            })
            .collect();
        WORK_ITEMS.with(|count| count.set(0));
        let inlines = with_converter(false, |conv| {
            conv.run_atoms = atoms;
            conv.run_text_buf = text_buf;
            conv.render_raw_inlines(&mut items)
        });
        let work = WORK_ITEMS.with(Cell::get);
        assert_eq!(inlines.len(), 2 * PAIRS);
        assert!(
            work <= 10 * PAIRS,
            "{work} normalized or lifted items for {PAIRS} barriers"
        );
    }

    #[test]
    fn empty_hyperlink_does_not_split_adjacent_inline_code() {
        let code_props = RunProps::default().with_style(
            Some("VerbatimChar"),
            crate::styles::StyleNames::from(vec!["VerbatimChar".into()]),
        );
        assert!(code_props.is_code_char());

        let mut atoms = Vec::new();
        let mut text_buf = String::new();
        let mut items = vec![
            run(code_props.clone(), "a", &mut atoms, &mut text_buf),
            RawInline::Link {
                target: Text::from("#x"),
                title: Text::default(),
                items: Vec::new(),
            },
            run(code_props, "b", &mut atoms, &mut text_buf),
        ];
        let inlines = with_converter(false, |conv| {
            conv.run_atoms = atoms;
            conv.run_text_buf = text_buf;
            conv.render_raw_inlines(&mut items)
        });
        assert_eq!(inlines, vec![Inline::code(Attr::default(), "ab".into())]);
    }
}

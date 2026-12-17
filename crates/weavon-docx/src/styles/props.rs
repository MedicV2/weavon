use super::*;

/// Vertical alignment of a run (`w:vertAlign`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VertAlign {
    /// Normal baseline.
    Baseline,
    /// Superscript.
    Superscript,
    /// Subscript.
    Subscript,
}

/// Run-level formatting properties (`w:rPr`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RunProps {
    pub(super) flags: u32,
    pub(super) style: Option<Arc<RunStyle>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct RunStyle {
    pub(super) font: Option<Arc<str>>,
    pub(super) style_id: Option<Arc<str>>,
    pub(super) style_name: Option<Arc<str>>,
    pub(super) style_names: StyleNames,
}

#[derive(Clone, Copy)]
pub(crate) enum RunFlag {
    Bold,
    Italic,
    Strike,
    DoubleStrike,
    Underline,
    SmallCaps,
    AllCaps,
    Highlight,
    Rtl,
}

impl RunFlag {
    const fn mask(self) -> u32 {
        1 << self as u32
    }
}

impl RunProps {
    // Bits 0 to 8 store values. Bits 9 to 17 distinguish false from unset.
    const PRESENT_SHIFT: u32 = 9;
    const PRESENT_MASK: u32 = 0x1ff << Self::PRESENT_SHIFT;
    const ALIGN_SHIFT: u32 = 18;
    const ALIGN_MASK: u32 = 0b11 << Self::ALIGN_SHIFT;
    pub(super) const CODE_CHAR_BIT: u32 = 1 << 20;
    pub(super) const HYPERLINK_BIT: u32 = 1 << 21;
    const WRAPPER_FLAGS: u32 = RunFlag::Bold.mask()
        | RunFlag::Italic.mask()
        | RunFlag::Strike.mask()
        | RunFlag::DoubleStrike.mask()
        | RunFlag::Underline.mask()
        | RunFlag::SmallCaps.mask()
        | RunFlag::Highlight.mask()
        | RunFlag::Rtl.mask()
        | Self::ALIGN_MASK
        | Self::CODE_CHAR_BIT;

    #[inline]
    pub(crate) fn is_on(&self, flag: RunFlag) -> bool {
        self.flags & flag.mask() != 0
    }

    #[inline]
    pub(crate) fn is_code_char(&self) -> bool {
        self.flags & Self::CODE_CHAR_BIT != 0
    }

    #[inline]
    pub(crate) fn is_hyperlink(&self) -> bool {
        self.flags & Self::HYPERLINK_BIT != 0
    }

    #[inline]
    pub(crate) fn has_formatting(&self) -> bool {
        self.flags & Self::WRAPPER_FLAGS != 0 || self.style.is_some()
    }

    #[inline]
    pub(crate) fn set(&mut self, flag: RunFlag, value: Option<bool>) {
        let bit = flag.mask();
        let present = bit << Self::PRESENT_SHIFT;
        self.flags &= !(bit | present);
        if let Some(on) = value {
            self.flags |= present | (u32::from(on) * bit);
        }
    }

    #[inline]
    pub(crate) fn vert_align(&self) -> Option<VertAlign> {
        match (self.flags & Self::ALIGN_MASK) >> Self::ALIGN_SHIFT {
            1 => Some(VertAlign::Baseline),
            2 => Some(VertAlign::Superscript),
            3 => Some(VertAlign::Subscript),
            _ => None,
        }
    }

    fn set_align(&mut self, align: Option<VertAlign>) {
        let bits = match align {
            None => 0,
            Some(VertAlign::Baseline) => 1,
            Some(VertAlign::Superscript) => 2,
            Some(VertAlign::Subscript) => 3,
        };
        self.flags = (self.flags & !Self::ALIGN_MASK) | (bits << Self::ALIGN_SHIFT);
    }

    #[inline]
    pub(crate) fn font(&self) -> Option<&str> {
        self.style.as_deref()?.font.as_deref()
    }

    #[inline]
    pub(crate) fn style_name(&self) -> Option<&str> {
        self.style.as_deref()?.style_name.as_deref()
    }

    /// Parses a `w:rPr` element.
    pub(crate) fn parse(el: ElemRef<'_>, ns: &DocxNs) -> Self {
        let mut p = Self::default();
        let mut style_id_str: Option<&str> = None;
        Self::parse_into(el, ns, &mut p, &mut style_id_str);
        if let Some(v) = style_id_str {
            Arc::make_mut(p.style.get_or_insert_default()).style_id = Some(Arc::from(v));
        }
        p
    }

    pub(super) fn parse_into<'a>(
        el: ElemRef<'a>,
        ns: &DocxNs,
        p: &mut Self,
        style_id_out: &mut Option<&'a str>,
    ) {
        let mut direct_fonts: Option<ElemRef<'a>> = None;
        let mut nested_before_fonts = false;
        for child in el.elements() {
            if !ns.in_w(child) {
                if direct_fonts.is_none() && child.has_element_children() {
                    nested_before_fonts = true;
                }
                continue;
            }
            match child.known_tag() {
                KnownTag::B => p.set(RunFlag::Bold, Some(ns.toggle_val(child))),
                KnownTag::I => p.set(RunFlag::Italic, Some(ns.toggle_val(child))),
                KnownTag::Rtl => p.set(RunFlag::Rtl, Some(ns.toggle_val(child))),
                KnownTag::Strike => p.set(RunFlag::Strike, Some(ns.toggle_val(child))),
                KnownTag::DStrike => p.set(RunFlag::DoubleStrike, Some(ns.toggle_val(child))),
                KnownTag::U => {
                    let on = match ns.w_attr(child, "val") {
                        None => true,
                        Some(v) => {
                            !(v == "0"
                                || v.eq_ignore_ascii_case("none")
                                || v.eq_ignore_ascii_case("false")
                                || v.eq_ignore_ascii_case("off"))
                        }
                    };
                    p.set(RunFlag::Underline, Some(on));
                }
                KnownTag::SmallCaps => p.set(RunFlag::SmallCaps, Some(ns.toggle_val(child))),
                KnownTag::Caps => p.set(RunFlag::AllCaps, Some(ns.toggle_val(child))),
                KnownTag::VertAlign => {
                    if let Some(v) = ns.w_attr(child, "val") {
                        p.set_align(match v {
                            "superscript" => Some(VertAlign::Superscript),
                            "subscript" => Some(VertAlign::Subscript),
                            "baseline" => Some(VertAlign::Baseline),
                            _ => None,
                        });
                    }
                }
                KnownTag::Highlight => {
                    if let Some(v) = ns.w_attr(child, "val") {
                        p.set(RunFlag::Highlight, Some(!v.eq_ignore_ascii_case("none")));
                    }
                }
                KnownTag::RStyle => {
                    if let Some(v) = ns.w_attr_val(child) {
                        *style_id_out = Some(v);
                    }
                }
                KnownTag::RFonts => {
                    if direct_fonts.is_none() {
                        direct_fonts = Some(child);
                    }
                }
                _ => {
                    if direct_fonts.is_none() && child.has_element_children() {
                        nested_before_fonts = true;
                    }
                }
            }
        }
        let fonts_el = if nested_before_fonts {
            first_fonts(el, ns)
        } else {
            direct_fonts
        };
        if let Some(font) = fonts_el.and_then(|fonts| {
            ns.w_attr(fonts, "ascii")
                .or_else(|| ns.w_attr(fonts, "hAnsi"))
                .or_else(|| ns.w_attr(fonts, "cs"))
        }) {
            Arc::make_mut(p.style.get_or_insert_default()).font = Some(Arc::from(font));
        }
    }

    /// Returns `true` if either `strike` or `dstrike` is active.
    #[inline(always)]
    pub(crate) fn is_strikeout(&self) -> bool {
        self.is_on(RunFlag::Strike) || self.is_on(RunFlag::DoubleStrike)
    }

    /// Overlays `other` (more specific) onto `self` (base).
    #[inline]
    pub(crate) fn overlay(&mut self, other: &RunProps) {
        let present = other.flags & Self::PRESENT_MASK;
        let mut mask = present | (present >> Self::PRESENT_SHIFT);
        if other.flags & Self::ALIGN_MASK != 0 {
            mask |= Self::ALIGN_MASK;
        }
        self.flags = (self.flags & !mask) | other.flags;
        if let Some(other_style) = other.style.as_ref()
            && let Some(font) = other_style.font.as_ref()
        {
            if self.style.is_none()
                && other_style.style_id.is_none()
                && other_style.style_name.is_none()
            {
                self.style = Some(Arc::clone(other_style));
            } else {
                Arc::make_mut(self.style.get_or_insert_default()).font = Some(Arc::clone(font));
            }
        }
    }
}

/// Returns the first `w:rFonts` element at any depth under `el`, in document
/// order. Pandoc also finds the fonts inside `mc:AlternateContent` this way.
fn first_fonts<'a>(el: ElemRef<'a>, ns: &DocxNs) -> Option<ElemRef<'a>> {
    let mut stack: Vec<ElemRef<'a>> = el.elements().collect();
    stack.reverse();
    while let Some(next) = stack.pop() {
        if ns.is_w(next, "rFonts") {
            return Some(next);
        }
        let start = stack.len();
        stack.extend(next.elements());
        stack[start..].reverse();
    }
    None
}

/// Numbering reference (`w:numPr`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NumPr {
    /// `w:numId/@w:val`.
    pub num_id: Text,
    /// `w:ilvl/@w:val` (defaults to `0`).
    pub ilvl: i64,
}

/// Paragraph-level properties (`w:pPr`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ParaProps {
    /// Paragraph style ID (`w:pStyle/@w:val`).
    pub style_id: Option<Arc<str>>,
    /// Numbering properties (`w:numPr`).
    pub num_pr: Option<NumPr>,
    /// Left / start indentation in twips (`w:ind/@w:left` or `@w:start`).
    pub indent_left: Option<i64>,
    /// Hanging indentation in twips (`w:ind/@w:hanging`).
    pub indent_hanging: Option<i64>,
    /// Direct left indent set on the paragraph itself (not inherited from style).
    pub direct_indent_left: Option<i64>,
    /// Direct hanging indent set on the paragraph itself.
    pub direct_indent_hanging: Option<i64>,
    /// Effective left indent of the paragraph's resolved style (before direct `w:ind`).
    pub style_indent_left: i64,
    /// Direct horizontal justification set on the paragraph itself (not inherited from style).
    pub direct_jc: Option<Alignment>,
    /// Whether `w:pStyle` was explicitly specified on the paragraph itself.
    pub has_explicit_style: bool,
    /// Whether the paragraph has a drop-cap frame (`w:framePr/@w:dropCap`).
    pub drop_cap: bool,
}

fn parse_jc_alignment(jc: &str) -> Alignment {
    match jc {
        "left" | "both" => Alignment::AlignLeft,
        "center" => Alignment::AlignCenter,
        "right" => Alignment::AlignRight,
        _ => Alignment::AlignDefault,
    }
}

/// Extra metadata collected in the same single pass over `<w:pPr>`.
#[derive(Clone, Copy, Default)]
pub(crate) struct ParaPrExtras<'a> {
    /// Direct `<w:pStyle w:val="..."/>` style ID (borrowed, zero `Arc` clone).
    pub style_id: Option<&'a str>,
    /// Direct `<w:rPr>` child of `<w:pPr>` (for tracked paragraph mark changes).
    pub r_pr: Option<ElemRef<'a>>,
    /// Whether `<w:pPr>/<w:pBdr>/<w:bottom>` is present.
    pub bottom_border: bool,
}

impl ParaProps {
    /// Parses a `w:pPr` element.
    pub(crate) fn parse(el: ElemRef<'_>, ns: &DocxNs) -> Self {
        let mut p = Self::default();
        let mut style_id_str: Option<&str> = None;
        let mut extras = ParaPrExtras::default();
        Self::parse_direct(el, ns, &mut p, &mut style_id_str, &mut extras);
        if let Some(v) = style_id_str {
            p.style_id = Some(Arc::from(v));
        }
        p
    }

    pub(super) fn parse_direct<'a>(
        el: ElemRef<'a>,
        ns: &DocxNs,
        p: &mut Self,
        style_id_out: &mut Option<&'a str>,
        extras: &mut ParaPrExtras<'a>,
    ) {
        for child in el.elements() {
            if !ns.in_w(child) {
                continue;
            }
            match child.known_tag() {
                KnownTag::PStyle => {
                    if let Some(v) = ns.w_attr_val(child) {
                        *style_id_out = Some(v);
                        p.has_explicit_style = true;
                    }
                }
                KnownTag::NumPr => {
                    let mut num_id = None;
                    let mut ilvl = 0i64;
                    for nc in child.elements() {
                        if !ns.in_w(nc) {
                            continue;
                        }
                        match nc.known_tag() {
                            KnownTag::NumId if num_id.is_none() => {
                                num_id = ns.w_attr_val(nc).map(Text::from);
                            }
                            KnownTag::Ilvl => {
                                if let Some(v) =
                                    ns.w_attr_val(nc).and_then(|v| v.parse::<i64>().ok())
                                {
                                    ilvl = v;
                                }
                            }
                            _ => {}
                        }
                    }
                    if let Some(num_id) = num_id {
                        p.num_pr = Some(NumPr { num_id, ilvl });
                    }
                }
                KnownTag::Ind => {
                    if let Some(v) = ns
                        .w_attr(child, "left")
                        .or_else(|| ns.w_attr(child, "start"))
                        .and_then(|s| s.parse::<i64>().ok())
                    {
                        p.indent_left = Some(v);
                        p.direct_indent_left = Some(v);
                    }
                    if let Some(v) = ns
                        .w_attr(child, "hanging")
                        .and_then(|s| s.parse::<i64>().ok())
                    {
                        p.indent_hanging = Some(v);
                        p.direct_indent_hanging = Some(v);
                    }
                }
                KnownTag::Jc => {
                    if let Some(v) = ns.w_attr_val(child) {
                        p.direct_jc = Some(parse_jc_alignment(v));
                    }
                }
                KnownTag::FramePr => {
                    if let Some(dc) = ns.w_attr(child, "dropCap")
                        && (dc.eq_ignore_ascii_case("drop") || dc.eq_ignore_ascii_case("margin"))
                    {
                        p.drop_cap = true;
                    }
                }
                KnownTag::RPr if extras.r_pr.is_none() => {
                    extras.r_pr = Some(child);
                }
                KnownTag::PBdr if !extras.bottom_border => {
                    let mut sides = child.elements();
                    extras.bottom_border = sides.next().is_some_and(|side| ns.is_w(side, "bottom"))
                        && sides.next().is_none();
                }
                _ => {}
            }
        }
    }

    /// Overlays `other` (more specific) onto `self` (base).
    pub(crate) fn overlay(&mut self, other: &ParaProps) {
        if other.style_id.is_some() {
            self.style_id = other.style_id.clone();
        }
        if other.num_pr.is_some() {
            self.num_pr = other.num_pr.clone();
        }
        if other.indent_left.is_some() {
            self.indent_left = other.indent_left;
        }
        if other.indent_hanging.is_some() {
            self.indent_hanging = other.indent_hanging;
        }
        if other.drop_cap {
            self.drop_cap = true;
        }
    }
}

#[cfg(test)]
impl RunProps {
    pub(crate) fn with_flag(mut self, flag: RunFlag, value: Option<bool>) -> Self {
        self.set(flag, value);
        self
    }

    pub(crate) fn with_style(mut self, name: Option<&str>, names: StyleNames) -> Self {
        if names.is_code_char() {
            self.flags |= Self::CODE_CHAR_BIT;
        }
        if names.is_hyperlink() {
            self.flags |= Self::HYPERLINK_BIT;
        }
        if name.is_some() || names.first().is_some() {
            let style = Arc::make_mut(self.style.get_or_insert_default());
            style.style_name = name.map(Arc::from);
            style.style_names = names;
        }
        self
    }

    pub(crate) fn with_align(mut self, align: Option<VertAlign>) -> Self {
        self.set_align(align);
        self
    }
}

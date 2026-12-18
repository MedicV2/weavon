use super::*;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;

/// The author's box around inline code: padding, border and corner radius.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) struct CodeBox {
    /// The horizontal inset of the pill on each side, in points.
    pub(in super::super) pad_x: f64,
    /// The vertical inset added above and below the pill, in points.
    pub(in super::super) pad_y: f64,
    /// The border color and width, when the author set one.
    pub(in super::super) border: Option<(Rgb, f64)>,
    /// The corner radius of the border, in points.
    pub(in super::super) radius: f64,
}

/// The style of a run of text. The layout interns each style once.
#[derive(Clone, Debug, PartialEq)]
pub(in super::super) struct RunStyle {
    pub(in super::super) size: f64,
    pub(in super::super) bold: bool,
    pub(in super::super) italic: bool,
    pub(in super::super) mono: bool,
    /// The `font-family` list of the run, or `None` for the bundled
    /// faces. See [`Fonts::resolve_family`].
    pub(in super::super) family: Option<FamilyId>,
    pub(in super::super) caps: bool,
    pub(in super::super) color: Rgb,
    pub(in super::super) underline: bool,
    pub(in super::super) strike: bool,
    /// A fill behind the text, for code and marked text.
    pub(in super::super) bg: Option<Rgb>,
    /// The author's padding and border around inline code.
    pub(in super::super) code_box: Option<CodeBox>,
    /// The size factor of superscript and subscript text.
    pub(in super::super) scale: f64,
    /// The baseline shift, as a fraction of `size`.
    pub(in super::super) rise: f64,
    pub(in super::super) link: Option<usize>,
    /// Optional CJK emphasis mark style (`text-emphasis`).
    pub(in super::super) emphasis: Option<EmphasisStyle>,
    /// The CJK chain that the run of CJK text of this style selected. See
    /// [`Fonts::cjk_run_font`].
    pub(in super::super) cjk: u16,
}

impl RunStyle {
    /// The font of this style, with its `font-family` list.
    pub(in super::super) fn font(&self) -> Font {
        Font::pick(self.bold, self.italic, self.mono)
            .with_cjk(self.cjk)
            .with_family(self.family)
    }

    /// Sets the `font-family` list. The first choice of the list decides
    /// the monospaced spacing; without a choice the names decide it.
    pub(in super::super) fn set_family(&mut self, fonts: &mut Fonts, family: &FontFamily) {
        self.family = fonts.resolve_family(&family.names);
        self.mono = self.family.map_or(family.mono, |id| fonts.family_mono(id));
    }

    pub(in super::super) fn font_size(&self) -> f64 {
        self.size * self.scale * if self.caps { 0.85 } else { 1.0 }
    }

    /// The bits of each field, for the intern table.
    pub(super) fn key(&self) -> [u64; 23] {
        let flags = u64::from(self.bold)
            | u64::from(self.italic) << 1
            | u64::from(self.mono) << 2
            | u64::from(self.caps) << 3
            | u64::from(self.underline) << 4
            | u64::from(self.strike) << 5
            | u64::from(self.cjk) << 6;
        let bg = self.bg.map_or([u64::MAX; 3], |c| c.map(f64::to_bits));
        let em = EmphasisStyle::key_words(self.emphasis);
        let code = self.code_box.map_or([u64::MAX; 7], |b| {
            let (width, color) = match b.border {
                Some((color, width)) => (width.to_bits(), color.map(f64::to_bits)),
                None => (u64::MAX, [u64::MAX; 3]),
            };
            [
                b.pad_x.to_bits(),
                b.pad_y.to_bits(),
                b.radius.to_bits(),
                width,
                color[0],
                color[1],
                color[2],
            ]
        });
        [
            self.size.to_bits(),
            flags,
            self.color[0].to_bits(),
            self.color[1].to_bits(),
            self.color[2].to_bits(),
            bg[0],
            bg[1],
            bg[2],
            self.scale.to_bits(),
            self.rise.to_bits(),
            self.link.map_or(u64::MAX, |link| link as u64),
            em[0],
            em[1],
            em[2],
            em[3],
            code[0],
            code[1],
            code[2],
            code[3],
            code[4],
            code[5],
            code[6],
            self.family.map_or(u64::MAX, FamilyId::key),
        ]
    }
}

/// The index of an interned [`RunStyle`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in super::super) struct StyleId(pub(super) u16);

/// The fonts and the interned run styles of one layout.
pub(in super::super) struct Typeset {
    pub(super) fonts: Fonts,
    pub(super) styles: Vec<RunStyle>,
    pub(super) index: Vec<([u64; 23], StyleId)>,
}

impl Typeset {
    #[cfg(test)]
    pub(in super::super) fn new(fonts: Fonts) -> Self {
        Self {
            fonts,
            styles: Vec::new(),
            index: Vec::new(),
        }
    }

    pub(in super::super) fn intern(&mut self, style: &RunStyle) -> Result<StyleId> {
        let key = style.key();
        match self.index.binary_search_by_key(&key, |&(k, _)| k) {
            Ok(i) => Ok(self.index[i].1),
            Err(i) => {
                let id = u16::try_from(self.styles.len())
                    .map(StyleId)
                    .map_err(|_| pdf_err("The document has too many different text styles."))?;
                self.fonts.prepare_stack(style.font())?;
                self.styles.push(style.clone());
                self.index.insert_at(i, (key, id));
                Ok(id)
            }
        }
    }

    #[inline(never)]
    pub(in super::super) fn style(&self, id: StyleId) -> &RunStyle {
        self.styles.at(usize::from(id.0))
    }

    #[inline(never)]
    pub(in super::super) fn measure(&mut self, text: &str, id: StyleId) -> f64 {
        let Some(style) = self.styles.get(usize::from(id.0)) else {
            return 0.0;
        };
        self.fonts.measure(text, style.font()) * style.font_size()
    }

    #[inline(never)]
    pub(in super::super) fn measure_prefer_cjk(&mut self, text: &str, id: StyleId) -> f64 {
        let Some(style) = self.styles.get(usize::from(id.0)) else {
            return 0.0;
        };
        self.fonts.measure_prefer_cjk(text, style.font()) * style.font_size()
    }

    #[inline(never)]
    pub(in super::super) fn measure_uncached(&self, text: &str, id: StyleId) -> f64 {
        let Some(style) = self.styles.get(usize::from(id.0)) else {
            return 0.0;
        };
        let (font, size) = (style.font(), style.font_size());
        self.fonts.extent(text, font).width * size
    }

    pub(in super::super) fn fonts_mut(&mut self) -> &mut Fonts {
        &mut self.fonts
    }
}

/// One Unicode ballot box drawn natively as PDF vector graphics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Checkbox {
    /// U+2610 BALLOT BOX `☐`.
    Unchecked,
    /// U+2611 BALLOT BOX WITH CHECK `☑`.
    Checked,
    /// U+2612 BALLOT BOX WITH X `☒`.
    Crossed,
}

impl Checkbox {
    pub(super) fn from_char(c: char) -> Option<Self> {
        match c {
            '\u{2610}' => Some(Checkbox::Unchecked),
            '\u{2611}' => Some(Checkbox::Checked),
            '\u{2612}' => Some(Checkbox::Crossed),
            _ => None,
        }
    }

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Checkbox::Unchecked => "\u{2610}",
            Checkbox::Checked => "\u{2611}",
            Checkbox::Crossed => "\u{2612}",
        }
    }

    /// The side length of the stroked square box for font size `size`.
    pub(super) fn box_size(size: f64) -> f64 {
        size * 0.72
    }

    /// The horizontal advance width of an inline checkbox for font size `size`.
    pub(in super::super) fn advance(size: f64) -> f64 {
        size * 0.86
    }
}

/// An East Asian ruby annotation (`<ruby>base<rt>annotation</rt></ruby>`).
#[derive(Clone, Debug)]
pub(in super::super) struct RubyPiece {
    pub(in super::super) base: String,
    pub(in super::super) annotation: String,
    pub(in super::super) style: StyleId,
    pub(in super::super) base_width: f64,
    pub(in super::super) ruby_width: f64,
    pub(in super::super) width: f64,
    pub(in super::super) ruby_size: f64,
    /// JLReq §3.3.3 overhang into preceding kana/punctuation (points, `<= 0.5 * ruby_size`).
    pub(in super::super) left_overhang: f64,
    /// JLReq §3.3.3 overhang into following kana/punctuation (points, `<= 0.5 * ruby_size`).
    pub(in super::super) right_overhang: f64,
}

pub(in super::super) enum Piece {
    Text(String, StyleId),
    Space(StyleId),
    /// A line break opportunity without a space.
    Soft,
    Break,
    Anchor(String),
    Image(ImagePiece),
    Math(MathPiece),
    Checkbox(Checkbox, StyleId),
    Ruby(RubyPiece),
    /// The page number at the end of a table of contents entry. A `leader()`
    /// fills the gap from the label to this piece, and the piece sits at the
    /// right edge of its line.
    TocPage(String, StyleId, LeaderKind),
}

/// The alternate text of an image.
#[derive(Clone, Debug, PartialEq)]
pub(in super::super) enum ImageAlt {
    /// The text of the image. An empty text is missing alternate text.
    Text(String),
    /// The image is decoration, so the PDF draws it as artifact content.
    Decorative,
}

/// An image in a text flow, at the size that its attributes ask for.
pub(in super::super) struct ImagePiece {
    pub(in super::super) index: usize,
    pub(in super::super) width: f64,
    pub(in super::super) height: f64,
    pub(in super::super) alt: ImageAlt,
    pub(in super::super) style: StyleId,
    /// The font size of the text around the image.
    pub(in super::super) size: f64,
    pub(in super::super) align: Option<VerticalAlign>,
    /// The baseline that the image states for itself, in points above its
    /// bottom edge at `height`. An SVG image carries one when its root
    /// element sets `vertical-align`.
    pub(in super::super) baseline: Option<f64>,
}

impl ImagePiece {
    pub(in super::super) fn baseline_at(&self, height: f64) -> Option<f64> {
        self.baseline
            .map(|baseline| baseline * height / self.height.max(0.01))
    }

    pub(in super::super) fn inline_cap(&self) -> f64 {
        if self.align.is_some() || self.baseline.is_some() {
            f64::INFINITY
        } else {
            self.size * INLINE_IMAGE_CAP
        }
    }
}

pub(super) const INLINE_IMAGE_CAP: f64 = 1.15;

pub(super) const FONT_ASCENT: f64 = 0.78;

pub(super) const FONT_DESCENT: f64 = 0.22;

pub(super) const IMAGE_BASELINE_DROP: f64 = 0.2;

pub(super) const HALF_X_HEIGHT: f64 = 0.25;

impl SegImage {
    pub(super) fn edges(&self, base: f64, line_height: f64) -> (f64, f64) {
        let half_leading = (line_height - base) / 2.0;
        let height = self.height;
        let align = self.align.unwrap_or(VerticalAlign::Baseline);
        let bottom = match align {
            VerticalAlign::Baseline => match self.baseline {
                Some(baseline) => -baseline,
                None => -IMAGE_BASELINE_DROP * base,
            },
            VerticalAlign::Middle => HALF_X_HEIGHT * base - height / 2.0,
            VerticalAlign::Top => half_leading + FONT_ASCENT * base - height,
            VerticalAlign::TextTop => FONT_ASCENT * base - height,
            VerticalAlign::Bottom => -half_leading - FONT_DESCENT * base,
            VerticalAlign::TextBottom => -FONT_DESCENT * base,
            VerticalAlign::Length(_) | VerticalAlign::Em(_) | VerticalAlign::LineHeight(_) => {
                -IMAGE_BASELINE_DROP * base + align.shift(base, line_height)
            }
        };
        (bottom, bottom + height)
    }
}

/// A laid-out formula in a text flow, in points.
#[derive(Clone, Copy)]
pub(in super::super) struct MathPiece {
    pub(in super::super) index: usize,
    pub(in super::super) width: f64,
    pub(in super::super) ascent: f64,
    pub(in super::super) descent: f64,
    pub(in super::super) display: bool,
    pub(in super::super) style: StyleId,
}

/// A formula of the document.
pub(super) struct Formula {
    pub(super) list: DisplayList,
    pub(super) tex: String,
    pub(super) display: bool,
}

/// An image in a line: its index, its height and its alt text.
#[derive(Clone)]
pub(in super::super) struct SegImage {
    pub(in super::super) index: usize,
    pub(in super::super) height: f64,
    pub(in super::super) alt: ImageAlt,
    pub(in super::super) align: Option<VerticalAlign>,
    /// The baseline that the image states for itself, in points above its
    /// bottom edge.
    pub(in super::super) baseline: Option<f64>,
}

/// A box in a line instead of text.
#[derive(Clone)]
pub(in super::super) enum SegBox {
    Image(SegImage),
    Math(MathPiece),
    Checkbox(Checkbox),
    Ruby(RubyPiece),
}

#[derive(Clone)]
pub(in super::super) struct Seg {
    pub(in super::super) text: String,
    pub(in super::super) style: StyleId,
    pub(in super::super) width: f64,
    /// Natural font advance width in points (equals `width` unless leading or
    /// trailing blank side-bearing of a fullwidth CJK punctuation glyph was trimmed).
    pub(in super::super) raw_width: f64,
    /// Visual x-origin offset in points (negative when leading punctuation
    /// side-bearing is trimmed).
    pub(in super::super) lead_shift: f64,
    /// Extra horizontal advance added after this segment (e.g. justified glue).
    pub(in super::super) extra_advance: f64,
    /// Whether bounded horizontal glyph scaling (`Tz`) applies to this segment.
    pub(in super::super) expandable: bool,
    pub(in super::super) boxed: Option<SegBox>,
    /// `true` when this segment is a discretionary line-break hyphen that draws
    /// `-` visually while mapping to `U+00AD` via `/ActualText` (ISO 32000-1
    /// §14.8.2.2.3).
    pub(in super::super) discretionary_hyphen: bool,
    /// `true` for CJK atoms in a CJK paragraph so shared marks (`——`, `……`,
    /// `“”`, `‘’`, `·`) resolve from the CJK fallback face before Latin faces.
    pub(in super::super) prefer_cjk_font: bool,
}

impl Seg {
    pub(in super::super) fn text(text: String, style: StyleId, ts: &mut Typeset) -> Self {
        let expandable = !ts.style(style).mono;
        let width = ts.measure(&text, style);
        Seg {
            width,
            raw_width: width,
            lead_shift: 0.0,
            text,
            style,
            extra_advance: 0.0,
            expandable,
            boxed: None,
            discretionary_hyphen: false,
            prefer_cjk_font: false,
        }
    }

    pub(in super::super) fn discretionary_hyphen(style: StyleId, ts: &mut Typeset) -> Self {
        let expandable = !ts.style(style).mono;
        let width = ts.measure("-", style);
        Seg {
            width,
            raw_width: width,
            lead_shift: 0.0,
            text: "-".to_owned(),
            style,
            extra_advance: 0.0,
            expandable,
            boxed: None,
            discretionary_hyphen: true,
            prefer_cjk_font: false,
        }
    }

    /// Builds the fill of a table of contents leader. Dots repeat while their
    /// natural width stays within `target`.
    pub(super) fn leader(kind: LeaderKind, style: StyleId, target: f64, ts: &mut Typeset) -> Self {
        let text = match kind {
            LeaderKind::Dots => {
                let dot = ts.measure(".", style);
                let count = if dot > 0.0 {
                    ((target / dot).floor() as usize).max(1)
                } else {
                    1
                };
                ".".repeat(count)
            }
            LeaderKind::Space => " ".to_owned(),
        };
        let mut seg = Seg::text(text, style, ts);
        seg.expandable = false;
        seg
    }

    pub(in super::super) fn checkbox(kind: Checkbox, style: StyleId, ts: &Typeset) -> Self {
        let size = ts.style(style).font_size();
        Self::checkbox_with_width(kind, style, Checkbox::advance(size))
    }

    pub(in super::super) fn checkbox_with_width(
        kind: Checkbox,
        style: StyleId,
        width: f64,
    ) -> Self {
        Seg {
            text: String::new(),
            style,
            width,
            raw_width: width,
            lead_shift: 0.0,
            extra_advance: 0.0,
            expandable: false,
            boxed: Some(SegBox::Checkbox(kind)),
            discretionary_hyphen: false,
            prefer_cjk_font: false,
        }
    }
}

#[derive(Clone)]
pub(in super::super) struct Line {
    pub(in super::super) segs: Vec<Seg>,
    pub(in super::super) width: f64,
    pub(in super::super) anchors: Vec<String>,
    /// Left optical margin protrusion shift (in points, >= 0).
    pub(in super::super) left_protrusion: f64,
    /// First-line indentation in points (`text-indent`, >= 0).
    pub(in super::super) indent: f64,
    /// PDF horizontal text scaling percentage (`Tz`), 100.0 when unscaled.
    pub(in super::super) tz: f64,
    /// `true` when spaces or CJK glues were justified across the full line width.
    pub(in super::super) justified: bool,
    /// `true` when CJK autospace, punctuation trimming, or CJK justification
    /// adjustments are present on this line.
    pub(in super::super) has_cjk_spacing: bool,
    /// `true` when this line ended at an explicit `Piece::Break`.
    pub(in super::super) hard_break_after: bool,
    /// `true` when this line wrapped at a non-space break (discretionary hyphen,
    /// explicit hyphen, soft break, or character break).
    pub(in super::super) join_without_space: bool,
    /// Paragraph-level base direction (UAX #9 P2/P3 or explicit `dir`).
    pub(in super::super) base_dir: Direction,
}

impl Default for Line {
    fn default() -> Self {
        Self {
            segs: Vec::new(),
            width: 0.0,
            anchors: Vec::new(),
            left_protrusion: 0.0,
            indent: 0.0,
            tz: 100.0,
            justified: false,
            has_cjk_spacing: false,
            hard_break_after: false,
            join_without_space: false,
            base_dir: Direction::Ltr,
        }
    }
}

impl Line {
    pub(in super::super) fn push(&mut self, seg: Seg) {
        self.width += seg.width + seg.extra_advance;
        if let Some(last) = self.segs.last_mut()
            && last.style == seg.style
            && last.boxed.is_none()
            && seg.boxed.is_none()
            && !last.discretionary_hyphen
            && !seg.discretionary_hyphen
            && last.extra_advance == 0.0
            && seg.extra_advance == 0.0
            && last.lead_shift == 0.0
            && seg.lead_shift == 0.0
            && (last.raw_width - last.width).abs() < 1e-6
            && (seg.raw_width - seg.width).abs() < 1e-6
            && last.expandable == seg.expandable
            && last.prefer_cjk_font == seg.prefer_cjk_font
        {
            last.text.push_str(&seg.text);
            last.width += seg.width;
            last.raw_width += seg.raw_width;
            return;
        }
        self.segs.push(seg);
    }

    /// Returns the display formula of a line that holds only one.
    pub(super) fn display(&self) -> bool {
        matches!(&self.segs[..], [Seg { boxed: Some(SegBox::Math(piece)), .. }] if piece.display)
    }

    /// Returns the extra vertical height above and below the normal line box
    /// needed for inline/display math, ruby annotations, and emphasis marks.
    ///
    /// Per JLReq §3.3.1 & §3.3.9, ruby and emphasis marks occupy the existing
    /// inter-line gap without altering baseline-to-baseline line pitch whenever
    /// `lh` leaves enough clearance; extra room is added only when `lh` is too
    /// tight to hold the annotation without touching an adjacent line.
    pub(super) fn line_vertical_extra(&self, base: f64, lh: f64, ts: &Typeset) -> (f64, f64) {
        let mut extra = self.inline_box_extra(base, lh);
        let interline_gap = (lh - base * 0.98).max(0.0);
        for seg in &self.segs {
            if let Some(SegBox::Ruby(ruby)) = &seg.boxed {
                let need = ruby.ruby_size * 0.85;
                extra.0 = extra.0.max((need - interline_gap).max(0.0));
            }
            if let Some(em) = ts.style(seg.style).emphasis {
                let sz = ts.style(seg.style).font_size();
                match em.position {
                    EmphasisPosition::Over => {
                        extra.0 = extra.0.max((sz * 0.28 - interline_gap).max(0.0));
                    }
                    EmphasisPosition::Under => {
                        extra.1 = extra.1.max((sz * 0.34 - interline_gap).max(0.0));
                    }
                }
            }
        }
        extra
    }

    pub(super) fn inline_box_extra(&self, base: f64, line_height: f64) -> (f64, f64) {
        let mut extra = (0.0f64, 0.0f64);
        let mut is_display = false;
        for seg in &self.segs {
            match &seg.boxed {
                Some(SegBox::Math(piece)) => {
                    extra.0 = extra.0.max(piece.ascent - 0.9 * base);
                    extra.1 = extra.1.max(piece.descent - 0.3 * base);
                    if piece.display {
                        is_display = true;
                    }
                }
                Some(SegBox::Image(piece)) => {
                    let half_leading = (line_height - base) / 2.0;
                    let (bottom, top) = piece.edges(base, line_height);
                    extra.0 = extra.0.max(top - half_leading - FONT_ASCENT * base);
                    extra.1 = extra.1.max(-bottom - half_leading - FONT_DESCENT * base);
                }
                _ => {}
            }
        }
        if is_display {
            extra.0 = extra.0.max(0.0) + 0.45 * base;
            extra.1 = extra.1.max(0.0) + 0.65 * base;
        }
        extra
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Align {
    Start,
    End,
    Left,
    Center,
    Right,
    Justify,
}

impl Align {
    pub(in super::super) fn parse(value: &str) -> Option<Self> {
        weavon_ast::match_name! { value.trim().to_ascii_lowercase().as_str(),
            "start" => Some(Align::Start),
            "end" => Some(Align::End),
            "left" => Some(Align::Left),
            "center" | "centre" => Some(Align::Center),
            "right" => Some(Align::Right),
            "justify" | "justified" => Some(Align::Justify),
            _ => None,
        }
    }

    pub(in super::super) fn resolve(self, dir: Direction) -> Self {
        match (self, dir) {
            (Align::Start, Direction::Ltr) | (Align::End, Direction::Rtl) => Align::Left,
            (Align::Start, Direction::Rtl) | (Align::End, Direction::Ltr) => Align::Right,
            (other, _) => other,
        }
    }

    pub(super) fn from_alignment(alignment: &Alignment) -> Self {
        match alignment {
            Alignment::AlignRight => Align::Right,
            Alignment::AlignCenter => Align::Center,
            Alignment::AlignLeft => Align::Left,
            Alignment::AlignDefault => Align::Start,
        }
    }
}

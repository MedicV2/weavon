use std::cmp::Reverse;
use std::collections::BTreeMap;

use crate::page::{GlyphRun, Page, PageItem, WritingDirection};

/// How much of the document an analysis knew when it read a page.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnalysisMode {
    /// The analysis had a summary of each page of the document, from a
    /// first pass, before it read a page.
    DocumentSummary,
    /// The analysis read the pages once, in order, and knew only the pages
    /// before the page that it read.
    PageLocalStream,
}

/// The caps and the margin bands of a [`DocumentSummaryBuilder`].
///
/// A cap holds the memory of the builder to a fixed size, however many
/// pages it observes.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SummaryLimits {
    /// The most font sizes that the builder counts.
    pub max_font_buckets: usize,
    /// The most page widths, and the most page heights, that the builder
    /// counts.
    pub max_page_size_buckets: usize,
    /// The most line templates that the builder counts in each margin band.
    pub max_margin_candidates: usize,
    /// The most bytes of a line template. The builder cuts a longer
    /// template at a character boundary.
    pub max_margin_text_bytes: usize,
    /// The top part of the page where a running header is, as a fraction of
    /// the page height from 0 to 0.5.
    pub header_band_ratio: f32,
    /// The bottom part of the page where a running footer is, as a fraction
    /// of the page height from 0 to 0.5.
    pub footer_band_ratio: f32,
}

impl Default for SummaryLimits {
    /// Caps of 256 font sizes, 64 page widths and heights, 512 templates in
    /// each band and 128 for [`Self::max_margin_text_bytes`], and bands of
    /// 0.12 of the page height.
    fn default() -> Self {
        Self {
            max_font_buckets: 256,
            max_page_size_buckets: 64,
            max_margin_candidates: 512,
            max_margin_text_bytes: 128,
            header_band_ratio: 0.12,
            footer_band_ratio: 0.12,
        }
    }
}

/// A line template that repeats in a margin band, for example
/// `Chapter # - Page # of #`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RepeatedBand {
    /// The template, as [`DocumentSummary::normalize_running_text`] makes
    /// it.
    pub text: String,
    /// The number of pages that have the template for certain.
    pub pages: u32,
}

#[derive(Clone, Debug)]
struct SpaceSaving<K> {
    cap: usize,
    entries: BTreeMap<K, Tally>,
}

#[derive(Clone, Copy, Debug)]
struct Tally {
    count: u64,
    inherited: u64,
}

impl<K: Ord + Clone> SpaceSaving<K> {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            entries: BTreeMap::new(),
        }
    }

    fn add(&mut self, key: K, weight: u64) {
        if weight == 0 || self.cap == 0 {
            return;
        }
        if let Some(tally) = self.entries.get_mut(&key) {
            tally.count = tally.count.saturating_add(weight);
            return;
        }
        let mut floor = 0;
        if self.entries.len() >= self.cap {
            let smallest = self
                .entries
                .iter()
                .min_by_key(|(_, tally)| tally.count)
                .map(|(key, tally)| (key.clone(), tally.count));
            if let Some((victim, count)) = smallest {
                self.entries.remove(&victim);
                floor = count;
            }
        }
        let tally = Tally {
            count: floor.saturating_add(weight),
            inherited: floor,
        };
        self.entries.insert(key, tally);
    }

    fn lower_bounds(&self) -> impl Iterator<Item = (&K, u64)> {
        self.entries
            .iter()
            .map(|(key, tally)| (key, tally.count - tally.inherited))
    }

    fn largest_lower_bound(&self) -> Option<K> {
        self.lower_bounds()
            .filter(|&(_, weight)| weight > 0)
            .max_by_key(|&(key, weight)| (weight, Reverse(key)))
            .map(|(key, _)| key.clone())
    }

    fn weighted_lower_median(&self) -> Option<K> {
        let total: u64 = self.lower_bounds().map(|(_, weight)| weight).sum();
        let half = total.div_ceil(2);
        let mut seen = 0;
        self.lower_bounds()
            .find(|&(_, weight)| {
                seen += weight;
                total > 0 && seen >= half
            })
            .map(|(key, _)| key.clone())
    }
}

/// Collects the facts of a document page by page, in memory that does not
/// grow with the number of pages.
///
/// Each call of [`Self::observe`] updates counters with caps from
/// [`SummaryLimits`] and keeps no page. A run that a reader cannot see
/// ([`GlyphRun::is_invisible`]) counts only in [`DocumentSummary::total_runs`].
#[derive(Clone, Debug)]
pub struct DocumentSummaryBuilder {
    limits: SummaryLimits,
    page_count: u32,
    total_runs: u64,
    total_paths: u64,
    total_images: u64,
    font_sizes: SpaceSaving<u32>,
    widths: SpaceSaving<u32>,
    heights: SpaceSaving<u32>,
    directions: [u64; 4],
    header: SpaceSaving<String>,
    footer: SpaceSaving<String>,
}

impl Default for DocumentSummaryBuilder {
    fn default() -> Self {
        Self::new(SummaryLimits::default())
    }
}

impl DocumentSummaryBuilder {
    /// A builder that has observed no page. A band ratio counts as the
    /// nearest value from 0 to 0.5, and NaN counts as 0.
    pub fn new(limits: SummaryLimits) -> Self {
        let band = |ratio: f32| {
            if ratio.is_nan() {
                0.0
            } else {
                ratio.clamp(0.0, 0.5)
            }
        };
        let limits = SummaryLimits {
            header_band_ratio: band(limits.header_band_ratio),
            footer_band_ratio: band(limits.footer_band_ratio),
            ..limits
        };
        Self {
            limits,
            page_count: 0,
            total_runs: 0,
            total_paths: 0,
            total_images: 0,
            font_sizes: SpaceSaving::new(limits.max_font_buckets),
            widths: SpaceSaving::new(limits.max_page_size_buckets),
            heights: SpaceSaving::new(limits.max_page_size_buckets),
            directions: [0; 4],
            header: SpaceSaving::new(limits.max_margin_candidates),
            footer: SpaceSaving::new(limits.max_margin_candidates),
        }
    }

    /// Counts the facts of the next page.
    ///
    /// The font size of a visible run counts in bins of a quarter point,
    /// with the number of characters of the run that are not white space.
    /// A size that is NaN, infinite, or rounds to less than a quarter point
    /// does not count. A margin band holds each visible run that is not all
    /// white space and whose middle is in the band, on the page. The run
    /// joins the line of the runs above it whose vertical extent holds its
    /// middle. Each line counts once for each page, as its template.
    pub fn observe(&mut self, page: &Page) {
        self.page_count = self.page_count.saturating_add(1);
        let (width, height) = page.boxes.display_size();
        self.widths.add(whole_points(width), 1);
        self.heights.add(whole_points(height), 1);
        let header_end = height * self.limits.header_band_ratio;
        let footer_start = height * (1.0 - self.limits.footer_band_ratio);
        let mut header = Vec::new();
        let mut footer = Vec::new();
        for item in &page.items {
            let run = match item {
                PageItem::GlyphRun(run) => run,
                PageItem::Path(_) => {
                    self.total_paths = self.total_paths.saturating_add(1);
                    continue;
                }
                PageItem::Image(_) => {
                    self.total_images = self.total_images.saturating_add(1);
                    continue;
                }
            };
            self.total_runs = self.total_runs.saturating_add(1);
            if run.is_invisible() {
                continue;
            }
            let characters = run.text.chars().filter(|c| !c.is_whitespace()).count();
            let weight = u64::try_from(characters).unwrap_or(u64::MAX);
            if weight == 0 {
                continue;
            }
            if let Some(size) = quarter_points(run.font_size) {
                self.font_sizes.add(size, weight);
            }
            let direction = &mut self.directions[direction_index(run.direction)];
            *direction = direction.saturating_add(weight);
            let middle = run.bbox.center().y();
            if (0.0..header_end).contains(&middle) {
                header.push(run);
            } else if middle > footer_start && middle <= height {
                footer.push(run);
            }
        }
        let max_bytes = self.limits.max_margin_text_bytes;
        for template in line_templates(header, max_bytes) {
            self.header.add(template, 1);
        }
        for template in line_templates(footer, max_bytes) {
            self.footer.add(template, 1);
        }
    }

    /// The number of font sizes that the builder counts. It is never more
    /// than [`SummaryLimits::max_font_buckets`].
    pub fn font_buckets(&self) -> usize {
        self.font_sizes.entries.len()
    }

    /// The larger of the numbers of page widths and page heights that the
    /// builder counts. It is never more than
    /// [`SummaryLimits::max_page_size_buckets`].
    pub fn page_size_buckets(&self) -> usize {
        self.widths.entries.len().max(self.heights.entries.len())
    }

    /// The larger of the numbers of templates that the builder counts in the
    /// header band and in the footer band. It is never more than
    /// [`SummaryLimits::max_margin_candidates`].
    pub fn margin_candidates(&self) -> usize {
        self.header.entries.len().max(self.footer.entries.len())
    }

    /// The summary of the pages so far, for an analysis in
    /// [`AnalysisMode::PageLocalStream`].
    pub fn snapshot(&self) -> DocumentSummary {
        self.summarize(AnalysisMode::PageLocalStream)
    }

    /// The summary of all the observed pages, for an analysis in
    /// [`AnalysisMode::DocumentSummary`].
    pub fn finish(self) -> DocumentSummary {
        self.summarize(AnalysisMode::DocumentSummary)
    }

    fn summarize(&self, mode: AnalysisMode) -> DocumentSummary {
        let repeated = |band: &SpaceSaving<String>| {
            band.lower_bounds()
                .filter(|&(_, pages)| {
                    self.page_count >= 3
                        && pages >= 3
                        && pages.saturating_mul(2) >= u64::from(self.page_count)
                })
                .map(|(text, pages)| RepeatedBand {
                    text: text.clone(),
                    pages: u32::try_from(pages).unwrap_or(u32::MAX),
                })
                .collect()
        };
        let directions = [
            WritingDirection::HorizontalLtr,
            WritingDirection::HorizontalRtl,
            WritingDirection::VerticalRl,
            WritingDirection::VerticalLr,
        ];
        let direction = directions
            .into_iter()
            .max_by_key(|&direction| {
                let index = direction_index(direction);
                (self.directions[index], Reverse(index))
            })
            .unwrap_or_default();
        DocumentSummary {
            mode,
            page_count: self.page_count,
            total_runs: self.total_runs,
            total_paths: self.total_paths,
            total_images: self.total_images,
            body_quarters: self.font_sizes.largest_lower_bound(),
            median_page_size: self
                .widths
                .weighted_lower_median()
                .zip(self.heights.weighted_lower_median()),
            direction,
            headers: repeated(&self.header),
            footers: repeated(&self.footer),
            max_margin_text_bytes: self.limits.max_margin_text_bytes,
        }
    }
}

/// The facts of a whole document that an analysis of one page needs, for
/// example the size of body text and the running headers.
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentSummary {
    mode: AnalysisMode,
    page_count: u32,
    total_runs: u64,
    total_paths: u64,
    total_images: u64,
    body_quarters: Option<u32>,
    median_page_size: Option<(u32, u32)>,
    direction: WritingDirection,
    headers: Vec<RepeatedBand>,
    footers: Vec<RepeatedBand>,
    max_margin_text_bytes: usize,
}

impl DocumentSummary {
    /// A font size is a heading candidate when it is at least this ratio
    /// times [`Self::dominant_body_font_size`].
    pub const HEADING_SIZE_RATIO: f32 = 1.15;

    /// Whether the summary covers the whole document or only the pages
    /// before the current page.
    pub fn mode(&self) -> AnalysisMode {
        self.mode
    }

    /// The number of pages.
    pub fn page_count(&self) -> u32 {
        self.page_count
    }

    /// The number of glyph runs, visible or not.
    pub fn total_runs(&self) -> u64 {
        self.total_runs
    }

    /// The number of paths.
    pub fn total_paths(&self) -> u64 {
        self.total_paths
    }

    /// The number of images.
    pub fn total_images(&self) -> u64 {
        self.total_images
    }

    /// The font size, to a quarter point, with the most visible characters
    /// in the document. On a tie, the smaller size. `None` when no visible
    /// run has a valid size.
    pub fn dominant_body_font_size(&self) -> Option<f32> {
        self.body_quarters.map(|quarters| quarters as f32 / 4.0)
    }

    /// Whether a font size, to a quarter point, is at least
    /// [`Self::HEADING_SIZE_RATIO`] times the dominant body font size.
    pub fn is_heading_candidate(&self, font_size: f32) -> bool {
        match (self.body_quarters, quarter_points(font_size)) {
            (Some(body), Some(size)) => {
                f64::from(size) >= f64::from(body) * f64::from(Self::HEADING_SIZE_RATIO)
            }
            _ => false,
        }
    }

    /// The templates of the header band on at least 3 pages and on at least
    /// half of the pages, in byte order. Empty for fewer than 3 pages. The
    /// runs of one line join from left to right, with a space only where the
    /// gap between two runs is more than 0.15 times the font size, so a word
    /// that two runs show stays one word.
    pub fn repeated_header_patterns(&self) -> &[RepeatedBand] {
        &self.headers
    }

    /// The templates of the footer band, as for
    /// [`Self::repeated_header_patterns`].
    pub fn repeated_footer_patterns(&self) -> &[RepeatedBand] {
        &self.footers
    }

    /// Whether the template of a line is a repeated template of the header
    /// band or of the footer band.
    pub fn is_repeated_running_text(&self, text: &str, in_header_band: bool) -> bool {
        let mut template = Template::new(self.max_margin_text_bytes);
        template.push(text);
        let template = template.finish();
        let band = if in_header_band {
            &self.headers
        } else {
            &self.footers
        };
        band.binary_search_by(|repeated| repeated.text.as_str().cmp(&template))
            .is_ok()
    }

    /// The template of a line of a margin band. Each run of ASCII digits
    /// becomes one `#`, each run of white space becomes one space, and the
    /// template has no white space at its ends. So `Page 9` and `Page 10`
    /// give the same template, `Page #`.
    pub fn normalize_running_text(text: &str) -> String {
        let mut template = Template::new(usize::MAX);
        template.push(text);
        template.finish()
    }

    /// The writing direction with the most visible characters. On a tie,
    /// the direction that [`WritingDirection`] lists first.
    pub fn dominant_writing_direction(&self) -> WritingDirection {
        self.direction
    }

    /// The median page width and the median page height, each to a whole
    /// point. `None` when the summary has no page or no page size bucket.
    pub fn median_page_size(&self) -> Option<(f32, f32)> {
        self.median_page_size
            .map(|(width, height)| (width as f32, height as f32))
    }

    /// A 64-bit FNV-1a hash of each fact of the summary, for an analysis
    /// identity. It is the same on each platform and for each run.
    pub fn fingerprint(&self) -> u64 {
        let mut hash = Fnv::default();
        hash.bytes(b"weavon-pages document summary 1");
        hash.bytes(&[match self.mode {
            AnalysisMode::DocumentSummary => 0,
            AnalysisMode::PageLocalStream => 1,
        }]);
        hash.u64(self.page_count.into());
        hash.u64(self.total_runs);
        hash.u64(self.total_paths);
        hash.u64(self.total_images);
        hash.u64(self.body_quarters.map_or(u64::MAX, u64::from));
        let (width, height) = self
            .median_page_size
            .map_or((u64::MAX, u64::MAX), |(w, h)| (u64::from(w), u64::from(h)));
        hash.u64(width);
        hash.u64(height);
        hash.u64(direction_index(self.direction) as u64);
        hash.u64(self.max_margin_text_bytes as u64);
        for band in [&self.headers, &self.footers] {
            hash.u64(band.len() as u64);
            for repeated in band {
                hash.u64(repeated.text.len() as u64);
                hash.bytes(repeated.text.as_bytes());
                hash.u64(repeated.pages.into());
            }
        }
        hash.0
    }
}

struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv {
    fn bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn u64(&mut self, value: u64) {
        self.bytes(&value.to_le_bytes());
    }
}

struct Template {
    text: String,
    max_bytes: usize,
    full: bool,
    in_digits: bool,
}

impl Template {
    fn new(max_bytes: usize) -> Self {
        Self {
            text: String::new(),
            max_bytes,
            full: false,
            in_digits: false,
        }
    }

    fn push(&mut self, text: &str) {
        if self.full {
            return;
        }
        for character in text.chars() {
            let digit = character.is_ascii_digit();
            let (character, repeated) = if digit {
                ('#', self.in_digits)
            } else if character.is_whitespace() {
                (' ', self.text.is_empty() || self.text.ends_with(' '))
            } else {
                (character, false)
            };
            self.in_digits = digit;
            if repeated {
                continue;
            }
            if self.text.len().saturating_add(character.len_utf8()) > self.max_bytes {
                self.full = true;
                return;
            }
            self.text.push(character);
        }
    }

    fn finish(mut self) -> String {
        if self.text.ends_with(' ') {
            self.text.pop();
        }
        self.text
    }
}

const WORD_GAP: f32 = 0.15;

fn line_templates(mut runs: Vec<&GlyphRun>, max_bytes: usize) -> Vec<String> {
    runs.sort_by(|a, b| {
        a.bbox
            .y0()
            .total_cmp(&b.bbox.y0())
            .then(a.bbox.x0().total_cmp(&b.bbox.x0()))
    });
    let mut lines: Vec<(f32, Vec<&GlyphRun>)> = Vec::new();
    for run in runs {
        match lines.last_mut() {
            Some((bottom, line)) if run.bbox.center().y() <= *bottom => {
                *bottom = bottom.max(run.bbox.y1());
                line.push(run);
            }
            _ => lines.push((run.bbox.y1(), vec![run])),
        }
    }
    let mut templates: Vec<String> = lines
        .into_iter()
        .map(|(_, mut line)| {
            line.sort_by(|a, b| a.bbox.x0().total_cmp(&b.bbox.x0()));
            let mut template = Template::new(max_bytes);
            let mut before: Option<(f32, f32)> = None;
            for run in line {
                let (x0, x1) = (run.bbox.x0(), run.bbox.x1());
                if let Some((right, size)) = before
                    && x0 - right > WORD_GAP * size.max(run.font_size)
                {
                    template.push(" ");
                }
                template.push(&run.text);
                let right = before.map_or(x1, |(right, _)| right.max(x1));
                before = Some((right, run.font_size));
            }
            template.finish()
        })
        .filter(|template| !template.is_empty())
        .collect();
    templates.sort_unstable();
    templates.dedup();
    templates
}

fn quarter_points(size: f32) -> Option<u32> {
    let quarters = (f64::from(size) * 4.0).round();
    (size.is_finite() && quarters >= 1.0).then(|| quarters.min(f64::from(u32::MAX)) as u32)
}

fn whole_points(side: f32) -> u32 {
    f64::from(side).round().clamp(0.0, f64::from(u32::MAX)) as u32
}

fn direction_index(direction: WritingDirection) -> usize {
    match direction {
        WritingDirection::HorizontalLtr => 0,
        WritingDirection::HorizontalRtl => 1,
        WritingDirection::VerticalRl => 2,
        WritingDirection::VerticalLr => 3,
    }
}

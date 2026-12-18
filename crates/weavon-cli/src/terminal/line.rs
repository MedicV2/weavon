//! The status line: a glyph, a label, a bar, a count, the time and the item
//! in work, cut to the width of the terminal.

use weavon::ast::slicing::SliceExt as _;

pub(super) const BOLD: &str = "\x1b[1m";
pub(super) const FAINT: &str = "\x1b[2m";
pub(super) const NORMAL: &str = "\x1b[22m";

/// Three dots that turn in one braille cell.
pub(super) const SPIN: [char; 6] = ['⠇', '⠋', '⠙', '⠸', '⠴', '⠦'];
/// The glyph of a line that waits.
pub(super) const WAIT: char = '◦';

/// Returns the columns that `text` takes in a terminal.
pub(super) fn columns(text: &str) -> usize {
    weavon_layout::real_length(text)
}

/// Splits `text` into the parts that a cut must keep whole: a character
/// with its combining marks, variation selectors, skin tones and joined
/// emoji.
fn clusters(text: &str) -> Vec<&str> {
    let mut clusters = Vec::new();
    let mut start = 0;
    let mut previous = None;
    for (index, c) in text.char_indices() {
        let joins = weavon_layout::char_width(c) == 0
            || weavon_layout::is_skin_tone_modifier(c)
            || previous.is_some_and(weavon_layout::is_zwj);
        if index > 0 && !joins {
            clusters.push(text.at(start..index));
            start = index;
        }
        previous = Some(c);
    }
    if start < text.len() {
        clusters.push(text.at(start..));
    }
    clusters
}

/// Returns the first of `clusters` that fit together in `room` columns.
fn fitting<'a>(clusters: impl Iterator<Item = &'a str>, room: usize) -> Vec<&'a str> {
    let mut used = 0;
    clusters
        .take_while(|cluster| {
            used += columns(cluster);
            used <= room
        })
        .collect()
}

/// Returns the start of `text` that fits in `room` columns, with `…` at
/// the end when the text is cut.
pub(super) fn head(text: &str, room: usize) -> String {
    if columns(text) <= room {
        return text.to_owned();
    }
    let Some(room) = room.checked_sub(1) else {
        return String::new();
    };
    fitting(clusters(text).into_iter(), room).concat() + "…"
}

/// Returns the end of `text` that fits in `room` columns, with `…` at the
/// start when the text is cut. A path keeps its file name and each whole
/// folder before it that fits.
pub(super) fn tail(text: &str, room: usize) -> String {
    if columns(text) <= room {
        return text.to_owned();
    }
    let Some(room) = room.checked_sub(1) else {
        return String::new();
    };
    let folders = text
        .rmatch_indices(std::path::is_separator)
        .map(|(index, _)| text.at(index..))
        .take_while(|folders| columns(folders) <= room)
        .last();
    let name = text
        .rsplit(std::path::is_separator)
        .next()
        .filter(|name| columns(name) <= room);
    if let Some(end) = folders.or(name) {
        return weavon::ast::join_text!("…", end);
    }
    let mut kept = fitting(clusters(text).into_iter().rev(), room);
    kept.reverse();
    "…".to_owned() + &kept.concat()
}

/// Returns a time such as `0.6s`, `12s` or `2m 05s`.
pub(super) fn elapsed(seconds: f32) -> String {
    let seconds = seconds.max(0.0);
    if seconds < 10.0 {
        format!("{seconds:.1}s")
    } else if seconds < 60.0 {
        weavon::ast::join_text!(seconds as u32, "s")
    } else {
        let whole = seconds as u32;
        format!("{}m {:02}s", whole / 60, whole % 60)
    }
}

/// Returns a bar of `width` columns for `done` of `total`: a heavy line
/// for the part that is done and a faint thin line for the rest. The bar
/// fills in steps of half a column and stays short of full until the job
/// is done.
fn bar(done: usize, total: usize, width: usize) -> String {
    let full = width * 2;
    let halves = if done >= total {
        full
    } else {
        ((done * full + total / 2) / total).min(full.saturating_sub(1))
    };
    let mut out = "━".repeat(halves / 2);
    if halves % 2 == 1 {
        out.push('╸');
    }
    out.push_str(FAINT);
    out.push_str(&"─".repeat(width - halves.div_ceil(2)));
    out.push_str(NORMAL);
    out
}

/// The parts of one status line.
pub(super) struct Line<'a> {
    pub glyph: char,
    pub label: &'a str,
    pub count: Option<(usize, usize)>,
    pub seconds: Option<f32>,
    pub detail: &'a str,
}

impl Line<'_> {
    /// Returns the line with its styles in fewer than `width` columns, so
    /// that the terminal never wraps it. A narrow terminal drops the item
    /// in work first, then the bar, then each of the time and the count
    /// that does not fit.
    pub(super) fn render(&self, width: usize) -> String {
        let room = width.saturating_sub(1);
        let mut out = String::new();
        if room < 3 {
            return out;
        }
        out.push(self.glyph);
        out.push(' ');
        let label = head(&super::line_text(self.label), room - 2);
        let mut free = room - 2 - columns(&label);
        out.push_str(&label);
        let count = self
            .count
            .map(|(done, total)| (done, total, weavon::ast::join_text!("  ", done, "/", total)))
            .filter(|(_, _, text)| take(&mut free, columns(text)));
        let time = self
            .seconds
            .map(|seconds| {
                let separator = if count.is_some() { " · " } else { "  " };
                format!("{separator}{}", elapsed(seconds))
            })
            .filter(|text| take(&mut free, columns(text)));
        if let Some((done, total, _)) = count
            && free >= 10
        {
            let width = (room / 5).clamp(8, 20).min(free - 2);
            free -= width + 2;
            out.push_str("  ");
            out.push_str(&bar(done, total, width));
        }
        out.push_str(FAINT);
        for part in [count.map(|(_, _, text)| text), time].into_iter().flatten() {
            out.push_str(&part);
        }
        if !self.detail.is_empty() && free >= 8 {
            out.push_str("  ");
            out.push_str(&tail(&super::line_text(self.detail), free - 2));
        }
        out.push_str(NORMAL);
        out
    }
}

fn take(free: &mut usize, needed: usize) -> bool {
    let fits = *free >= needed;
    if fits {
        *free -= needed;
    }
    fits
}

/// Returns the columns that `text` takes in a terminal, without the escape
/// codes of its styles.
pub(super) fn visible_columns(text: &str) -> usize {
    columns(&visible(text))
}

/// Returns `text` without the escape codes of its styles.
pub(super) fn visible(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(detail: &str) -> Line<'_> {
        Line {
            glyph: SPIN[0],
            label: "Building 24 files",
            count: Some((16, 24)),
            seconds: Some(1.62),
            detail,
        }
    }

    #[test]
    fn a_wide_terminal_shows_each_part() {
        let text = visible(&build("docs/blog/0.2.0.md").render(100));
        assert!(
            text.starts_with("⠇ Building 24 files  ━━━━━━━━━━━━╸──────  16/24"),
            "{text}"
        );
        assert!(text.ends_with("16/24 · 1.6s  docs/blog/0.2.0.md"), "{text}");
    }

    #[test]
    fn the_bar_shows_halves_and_fills_only_when_the_job_is_done() {
        let cells = |done, total, width| {
            let text = visible(&bar(done, total, width));
            assert_eq!(columns(&text), width, "{text}");
            text.matches('━').count() * 2 + text.matches('╸').count()
        };
        assert_eq!(cells(16, 24, 19), 25, "12.67 cells is nearest to 12.5");
        assert_eq!(cells(1, 2, 19), 19);
        assert_eq!(cells(0, 1000, 8), 0);
        assert_eq!(cells(999, 1000, 8), 15);
        assert_eq!(cells(1000, 1000, 8), 16);
        let row = Line {
            glyph: SPIN[0],
            label: "Building",
            count: Some((999, 1000)),
            seconds: Some(2.1),
            detail: "",
        };
        assert_eq!(
            visible(&row.render(40)),
            "⠇ Building  ━━━━━━━╸  999/1000 · 2.1s"
        );
    }

    #[test]
    fn a_label_and_a_detail_stay_on_one_line_in_their_own_order() {
        let row = Line {
            label: "Building a\nb\u{202e}",
            ..build("docs/x\ty\u{2067}z.md")
        };
        let text = row.render(100);
        assert!(
            !text.contains(['\n', '\t', '\u{202e}', '\u{2067}']),
            "{text:?}"
        );
        assert!(visible(&text).contains("16/24"), "{text:?}");
    }

    #[test]
    fn a_time_without_its_count_has_no_separator() {
        let row = Line {
            glyph: SPIN[0],
            label: "Building",
            count: Some((999, 1000)),
            seconds: Some(2.1),
            detail: "",
        };
        assert_eq!(visible(&row.render(18)), "⠇ Building  2.1s");
    }

    #[test]
    fn each_line_stays_narrower_than_the_terminal() {
        let names = [
            "a/very/long/path/to/a/chapter/with/a/long/name.md",
            "章节.md",
            "👋🏽.md",
            "🚀.md",
            "👨‍👩‍👧.md",
            "✈️.md",
            "\u{301}.md",
            "✏️/🪶/e\u{301}.md",
        ];
        for name in names {
            for width in 0..120 {
                for row in [
                    build(name),
                    Line {
                        label: name,
                        ..build("")
                    },
                ] {
                    let text = visible(&row.render(width));
                    assert!(columns(&text) < width.max(1), "{width} {text}");
                }
            }
        }
    }

    #[test]
    fn a_narrow_terminal_drops_the_file_then_the_bar() {
        assert_eq!(
            visible(&build("docs/x.md").render(40)),
            "⠇ Building 24 files  16/24 · 1.6s"
        );
        assert_eq!(
            visible(&build("docs/x.md").render(20)),
            "⠇ Building 24 files"
        );
        assert_eq!(visible(&build("docs/x.md").render(12)), "⠇ Building…");
    }

    #[test]
    fn a_long_path_keeps_its_file_name_and_whole_folders() {
        let path = "chapters/part-one/section-two/the-file-name.md";
        let text = visible(&build(path).render(72));
        assert!(text.ends_with("  …/the-file-name.md"), "{text}");
        assert_eq!(tail(path, 30), "…/section-two/the-file-name.md");
        assert_eq!(tail(path, 17), "…the-file-name.md");
        assert_eq!(tail(path, 10), "…e-name.md");
    }

    #[test]
    fn a_cut_keeps_wide_and_joined_characters_whole() {
        assert_eq!(columns("章节.md"), 7);
        assert_eq!(columns("🚀.md"), 5);
        assert_eq!(columns("✈️.md"), 5);
        assert_eq!(head("章节章节", 5), "章节…");
        assert_eq!(tail("章节章节", 5), "…章节");
        assert_eq!(head("👨‍👩‍👧👨‍👩‍👧", 3), "👨‍👩‍👧…");
        assert_eq!(tail("✈️✈️✈️", 3), "…✈️");
        assert_eq!(head("👋🏽👋🏽", 3), "👋🏽…");
        assert_eq!(head("e\u{301}e\u{301}e\u{301}", 2), "e\u{301}…");
    }

    #[test]
    fn times_get_shorter_forms_as_they_grow() {
        assert_eq!(elapsed(0.04), "0.0s");
        assert_eq!(elapsed(9.96), "10.0s");
        assert_eq!(elapsed(42.7), "42s");
        assert_eq!(elapsed(125.0), "2m 05s");
    }
}

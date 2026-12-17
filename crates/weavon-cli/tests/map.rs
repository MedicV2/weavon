//! `--map` selects the parts of the input that each output keeps.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "a failed program start or file read stops the test"
)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");

static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

const DECK: &str =
    "---\ntitle: Deck\n---\n# Slide\n\nBody text.\n\n::: notes\nSpeaker text.\n:::\n";

const PAPER: &str = "---
lang: en
---
Hello [A remark]{.comment-start comment-id=\"1\"}checked[]{.comment-end comment-id=\"1\"} text ![a pixel](pixel.svg).

::: {lang=fr-CA}
Bonjour.
:::

Plain [Salut]{lang=fr} end.
";

const COUNTING_READER: &str = "function Reader(input, opts)
  local log = io.open('parses.log', 'a')
  log:write('parse\\n')
  log:close()
  return pandoc.Pandoc({
    pandoc.Para({pandoc.Str('public')}),
    pandoc.Div({pandoc.Para({pandoc.Str('private')})}, {class = 'notes'}),
  })
end
";

struct Work(PathBuf);

impl Work {
    fn new(label: &str) -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("weavon-map-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let work = Self(dir);
        work.write("paper.md", PAPER);
        work.write("pixel.svg", "<svg xmlns=\"http://www.w3.org/2000/svg\"/>\n");
        work
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.0.join(name), text).unwrap();
    }

    fn text(&self, name: &str) -> String {
        fs::read_to_string(self.0.join(name))
            .unwrap()
            .replace("\r\n", "\n")
    }

    fn exists(&self, name: &str) -> bool {
        self.0.join(name).exists()
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut all = vec!["--no-config"];
        all.extend(args);
        self.run_as_given(&all)
    }

    fn run_as_given(&self, args: &[&str]) -> Output {
        Command::new(WEAVON)
            .current_dir(&self.0)
            .args(args)
            .env_remove("WEAVON_COMPAT")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap()
    }

    fn markdown(&self, args: &[&str]) -> String {
        let mut all = vec!["paper.md", "-t", "markdown"];
        all.extend(args);
        let run = self.run(&all);
        assert!(run.status.success(), "{args:?}: {}", stderr(&run));
        String::from_utf8(run.stdout).unwrap()
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn each_output_of_a_deck_keeps_the_tracks_of_its_own_map() {
    let work = Work::new("deck");
    work.write("deck.md", DECK);
    let deck = work.run(&["deck.md", "-o", "deck.pptx"]);
    assert!(deck.status.success(), "{}", stderr(&deck));
    let run = work.run(&[
        "deck.pptx",
        "--map",
        "body",
        "-o",
        "public.html",
        "--map",
        "notes",
        "-o",
        "speaker.md",
    ]);
    assert!(run.status.success(), "{}", stderr(&run));
    let public = work.text("public.html");
    assert!(public.contains("Body text."), "{public}");
    assert!(!public.contains("Speaker text."), "{public}");
    let speaker = work.text("speaker.md");
    assert!(speaker.contains("Speaker text."), "{speaker}");
    assert!(!speaker.contains("Body text."), "{speaker}");
}

#[test]
fn outputs_with_different_maps_share_one_parse() {
    let work = Work::new("parses");
    work.write("count.lua", COUNTING_READER);
    work.write("in.txt", "anything\n");
    let run = work.run(&[
        "-f",
        "count.lua",
        "in.txt",
        "--map",
        "body",
        "-o",
        "public.md",
        "--map",
        "notes",
        "-o",
        "speaker.md",
        "-o",
        "all.md",
    ]);
    assert!(run.status.success(), "{}", stderr(&run));
    assert_eq!(work.text("parses.log"), "parse\n");
    assert_eq!(work.text("public.md"), "public\n");
    assert_eq!(work.text("speaker.md"), "::: notes\nprivate\n:::\n");
    assert_eq!(work.text("all.md"), "public\n\n::: notes\nprivate\n:::\n");
}

#[test]
fn a_dropped_track_leaves_the_rest_of_the_document() {
    let work = Work::new("drop");
    let no_comments = work.markdown(&["--map=-comments"]);
    assert!(!no_comments.contains("A remark"), "{no_comments}");
    assert!(no_comments.contains("checked text"), "{no_comments}");
    assert!(no_comments.contains("pixel.svg"), "{no_comments}");
    let no_images = work.markdown(&["--map=-images"]);
    assert!(!no_images.contains("pixel"), "{no_images}");
    assert!(no_images.contains("A remark"), "{no_images}");
}

#[test]
fn a_language_track_keeps_only_text_tagged_with_that_language() {
    let work = Work::new("lang");
    let french = work.markdown(&["--map", "lang:fr"]);
    assert!(french.contains("Bonjour."), "{french}");
    assert!(french.contains("Salut"), "{french}");
    assert!(!french.contains("Hello"), "{french}");
    assert!(!french.contains("Plain"), "{french}");
    let english = work.markdown(&["--map", "lang:EN", "--map=-images"]);
    assert!(english.contains("Hello"), "{english}");
    assert!(english.contains("Plain"), "{english}");
    assert!(!english.contains("Bonjour"), "{english}");
    assert!(!english.contains("Salut"), "{english}");
    assert!(!english.contains("pixel"), "{english}");
}

#[test]
fn untagged_text_is_not_english() {
    let work = Work::new("untagged");
    work.write("mixed.md", "Untagged [Tagged]{lang=en-GB} words.\n");
    let run = work.run(&["mixed.md", "-t", "markdown", "--map", "lang:en"]);
    assert!(run.status.success(), "{}", stderr(&run));
    let text = String::from_utf8(run.stdout).unwrap();
    assert!(text.contains("Tagged"), "{text}");
    assert!(
        !text.contains("Untagged") && !text.contains("words"),
        "{text}"
    );
}

#[test]
fn a_track_inside_a_list_a_table_or_a_note_keeps_its_place() {
    let work = Work::new("nested");
    work.write(
        "nested.md",
        "- Keep [oui]{lang=fr} item\n- Other item\n\n| Head |\n|------|\n| [cellule]{lang=fr} |\n| plain |\n\nText[^1].\n\n[^1]: Note [remarque]{lang=fr}.\n",
    );
    let run = work.run(&["nested.md", "-t", "markdown", "--map", "lang:fr"]);
    assert!(run.status.success(), "{}", stderr(&run));
    let text = String::from_utf8(run.stdout).unwrap();
    for kept in ["oui", "cellule", "[^1]: [remarque]"] {
        assert!(text.contains(kept), "{kept}: {text}");
    }
    for dropped in ["Keep", "Other", "Head", "plain", "Text", "Note"] {
        assert!(!text.contains(dropped), "{dropped}: {text}");
    }
    assert!(!text.lines().any(|line| line.trim_end() == "-"), "{text}");
}

#[test]
fn a_missing_track_stops_the_run_before_any_write() {
    let work = Work::new("missing");
    let run = work.run(&[
        "paper.md", "--map", "body", "-o", "a.md", "--map", "notes", "-o", "b.md",
    ]);
    assert!(!run.status.success());
    assert!(
        stderr(&run).contains("weavon: --map notes found nothing in the input."),
        "{}",
        stderr(&run)
    );
    assert!(!work.exists("a.md") && !work.exists("b.md"));
}

#[test]
fn a_wrong_map_is_refused_before_the_read() {
    let work = Work::new("wrong");
    for (args, message) in [
        (
            &["paper.md", "--map", "slides", "-o", "a.md"][..],
            "weavon: --map slides names no track. Give body, notes, comments, images or lang:TAG, with - before a track to drop it.",
        ),
        (
            &["paper.md", "--map", "lang:", "-o", "a.md"],
            "weavon: --map lang: names no track.",
        ),
        (
            &["paper.md", "-o", "a.md", "-o", "b.md", "--map", "body"],
            "weavon: give each --map before the -o of its output.",
        ),
    ] {
        let run = work.run(args);
        assert_eq!(run.status.code(), Some(6), "{args:?}: {}", stderr(&run));
        assert!(stderr(&run).contains(message), "{args:?}: {}", stderr(&run));
        assert!(!work.exists("a.md") && !work.exists("b.md"));
    }
}

#[test]
fn one_output_takes_each_map_of_the_command_line() {
    let work = Work::new("one");
    let run = work.run(&["paper.md", "-o", "a.md", "--map=-images"]);
    assert!(run.status.success(), "{}", stderr(&run));
    let text = work.text("a.md");
    assert!(text.contains("Hello") && !text.contains("pixel"), "{text}");
}

#[test]
fn compat_mode_does_not_know_map() {
    let work = Work::new("compat");
    let run = work.run_as_given(&["--compat=pandoc-3.14", "paper.md", "--map", "body"]);
    assert_eq!(run.status.code(), Some(6), "{}", stderr(&run));
    assert_eq!(
        stderr(&run),
        "Unknown option --map.\nTry pandoc --help for more information.\n"
    );
}

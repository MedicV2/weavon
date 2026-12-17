#[path = "../tests/fixtures/mod.rs"]
mod fixtures;

use weavon_plugin_kit::xml::MAX_XML_BYTES;
use weavon_plugin_sdk::{Failure, run_on_bytes};

use crate::{Format, MAX_JSON_BYTES, MAX_JSON_VALUES, MAX_TAG_BYTES, MAX_TEXT_BYTES};
use fixtures::*;

const UNKNOWN: i32 = Failure::UnknownFormat.status();
const MALFORMED: i32 = Failure::Malformed.status();
const LIMIT: i32 = Failure::Limit.status();

fn convert(input: &[u8]) -> String {
    let run = run_on_bytes(crate::run, input);
    assert_eq!(run.status, 0, "the plugin fails");
    canonical_outline(&run.output)
}

fn status(input: &[u8]) -> i32 {
    run_on_bytes(crate::run, input).status
}

#[test]
fn evernote_export_gives_each_note_with_its_metadata_and_attachments() {
    assert_eq!(convert(ENEX.as_bytes()), ENEX_OUTLINE);
}

#[test]
fn slack_export_gives_each_conversation_by_day() {
    assert_eq!(convert(&slack()), SLACK_OUTLINE);
}

#[test]
fn discord_package_gives_each_channel_by_day_in_time_order() {
    assert_eq!(convert(&discord()), DISCORD_OUTLINE);
}

#[test]
fn each_format_reads_only_its_inputs() {
    let inputs = [
        (Format::Enex, ENEX.as_bytes().to_vec()),
        (Format::Slack, slack()),
        (Format::Discord, discord()),
    ];
    for format in Format::ALL {
        assert_eq!(Format::from_name(format.name()), Some(format));
        let entry: weavon_plugin_sdk::Entry = match format {
            Format::Enex => |i, o| crate::convert(i, o, Some(Format::Enex)),
            Format::Slack => |i, o| crate::convert(i, o, Some(Format::Slack)),
            Format::Discord => |i, o| crate::convert(i, o, Some(Format::Discord)),
        };
        for (found, input) in &inputs {
            let run = run_on_bytes(entry, input);
            let expected = if *found == format { 0 } else { UNKNOWN };
            assert_eq!(run.status, expected, "{} reads {found:?}", format.name());
        }
    }
}

#[test]
fn input_in_no_format_of_the_plugin_is_unknown() {
    let inputs = [
        b"<html><body>A</body></html>".to_vec(),
        b"plain text".to_vec(),
        zip(&[("notes/a.json", "[]")]),
    ];
    for input in inputs {
        assert_eq!(status(&input), UNKNOWN);
    }
}

#[test]
fn note_without_its_end_tag_is_malformed() {
    let input = "<en-export><note><title>A</title><content><![CDATA[<en-note/>]]></content>";
    assert_eq!(status(input.as_bytes()), MALFORMED);
}

#[test]
fn resource_bytes_do_not_count_toward_the_note_cap() {
    let cap = usize::try_from(MAX_XML_BYTES).unwrap();
    let outline = convert(enex_resource(2 * cap).as_bytes());
    let decoded = 2 * cap / 3 * 3;
    let item =
        format!("- plain: [resource-1](resource-1) (application/octet-stream, {decoded} bytes)");
    assert_eq!(outline, format!("h1#note-1: Big\nh2: Attachments\n{item}"));
}

#[test]
fn note_or_data_tag_past_its_cap_is_a_limit() {
    let cap = usize::try_from(MAX_XML_BYTES).unwrap();
    assert_eq!(status(enex_long_note(cap).as_bytes()), LIMIT);
    assert_eq!(status(enex_long_data_tag(MAX_TAG_BYTES).as_bytes()), LIMIT);
    let outline = convert(enex_long_data_tag(MAX_TAG_BYTES / 2).as_bytes());
    assert_eq!(
        outline.lines().last(),
        Some("- plain: [resource-1](resource-1) (5 bytes)")
    );
}

#[test]
fn json_file_that_passes_a_cap_is_a_limit() {
    let cap = usize::try_from(MAX_JSON_BYTES).unwrap();
    let long = format!("[\"{}\"]", "x".repeat(cap));
    for day in [json_array("0", MAX_JSON_VALUES + 1), json_depth(200), long] {
        assert_eq!(status(&slack_day(&day)), LIMIT);
    }
    assert_eq!(status(&slack_day("[{")), MALFORMED);
    assert_eq!(
        status(&discord_messages(&json_array("0", MAX_JSON_VALUES + 1))),
        LIMIT
    );
}

#[test]
fn long_message_text_is_cut_with_an_ellipsis() {
    let message = slack_message(&"ab ".repeat(MAX_TEXT_BYTES));
    let outline = convert(&slack_day(&json_array(&message, 1)));
    let para = outline
        .lines()
        .find(|line| line.contains("para: ab ab"))
        .unwrap();
    assert!(para.ends_with("ab\u{2026}"), "{}", &para[para.len() - 20..]);
    assert!(para.len() < MAX_TEXT_BYTES + 100, "{}", para.len());
}

#[test]
fn markup_without_closing_delimiters_stays_text() {
    let texts = [
        "*".repeat(MAX_TEXT_BYTES / 2),
        "_a".repeat(MAX_TEXT_BYTES / 4),
        "`a".repeat(MAX_TEXT_BYTES / 4),
        "<".repeat(MAX_TEXT_BYTES / 2),
    ];
    for text in texts {
        let input = discord_messages(&json_array(&discord_message(&text), 1));
        assert!(convert(&input).contains("div.message"));
    }
    let message = slack_message("a_b_c *x * y* <@U9>");
    let outline = convert(&slack_day(&json_array(&message, 1)));
    assert!(outline.ends_with("para: a_b_c [b:x * y] @U9"), "{outline}");
}

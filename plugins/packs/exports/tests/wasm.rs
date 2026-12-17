//! Tests of the release WebAssembly module in the plugin host of Weavon,
//! `weavon_wasm_filter`, with the restricted limits of a sandboxed run.

mod fixtures;

use exports::{MAX_JSON_BYTES, MAX_TAG_BYTES, MAX_TEXT_BYTES};
use weavon_plugin_kit::testing::{Module, check_pack, convert, module, returned, run};
use weavon_plugin_sdk::Failure;

use fixtures::*;

const UNKNOWN: i32 = Failure::UnknownFormat.status();
const MALFORMED: i32 = Failure::Malformed.status();
const LIMIT: i32 = Failure::Limit.status();

fn exports() -> &'static Module {
    module("weavon-plugin-exports")
}

#[test]
fn pack_names_one_module_for_each_format() {
    let formats = ["enex", "slack", "discord"];
    check_pack(
        "exports",
        include_bytes!("../plugin.json"),
        exports(),
        &formats,
    );
    assert_eq!(exports().file_name, "exports.wasm");
}

#[test]
fn module_gives_the_outline_of_each_format() {
    assert_eq!(convert(exports(), ENEX.as_bytes()), ENEX_OUTLINE);
    assert_eq!(convert(exports(), &slack()), SLACK_OUTLINE);
    assert_eq!(convert(exports(), &discord()), DISCORD_OUTLINE);
}

#[test]
fn module_refuses_inputs_in_no_format_and_broken_inputs() {
    assert_eq!(returned(exports(), b"plain text"), UNKNOWN);
    assert_eq!(
        returned(exports(), &zip(&[("notes/a.json", "[]")])),
        UNKNOWN
    );
    assert_eq!(
        returned(exports(), b"<en-export><note><title>A</title>"),
        MALFORMED
    );
    assert_eq!(returned(exports(), &slack_day("[{")), MALFORMED);
}

#[test]
fn module_stops_at_the_json_and_tag_caps_with_a_limit() {
    let cap = usize::try_from(MAX_JSON_BYTES).expect("the cap fits in usize");
    let long = format!("[\"{}\"]", "x".repeat(cap));
    assert_eq!(returned(exports(), &slack_day(&long)), LIMIT);
    assert_eq!(returned(exports(), &slack_day(&json_depth(200))), LIMIT);
    assert_eq!(
        returned(exports(), enex_long_data_tag(MAX_TAG_BYTES).as_bytes()),
        LIMIT
    );
}

#[test]
fn longest_message_text_fits_the_restricted_fuel() {
    let message = slack_message(&"ab ".repeat(MAX_TEXT_BYTES));
    let outline = convert(exports(), &slack_day(&json_array(&message, 1)));
    assert!(outline.ends_with("ab\u{2026}"));
}

#[test]
fn chat_day_of_one_hundred_fifty_messages_fits_the_restricted_fuel() {
    let slack = slack_day(&json_array(&slack_message(SLACK_MARKUP), 150));
    let discord = discord_messages(&json_array(&discord_message(DISCORD_MARKUP), 150));
    for input in [slack, discord] {
        let outline = convert(exports(), &input);
        let heads = outline
            .lines()
            .filter(|line| line.contains("> plain: ") && line.ends_with(" 09:15"));
        assert_eq!(heads.count(), 150);
    }
}

#[test]
fn attachment_of_sixty_four_kib_fits_the_restricted_fuel() {
    let (result, output) = run(exports(), enex_resource(64 << 10).as_bytes());
    result.expect("the plugin succeeds");
    assert!(canonical_outline(&output).ends_with("(application/octet-stream, 65535 bytes)"));
}

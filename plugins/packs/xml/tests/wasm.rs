//! Tests of the release WebAssembly module in the plugin host of Weavon,
//! `weavon_wasm_filter`, with the restricted limits of a sandboxed run.

mod fixtures;

use weavon_plugin_kit::testing::{Module, check_pack, convert, module, returned, run};
use weavon_plugin_kit::xml::{MAX_DEPTH, MAX_XML_BYTES};
use weavon_plugin_sdk::Failure;

use fixtures::*;

const UNKNOWN: i32 = Failure::UnknownFormat.status();
const MALFORMED: i32 = Failure::Malformed.status();
const LIMIT: i32 = Failure::Limit.status();

fn xml() -> &'static Module {
    module("weavon-plugin-xml")
}

#[test]
fn pack_names_one_module_for_each_format() {
    let formats = ["dita", "s1000d", "akoma-ntoso", "xbrl", "ixbrl"];
    check_pack("xml", include_bytes!("../plugin.json"), xml(), &formats);
    assert_eq!(xml().file_name, "xml.wasm");
}

#[test]
fn module_gives_the_outline_of_each_format() {
    let fixtures = [
        (DITA_TASK, DITA_TASK_OUTLINE),
        (DITA_REFERENCE, DITA_REFERENCE_OUTLINE),
        (DITA_MAP, DITA_MAP_OUTLINE),
        (S1000D, S1000D_OUTLINE),
        (AKOMA_NTOSO, AKOMA_NTOSO_OUTLINE),
        (XBRL_INSTANCE, XBRL_INSTANCE_OUTLINE),
        (IXBRL, IXBRL_OUTLINE),
    ];
    for (input, outline) in fixtures {
        assert_eq!(convert(xml(), input.as_bytes()), outline);
    }
}

#[test]
fn module_refuses_inputs_in_no_format_and_broken_xml() {
    assert_eq!(returned(xml(), b"<book><title>A</title></book>"), UNKNOWN);
    assert_eq!(
        returned(xml(), b"<topic id=\"t\"><title>A</topic>"),
        MALFORMED
    );
}

#[test]
fn module_stops_at_each_cap_with_a_limit() {
    let cap = usize::try_from(MAX_XML_BYTES).expect("the cap fits in usize");
    assert_eq!(returned(xml(), long_topic(cap).as_bytes()), LIMIT);
    assert_eq!(returned(xml(), deep_topic(MAX_DEPTH).as_bytes()), LIMIT);
    assert_eq!(returned(xml(), deep_sections(MAX_DEPTH).as_bytes()), LIMIT);
}

#[test]
fn deepest_document_fits_the_call_depth_of_the_host() {
    let outline = convert(xml(), deep_sections(MAX_DEPTH - 3).as_bytes());
    assert_eq!(outline, "meta title: Deep\npara: x");
    let outline = convert(xml(), deep_topic(MAX_DEPTH - 3).as_bytes());
    assert_eq!(outline, "meta title: Deep\npara: x");
}

#[test]
fn long_text_fact_is_cut_with_an_ellipsis() {
    let input = xbrl_long_fact(256 << 10);
    let outline = convert(xml(), input.as_bytes());
    let row = outline
        .lines()
        .find(|line| line.starts_with("td: ex:Note | "));
    assert!(
        row.is_some_and(|row| row.ends_with("\u{2026} |  |")),
        "{outline}"
    );
}

#[test]
fn report_of_five_hundred_facts_fits_the_restricted_fuel() {
    let (result, output) = run(xml(), xbrl_facts(500).as_bytes());
    result.expect("the plugin succeeds");
    let outline = canonical_outline(&output);
    let rows = outline
        .lines()
        .filter(|line| line.starts_with("td: ex:Fact"));
    assert_eq!(rows.count(), 500);
}

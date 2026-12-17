#[path = "../tests/fixtures/mod.rs"]
mod fixtures;

use weavon_plugin_kit::markup::MAX_NODES;
use weavon_plugin_kit::xml::{MAX_DEPTH, MAX_XML_BYTES};
use weavon_plugin_sdk::{Failure, run_on_bytes};

use crate::Format;
use crate::dita::MAX_MAP_ENTRIES;
use crate::xbrl::MAX_CELL_BYTES;
use fixtures::*;

const UNKNOWN: i32 = Failure::UnknownFormat.status();
const MALFORMED: i32 = Failure::Malformed.status();
const LIMIT: i32 = Failure::Limit.status();

fn convert(input: &str) -> String {
    let run = run_on_bytes(crate::run, input.as_bytes());
    assert_eq!(run.status, 0, "the plugin fails");
    canonical_outline(&run.output)
}

fn status(input: &str) -> i32 {
    run_on_bytes(crate::run, input.as_bytes()).status
}

const FIXTURES: [(Format, &str, &str); 7] = [
    (Format::Dita, DITA_TASK, DITA_TASK_OUTLINE),
    (Format::Dita, DITA_REFERENCE, DITA_REFERENCE_OUTLINE),
    (Format::Dita, DITA_MAP, DITA_MAP_OUTLINE),
    (Format::S1000d, S1000D, S1000D_OUTLINE),
    (Format::AkomaNtoso, AKOMA_NTOSO, AKOMA_NTOSO_OUTLINE),
    (Format::Xbrl, XBRL_INSTANCE, XBRL_INSTANCE_OUTLINE),
    (Format::Ixbrl, IXBRL, IXBRL_OUTLINE),
];

#[test]
fn dita_task_gives_numbered_steps_and_nested_topics() {
    assert_eq!(convert(DITA_TASK), DITA_TASK_OUTLINE);
}

#[test]
fn dita_reference_gives_properties_definitions_and_figures() {
    assert_eq!(convert(DITA_REFERENCE), DITA_REFERENCE_OUTLINE);
}

#[test]
fn dita_map_gives_the_tree_of_its_references() {
    assert_eq!(convert(DITA_MAP), DITA_MAP_OUTLINE);
}

#[test]
fn s1000d_procedure_gives_numbered_steps_and_data_module_codes() {
    assert_eq!(convert(S1000D), S1000D_OUTLINE);
}

#[test]
fn akoma_ntoso_gives_numbered_headings() {
    assert_eq!(convert(AKOMA_NTOSO), AKOMA_NTOSO_OUTLINE);
}

#[test]
fn xbrl_instance_gives_contexts_units_and_facts() {
    assert_eq!(convert(XBRL_INSTANCE), XBRL_INSTANCE_OUTLINE);
}

#[test]
fn inline_xbrl_gives_the_text_and_the_values_of_its_facts() {
    assert_eq!(convert(IXBRL), IXBRL_OUTLINE);
}

#[test]
fn each_format_reads_only_its_inputs() {
    for format in Format::ALL {
        assert_eq!(Format::from_name(format.name()), Some(format));
        for (found, input, outline) in FIXTURES {
            let run = run_on_bytes(
                match format {
                    Format::Dita => |i, o| crate::convert(i, o, Some(Format::Dita)),
                    Format::S1000d => |i, o| crate::convert(i, o, Some(Format::S1000d)),
                    Format::AkomaNtoso => |i, o| crate::convert(i, o, Some(Format::AkomaNtoso)),
                    Format::Xbrl => |i, o| crate::convert(i, o, Some(Format::Xbrl)),
                    Format::Ixbrl => |i, o| crate::convert(i, o, Some(Format::Ixbrl)),
                },
                input.as_bytes(),
            );
            if found == format {
                assert_eq!(canonical_outline(&run.output), outline);
            } else {
                assert_eq!(run.status, UNKNOWN, "{} reads {found:?}", format.name());
            }
        }
    }
}

#[test]
fn xml_in_no_format_of_the_plugin_is_unknown() {
    let inputs = [
        "<book><title>A</title></book>",
        "<map><topicref href=\"a.dita\"/></map>",
        "<xbrl><context id=\"c\"/></xbrl>",
        "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>A</p></body></html>",
        "plain text",
    ];
    for input in inputs {
        assert_eq!(status(input), UNKNOWN, "{input}");
    }
}

#[test]
fn xml_that_is_not_well_formed_is_malformed() {
    assert_eq!(status("<topic id=\"t\"><title>A</topic>"), MALFORMED);
}

#[test]
fn input_larger_than_the_xml_cap_is_a_limit() {
    let cap = usize::try_from(MAX_XML_BYTES).unwrap();
    assert_eq!(status(&long_topic(cap)), LIMIT);
    assert_eq!(convert(&long_topic(cap / 2)), "meta title: Long");
}

#[test]
fn nesting_deeper_than_the_cap_is_a_limit() {
    assert_eq!(status(&deep_topic(MAX_DEPTH)), LIMIT);
    assert_eq!(
        convert(&deep_topic(MAX_DEPTH / 2)),
        "meta title: Deep\npara: x"
    );
}

#[test]
fn block_with_more_nodes_than_the_cap_is_a_limit() {
    assert_eq!(status(&wide_topic(MAX_NODES)), LIMIT);
    assert!(convert(&wide_topic(MAX_NODES / 4)).starts_with("meta title: Wide\npara: word word"));
}

#[test]
fn map_with_more_references_than_the_cap_is_a_limit() {
    assert_eq!(status(&wide_map(MAX_MAP_ENTRIES + 1)), LIMIT);
    let outline = convert(&wide_map(MAX_MAP_ENTRIES));
    assert_eq!(outline.lines().count(), MAX_MAP_ENTRIES);
}

#[test]
fn long_text_fact_is_cut_with_an_ellipsis() {
    let outline = convert(&xbrl_long_fact(1 << 20));
    let row = outline
        .lines()
        .find(|line| line.starts_with("td: ex:Note | "))
        .unwrap();
    let value = row.split(" | ").nth(1).unwrap();
    assert!(value.starts_with("ab ab ab"), "{value}");
    assert!(value.ends_with('\u{2026}'), "{value}");
    assert!(
        value.len() <= MAX_CELL_BYTES + '\u{2026}'.len_utf8(),
        "{}",
        value.len()
    );
}

#[test]
fn many_facts_make_several_tables_with_the_same_header() {
    let outline = convert(&xbrl_facts(2_500));
    let heads = outline
        .lines()
        .filter(|line| *line == "th: Concept | Value | Unit | Decimals")
        .count();
    let rows: Vec<&str> = outline
        .lines()
        .filter(|line| line.starts_with("td: ex:Fact"))
        .collect();
    assert_eq!(heads, 3);
    assert_eq!(rows.len(), 2_500);
    assert_eq!(rows.first(), Some(&"td: ex:Fact0 | 0 |  |"));
    assert_eq!(rows.last(), Some(&"td: ex:Fact2499 | 2499 |  |"));
}

#[test]
fn scale_out_of_range_keeps_the_shown_value() {
    let value = |scale: &str| {
        let outline = convert(&ixbrl_scale(scale));
        let row = outline.lines().find(|line| line.starts_with("td: ex:A |"));
        row.unwrap().to_owned()
    };
    assert_eq!(value("2"), "td: ex:A | 700 |  |");
    assert_eq!(value("-2"), "td: ex:A | 0.07 |  |");
    assert_eq!(value("99999"), "td: ex:A | 7 |  |");
}

use weavon_core::Limits;
use weavon_core::byte_source::SliceSource;

use super::builder::{self, CREATED, MODIFIED, Node, SIZE, Spec, storage, stream};
use crate::cfb::{CfbArchive, CfbEntryKind, CfbError, CfbLimits, CfbVersion};

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|index| (index as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

fn build(version: CfbVersion, children: Vec<Node>) -> Vec<u8> {
    builder::build(&Spec::new(version, children)).bytes
}

fn paths<'a>(archive: &'a CfbArchive<'_>) -> Vec<(&'a str, CfbEntryKind)> {
    archive
        .entries()
        .iter()
        .map(|entry| (entry.path.as_str(), entry.kind))
        .collect()
}

#[test]
fn a_version_3_file_reads_its_small_streams_back() {
    let bytes = build(
        CfbVersion::V3,
        vec![
            stream("Alpha", pattern(10, 1)),
            stream("Beta", pattern(700, 2)),
        ],
    );
    let archive = CfbArchive::open_slice(&bytes, CfbLimits::default()).unwrap();
    assert_eq!(archive.version(), CfbVersion::V3);
    assert_eq!(archive.read_stream("Alpha").unwrap(), pattern(10, 1));
    assert_eq!(archive.read_stream("Beta").unwrap(), pattern(700, 2));
}

#[test]
fn a_version_4_file_reads_small_and_regular_streams_back() {
    let bytes = build(
        CfbVersion::V4,
        vec![
            stream("Small", pattern(65, 3)),
            stream("Large", pattern(20_000, 4)),
        ],
    );
    let archive = CfbArchive::open_slice(&bytes, CfbLimits::default()).unwrap();
    assert_eq!(archive.version(), CfbVersion::V4);
    assert_eq!(archive.read_stream("Small").unwrap(), pattern(65, 3));
    assert_eq!(archive.read_stream("Large").unwrap(), pattern(20_000, 4));
}

#[test]
fn streams_at_the_mini_stream_cutoff_read_back_in_both_versions() {
    for version in [CfbVersion::V3, CfbVersion::V4] {
        let bytes = build(
            version,
            vec![
                stream("Below", pattern(4095, 5)),
                stream("At", pattern(4096, 6)),
                stream("Above", pattern(4097, 7)),
            ],
        );
        let archive = CfbArchive::open_slice(&bytes, CfbLimits::default()).unwrap();
        assert_eq!(archive.read_stream("Below").unwrap(), pattern(4095, 5));
        assert_eq!(archive.read_stream("At").unwrap(), pattern(4096, 6));
        assert_eq!(archive.read_stream("Above").unwrap(), pattern(4097, 7));
    }
}

#[test]
fn only_streams_below_the_cutoff_depend_on_the_mini_fat() {
    let mut built = builder::build(&Spec::new(
        CfbVersion::V3,
        vec![
            stream("Below", pattern(4095, 5)),
            stream("At", pattern(4096, 6)),
        ],
    ));
    let first = built.mini_fat_sectors[0];
    let at = built.sector_offset(first);
    built.put_u32(at, builder::FREE);
    let archive = CfbArchive::open_slice(&built.bytes, CfbLimits::default()).unwrap();
    assert!(matches!(
        archive.read_stream("Below"),
        Err(CfbError::Malformed(_))
    ));
    assert_eq!(archive.read_stream("At").unwrap(), pattern(4096, 6));
}

#[test]
fn a_regular_stream_follows_its_chain_over_many_sectors() {
    let data = pattern(512 * 9 + 17, 8);
    let bytes = build(CfbVersion::V3, vec![stream("Many", data.clone())]);
    let archive = CfbArchive::open_slice(&bytes, CfbLimits::default()).unwrap();
    assert_eq!(archive.read_stream("Many").unwrap(), data);
}

#[test]
fn an_empty_stream_reads_as_no_bytes() {
    let bytes = build(CfbVersion::V3, vec![stream("Empty", Vec::new())]);
    let archive = CfbArchive::open_slice(&bytes, CfbLimits::default()).unwrap();
    assert_eq!(archive.entry("Empty").unwrap().size, 0);
    assert_eq!(archive.read_stream("Empty").unwrap(), Vec::<u8>::new());
}

#[test]
fn nested_storages_give_paths_in_tree_order() {
    let bytes = build(
        CfbVersion::V3,
        vec![
            stream("Zed", pattern(5, 1)),
            storage(
                "Box",
                vec![
                    stream("Inner", pattern(6, 2)),
                    storage("Deep", vec![stream("Leaf", pattern(7, 3))]),
                ],
            ),
            stream("Ab", pattern(8, 4)),
        ],
    );
    let archive = CfbArchive::open_slice(&bytes, CfbLimits::default()).unwrap();
    assert_eq!(
        paths(&archive),
        [
            ("", CfbEntryKind::RootStorage),
            ("Ab", CfbEntryKind::Stream),
            ("Box", CfbEntryKind::Storage),
            ("Box/Deep", CfbEntryKind::Storage),
            ("Box/Deep/Leaf", CfbEntryKind::Stream),
            ("Box/Inner", CfbEntryKind::Stream),
            ("Zed", CfbEntryKind::Stream),
        ]
    );
    assert_eq!(archive.read_stream("Box/Deep/Leaf").unwrap(), pattern(7, 3));
    assert_eq!(archive.entry("Box/Deep/Leaf").unwrap().name, "Leaf");
}

#[test]
fn more_than_109_fat_sectors_come_through_the_difat_chain() {
    let data = pattern(512 * 14_100, 9);
    let built = builder::build(&Spec::new(
        CfbVersion::V3,
        vec![stream("Big", data.clone())],
    ));
    assert!(built.fat_sectors.len() > 109);
    assert!(!built.difat_sectors.is_empty());
    let archive = CfbArchive::open_slice(&built.bytes, CfbLimits::default()).unwrap();
    assert!(archive.read_stream("Big").unwrap() == data);
}

#[test]
fn padding_fat_sectors_after_the_header_slots_are_read_through_two_difat_sectors() {
    let mut spec = Spec::new(CfbVersion::V3, vec![stream("Data", pattern(5000, 1))]);
    spec.extra_fat_sectors = 300;
    let built = builder::build(&spec);
    assert_eq!(built.difat_sectors.len(), 2);
    let archive = CfbArchive::open_slice(&built.bytes, CfbLimits::default()).unwrap();
    assert_eq!(archive.read_stream("Data").unwrap(), pattern(5000, 1));
}

#[test]
fn read_stream_to_writer_copies_the_exact_bytes_and_returns_the_count() {
    for data in [pattern(3000, 1), pattern(70_000, 2)] {
        let bytes = build(CfbVersion::V4, vec![stream("S", data.clone())]);
        let archive = CfbArchive::open_slice(&bytes, CfbLimits::default()).unwrap();
        let mut out = Vec::new();
        let count = archive.read_stream_to_writer("S", &mut out).unwrap();
        assert_eq!(count, data.len() as u64);
        assert!(out == data);
    }
}

#[test]
fn lookup_ignores_case_and_empty_path_components() {
    let bytes = build(
        CfbVersion::V3,
        vec![storage(
            "ObjectPool",
            vec![stream("WordDocument", pattern(9, 1))],
        )],
    );
    let archive = CfbArchive::open_slice(&bytes, CfbLimits::default()).unwrap();
    for path in ["objectpool/worddocument", "/OBJECTPOOL//WordDocument/"] {
        assert_eq!(archive.entry(path).unwrap().path, "ObjectPool/WordDocument");
        assert_eq!(archive.read_stream(path).unwrap(), pattern(9, 1));
    }
    assert_eq!(archive.entry("/").unwrap().kind, CfbEntryKind::RootStorage);
    assert!(archive.entry("ObjectPoolX/WordDocument").is_none());
}

#[test]
fn a_name_in_two_storages_gives_the_entry_of_the_storage_in_the_path() {
    let bytes = build(
        CfbVersion::V3,
        vec![
            storage("A", vec![stream("Data", pattern(5, 1))]),
            storage("B", vec![stream("Data", pattern(7, 2))]),
            stream("Data", pattern(3, 3)),
        ],
    );
    let archive = CfbArchive::open_slice(&bytes, CfbLimits::default()).unwrap();
    assert_eq!(archive.read_stream("a/data").unwrap(), pattern(5, 1));
    assert_eq!(archive.read_stream("B/DATA").unwrap(), pattern(7, 2));
    assert_eq!(archive.read_stream("Data").unwrap(), pattern(3, 3));
    assert!(archive.entry("Data/Data").is_none());
    assert!(archive.entry("A/B").is_none());
    for entry in archive.entries() {
        assert_eq!(archive.entry(&entry.path.to_lowercase()), Some(entry));
    }
}

#[test]
fn unicode_names_read_back_and_match_without_case() {
    let bytes = build(
        CfbVersion::V4,
        vec![
            stream("Ärger", pattern(3, 1)),
            stream("数据😀", pattern(4, 2)),
        ],
    );
    let archive = CfbArchive::open_slice(&bytes, CfbLimits::default()).unwrap();
    assert_eq!(archive.read_stream("äRGER").unwrap(), pattern(3, 1));
    assert_eq!(archive.read_stream("数据😀").unwrap(), pattern(4, 2));
    assert_eq!(archive.entry("数据😀").unwrap().name, "数据😀");
}

#[test]
fn class_identifiers_and_times_come_from_the_entries() {
    let clsid = *b"\x06\x09\x02\x00\x00\x00\x00\x00\xC0\x00\x00\x00\x00\x00\x00\x46";
    let mut spec = Spec::new(
        CfbVersion::V3,
        vec![
            Node::Storage("Store", [7; 16], vec![]),
            stream("Text", pattern(2, 1)),
        ],
    );
    spec.root_clsid = clsid;
    let bytes = builder::build(&spec).bytes;
    let archive = CfbArchive::open_slice(&bytes, CfbLimits::default()).unwrap();
    let root = archive.entry("").unwrap();
    assert_eq!(root.clsid, clsid);
    let store = archive.entry("Store").unwrap();
    assert_eq!(store.clsid, [7; 16]);
    assert_eq!(
        (store.created_filetime, store.modified_filetime),
        (CREATED, MODIFIED)
    );
    let text = archive.entry("Text").unwrap();
    assert_eq!((text.created_filetime, text.modified_filetime), (0, 0));
}

#[test]
fn open_reads_through_a_byte_source() {
    let bytes = build(CfbVersion::V3, vec![stream("S", pattern(100, 1))]);
    let source = SliceSource(bytes.clone());
    let archive = CfbArchive::open(&source, CfbLimits::default()).unwrap();
    assert_eq!(archive.read_stream("S").unwrap(), pattern(100, 1));
}

#[test]
fn a_missing_path_and_a_storage_are_not_streams() {
    let bytes = build(CfbVersion::V3, vec![storage("Store", vec![])]);
    let archive = CfbArchive::open_slice(&bytes, CfbLimits::default()).unwrap();
    assert!(matches!(
        archive.read_stream("Nope"),
        Err(CfbError::NotFound { .. })
    ));
    assert!(matches!(
        archive.read_stream("store"),
        Err(CfbError::NotAStream { path }) if path == "Store"
    ));
    assert!(matches!(
        archive.read_stream(""),
        Err(CfbError::NotAStream { .. })
    ));
}

#[test]
fn a_version_3_reader_ignores_the_high_half_of_the_stream_size() {
    let mut built = builder::build(&Spec::new(
        CfbVersion::V3,
        vec![stream("S", pattern(5000, 1))],
    ));
    built.set_entry_u32("S", SIZE + 4, 0xDEAD_BEEF);
    let archive = CfbArchive::open_slice(&built.bytes, CfbLimits::default()).unwrap();
    assert_eq!(archive.entry("S").unwrap().size, 5000);
    assert_eq!(archive.read_stream("S").unwrap(), pattern(5000, 1));
}

#[test]
fn the_total_limit_counts_the_bytes_of_every_read() {
    let bytes = build(CfbVersion::V3, vec![stream("S", pattern(600, 1))]);
    let limits = CfbLimits {
        max_total_bytes: 1000,
        ..CfbLimits::default()
    };
    let archive = CfbArchive::open_slice(&bytes, limits).unwrap();
    assert_eq!(archive.read_stream("S").unwrap().len(), 600);
    assert_eq!(
        archive.read_stream("S"),
        Err(CfbError::TotalTooLarge { limit: 1000 })
    );
}

#[test]
fn limits_from_the_restricted_limits_follow_them() {
    let restricted = Limits::restricted();
    let limits = CfbLimits::from_limits(&restricted);
    assert_eq!(limits.max_input_bytes, restricted.max_input_size);
    assert_eq!(limits.max_entries, restricted.max_archive_entries);
    assert_eq!(limits.max_depth, restricted.max_nesting_depth);
    assert_eq!(limits.max_total_bytes, restricted.max_archive_size);
    assert_eq!(limits.max_stream_bytes, restricted.max_resource_size);
    assert_eq!(limits.max_fat_sectors, (64 << 20 >> 16) + 1);
    assert_eq!(limits.max_mini_fat_sectors, (64 << 20 >> 13) + 1);
    assert_eq!(
        CfbLimits::default(),
        CfbLimits::from_limits(&Limits::default())
    );
}

#[test]
fn each_error_has_a_stable_diagnostic_code() {
    let cases = [
        (CfbError::NotCompoundFile, "E_CFB_NOT_COMPOUND_FILE"),
        (CfbError::TooDeep { limit: 1 }, "E_CFB_LIMIT"),
        (
            CfbError::Malformed(crate::cfb::CfbFault::ChainTooShort),
            "E_CFB_MALFORMED",
        ),
        (CfbError::Io { detail: "x".into() }, "E_IO"),
    ];
    for (error, code) in cases {
        let entry = error.to_diagnostic_entry();
        assert_eq!(entry.diagnostic().code, code);
        assert_eq!(entry.diagnostic().message, error.to_string());
        assert!(!error.to_string().contains(':'));
    }
}

#[test]
fn a_version_3_mini_fat_can_need_more_sectors_than_the_fat() {
    let names: Vec<&'static str> = (0..48)
        .map(|index| &*Box::leak(format!("S{index:02}").into_boxed_str()))
        .collect();
    let children = names
        .iter()
        .zip(0u8..)
        .map(|(name, seed)| stream(name, pattern(3 << 10, seed)))
        .collect();
    let built = builder::build(&Spec::new(CfbVersion::V3, children));
    let limits = CfbLimits::from_limits(&Limits {
        max_input_size: 1 << 20,
        ..Limits::restricted()
    });
    assert_eq!(built.mini_fat_sectors.len(), 18);
    assert!(limits.max_fat_sectors < 18);
    let archive = CfbArchive::open_slice(&built.bytes, limits).unwrap();
    for (name, seed) in names.iter().zip(0u8..) {
        assert_eq!(archive.read_stream(name).unwrap(), pattern(3 << 10, seed));
    }
}

#[test]
fn greek_letters_with_ypogegrammeni_match_their_simple_uppercase() {
    let bytes = build(
        CfbVersion::V4,
        vec![
            stream("\u{1F80}x", pattern(3, 1)),
            stream("\u{1FB3}", pattern(4, 2)),
        ],
    );
    let archive = CfbArchive::open_slice(&bytes, CfbLimits::default()).unwrap();
    assert_eq!(archive.read_stream("\u{1F88}X").unwrap(), pattern(3, 1));
    assert_eq!(archive.read_stream("\u{1FBC}").unwrap(), pattern(4, 2));
    assert!(archive.entry("\u{1F81}x").is_none());
}

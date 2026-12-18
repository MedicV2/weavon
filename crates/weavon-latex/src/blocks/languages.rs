use super::*;

/// A string of `LANGUAGE_TEXT`: its start and end byte offsets.
type Span = (u16, u16);

fn language_text((start, end): Span) -> &'static str {
    LANGUAGE_TEXT
        .get(usize::from(start)..usize::from(end))
        .unwrap_or_default()
}

/// The text of `LANGUAGES` and `LISTINGS_LANGUAGES`.
const LANGUAGE_TEXT: &str = concat!(
    "javascriptreactliteratehaskelldjangotemplaterelaxngcompactdebiancontrolliteratecurrysqlp",
    "ostgresqlsystemverilog{command.com}actionscriptfortranfixedgnuassemblerobjectivecppspdxc",
    "ommentsMathematicafortranfreemathematicaPostScriptcoldfusioncommonlispdockerfiledoxygenl",
    "uaelixirheexpostscriptpowershellpurescripttypescript{Modula-2}ACMscriptAssembleracmscrip",
    "tchangelogelixireexmediawikimodelinesmonobasicocamlyaccpurebasicrmarkdownterraformEuphor",
    "iaMetaPostPSTricksVBScriptasciidoceuphoriagdscriptlilypondmakefilemetafontmetapostmustac",
    "heocamllexprotobufpstrickssqlmysqlvbscriptFortranGnuplotHaskellMercuryMirandaNASTRANProm",
    "elaVerilogclojurecontextcrystaldefaultdesktopgnuplotgraphqljavadoclogfilemercurymermaidm",
    "irandamodula2modula3nastranorgmodepromelatexinfotextiletlaplusComsolDelphiEiffelMatlabOO",
    "RexxOctavePascalPrologPythonReduceSHELXLSPARQLScilabSimulaapachebibtexcoffeecomsoldelphi",
    "dosbateiffelerlangfsharpgroovyhamletinformisocppkotlinmandocmatlabmaximaoctaveoorexxopen",
    "clpascalpovrayprologpythonquartoracketreduceschemescilabshelxlsimulasparqlAlgolBasicClea",
    "nCobolJVMISLingoMizarMuPADPlasmScalaSwiftalgolcabalcleancmakecobolelispemailgleamhanslid",
    "risjinjajuliajvmislingomesonmizarmupadnginxninjanowebplasmrhtmlscalastataswifttypst{C++}",
    "ABAPACSLCamlElanHTMLJavaLLVMLispLogoPerlRubyVHDLVRMLXSLTabapabnfacslagdaasn1bashdartdiff",
    "elanfasmglslhaxejirajsonllvmlogomipsnasmodinperlpikerakurdocrestroffrubyrustsassscsssgml",
    "stantcshtodotomlvhdlvrmlxorgxsltyamlAdaAntAwkCILGAPGCLIDLLuaOCLPHPPOVRSLSASSQLTeXXMLabca",
    "daatsawkbooc++csvdtdelmgapgccgpridlinijspkshnimnixphpqmlrslrtfsedsmltclvuexmlxulzigzshGo",
    "Ozm4oz",
);

/// The language names that the highlighter of the oracle knows
/// (`pandoc --list-highlight-languages`), sorted in byte order.
static LANGUAGES: [Span; 194] = [
    (1492, 1495),
    (1292, 1296),
    (123, 135),
    (1495, 1498),
    (1300, 1304),
    (850, 856),
    (466, 474),
    (1304, 1308),
    (1035, 1038),
    (1498, 1501),
    (1501, 1504),
    (1308, 1312),
    (856, 862),
    (1504, 1507),
    (5, 6),
    (1102, 1107),
    (353, 362),
    (626, 633),
    (1112, 1117),
    (1117, 1122),
    (862, 868),
    (226, 236),
    (175, 183),
    (236, 246),
    (633, 640),
    (168, 171),
    (640, 647),
    (1297, 1299),
    (1401, 1404),
    (1510, 1513),
    (79, 84),
    (30, 31),
    (1312, 1316),
    (58, 71),
    (647, 654),
    (654, 661),
    (1316, 1320),
    (30, 44),
    (246, 256),
    (880, 886),
    (1418, 1421),
    (256, 263),
    (256, 266),
    (1513, 1516),
    (886, 892),
    (266, 272),
    (362, 371),
    (266, 276),
    (1516, 1519),
    (1127, 1132),
    (892, 898),
    (1324, 1328),
    (135, 147),
    (194, 205),
    (898, 904),
    (1519, 1522),
    (1522, 1525),
    (482, 490),
    (1132, 1137),
    (1328, 1332),
    (147, 159),
    (34, 36),
    (1525, 1528),
    (668, 675),
    (904, 910),
    (910, 914),
    (910, 916),
    (23, 30),
    (1332, 1336),
    (1203, 1207),
    (1528, 1531),
    (1142, 1147),
    (1531, 1534),
    (922, 928),
    (0, 1),
    (0, 4),
    (675, 682),
    (0, 10),
    (0, 15),
    (1147, 1152),
    (1336, 1340),
    (1340, 1344),
    (1534, 1537),
    (1152, 1157),
    (26, 27),
    (928, 934),
    (743, 748),
    (535, 538),
    (490, 498),
    (71, 84),
    (15, 30),
    (1344, 1348),
    (682, 689),
    (263, 266),
    (1586, 1588),
    (498, 506),
    (934, 940),
    (417, 425),
    (205, 216),
    (940, 946),
    (946, 952),
    (371, 380),
    (696, 703),
    (1167, 1172),
    (506, 514),
    (1352, 1356),
    (380, 389),
    (710, 717),
    (717, 724),
    (389, 398),
    (522, 530),
    (1356, 1360),
    (1182, 1187),
    (1540, 1543),
    (1187, 1192),
    (1543, 1546),
    (1192, 1197),
    (159, 169),
    (159, 171),
    (398, 403),
    (530, 538),
    (398, 407),
    (952, 958),
    (1360, 1364),
    (964, 970),
    (731, 738),
    (970, 976),
    (1364, 1368),
    (1546, 1549),
    (1368, 1372),
    (276, 286),
    (976, 982),
    (286, 296),
    (982, 988),
    (538, 546),
    (296, 300),
    (407, 416),
    (296, 306),
    (988, 994),
    (85, 86),
    (1549, 1552),
    (994, 1000),
    (6, 7),
    (1000, 1006),
    (1372, 1376),
    (1376, 1380),
    (44, 51),
    (44, 58),
    (1380, 1384),
    (1202, 1207),
    (416, 425),
    (1384, 1388),
    (1555, 1558),
    (1388, 1392),
    (1392, 1396),
    (1396, 1399),
    (1396, 1400),
    (1207, 1212),
    (1012, 1018),
    (467, 470),
    (1400, 1404),
    (1558, 1561),
    (1404, 1408),
    (1561, 1564),
    (1036, 1042),
    (171, 183),
    (84, 87),
    (554, 562),
    (84, 97),
    (1408, 1412),
    (1212, 1217),
    (1217, 1222),
    (97, 110),
    (1564, 1567),
    (1412, 1416),
    (425, 434),
    (745, 752),
    (752, 759),
    (759, 766),
    (1416, 1420),
    (1420, 1424),
    (306, 316),
    (1222, 1227),
    (103, 110),
    (1424, 1428),
    (1567, 1570),
    (1570, 1573),
    (1432, 1436),
    (1436, 1440),
    (1573, 1576),
    (403, 407),
    (1440, 1444),
    (1576, 1579),
    (1579, 1582),
];

/// The `listings` names of languages, from black-box tests of the oracle
/// with `--listings`. `tools/listings.py` makes this table.
static LISTINGS_LANGUAGES: [(Span, Span); 100] = [
    ((1288, 1292), (1232, 1236)),
    ((344, 347), (326, 329)),
    ((344, 353), (326, 335)),
    ((1296, 1300), (1236, 1240)),
    ((1495, 1498), (1444, 1447)),
    ((1097, 1102), (1042, 1047)),
    ((1410, 1413), (1447, 1450)),
    ((150, 159), (335, 344)),
    ((1501, 1504), (1450, 1453)),
    ((1308, 1312), (1308, 1312)),
    ((5, 6), (327, 328)),
    ((1507, 1510), (1227, 1232)),
    ((839, 842), (1453, 1456)),
    ((1107, 1112), (1052, 1057)),
    ((1117, 1122), (1057, 1062)),
    ((111, 122), (110, 123)),
    ((236, 246), (1260, 1264)),
    ((868, 874), (766, 772)),
    ((168, 171), (1227, 1232)),
    ((1297, 1299), (327, 328)),
    ((1413, 1416), (1413, 1416)),
    ((874, 880), (772, 778)),
    ((886, 892), (778, 784)),
    ((1320, 1324), (1244, 1248)),
    ((1122, 1127), (1122, 1127)),
    ((892, 898), (892, 898)),
    ((474, 482), (434, 442)),
    ((135, 142), (570, 577)),
    ((1519, 1522), (1456, 1459)),
    ((625, 628), (1459, 1462)),
    ((147, 159), (335, 344)),
    ((661, 668), (577, 584)),
    ((34, 36), (1582, 1584)),
    ((1137, 1142), (1137, 1142)),
    ((23, 30), (584, 591)),
    ((1203, 1207), (1248, 1252)),
    ((1528, 1531), (1462, 1465)),
    ((916, 922), (916, 922)),
    ((0, 4), (1252, 1256)),
    ((1157, 1162), (1062, 1067)),
    ((1537, 1540), (1537, 1540)),
    ((743, 748), (1486, 1489)),
    ((1162, 1167), (1067, 1072)),
    ((242, 246), (1260, 1264)),
    ((1344, 1348), (1256, 1260)),
    ((1348, 1352), (1264, 1268)),
    ((263, 266), (1465, 1468)),
    ((498, 502), (498, 502)),
    ((498, 506), (498, 502)),
    ((205, 216), (183, 194)),
    ((940, 946), (784, 790)),
    ((689, 696), (591, 598)),
    ((514, 522), (442, 450)),
    ((703, 710), (598, 605)),
    ((1172, 1177), (1072, 1077)),
    ((401, 403), (1250, 1252)),
    ((710, 717), (316, 326)),
    ((389, 398), (1047, 1052)),
    ((1177, 1182), (1077, 1082)),
    ((724, 731), (605, 612)),
    ((159, 169), (327, 328)),
    ((398, 403), (1240, 1244)),
    ((680, 683), (1468, 1471)),
    ((952, 958), (796, 802)),
    ((958, 964), (790, 796)),
    ((1588, 1590), (1584, 1586)),
    ((970, 976), (802, 808)),
    ((1364, 1368), (1268, 1272)),
    ((1546, 1549), (1471, 1474)),
    ((1197, 1202), (1082, 1087)),
    ((276, 286), (216, 226)),
    ((976, 979), (1474, 1477)),
    ((982, 988), (808, 814)),
    ((738, 745), (612, 619)),
    ((546, 554), (450, 458)),
    ((407, 416), (1047, 1052)),
    ((988, 994), (814, 820)),
    ((6, 7), (609, 610)),
    ((1006, 1012), (820, 826)),
    ((960, 964), (792, 796)),
    ((1552, 1555), (1477, 1480)),
    ((1388, 1392), (1272, 1276)),
    ((4, 5), (220, 221)),
    ((1396, 1399), (1480, 1483)),
    ((1207, 1212), (1087, 1092)),
    ((1018, 1024), (838, 844)),
    ((291, 293), (291, 293)),
    ((1024, 1030), (826, 832)),
    ((1030, 1036), (844, 850)),
    ((1036, 1042), (832, 838)),
    ((84, 87), (1483, 1486)),
    ((1217, 1222), (1092, 1097)),
    ((1564, 1567), (1564, 1567)),
    ((636, 639), (1486, 1489)),
    ((562, 570), (458, 466)),
    ((103, 110), (619, 626)),
    ((1424, 1428), (1276, 1280)),
    ((1428, 1432), (1280, 1284)),
    ((1570, 1573), (1489, 1492)),
    ((1436, 1440), (1284, 1288)),
];

/// Returns the `listings` language of the first class that has one.
pub(crate) fn listings_language(attr: &Attr) -> Option<&'static str> {
    attr.classes.iter().find_map(|class| {
        let lower = class.to_ascii_lowercase();
        LISTINGS_LANGUAGES
            .binary_search_by(|&(name, _)| language_text(name).cmp(lower.as_str()))
            .ok()
            .map(|index| language_text(LISTINGS_LANGUAGES.at(index).1))
    })
}

pub(crate) fn listings_attributes(attr: &Attr) -> impl Iterator<Item = (&str, &str)> {
    attr.attributes.iter().filter_map(|(key, value)| {
        (!weavon_ast::is_name!(key.as_str(), "exports" | "tangle" | "results"))
            .then_some((key.as_str(), value.as_str()))
    })
}

/// Splits code into lines. A final newline gives no empty line.
pub(super) fn code_lines(code: &str) -> impl Iterator<Item = &str> {
    code.strip_suffix('\n').unwrap_or(code).split('\n')
}

/// Returns `true` for the classes that ask for line numbers.
pub(crate) fn has_number_lines(attr: &Attr) -> bool {
    attr.has_class("numberLines") || attr.has_class("number-lines")
}

/// Returns `true` when the highlighter knows the language name.
pub(crate) fn is_known_language(name: &str) -> bool {
    LANGUAGES
        .binary_search_by(|&span| {
            language_text(span)
                .bytes()
                .cmp(name.bytes().map(|b| b.to_ascii_lowercase()))
        })
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_list_is_sorted_for_binary_search() {
        assert!(
            LANGUAGES
                .windows(2)
                .all(|pair| language_text(pair[0]) < language_text(pair[1]))
        );
        assert!(
            LISTINGS_LANGUAGES
                .windows(2)
                .all(|pair| language_text(pair[0].0) < language_text(pair[1].0))
        );
        let mut fp: u64 = 0xcbf2_9ce4_8422_2325;
        for &span in &LANGUAGES {
            let s = LANGUAGE_TEXT
                .get(usize::from(span.0)..usize::from(span.1))
                .expect("span");
            assert!(is_known_language(s), "{s}");
            for byte in s.bytes().chain([0xFF]) {
                fp = (fp ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        assert_eq!(fp, 0xc01e_7ec8_9366_7429);
        let mut lfp: u64 = 0xcbf2_9ce4_8422_2325;
        for &(k, v) in &LISTINGS_LANGUAGES {
            let ks = LANGUAGE_TEXT
                .get(usize::from(k.0)..usize::from(k.1))
                .expect("span");
            let vs = LANGUAGE_TEXT
                .get(usize::from(v.0)..usize::from(v.1))
                .expect("span");
            let attr = Attr::new("", vec![weavon_ast::Text::new(ks)], vec![]);
            assert_eq!(listings_language(&attr), Some(vs));
            for byte in ks.bytes().chain([0xFF]).chain(vs.bytes()).chain([0xFF]) {
                lfp = (lfp ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        assert_eq!(lfp, 0x0124_1fd0_ecc2_63a8);
        assert!(is_known_language("Python"));
        assert!(!is_known_language("zzzz"));
    }
}

//! The option table and the parser of the command-line arguments.
//!
//! The parser follows the rules of the GNU-style `getopt` that Pandoc uses:
//! options and input files can mix, `--` ends the options, a long option can
//! be abbreviated to a unique prefix, and short options can form a cluster.

use weavon::ast::slicing::SliceExt as _;

/// The argument of an option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arg {
    /// The option takes no argument.
    None,
    /// The option needs an argument. The text names it in the help.
    Required(&'static str),
    /// The option can have an argument after `=`. The text names it in the help.
    Optional(&'static str),
}

/// A byte span into `OPTIONS_TEXT`.
type Span = (u16, u16);

fn opt_text((start, end): Span) -> &'static str {
    OPTIONS_TEXT
        .get(usize::from(start)..usize::from(end))
        .unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArgKind {
    None,
    Required,
    Optional,
}

/// One row of the option table (zero pointers in `__DATA_CONST`).
#[derive(Debug, Clone, Copy)]
pub struct OptDef {
    /// The option.
    pub id: Opt,
    short: Span,
    long1: Span,
    long2: Span,
    arg_kind: ArgKind,
    arg_name: Span,
}

impl OptDef {
    /// Returns the short option characters, one character each.
    pub fn short(&self) -> &'static str {
        opt_text(self.short)
    }

    /// Returns the long names without the leading `--`.
    pub fn long_names(&self) -> impl Iterator<Item = &'static str> {
        let first = opt_text(self.long1);
        let second = (self.long2.1 > self.long2.0).then(|| opt_text(self.long2));
        std::iter::once(first).chain(second)
    }

    /// Returns the primary long name without the leading `--`.
    pub fn first_long(&self) -> &'static str {
        opt_text(self.long1)
    }

    /// Returns the argument specification of the option.
    pub fn arg(&self) -> Arg {
        match self.arg_kind {
            ArgKind::None => Arg::None,
            ArgKind::Required => Arg::Required(opt_text(self.arg_name)),
            ArgKind::Optional => Arg::Optional(opt_text(self.arg_name)),
        }
    }
}

/// The packed text of `OPTIONS`.
const OPTIONS_TEXT: &str = concat!(
    "none|default|idiomatic|<stylename>|<themepath>none|javascript|referenceslist-highlight-l",
    "anguagesdefault-image-extensionfigure-caption-positionprint-default-data-fileblock|secti",
    "on|documentcitation-abbreviationsprint-default-templateshift-heading-level-bytable-capti",
    "on-positionindented-code-classeslist-highlight-stylesprint-highlight-styleno-check-certi",
    "ficatesection|chapter|partinclude-before-bodylist-output-formatssyntax-highlightingauto|",
    "none|preserveepub-chapter-levelinclude-after-bodylist-input-formatsreference-locationtop",
    "-level-divisionaccept|reject|allbase-header-levelemail-obfuscationepub-subdirectoryinclu",
    "de-in-headermarkdown-headingssyntax-definitiontable-of-contentsepub-cover-imagefail-if-w",
    "arningsbash-completionembed-resourcesepub-embed-fontepub-title-pagelist-extensionslist-o",
    "f-figuresnumber-sectionsreference-linkschunk-templatecrlf|lf|nativelist-of-tablespdf-eng",
    "ine-optrequest-headerself-containedstrip-commentsall|none|bestepub-metadataextract-media",
    "metadata-filenumber-offsetpreserve-tabsreference-docresource-pathtrack-changesvariable-j",
    "sonPATHTEMPLATEbibliographyipynb-outputno-highlightsection-divstitle-prefixKEY[=VALUE]ab",
    "ove|belowhtml-q-tagsignore-argsincrementallink-imageslist-tablesmath-methodslide-levelsp",
    "lit-leveltypst-inputKEY[:JSON]NAME=VALUESCRIPTPATHSEARCHPATHSTYLE|FILEfile-scopelua-filt",
    "ersetext|atxstandalonetrue|falseDIRECTORYKEY=VALUEdump-argsid-prefixtoc-depthbiblatexcit",
    "eprocdata-dirdefaultslistingstab-stopDIRNAMENUMBERSPROGRAMcolumnsgladtexmathjaxsandboxve",
    "rboseversionFORMATMETHODSTRINGmathmlnatbibwebtexSHELLasciikatexquiettracewritefromhelpre",
    "adwrapURLcslcssdpieollofloglottw",
);

/// The options in the order of `pandoc --help`.
#[rustfmt::skip]
pub const OPTIONS: &[OptDef] = &[
    OptDef { id: Opt::From, short: (1574, 1576), long1: (1574, 1578), long2: (1582, 1586), arg_kind: ArgKind::Required, arg_name: (1508, 1514) },
    OptDef { id: Opt::To, short: (1614, 1616), long1: (437, 439), long2: (1569, 1574), arg_kind: ArgKind::Required, arg_name: (1508, 1514) },
    OptDef { id: Opt::Output, short: (1, 2), long1: (402, 408), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::DataDir, short: (0, 0), long1: (1413, 1421), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1352, 1361) },
    OptDef { id: Opt::Metadata, short: (1065, 1066), long1: (947, 955), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1131, 1142) },
    OptDef { id: Opt::MetadataFile, short: (0, 0), long1: (968, 981), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::Defaults, short: (5, 6), long1: (1421, 1429), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::FileScope, short: (0, 0), long1: (1302, 1312), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::Sandbox, short: (0, 0), long1: (1487, 1494), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::Standalone, short: (24, 25), long1: (1332, 1342), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::Template, short: (0, 0), long1: (223, 231), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::Variable, short: (1136, 1137), long1: (1046, 1054), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1131, 1142) },
    OptDef { id: Opt::VariableJson, short: (0, 0), long1: (1046, 1059), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1252, 1262) },
    OptDef { id: Opt::Wrap, short: (0, 0), long1: (1586, 1590), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (435, 453) },
    OptDef { id: Opt::Ascii, short: (0, 0), long1: (1549, 1554), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::Toc, short: (0, 0), long1: (1388, 1391), long2: (662, 679), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::TocDepth, short: (0, 0), long1: (1388, 1397), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1452, 1458) },
    OptDef { id: Opt::Lof, short: (0, 0), long1: (1605, 1608), long2: (786, 801), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::Lot, short: (0, 0), long1: (1611, 1614), long2: (859, 873), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::NumberSections, short: (1260, 1261), long1: (801, 816), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::NumberOffset, short: (0, 0), long1: (981, 994), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1452, 1459) },
    OptDef { id: Opt::TopLevelDivision, short: (0, 0), long1: (525, 543), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (358, 378) },
    OptDef { id: Opt::ExtractMedia, short: (0, 0), long1: (955, 968), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1059, 1063) },
    OptDef { id: Opt::ResourcePath, short: (0, 0), long1: (1020, 1033), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1282, 1292) },
    OptDef { id: Opt::IncludeInHeader, short: (1062, 1063), long1: (611, 628), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::IncludeBeforeBody, short: (1455, 1456), long1: (378, 397), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::IncludeAfterBody, short: (1060, 1061), long1: (471, 489), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::NoHighlight, short: (0, 0), long1: (1095, 1107), long2: (0, 0), arg_kind: ArgKind::None, arg_name: (0, 0) },
    OptDef { id: Opt::HighlightStyle, short: (0, 0), long1: (301, 316), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1292, 1302) },
    OptDef { id: Opt::SyntaxDefinition, short: (0, 0), long1: (645, 662), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::SyntaxHighlighting, short: (0, 0), long1: (416, 435), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (0, 46) },
    OptDef { id: Opt::Dpi, short: (0, 0), long1: (1599, 1602), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1452, 1458) },
    OptDef { id: Opt::Eol, short: (0, 0), long1: (1602, 1605), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (845, 859) },
    OptDef { id: Opt::Columns, short: (0, 0), long1: (1466, 1473), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1452, 1458) },
    OptDef { id: Opt::PreserveTabs, short: (41, 42), long1: (994, 1007), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::TabStop, short: (0, 0), long1: (1437, 1445), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1452, 1458) },
    OptDef { id: Opt::PdfEngine, short: (0, 0), long1: (873, 883), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1459, 1466) },
    OptDef { id: Opt::PdfEngineOpt, short: (0, 0), long1: (873, 887), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1520, 1526) },
    OptDef { id: Opt::ReferenceDoc, short: (0, 0), long1: (1007, 1020), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::SelfContained, short: (0, 0), long1: (901, 915), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::EmbedResources, short: (0, 0), long1: (726, 741), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::LinkImages, short: (0, 0), long1: (1186, 1197), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::RequestHeader, short: (0, 0), long1: (887, 901), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1262, 1272) },
    OptDef { id: Opt::NoCheckCertificate, short: (0, 0), long1: (338, 358), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::Abbreviations, short: (0, 0), long1: (196, 209), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::TypstInput, short: (0, 0), long1: (1241, 1252), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1361, 1370) },
    OptDef { id: Opt::IndentedCodeClasses, short: (0, 0), long1: (275, 296), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1520, 1526) },
    OptDef { id: Opt::DefaultImageExtension, short: (0, 0), long1: (96, 119), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (110, 119) },
    OptDef { id: Opt::Filter, short: (1298, 1299), long1: (1316, 1322), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1459, 1466) },
    OptDef { id: Opt::LuaFilter, short: (1067, 1068), long1: (1312, 1322), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1272, 1282) },
    OptDef { id: Opt::ShiftHeadingLevelBy, short: (0, 0), long1: (231, 253), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1452, 1458) },
    OptDef { id: Opt::BaseHeaderLevel, short: (0, 0), long1: (560, 577), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1452, 1458) },
    OptDef { id: Opt::TrackChanges, short: (0, 0), long1: (1033, 1046), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (543, 560) },
    OptDef { id: Opt::StripComments, short: (0, 0), long1: (915, 929), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::ReferenceLinks, short: (0, 0), long1: (816, 831), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::ReferenceLocation, short: (0, 0), long1: (507, 525), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (165, 187) },
    OptDef { id: Opt::FigureCaptionPosition, short: (0, 0), long1: (119, 142), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1142, 1153) },
    OptDef { id: Opt::TableCaptionPosition, short: (0, 0), long1: (253, 275), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1142, 1153) },
    OptDef { id: Opt::MarkdownHeadings, short: (0, 0), long1: (628, 645), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1322, 1332) },
    OptDef { id: Opt::ListTables, short: (0, 0), long1: (1197, 1208), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::Listings, short: (0, 0), long1: (1429, 1437), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::Incremental, short: (13, 14), long1: (1175, 1186), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::SlideLevel, short: (0, 0), long1: (1219, 1230), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1452, 1458) },
    OptDef { id: Opt::SectionDivs, short: (0, 0), long1: (1107, 1119), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::HtmlQTags, short: (0, 0), long1: (1153, 1164), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::EmailObfuscation, short: (0, 0), long1: (577, 594), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (46, 72) },
    OptDef { id: Opt::IdPrefix, short: (0, 0), long1: (1379, 1388), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1520, 1526) },
    OptDef { id: Opt::TitlePrefix, short: (1061, 1062), long1: (1119, 1131), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1520, 1526) },
    OptDef { id: Opt::Css, short: (21, 22), long1: (1596, 1599), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1590, 1593) },
    OptDef { id: Opt::EpubSubdirectory, short: (0, 0), long1: (594, 611), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1445, 1452) },
    OptDef { id: Opt::EpubCoverImage, short: (0, 0), long1: (679, 695), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::EpubTitlePage, short: (0, 0), long1: (756, 771), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::EpubMetadata, short: (0, 0), long1: (942, 955), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::EpubEmbedFont, short: (0, 0), long1: (741, 756), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::SplitLevel, short: (0, 0), long1: (1230, 1241), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1452, 1458) },
    OptDef { id: Opt::ChunkTemplate, short: (0, 0), long1: (831, 845), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1059, 1071) },
    OptDef { id: Opt::EpubChapterLevel, short: (0, 0), long1: (453, 471), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1452, 1458) },
    OptDef { id: Opt::IpynbOutput, short: (0, 0), long1: (1083, 1095), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (929, 942) },
    OptDef { id: Opt::Citeproc, short: (1273, 1274), long1: (1405, 1413), long2: (0, 0), arg_kind: ArgKind::None, arg_name: (0, 0) },
    OptDef { id: Opt::Bibliography, short: (0, 0), long1: (1071, 1083), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::Csl, short: (0, 0), long1: (1593, 1596), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::CitationAbbreviations, short: (0, 0), long1: (187, 209), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::Natbib, short: (0, 0), long1: (1532, 1538), long2: (0, 0), arg_kind: ArgKind::None, arg_name: (0, 0) },
    OptDef { id: Opt::Biblatex, short: (0, 0), long1: (1397, 1405), long2: (0, 0), arg_kind: ArgKind::None, arg_name: (0, 0) },
    OptDef { id: Opt::MathMethod, short: (0, 0), long1: (1208, 1219), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1514, 1520) },
    OptDef { id: Opt::Mathml, short: (0, 0), long1: (1526, 1532), long2: (0, 0), arg_kind: ArgKind::None, arg_name: (0, 0) },
    OptDef { id: Opt::Webtex, short: (0, 0), long1: (1538, 1544), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1590, 1593) },
    OptDef { id: Opt::Mathjax, short: (0, 0), long1: (1480, 1487), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1590, 1593) },
    OptDef { id: Opt::Katex, short: (0, 0), long1: (1554, 1559), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1590, 1593) },
    OptDef { id: Opt::Gladtex, short: (0, 0), long1: (1473, 1480), long2: (0, 0), arg_kind: ArgKind::None, arg_name: (0, 0) },
    OptDef { id: Opt::Trace, short: (0, 0), long1: (1564, 1569), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::DumpArgs, short: (0, 0), long1: (1370, 1379), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::IgnoreArgs, short: (0, 0), long1: (1164, 1175), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::Verbose, short: (0, 0), long1: (1494, 1501), long2: (0, 0), arg_kind: ArgKind::None, arg_name: (0, 0) },
    OptDef { id: Opt::Quiet, short: (0, 0), long1: (1559, 1564), long2: (0, 0), arg_kind: ArgKind::None, arg_name: (0, 0) },
    OptDef { id: Opt::FailIfWarnings, short: (0, 0), long1: (695, 711), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1342, 1352) },
    OptDef { id: Opt::Log, short: (0, 0), long1: (1608, 1611), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::Completion, short: (0, 0), long1: (716, 726), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1544, 1549) },
    OptDef { id: Opt::BashCompletion, short: (0, 0), long1: (711, 726), long2: (0, 0), arg_kind: ArgKind::None, arg_name: (0, 0) },
    OptDef { id: Opt::ListInputFormats, short: (0, 0), long1: (489, 507), long2: (0, 0), arg_kind: ArgKind::None, arg_name: (0, 0) },
    OptDef { id: Opt::ListOutputFormats, short: (0, 0), long1: (397, 416), long2: (0, 0), arg_kind: ArgKind::None, arg_name: (0, 0) },
    OptDef { id: Opt::ListExtensions, short: (0, 0), long1: (771, 786), long2: (0, 0), arg_kind: ArgKind::Optional, arg_name: (1508, 1514) },
    OptDef { id: Opt::ListHighlightLanguages, short: (0, 0), long1: (72, 96), long2: (0, 0), arg_kind: ArgKind::None, arg_name: (0, 0) },
    OptDef { id: Opt::ListHighlightStyles, short: (0, 0), long1: (296, 317), long2: (0, 0), arg_kind: ArgKind::None, arg_name: (0, 0) },
    OptDef { id: Opt::PrintDefaultTemplate, short: (1352, 1353), long1: (209, 231), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1508, 1514) },
    OptDef { id: Opt::PrintDefaultDataFile, short: (0, 0), long1: (142, 165), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1298, 1302) },
    OptDef { id: Opt::PrintHighlightStyle, short: (0, 0), long1: (317, 338), long2: (0, 0), arg_kind: ArgKind::Required, arg_name: (1292, 1302) },
    OptDef { id: Opt::Version, short: (53, 54), long1: (1501, 1508), long2: (0, 0), arg_kind: ArgKind::None, arg_name: (0, 0) },
    OptDef { id: Opt::Help, short: (37, 38), long1: (1578, 1582), long2: (0, 0), arg_kind: ArgKind::None, arg_name: (0, 0) },
];

/// Each option of the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    missing_docs,
    reason = "each variant names one command-line option, and `--help` lists it"
)]
pub enum Opt {
    From,
    To,
    Output,
    DataDir,
    Metadata,
    MetadataFile,
    Defaults,
    FileScope,
    Sandbox,
    Standalone,
    Template,
    Variable,
    VariableJson,
    Wrap,
    Ascii,
    Toc,
    TocDepth,
    Lof,
    Lot,
    NumberSections,
    NumberOffset,
    TopLevelDivision,
    ExtractMedia,
    ResourcePath,
    IncludeInHeader,
    IncludeBeforeBody,
    IncludeAfterBody,
    NoHighlight,
    HighlightStyle,
    SyntaxDefinition,
    SyntaxHighlighting,
    Dpi,
    Eol,
    Columns,
    PreserveTabs,
    TabStop,
    PdfEngine,
    PdfEngineOpt,
    ReferenceDoc,
    SelfContained,
    EmbedResources,
    LinkImages,
    RequestHeader,
    NoCheckCertificate,
    Abbreviations,
    TypstInput,
    IndentedCodeClasses,
    DefaultImageExtension,
    Filter,
    LuaFilter,
    ShiftHeadingLevelBy,
    BaseHeaderLevel,
    TrackChanges,
    StripComments,
    ReferenceLinks,
    ReferenceLocation,
    FigureCaptionPosition,
    TableCaptionPosition,
    MarkdownHeadings,
    ListTables,
    Listings,
    Incremental,
    SlideLevel,
    SectionDivs,
    HtmlQTags,
    EmailObfuscation,
    IdPrefix,
    TitlePrefix,
    Css,
    EpubSubdirectory,
    EpubCoverImage,
    EpubTitlePage,
    EpubMetadata,
    EpubEmbedFont,
    SplitLevel,
    ChunkTemplate,
    EpubChapterLevel,
    IpynbOutput,
    Citeproc,
    Bibliography,
    Csl,
    CitationAbbreviations,
    Natbib,
    Biblatex,
    MathMethod,
    Mathml,
    Webtex,
    Mathjax,
    Katex,
    Gladtex,
    Trace,
    DumpArgs,
    IgnoreArgs,
    Verbose,
    Quiet,
    FailIfWarnings,
    Log,
    Completion,
    BashCompletion,
    ListInputFormats,
    ListOutputFormats,
    ListExtensions,
    ListHighlightLanguages,
    ListHighlightStyles,
    PrintDefaultTemplate,
    PrintDefaultDataFile,
    PrintHighlightStyle,
    Version,
    Help,
}

impl Opt {
    /// Returns the row of the option table for the option.
    pub fn def(self) -> &'static OptDef {
        // Each variant has a row, and the rows are in the order of the variants.
        &OPTIONS[self as usize]
    }

    /// Returns the long names and the short names that Pandoc shows in a
    /// message about the value, for example `--toc/--table-of-contents`.
    pub fn spellings(self) -> String {
        let def = self.def();
        let mut names: Vec<String> = def
            .long_names()
            .map(|name| weavon_data::concat2("--", name))
            .collect();
        names.extend(def.short().chars().map(|c| weavon::ast::join_text!("-", c)));
        names.join("/")
    }
}

/// One option on the command line with its argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    /// The option.
    pub opt: Opt,
    /// The argument, when the option has one.
    pub value: Option<String>,
}

/// The result of the parse.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    /// The options in the order of the command line.
    pub actions: Vec<Action>,
    /// The arguments that are not options: the input files.
    pub positional: Vec<String>,
    /// The messages for a missing argument, an argument that is not permitted
    /// or an ambiguous abbreviation. Each message ends with a newline.
    pub errors: Vec<String>,
    /// The options that are not known, as the user typed them.
    pub unknown: Vec<String>,
    /// The native options of [`parse_with_native`], in the order of the
    /// command line.
    pub native: Vec<NativeAction>,
    /// `true` when the first positional argument came after an explicit `--`
    /// option terminator.
    pub first_positional_after_separator: bool,
}

/// A native option (ADR 34). Only native mode knows it, so compat mode
/// gives the unknown-option error of Pandoc for it.
///
/// A native option matches only its full name: an abbreviation does not
/// select it, so the abbreviations of the Pandoc options do not change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeDef {
    /// The long name without the leading `--`.
    pub long: &'static str,
    /// The short name, used only when Pandoc has no option with that letter.
    pub short: Option<char>,
    /// The name of the argument, or `None` for a flag.
    pub value: Option<&'static str>,
    /// `true` when the argument is optional. It then comes only after `=`,
    /// for example `--loss-report=json` or `--pdf-check=all`, as for an optional Pandoc argument.
    pub optional: bool,
}

/// The native option whose argument is a secret. A scan of the command
/// line takes the next argument as its value also in compat mode, so no
/// message shows the secret, and `Debug` does not show it.
pub const SECRET: &str = "password";

/// One native option of the command line.
#[derive(Clone, PartialEq, Eq)]
pub struct NativeAction {
    /// The long name of the option.
    pub name: &'static str,
    /// The argument, if the option has one.
    pub value: Option<String>,
    /// The number of Pandoc options before this option.
    pub at: usize,
}

impl std::fmt::Debug for NativeAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let value = match self.name {
            SECRET => self.value.as_ref().map(|_| "[REDACTED]"),
            _ => self.value.as_deref(),
        };
        f.debug_struct("NativeAction")
            .field("name", &self.name)
            .field("value", &value)
            .finish()
    }
}

fn find_short(c: char) -> Option<&'static OptDef> {
    OPTIONS.iter().find(|def| def.short().contains(c))
}

fn find_long(name: &str) -> Result<&'static OptDef, Vec<&'static OptDef>> {
    if let Some(def) = OPTIONS
        .iter()
        .find(|def| def.long_names().any(|long| long == name))
    {
        return Ok(def);
    }
    let candidates: Vec<&OptDef> = OPTIONS
        .iter()
        .filter(|def| def.long_names().any(|long| long.starts_with(name)))
        .collect();
    match candidates.as_slice() {
        [one] => Ok(one),
        _ => Err(candidates),
    }
}

/// Parses the arguments after the program name.
pub fn parse(args: &[String]) -> Parsed {
    parse_with_native(args, &[])
}

/// Parses the arguments after the program name with the native options of
/// native mode. With no native options, the result is the result of [`parse`].
pub fn parse_with_native(args: &[String], native: &[NativeDef]) -> Parsed {
    let mut parsed = Parsed::default();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg == "--" {
            if parsed.positional.is_empty() {
                parsed.first_positional_after_separator = true;
            }
            parsed.positional.extend(rest.by_ref().cloned());
            break;
        }
        if let Some(long) = arg.strip_prefix("--") {
            parse_long(long, &mut rest, &mut parsed, native);
        } else if let Some(cluster) = arg.strip_prefix('-').filter(|c| !c.is_empty()) {
            parse_short(cluster, &mut rest, &mut parsed, native);
        } else {
            parsed.positional.push(arg.clone());
        }
    }
    parsed
}

#[inline(never)]
fn parse_long<'a>(
    long: &str,
    rest: &mut std::slice::Iter<'a, String>,
    parsed: &mut Parsed,
    native: &[NativeDef],
) {
    let (name, inline) = match long.split_once('=') {
        Some((name, value)) => (name, Some(value.to_owned())),
        None => (long, None),
    };
    let typed = weavon_data::concat2("--", name);
    if let Some(def) = native.iter().find(|def| def.long == name) {
        let value = match (def.value, def.optional, inline) {
            (None, _, Some(_)) => {
                parsed.errors.push(weavon_data::concat3(
                    "option `",
                    &typed,
                    "' doesn't allow an argument\n",
                ));
                return;
            }
            (None, _, None) => None,
            (Some(_), _, Some(value)) => Some(value),
            (Some(_), true, None) => None,
            (Some(placeholder), false, None) => match rest.next() {
                Some(value) => Some(value.clone()),
                None => {
                    parsed.errors.push(missing(&typed, placeholder));
                    return;
                }
            },
        };
        parsed.native.push(NativeAction {
            name: def.long,
            value,
            at: parsed.actions.len(),
        });
        return;
    }
    let def = match find_long(name) {
        Ok(def) => def,
        Err(candidates) if candidates.is_empty() => {
            if name == SECRET && inline.is_none() {
                rest.next();
            }
            parsed.unknown.push(typed);
            return;
        }
        Err(candidates) => {
            let mut message =
                weavon_data::concat3("option `", &typed, "' is ambiguous; could be one of:\n");
            for line in usage_lines(&candidates) {
                message.push_str(&line);
                message.push('\n');
            }
            parsed.errors.push(message);
            return;
        }
    };
    let value = match (def.arg(), inline) {
        (Arg::None, Some(_)) => {
            parsed.errors.push(weavon_data::concat3(
                "option `",
                &typed,
                "' doesn't allow an argument\n",
            ));
            return;
        }
        (Arg::None, None) => None,
        (Arg::Required(_), Some(value)) => Some(value),
        (Arg::Required(placeholder), None) => match rest.next() {
            Some(value) => Some(value.clone()),
            None => {
                parsed.errors.push(missing(&typed, placeholder));
                return;
            }
        },
        (Arg::Optional(_), value) => value,
    };
    parsed.actions.push(Action { opt: def.id, value });
}

fn missing(typed: &str, placeholder: &str) -> String {
    weavon_data::concat5(
        "option `",
        typed,
        "' requires an argument ",
        placeholder,
        "\n",
    )
}

#[inline(never)]
fn parse_short<'a>(
    cluster: &str,
    rest: &mut std::slice::Iter<'a, String>,
    parsed: &mut Parsed,
    native: &[NativeDef],
) {
    let mut split = false;
    for (index, c) in cluster.char_indices() {
        let tail = cluster.at(index + c.len_utf8()..);
        let Some(def) = find_short(c) else {
            match native.iter().find(|def| def.short == Some(c)) {
                Some(def) => {
                    let Some(placeholder) = def.value else {
                        parsed.native.push(NativeAction {
                            name: def.long,
                            value: None,
                            at: parsed.actions.len(),
                        });
                        continue;
                    };
                    let value = if tail.is_empty() {
                        match rest.next() {
                            Some(value) => value.clone(),
                            None => {
                                parsed
                                    .errors
                                    .push(missing(&weavon::ast::join_text!("-", c), placeholder));
                                return;
                            }
                        }
                    } else {
                        tail.to_owned()
                    };
                    parsed.native.push(NativeAction {
                        name: def.long,
                        value: Some(value),
                        at: parsed.actions.len(),
                    });
                    return;
                }
                None => parsed.unknown.push(weavon::ast::join_text!("-", c)),
            }
            continue;
        };
        match def.arg() {
            Arg::None => {
                split = false;
                parsed.actions.push(Action {
                    opt: def.id,
                    value: None,
                });
            }
            Arg::Required(placeholder) => {
                let value = if tail.is_empty() {
                    match rest.next() {
                        Some(value) => value.clone(),
                        None => {
                            parsed
                                .errors
                                .push(missing(&weavon::ast::join_text!("-", c), placeholder));
                            return;
                        }
                    }
                } else {
                    tail.to_owned()
                };
                parsed.actions.push(Action {
                    opt: def.id,
                    value: Some(value),
                });
                return;
            }
            Arg::Optional(_) => {
                let boolean =
                    tail.eq_ignore_ascii_case("true") || tail.eq_ignore_ascii_case("false");
                let starts_option = tail.chars().next().is_some_and(|n| find_short(n).is_some());
                split |= index == 0 && starts_option && !boolean;
                if tail.is_empty() || split && starts_option {
                    parsed.actions.push(Action {
                        opt: def.id,
                        value: None,
                    });
                } else {
                    parsed.actions.push(Action {
                        opt: def.id,
                        value: Some(tail.to_owned()),
                    });
                    return;
                }
            }
        }
    }
}

/// Returns the rows of the option table in the format of the `getopt` usage text.
///
/// Each row has the short names and the long names in two padded columns.
/// The rows keep the trailing spaces, as in the message for an ambiguous option.
pub fn usage_lines(defs: &[&OptDef]) -> Vec<String> {
    let columns: Vec<(String, String)> = defs
        .iter()
        .map(|def| {
            let arg = def.arg();
            let shorts: Vec<String> = def
                .short()
                .chars()
                .map(|c| match arg {
                    Arg::None => weavon::ast::join_text!("-", c),
                    Arg::Required(a) => weavon::ast::join_text!("-", c, " ", a),
                    Arg::Optional(a) => weavon::ast::join_text!("-", c, "[", a, "]"),
                })
                .collect();
            let longs: Vec<String> = def
                .long_names()
                .map(|name| match arg {
                    Arg::None => weavon_data::concat2("--", name),
                    Arg::Required(a) => weavon_data::concat4("--", name, "=", a),
                    Arg::Optional(a) => weavon_data::concat5("--", name, "[=", a, "]"),
                })
                .collect();
            (shorts.join(", "), longs.join(", "))
        })
        .collect();
    let short_width = columns
        .iter()
        .map(|(s, _)| s.chars().count())
        .max()
        .unwrap_or(0);
    let long_width = columns
        .iter()
        .map(|(_, l)| l.chars().count())
        .max()
        .unwrap_or(0);
    columns
        .iter()
        .map(|(s, l)| format!("  {s:short_width$}  {l:long_width$}  "))
        .collect()
}

/// Returns the text of `--help`.
pub fn help_text() -> String {
    let all: Vec<&OptDef> = OPTIONS.iter().collect();
    let mut text = String::from("pandoc [OPTIONS] [FILES]\n");
    for line in usage_lines(&all) {
        text.push_str(line.trim_end());
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn each_variant_has_its_row() {
        for (index, def) in OPTIONS.iter().enumerate() {
            assert_eq!(def.id as usize, index, "{def:?}");
        }
        assert_eq!(OPTIONS.len(), 109);
        let mut fp: u64 = 0xcbf2_9ce4_8422_2325;
        let mut mix = |s: &str| {
            for b in s.bytes().chain([0xFF]) {
                fp = (fp ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
            }
        };
        for def in OPTIONS {
            mix(&format!("{:?}", def.id));
            mix(def.short());
            let longs: Vec<&str> = def.long_names().collect();
            mix(&longs.join(","));
            match def.arg() {
                Arg::None => {
                    mix("None");
                    mix("");
                }
                Arg::Required(name) => {
                    mix("Required");
                    mix(name);
                }
                Arg::Optional(name) => {
                    mix("Optional");
                    mix(name);
                }
            }
        }
        assert_eq!(fp, 0x038b_b7d6_9918_3914);
    }

    #[test]
    fn short_clusters_follow_pandoc() {
        let parsed = parse(&args(&["-sfjson", "-Ns", "-sjson", "-sfalse", "x"]));
        let values: Vec<(Opt, Option<&str>)> = parsed
            .actions
            .iter()
            .map(|a| (a.opt, a.value.as_deref()))
            .collect();
        assert_eq!(
            values,
            [
                (Opt::Standalone, None),
                (Opt::From, Some("json")),
                (Opt::NumberSections, None),
                (Opt::Standalone, None),
                (Opt::Standalone, Some("json")),
                (Opt::Standalone, Some("false")),
            ]
        );
        assert_eq!(parsed.positional, ["x"]);

        use Opt::{Citeproc, Filter, From, Incremental, NumberSections, PreserveTabs, Standalone};
        for (cluster, expected) in [
            (
                "-Csfalse",
                &[(Citeproc, None), (Standalone, Some("false"))][..],
            ),
            (
                "-Cifalse",
                &[(Citeproc, None), (Incremental, Some("false"))],
            ),
            (
                "-Cpfalse",
                &[(Citeproc, None), (PreserveTabs, Some("false"))],
            ),
            (
                "-CNfalse",
                &[(Citeproc, None), (NumberSections, Some("false"))],
            ),
            ("-Csfoo", &[(Citeproc, None), (Standalone, Some("foo"))]),
            ("-Csfjson", &[(Citeproc, None), (Standalone, Some("fjson"))]),
            (
                "-CNsfalse",
                &[(Citeproc, None), (NumberSections, Some("sfalse"))],
            ),
            ("-sFALSE", &[(Standalone, Some("FALSE"))]),
            (
                "-sssx",
                &[
                    (Standalone, None),
                    (Standalone, None),
                    (Standalone, Some("x")),
                ],
            ),
            (
                "-NsFALSE",
                &[
                    (NumberSections, None),
                    (Standalone, None),
                    (Filter, Some("ALSE")),
                ],
            ),
            ("-sfjson", &[(Standalone, None), (From, Some("json"))]),
            (
                "-Nsfalse",
                &[
                    (NumberSections, None),
                    (Standalone, None),
                    (From, Some("alse")),
                ],
            ),
            (
                "-Nsifalse",
                &[
                    (NumberSections, None),
                    (Standalone, None),
                    (Incremental, None),
                    (From, Some("alse")),
                ],
            ),
            (
                "-NsCifalse",
                &[
                    (NumberSections, None),
                    (Standalone, None),
                    (Citeproc, None),
                    (Incremental, Some("false")),
                ],
            ),
            (
                "-NCsfalse",
                &[
                    (NumberSections, None),
                    (Citeproc, None),
                    (Standalone, Some("false")),
                ],
            ),
            (
                "-NiN",
                &[
                    (NumberSections, None),
                    (Incremental, None),
                    (NumberSections, None),
                ],
            ),
        ] {
            let parsed = parse(&args(&[cluster]));
            let values: Vec<_> = parsed
                .actions
                .iter()
                .map(|a| (a.opt, a.value.as_deref()))
                .collect();
            assert_eq!(values, expected, "{cluster}");
        }
    }

    #[test]
    fn long_options_accept_unique_prefixes_and_report_errors() {
        let parsed = parse(&args(&[
            "--fro",
            "json",
            "--to",
            "x",
            "--verbose=1",
            "--nosuch=2",
        ]));
        assert_eq!(parsed.actions.len(), 2);
        assert_eq!(
            parsed.errors,
            ["option `--verbose' doesn't allow an argument\n"]
        );
        assert_eq!(parsed.unknown, ["--nosuch"]);
        let parsed = parse(&args(&["--ver"]));
        assert_eq!(
            parsed.errors,
            [
                "option `--ver' is ambiguous; could be one of:\n      --verbose  \n  -v  --version  \n"
            ]
        );
        let parsed = parse(&args(&["-t", "--", "a", "--", "-x"]));
        assert_eq!(parsed.actions[0].value.as_deref(), Some("--"));
        assert_eq!(parsed.positional, ["a", "-x"]);
        let parsed = parse(&args(&["-f"]));
        assert_eq!(parsed.errors, ["option `-f' requires an argument FORMAT\n"]);
    }

    #[test]
    fn spellings_name_long_then_short_options() {
        assert_eq!(Opt::Toc.spellings(), "--toc/--table-of-contents");
        assert_eq!(Opt::Standalone.spellings(), "--standalone/-s");
    }
}

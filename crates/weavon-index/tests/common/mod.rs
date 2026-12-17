#![allow(
    dead_code,
    reason = "each test file and the benchmark use a different part of this module"
)]
#![allow(clippy::unwrap_used, reason = "a broken fixture stops the test")]

use std::collections::BTreeMap;

use weavon_core::shared::sha256;
use weavon_index::{
    Corpus, CorpusEntry, DocPath, DocumentText, FileStamp, IndexBuilder, IndexConfig, IndexError,
    Interrupt, SourceDocument,
};

#[derive(Debug, Clone)]
pub(crate) struct SplitMix64(u64);

impl SplitMix64 {
    pub(crate) fn new(seed: u64) -> Self {
        SplitMix64(seed)
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub(crate) fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    pub(crate) fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    pub(crate) fn zipf(&mut self, n: usize) -> usize {
        let u = (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64;
        ((n as f64).powf(u) as usize).saturating_sub(1).min(n - 1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MemFile {
    pub(crate) stamp: FileStamp,
    pub(crate) bytes: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct MemCorpus {
    pub(crate) files: BTreeMap<String, MemFile>,
    pub(crate) reads: usize,
    pub(crate) extracts: usize,
}

impl MemCorpus {
    pub(crate) fn from_texts(texts: &[(String, String)]) -> Self {
        let mut corpus = MemCorpus::default();
        for (path, text) in texts {
            corpus.put(path, text, 1);
        }
        corpus
    }

    pub(crate) fn put(&mut self, path: &str, text: &str, mtime_secs: i64) {
        let file = MemFile {
            stamp: FileStamp {
                mtime_secs,
                mtime_nanos: 0,
                size: text.len() as u64,
            },
            bytes: text.as_bytes().to_vec(),
        };
        self.files.insert(path.to_owned(), file);
    }

    pub(crate) fn reset_counts(&mut self) {
        self.reads = 0;
        self.extracts = 0;
    }
}

impl Corpus for MemCorpus {
    fn list(&mut self) -> Result<Vec<CorpusEntry>, IndexError> {
        self.files
            .iter()
            .map(|(path, file)| {
                Ok(CorpusEntry {
                    path: DocPath::new(path.as_str())?,
                    stamp: file.stamp,
                })
            })
            .collect()
    }

    fn read(&mut self, path: &DocPath, max_bytes: u64) -> Result<Vec<u8>, IndexError> {
        self.reads += 1;
        let file = self
            .files
            .get(path.as_str())
            .ok_or_else(|| IndexError::Source {
                path: path.to_string(),
                message: "no such file".to_owned(),
            })?;
        if file.bytes.len() as u64 > max_bytes {
            return Err(IndexError::LimitExceeded {
                limit: "max_document_bytes",
                value: file.bytes.len() as u64,
                max: max_bytes,
            });
        }
        Ok(file.bytes.clone())
    }

    fn extract(&mut self, path: &DocPath, bytes: &[u8]) -> Result<DocumentText, IndexError> {
        self.extracts += 1;
        let text = std::str::from_utf8(bytes).map_err(|_| IndexError::Source {
            path: path.to_string(),
            message: "not UTF-8".to_owned(),
        })?;
        Ok(extract_text(text))
    }
}

pub(crate) fn extract_text(text: &str) -> DocumentText {
    let (title, body) = text.split_once('\n').unwrap_or((text, ""));
    DocumentText::from_plain_text("text", title, body)
}

pub(crate) fn source_document(path: &str, text: &str) -> SourceDocument {
    SourceDocument {
        path: DocPath::new(path).unwrap(),
        stamp: FileStamp {
            mtime_secs: 1,
            mtime_nanos: 0,
            size: text.len() as u64,
        },
        content_hash: sha256(text.as_bytes()),
        text: extract_text(text),
    }
}

pub(crate) fn build_index(
    config: &IndexConfig,
    texts: &[(&str, &str)],
) -> weavon_index::CorpusIndex {
    let mut builder = IndexBuilder::new(config.clone());
    for (path, text) in texts {
        builder.insert(source_document(path, text)).unwrap();
    }
    builder.build(&Interrupt::none()).unwrap()
}

const COMMON: &[&str] = &[
    "the",
    "of",
    "and",
    "to",
    "in",
    "a",
    "is",
    "for",
    "on",
    "with",
    "as",
    "by",
    "that",
    "this",
    "be",
    "are",
    "or",
    "from",
    "at",
    "an",
    "which",
    "it",
    "not",
    "all",
    "any",
    "each",
    "may",
    "will",
    "can",
    "has",
    "have",
    "under",
    "agreement",
    "party",
    "parties",
    "services",
    "service",
    "data",
    "system",
    "systems",
    "payment",
    "notice",
    "term",
    "period",
    "information",
    "confidential",
    "obligations",
    "rights",
    "license",
    "software",
    "customer",
    "supplier",
    "provider",
    "company",
    "contract",
    "liability",
    "damages",
    "warranty",
    "fees",
    "invoice",
    "tax",
    "law",
    "court",
    "dispute",
    "arbitration",
    "termination",
    "breach",
    "remedy",
    "insurance",
    "security",
    "access",
    "network",
    "server",
    "storage",
    "backup",
    "recovery",
    "latency",
    "throughput",
    "request",
    "response",
    "client",
    "protocol",
    "encryption",
    "key",
    "certificate",
    "token",
    "session",
    "user",
    "account",
    "report",
    "audit",
    "review",
    "approval",
    "change",
    "release",
    "version",
    "deployment",
    "configuration",
    "monitoring",
    "incident",
    "support",
    "maintenance",
    "availability",
    "performance",
    "capacity",
    "quality",
    "delivery",
    "acceptance",
    "milestone",
    "schedule",
    "plan",
    "budget",
    "cost",
    "price",
    "discount",
    "credit",
    "loan",
    "interest",
    "rate",
    "principal",
    "borrower",
    "lender",
    "guarantee",
    "collateral",
    "default",
    "property",
    "intellectual",
    "patent",
    "copyright",
    "trademark",
    "source",
    "code",
    "document",
    "documents",
    "records",
    "personal",
    "privacy",
    "processing",
    "processor",
    "controller",
    "transfer",
    "region",
    "market",
    "product",
    "products",
    "research",
    "development",
    "engineering",
    "design",
    "testing",
    "training",
    "staff",
    "employee",
    "contractor",
    "subcontractor",
    "vendor",
    "partner",
    "affiliate",
    "subsidiary",
    "director",
    "officer",
    "board",
    "meeting",
    "vote",
    "resolution",
    "share",
    "shares",
    "capital",
    "equity",
    "revenue",
    "profit",
    "loss",
    "asset",
    "assets",
    "inventory",
    "shipment",
    "warehouse",
    "freight",
    "carrier",
    "customs",
    "import",
    "export",
    "license",
    "permit",
    "regulation",
    "compliance",
    "policy",
    "procedure",
    "standard",
    "risk",
    "control",
    "measure",
    "safeguard",
    "breach",
    "event",
    "force",
    "majeure",
    "governing",
    "jurisdiction",
    "venue",
    "assignment",
    "waiver",
    "severability",
    "entire",
    "amendment",
    "counterparts",
    "signature",
    "written",
    "reasonable",
    "material",
    "prior",
    "following",
    "within",
    "days",
    "months",
    "years",
    "annual",
    "monthly",
    "quarterly",
    "daily",
    "first",
    "second",
    "third",
    "final",
    "initial",
    "additional",
    "other",
    "such",
    "applicable",
    "relevant",
    "respective",
    "certain",
    "specific",
    "general",
    "public",
    "private",
    "internal",
    "external",
    "local",
    "global",
    "national",
    "federal",
    "state",
    "city",
    "county",
    "office",
    "building",
    "facility",
    "equipment",
    "hardware",
    "device",
    "devices",
    "sensor",
    "network",
    "cable",
    "power",
    "energy",
    "battery",
    "solar",
    "wind",
    "water",
    "gas",
    "oil",
    "fuel",
    "vehicle",
    "fleet",
    "route",
    "map",
    "location",
    "address",
    "phone",
    "email",
    "website",
    "portal",
    "platform",
    "application",
    "module",
    "interface",
    "database",
    "query",
    "index",
    "search",
    "ranking",
    "score",
    "result",
    "results",
    "cache",
    "memory",
    "disk",
    "file",
    "files",
    "folder",
    "path",
    "format",
    "parser",
    "reader",
    "writer",
    "converter",
];

const SYLLABLES: &[&str] = &[
    "ka", "lo", "mi", "ra", "ten", "vos", "dril", "pha", "qua", "zen", "bri", "cor", "dun", "fel",
    "gor", "hal", "jin", "kel", "mor", "nex", "pol", "rin", "sol", "tor", "ul", "vin", "wex",
    "yor", "zap", "ix",
];

const FIRMS: &[&str] = &[
    "Alder",
    "Brightwater",
    "Cobalt",
    "Dunmore",
    "Elmstead",
    "Fairhaven",
    "Granite",
    "Harlow",
    "Ironbridge",
    "Juniper",
    "Kestrel",
    "Larkspur",
    "Meridian",
    "Northgate",
    "Oakridge",
    "Pinecrest",
    "Quarry",
    "Redwood",
    "Silverline",
    "Thornbury",
    "Upland",
    "Vantage",
    "Westbrook",
    "Yarrow",
    "Zenith",
];

const FIRM_KINDS: &[&str] = &[
    "Logistics",
    "Fintech",
    "Health",
    "Robotics",
    "Energy",
    "Media",
    "Foods",
    "Labs",
];
const FIRM_SUFFIXES: &[&str] = &["Inc.", "Ltd.", "LLC", "GmbH", "Limited", "Corporation"];
const MONTHS: &[&str] = &[
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DEFINED: &[&str] = &[
    "Services",
    "Deliverables",
    "Confidential Information",
    "Effective Date",
    "Fees",
    "Term",
    "Territory",
    "Software",
    "Personal Data",
    "Intellectual Property Rights",
    "Change Request",
    "Service Levels",
];
const ANNEXES: &[&str] = &["Schedule", "Exhibit", "Annex", "Appendix"];

pub(crate) const ZH_WORDS: &[&str] = &[
    "合同",
    "甲方",
    "乙方",
    "付款",
    "违约",
    "责任",
    "保密",
    "信息",
    "知识产权",
    "争议",
    "解决",
    "仲裁",
    "法院",
    "生效",
    "日期",
    "终止",
    "条款",
    "服务",
    "费用",
    "发票",
    "交付",
    "验收",
    "质量",
    "保证",
    "期限",
    "通知",
    "地址",
    "双方",
    "签署",
    "本协议",
    "北京",
    "上海",
    "深圳",
    "有限公司",
    "技术",
    "软件",
    "数据",
    "安全",
    "系统",
    "平台",
    "用户",
    "管理",
    "研究",
    "开发",
    "市场",
    "销售",
    "产品",
    "价格",
    "人工智能",
    "云计算",
    "数据中心",
    "供应商",
    "客户",
    "员工",
    "培训",
    "风险",
    "控制",
    "审计",
    "报告",
    "预算",
];

pub(crate) const JA_WORDS: &[&str] = &[
    "契約",
    "当事者",
    "支払",
    "秘密",
    "情報",
    "知的財産権",
    "紛争",
    "解決",
    "東京",
    "大阪",
    "株式会社",
    "技術",
    "ソフトウェア",
    "データ",
    "安全",
    "システム",
    "利用者",
    "管理",
    "研究",
    "開発",
    "市場",
    "販売",
    "製品",
    "価格",
    "サービス",
    "期間",
    "通知",
    "署名",
    "責任",
    "保証",
];

pub(crate) fn vocabulary_word(rank: usize) -> String {
    if rank < COMMON.len() {
        return COMMON[rank].to_owned();
    }
    let mut n = rank - COMMON.len();
    let mut word = String::new();
    loop {
        word.push_str(SYLLABLES[n % SYLLABLES.len()]);
        n /= SYLLABLES.len();
        if n == 0 {
            break;
        }
    }
    word
}

pub(crate) const VOCABULARY: usize = 30_000;

fn sentence(rng: &mut SplitMix64, words: usize) -> String {
    let mut out = String::new();
    for index in 0..words {
        if index > 0 {
            out.push(' ');
        }
        out.push_str(&vocabulary_word(rng.zipf(VOCABULARY)));
    }
    let mut chars = out.chars();
    let first: String = chars
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default();
    format!("{first}{}.", chars.as_str())
}

fn paragraph(rng: &mut SplitMix64) -> String {
    let count = 2 + rng.below(4);
    (0..count)
        .map(|_| {
            let words = 8 + rng.below(12);
            sentence(rng, words)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn firm(rng: &mut SplitMix64) -> String {
    format!(
        "{} {} {}",
        rng.pick(FIRMS),
        rng.pick(FIRM_KINDS),
        rng.pick(FIRM_SUFFIXES)
    )
}

fn date(rng: &mut SplitMix64) -> String {
    format!(
        "{} {}, {}",
        rng.pick(MONTHS),
        1 + rng.below(28),
        2015 + rng.below(12)
    )
}

fn amount(rng: &mut SplitMix64) -> String {
    let value = 1_000 + rng.below(9_000_000);
    let grouped = value
        .to_string()
        .as_bytes()
        .rchunks(3)
        .rev()
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or_default())
        .collect::<Vec<_>>()
        .join(",");
    match rng.below(3) {
        0 => format!("${grouped}"),
        1 => format!("EUR {grouped}"),
        _ => format!("£{grouped}.00"),
    }
}

fn contract(rng: &mut SplitMix64, number: usize) -> String {
    let defined = *rng.pick(DEFINED);
    let annex = *rng.pick(ANNEXES);
    let letter = (b'A' + rng.below(6) as u8) as char;
    let mut text = format!(
        "Agreement {number} on {}\n\
         # Master Services Agreement\n\n\
         This Master Services Agreement (the \"Agreement\") is made on {} between {} (the \"Supplier\") and {} (the \"Customer\").\n\n\
         # 1. Definitions\n\n\
         \"{defined}\" means the {} described in {annex} {letter}. {}\n\n\
         # 2. Fees\n\n\
         The Customer shall pay {} within {} days of each invoice, as Section {}.{} states. {}\n\n",
        vocabulary_word(rng.zipf(VOCABULARY)),
        date(rng),
        firm(rng),
        firm(rng),
        vocabulary_word(rng.zipf(VOCABULARY)),
        paragraph(rng),
        amount(rng),
        15 + rng.below(76),
        2 + rng.below(9),
        1 + rng.below(9),
        paragraph(rng),
    );
    for section in 3..3 + rng.below(6) {
        text.push_str(&format!(
            "# {section}. {}\n\n{}\n\n",
            sentence(rng, 3),
            paragraph(rng)
        ));
    }
    text
}

fn note(rng: &mut SplitMix64, number: usize) -> String {
    let mut text = format!(
        "Technical note {number} on {} {}\n",
        vocabulary_word(rng.zipf(VOCABULARY)),
        vocabulary_word(rng.zipf(VOCABULARY))
    );
    for _ in 0..2 + rng.below(6) {
        if rng.below(3) == 0 {
            text.push_str(&format!("# {}\n\n", sentence(rng, 4)));
        }
        text.push_str(&paragraph(rng));
        text.push_str("\n\n");
    }
    text
}

fn cjk(rng: &mut SplitMix64, number: usize, words: &[&str], stop: &str) -> String {
    let mut text = format!("{number} {}{}\n", rng.pick(words), rng.pick(words));
    for _ in 0..2 + rng.below(4) {
        for _ in 0..3 + rng.below(5) {
            for _ in 0..4 + rng.below(8) {
                text.push_str(rng.pick::<&str>(words));
            }
            text.push_str(stop);
        }
        text.push_str("\n\n");
    }
    text
}

pub(crate) fn synthetic_corpus(count: usize, seed: u64) -> Vec<(String, String)> {
    let mut rng = SplitMix64::new(seed);
    (0..count)
        .map(|number| {
            let (folder, text) = match rng.below(10) {
                0..=3 => ("contracts", contract(&mut rng, number)),
                4..=7 => ("notes", note(&mut rng, number)),
                8 => ("zh", cjk(&mut rng, number, ZH_WORDS, "。")),
                _ => ("ja", cjk(&mut rng, number, JA_WORDS, "。")),
            };
            (format!("{folder}/{number:05}.txt"), text)
        })
        .collect()
}

pub(crate) fn cjk_dictionary() -> String {
    ZH_WORDS
        .iter()
        .chain(JA_WORDS)
        .enumerate()
        .map(|(rank, word)| format!("{word} {}\n", 1000 - rank))
        .collect()
}

pub(crate) const FOLD_DOCUMENTS: &[(&str, &str)] = &[
    (
        "fold/strasse.txt",
        "ＳＴＲＡßＥ survey\n\nThe ﬁle of the Straße project lists naïve Café owners.\n",
    ),
    (
        "fold/istanbul.txt",
        "İSTANBUL ports\n\nShips from İzmir and ÅLESUND share the ÉCOLE quay.\n",
    ),
    (
        "fold/greek.txt",
        "ΣΟΦΙΑ notes\n\nΟδυσσεύς met Σοφία at the ΑΓΟΡΆ in ﬂoral season.\n",
    ),
    (
        "fold/mixed.txt",
        "Ｗｅａｖｏｎ ledger\n\nThe ledger of ＷＥＡＶＯＮ and Weavon matches 合同期限 and 契約期間.\n",
    ),
    (
        "fold/numbers.txt",
        "Unit ２０２４ plan\n\nThe ２０２４ plan and the 2024 budget share Ⅻ steps.\n",
    ),
];

pub(crate) fn vault_corpus() -> Vec<(String, String)> {
    let mut texts = synthetic_corpus(995, 0x7A_0017);
    texts.extend(
        FOLD_DOCUMENTS
            .iter()
            .map(|(path, text)| ((*path).to_owned(), (*text).to_owned())),
    );
    texts
}

fn is_cjk_char(c: char) -> bool {
    matches!(u32::from(c), 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7FF)
}

pub(crate) fn vault_queries(
    texts: &[(String, String)],
    count: usize,
    seed: u64,
) -> Vec<(String, Vec<String>)> {
    let mut rng = SplitMix64::new(seed);
    let folded: Vec<String> = texts
        .iter()
        .map(|(_, text)| weavon_index::fold(text))
        .collect();
    let words: Vec<std::collections::HashSet<&str>> = folded
        .iter()
        .map(|text| {
            text.split(|c: char| !c.is_alphanumeric() || is_cjk_char(c))
                .filter(|word| !word.is_empty())
                .collect()
        })
        .collect();
    let fold_start = texts.len() - FOLD_DOCUMENTS.len();
    let mut out = Vec::new();
    while out.len() < count {
        let kind = out.len() % 10;
        let document = match kind {
            9 => fold_start + rng.below(FOLD_DOCUMENTS.len()),
            7 | 8 => {
                let cjk: Vec<usize> = (0..fold_start)
                    .filter(|&index| {
                        texts[index].0.starts_with("zh/") || texts[index].0.starts_with("ja/")
                    })
                    .collect();
                *rng.pick(&cjk)
            }
            _ => rng.below(fold_start),
        };
        let text = &texts[document].1;
        let query = if kind == 7 || kind == 8 {
            let chars: Vec<char> = text.chars().collect();
            let pairs: Vec<String> = chars
                .windows(2)
                .filter(|pair| pair.iter().all(|&c| is_cjk_char(c)))
                .map(|pair| pair.iter().collect())
                .collect();
            if pairs.is_empty() {
                continue;
            }
            rng.pick(&pairs).clone()
        } else {
            let candidates: Vec<&str> = text
                .split_whitespace()
                .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
                .filter(|word| {
                    !word.is_empty() && word.chars().all(|c| c.is_alphanumeric() && !is_cjk_char(c))
                })
                .collect();
            if candidates.is_empty() {
                continue;
            }
            (*rng.pick(&candidates)).to_owned()
        };
        let key = weavon_index::fold(&query);
        let mut paths: Vec<String> = (0..texts.len())
            .filter(|&index| {
                if kind == 7 || kind == 8 {
                    folded[index].contains(&key)
                } else {
                    words[index].contains(key.as_str())
                }
            })
            .map(|index| texts[index].0.clone())
            .collect();
        paths.sort();
        out.push((query, paths));
    }
    out
}

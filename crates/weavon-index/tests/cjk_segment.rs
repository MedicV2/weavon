//! A word list gives fewer false hits than bigrams for CJK queries, and
//! both segmenters find every relevant document.
//!
//! Each query is a word of three or more characters. Each relevant document
//! holds the word. Each distractor holds every character pair of the word
//! but not the word, so a bigram query matches it and a word query does not.

#![allow(clippy::unwrap_used, reason = "a failed step stops the test")]

mod common;

use std::collections::BTreeSet;
use std::sync::Arc;

use common::build_index;
use weavon_index::{
    BigramSegmenter, CorpusIndex, DictCjkSegmenter, IndexConfig, IndexLimits, Interrupt, Query,
};

const WORDS: &str = "\
# A word list of the test, with frequencies.
北京 100
大学 90
北京大学 50
东京 60
东京大学 30
师范 20
知识 70
共识 40
产生 60
产权 50
知识产权 45
人工 50
智能 60
人工智能 55
手工 30
智慧 30
有限 40
责任 80
公司 90
有限公司 60
有限责任公司 30
主任 40
公布 30
数据 90
中心 80
数据中心 40
根据 70
知的 30
財産 40
知的財産権 30
不動産 30
権利 50
";

struct Case {
    query: &'static str,
    relevant: [&'static str; 3],
    distractors: [&'static str; 2],
}

const CASES: [Case; 6] = [
    Case {
        query: "北京大学",
        relevant: [
            "北京大学的研究生在图书馆学习。",
            "我在北京大学工作了十年。",
            "这份合同由北京大学签署。",
        ],
        distractors: [
            "他从北京出发，去东京大学访问。",
            "东京大学和北京师范大学合作。",
        ],
    },
    Case {
        query: "知识产权",
        relevant: [
            "双方应当保护知识产权。",
            "知识产权归甲方所有。",
            "本条款适用于全部知识产权。",
        ],
        distractors: [
            "知识共识产生了新的产权制度。",
            "共识产生于知识交流，产权清晰。",
        ],
    },
    Case {
        query: "人工智能",
        relevant: [
            "人工智能改变了软件开发。",
            "公司投资人工智能研究。",
            "人工智能系统需要数据。",
        ],
        distractors: [
            "人工成本和手工智慧以及智能设备。",
            "智能手表靠手工智慧和人工组装。",
        ],
    },
    Case {
        query: "有限责任公司",
        relevant: [
            "甲方是一家有限责任公司。",
            "乙方为深圳某有限责任公司。",
            "本有限责任公司的注册资本已缴足。",
        ],
        distractors: [
            "责任有限，限责条款由主任公布给公司。",
            "公司主任公布了有限的限责方案和责任。",
        ],
    },
    Case {
        query: "数据中心",
        relevant: [
            "新的数据中心位于上海。",
            "数据中心的电力供应很稳定。",
            "我们租用了两个数据中心。",
        ],
        distractors: [
            "我们根据中心的数据进行分析。",
            "根据中心规定，数据必须加密。",
        ],
    },
    Case {
        query: "知的財産権",
        relevant: [
            "知的財産権は甲に帰属する。",
            "当事者は知的財産権を尊重する。",
            "この契約は知的財産権を定める。",
        ],
        distractors: [
            "知的財産の話と不動産権利の話。",
            "不動産権利と知的財産の管理。",
        ],
    },
];

const FILLER: [&str; 6] = [
    "甲方应当按时付款。",
    "乙方负责交付和验收。",
    "双方签署本协议后生效。",
    "上海的市场价格上涨。",
    "契約の期間は一年である。",
    "サービスの品質を保証する。",
];

fn corpus() -> Vec<(String, String)> {
    let mut texts = Vec::new();
    for (number, case) in CASES.iter().enumerate() {
        for (n, text) in case.relevant.iter().enumerate() {
            texts.push((format!("r{number}-{n}.txt"), format!("文档\n{text}")));
        }
        for (n, text) in case.distractors.iter().enumerate() {
            texts.push((format!("d{number}-{n}.txt"), format!("文档\n{text}")));
        }
    }
    for (n, text) in FILLER.iter().enumerate() {
        texts.push((format!("f{n}.txt"), format!("文档\n{text}")));
    }
    texts
}

fn index(config: &IndexConfig) -> CorpusIndex {
    let texts = corpus();
    let pairs: Vec<(&str, &str)> = texts
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    build_index(config, &pairs)
}

#[derive(Debug, PartialEq, Eq)]
struct Judged {
    relevant: usize,
    distractors: usize,
}

fn judge(index: &CorpusIndex) -> Vec<Judged> {
    CASES
        .iter()
        .enumerate()
        .map(|(number, case)| {
            let hits = index
                .search(&Query::new(case.query), &Interrupt::none())
                .unwrap();
            let found: BTreeSet<&str> = hits.iter().map(|hit| hit.path).collect();
            let relevant = found
                .iter()
                .filter(|path| path.starts_with(&format!("r{number}-")))
                .count();
            Judged {
                relevant,
                distractors: found.len() - relevant,
            }
        })
        .collect()
}

#[test]
fn the_cases_hold_what_they_claim() {
    for case in &CASES {
        assert!(case.relevant.iter().all(|text| text.contains(case.query)));
        for text in case.distractors {
            assert!(!text.contains(case.query), "{text}");
            let chars: Vec<char> = case.query.chars().collect();
            for pair in chars.windows(2) {
                let pair: String = pair.iter().collect();
                assert!(text.contains(&pair), "{text} lacks {pair}");
            }
        }
    }
}

#[test]
fn a_word_list_finds_each_relevant_document_and_no_distractor() {
    let dict = DictCjkSegmenter::from_utf8(WORDS.as_bytes()).unwrap();
    let words = judge(&index(&IndexConfig::new(Arc::new(dict))));
    let bigrams = judge(&index(&IndexConfig::new(Arc::new(BigramSegmenter))));
    for (case, (word, bigram)) in CASES.iter().zip(words.iter().zip(&bigrams)) {
        let expected = |distractors| Judged {
            relevant: 3,
            distractors,
        };
        assert_eq!(*word, expected(0), "word list, {}", case.query);
        assert_eq!(*bigram, expected(2), "bigrams, {}", case.query);
    }
    let precision = |judged: &[Judged]| {
        let relevant: usize = judged.iter().map(|case| case.relevant).sum();
        let all: usize = judged
            .iter()
            .map(|case| case.relevant + case.distractors)
            .sum();
        relevant as f64 / all as f64
    };
    assert_eq!(precision(&words), 1.0);
    assert_eq!(precision(&bigrams), 18.0 / 30.0);
}

#[test]
fn a_query_word_outside_the_list_still_finds_its_documents() {
    let dict = DictCjkSegmenter::from_utf8(WORDS.as_bytes()).unwrap();
    let texts = [
        ("a.txt", "人名\n王小明在北京大学学习。"),
        ("b.txt", "人名\n王小红在上海。"),
    ];
    for config in [IndexConfig::new(Arc::new(dict)), IndexConfig::default()] {
        let index = build_index(&config, &texts);
        for query in ["王小明", "王小明 北京大学", "小明"] {
            let hits = index
                .search(&Query::new(query), &Interrupt::none())
                .unwrap();
            let paths: Vec<&str> = hits.iter().map(|hit| hit.path).collect();
            assert_eq!(paths, ["a.txt"], "{query}");
        }
    }
}

#[test]
fn a_word_list_with_no_words_is_empty() {
    let dict = DictCjkSegmenter::from_utf8(b"# only a comment\n\nabc 5\n").unwrap();
    assert!(dict.is_empty());
    assert_eq!(dict.len(), 0);
}

#[test]
fn a_query_word_longer_than_the_token_limit_still_finds_its_documents() {
    let long = "北".repeat(22);
    let dict = DictCjkSegmenter::from_utf8(format!("{long} 5\n").as_bytes()).unwrap();
    let text = format!("长词\n他写了{long}。");
    let texts = [("a.txt", text.as_str()), ("b.txt", "短词\n北京。")];
    let narrow = IndexConfig {
        limits: IndexLimits {
            max_token_bytes: 4,
            ..IndexLimits::default()
        },
        ..IndexConfig::default()
    };
    for (config, query) in [
        (IndexConfig::new(Arc::new(dict)), long.as_str()),
        (narrow, "他写"),
    ] {
        let index = build_index(&config, &texts);
        let hits = index
            .search(&Query::new(query), &Interrupt::none())
            .unwrap();
        let paths: Vec<&str> = hits.iter().map(|hit| hit.path).collect();
        assert_eq!(paths, ["a.txt"], "{query}");
    }
}

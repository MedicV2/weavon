//! Regression cases of the clean-room languages: inputs written for the
//! black-box runs, with the tokens of the oracle (<!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->). Each case
//! is the name, the classes, the inline flag, the code and the token dump:
//! one `class<TAB>text` line for each token (`--` for `Normal`, a tab as
//! `\t`, a backslash as `\\`), and an empty line after each source line.
//! `tools/oracle-tokens.py` compares each case with the oracle.

#[path = "clean_languages/unit_a_1.rs"]
mod unit_a_1;
#[path = "clean_languages/unit_a_2.rs"]
mod unit_a_2;
#[path = "clean_languages/unit_a_3.rs"]
mod unit_a_3;
#[path = "clean_languages/unit_a_4.rs"]
mod unit_a_4;
#[path = "clean_languages/unit_a_5.rs"]
mod unit_a_5;
#[path = "clean_languages/unit_bash_1.rs"]
mod unit_bash_1;
#[path = "clean_languages/unit_bash_2.rs"]
mod unit_bash_2;
#[path = "clean_languages/unit_bash_3.rs"]
mod unit_bash_3;
#[path = "clean_languages/unit_bash_4.rs"]
mod unit_bash_4;
#[path = "clean_languages/unit_bash_5.rs"]
mod unit_bash_5;
#[path = "clean_languages/unit_bash_6.rs"]
mod unit_bash_6;
#[path = "clean_languages/unit_bash_7.rs"]
mod unit_bash_7;
#[path = "clean_languages/unit_bash_8.rs"]
mod unit_bash_8;
#[path = "clean_languages/unit_c_1.rs"]
mod unit_c_1;
#[path = "clean_languages/unit_c_2.rs"]
mod unit_c_2;
#[path = "clean_languages/unit_d_1.rs"]
mod unit_d_1;
#[path = "clean_languages/unit_d_2.rs"]
mod unit_d_2;
#[path = "clean_languages/unit_e.rs"]
mod unit_e;
#[path = "clean_languages/unit_fg_1.rs"]
mod unit_fg_1;
#[path = "clean_languages/unit_fg_2.rs"]
mod unit_fg_2;

use weavon_highlight::{Registry, SourceLine, TokenType};

type Case = (&'static str, &'static str, bool, &'static str, &'static str);

/// The token dump of highlighted lines. The writers merge neighbouring
/// `Normal` text, so the dump does too.
fn dump(lines: Option<Vec<SourceLine>>, inline: bool) -> String {
    let Some(lines) = lines else {
        return "NOT-HIGHLIGHTED\n".to_string();
    };
    let lines: Vec<SourceLine> = if inline {
        let mut one = Vec::new();
        for (i, line) in lines.into_iter().enumerate() {
            if i > 0 {
                one.push((TokenType::Normal, "\n".to_string()));
            }
            one.extend(line);
        }
        vec![one]
    } else {
        lines
    };
    let mut out = String::new();
    for line in lines {
        let mut tokens: Vec<(&str, String)> = Vec::new();
        for (t, text) in line {
            let class = match t.html_class() {
                "" => "--",
                class => class,
            };
            match tokens.last_mut() {
                _ if class == "--" && text.is_empty() => {}
                Some(last) if class == "--" && last.0 == "--" => last.1.push_str(&text),
                _ => tokens.push((class, text)),
            }
        }
        for (class, text) in tokens {
            let text = text.replace('\\', "\\\\").replace('\t', "\\t");
            out.push_str(&format!("{class}\t{text}\n"));
        }
        out.push('\n');
    }
    out
}

enum Comparison {
    Exact,
    IgnoreTrailingSpace,
}

fn assert_cases(tables: &[&[Case]], comparison: Comparison) {
    let registry = Registry::embedded();
    let mut failed = Vec::new();
    for (name, classes, inline, code, expected) in tables.iter().copied().flatten() {
        let classes: Vec<String> = classes.split(',').map(str::to_string).collect();
        let lines = registry
            .highlight_classes(&classes, code, 128)
            .and_then(Result::ok)
            .map(|c| c.lines);
        let got = dump(lines, *inline);
        let same = match comparison {
            Comparison::Exact => got == *expected,
            Comparison::IgnoreTrailingSpace => got.trim_end() == expected.trim_end(),
        };
        if !same {
            failed.push(format!("{name}:\n{got}"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn clean_languages_give_the_tokens_of_the_oracle() {
    assert_cases(
        &[
            unit_a_1::CASES,
            unit_a_2::CASES,
            unit_a_3::CASES,
            unit_a_4::CASES,
            unit_a_5::CASES,
        ],
        Comparison::IgnoreTrailingSpace,
    );
}

#[test]
fn unit_c_gives_the_tokens_of_the_oracle() {
    assert_cases(
        &[unit_c_1::CASES, unit_c_2::CASES],
        Comparison::IgnoreTrailingSpace,
    );
}

#[test]
fn unit_d_gives_the_tokens_of_the_oracle() {
    assert_cases(
        &[unit_d_1::CASES, unit_d_2::CASES],
        Comparison::IgnoreTrailingSpace,
    );
}

#[test]
fn unit_e_gives_the_exact_tokens_of_the_oracle() {
    assert_cases(&[unit_e::CASES], Comparison::Exact);
}

#[test]
fn unit_fg_gives_the_tokens_of_the_oracle() {
    assert_cases(
        &[unit_fg_1::CASES, unit_fg_2::CASES],
        Comparison::IgnoreTrailingSpace,
    );
}

#[test]
fn bash_gives_the_exact_tokens_of_the_oracle() {
    assert_cases(
        &[
            unit_bash_1::CASES,
            unit_bash_2::CASES,
            unit_bash_3::CASES,
            unit_bash_4::CASES,
            unit_bash_5::CASES,
            unit_bash_6::CASES,
            unit_bash_7::CASES,
            unit_bash_8::CASES,
        ],
        Comparison::Exact,
    );
}

#[test]
fn oversized_dynamic_delimiters_return_a_highlight_error() {
    let registry = Registry::embedded();
    let tag = "x".repeat(128 * 1024);
    let equals = "=".repeat(128 * 1024);
    for (language, code) in [
        ("lua", format!("local s = [{equals}[\nbody\n]{equals}]")),
        ("sqlpostgresql", format!("SELECT ${tag}$\nbody\n${tag}$;")),
        ("php", format!("<?php $x = <<<{tag}\nbody\n{tag};")),
        ("perl", format!("my $x = <<{tag};\nbody\n{tag}")),
    ] {
        let start = std::time::Instant::now();
        let result = registry.highlight_classes(&[language.to_string()], &code, 128);
        assert!(
            matches!(result, Some(Err(ref err)) if err.starts_with("Dynamic regular expression exceeds its budget")),
            "{language} did not reject its oversized delimiter"
        );
        eprintln!(
            "{language} rejected its 128 KiB delimiter in {:?}",
            start.elapsed()
        );
    }
}

#[test]
fn perl_transliteration_skips_escapes_and_reaches_later_tokens() -> Result<(), String> {
    let registry = Registry::embedded();
    let classes = ["perl".to_string()];
    for (search, replacement) in [(r"a\/b", r"c\/d"), (r"a\\", "b"), ("a", "b")] {
        let spans = format!("tr/{search}/{replacement}/");
        let code = format!("{spans}; print 1;");
        let output = registry
            .highlight_classes(&classes, &code, 128)
            .ok_or("Perl syntax is missing")??;
        assert_eq!(output.lines[0][0], (TokenType::Other, spans));
        assert!(output.lines[0].contains(&(TokenType::Function, "print".to_string())));
    }
    let search = r"a\/".repeat(16 * 1024);
    let code = format!("tr/{search}/b/; print 1;");
    let output = registry
        .highlight_classes(&classes, &code, 128)
        .ok_or("Perl syntax is missing")??;
    assert!(output.lines[0].contains(&(TokenType::Function, "print".to_string())));
    Ok(())
}

/// A developer aid for new cases: prints the token dump of each input of
/// the JSON file in `WEAVON_PROBE_INPUT` (a list of `[classes, code]`).
/// Run it with `cargo test -p weavon-highlight --test clean_languages --
/// --ignored --nocapture probe_inputs`.
#[test]
#[ignore = "a developer aid that needs WEAVON_PROBE_INPUT"]
fn probe_inputs() {
    let Ok(path) = std::env::var("WEAVON_PROBE_INPUT") else {
        return;
    };
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let inputs: Vec<(String, String)> = serde_json::from_str(&text).unwrap_or_default();
    let registry = Registry::embedded();
    let dumps: Vec<String> = inputs
        .iter()
        .map(|(classes, code)| {
            let classes: Vec<String> = classes.split(',').map(str::to_string).collect();
            let lines = registry
                .highlight_classes(&classes, code, 128)
                .and_then(Result::ok)
                .map(|c| c.lines);
            dump(lines, false)
        })
        .collect();
    println!(
        "PROBE-OUTPUT {}",
        serde_json::to_string(&dumps).unwrap_or_default()
    );
}

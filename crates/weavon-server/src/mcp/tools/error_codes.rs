use std::collections::BTreeSet;

use serde_json::Value;
use weavon::error::PANDOC_EXIT_CODES;
use weavon::{ByteSpan, Diagnostic, SourceMap, render_json};
use weavon_data::cold;

use super::{ErrorRecord, ProtocolVersion, ToolError, failure};

const NATIVE: &[&str] = &[
    "E_ADDRESS",
    "E_ADDRESS_STALE",
    "E_AMBIGUOUS",
    "E_BUSY",
    "E_CANCELLED",
    "E_CHECK",
    "E_INPUT",
    "E_INTERNAL",
    "E_LIMIT",
    "E_NO_MATCH",
    "E_OCR_PACK_MISSING",
    "E_OUTPUT",
    "E_PARTIAL",
    "E_PASSWORD",
    "E_PERMISSION",
    "E_SANDBOX",
    "E_TIMEOUT",
    "E_TOOL_MISSING",
    "E_USAGE",
];

fn codes() -> BTreeSet<&'static str> {
    PANDOC_EXIT_CODES
        .iter()
        .map(|&(code, _)| code)
        .chain(NATIVE.iter().copied())
        .collect()
}

#[test]
fn error_codes_match_stderr_command_output_and_tool_failures() -> serde_json::Result<()> {
    let mut sources = SourceMap::new();
    let file = sources.add_file("doc.md", "text");
    let registered = codes();
    assert_eq!(registered.len(), PANDOC_EXIT_CODES.len() + NATIVE.len());
    for code in registered {
        for address in [None, Some("doc.md")] {
            let message = "Cannot read \"item\".\nTry another file.";
            let record = ErrorRecord::new(code, message, address);
            let stderr: Value = serde_json::from_str(&record.json())?;
            assert_eq!(stderr["schema_version"], 1);
            assert_eq!(stderr["code"], code);
            assert_eq!(stderr["message"], message);
            assert_eq!(stderr["address"], serde_json::json!(address));
            if NATIVE.contains(&code) && !matches!(code, "E_INTERNAL" | "E_BUSY")
                || matches!(code, "E_FORMAT" | "E_PARSE")
            {
                assert!(
                    stderr["fix"].as_str().is_some_and(|s| !s.is_empty()),
                    "{code}"
                );
            }
            let mut diagnostic = Diagnostic::error(code, message);
            if address.is_some() {
                diagnostic = diagnostic.with_span(ByteSpan::new(file, 0, 1));
            }
            let command: Value = serde_json::from_str(&render_json(&[diagnostic], &sources))?;
            let mut error = ToolError::new(code, message);
            error.address = address.map(str::to_owned);
            let mcp: Value = serde_json::from_str(&failure(error, ProtocolVersion::V2025_06_18))?;
            assert_eq!(mcp["isError"], true);
            for result in [&command[0], &mcp["structuredContent"]["diagnostics"][0]] {
                for key in ["schema_version", "code", "message", "address", "fix"] {
                    assert!(result.get(key).is_some(), "{result}");
                    assert_eq!(result[key], stderr[key], "{code} {key}");
                }
            }
        }
    }
    Ok(())
}

#[test]
fn error_codes_cover_each_registered_name() {
    let registered = codes();
    for line in cold::get(cold::ERROR_FIXES).lines() {
        assert!(
            line.split_once('\t')
                .is_some_and(|(code, fix)| registered.contains(code) && !fix.is_empty()),
            "{line}"
        );
    }
    for source in [
        include_str!("../../../../weavon-core/src/error.rs"),
        include_str!("../../../../weavon-core/src/error/record.rs"),
        include_str!("../../../../weavon-cli/src/report.rs"),
        include_str!("../../../../weavon-cli/src/memory.rs"),
        include_str!("../tools.rs"),
        include_str!("../child.rs"),
        include_str!("../edit.rs"),
        include_str!("../document.rs"),
        include_str!("../handlers.rs"),
        include_str!("../../mcp.rs"),
    ] {
        let implementation = source.split("#[cfg(test)]").next().unwrap_or_default();
        for code in implementation.split('"').filter(|s| s.starts_with("E_")) {
            assert!(registered.contains(code), "Unregistered code {code}");
        }
    }
}

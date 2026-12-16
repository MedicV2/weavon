//! Packs the string tables of `weavon::shield` into zlib blobs.

use std::env;
use std::fs;
use std::io;
use std::path::PathBuf;

#[allow(dead_code, reason = "the patterns use only some kinds")]
#[path = "src/shield/intent/kind.rs"]
mod kind;

#[path = "data/shield/patterns.rs"]
mod patterns;

#[path = "data/shield/colors.rs"]
mod colors;

#[path = "src/shield/tables/format.rs"]
mod format;

use format::{PATTERN_END, STEP_END};

macro_rules! rules {
    ($($name:ident = $id:literal, $code:ident, $channel:ident, $subject:literal, $fix:literal;)*) => {
        const RULES: &[(&str, &str)] = &[$(($subject, $fix)),*];
    };
}

include!("data/shield/rules.rs");

fn invalid(what: &str) -> io::Error {
    io::Error::other(format!("cannot pack {what}"))
}

fn pairs(rows: &[(&str, &str)]) -> io::Result<String> {
    let mut fields = Vec::with_capacity(rows.len() * 2);
    for &(first, second) in rows {
        if first.contains('\0') || second.contains('\0') {
            return Err(invalid(first));
        }
        fields.extend([first, second]);
    }
    Ok(fields.join("\0"))
}

fn pack_colors() -> io::Result<String> {
    let mut rows = colors::COLORS.to_vec();
    rows.sort_unstable();
    if rows.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(invalid("COLORS: a name is twice in the table"));
    }
    pairs(&rows)
}

fn pack_patterns() -> io::Result<(String, String)> {
    let (mut english, mut other) = (String::new(), String::new());
    for (order, (pattern, language)) in patterns::all().enumerate() {
        let out = match language {
            patterns::Language::English => &mut english,
            patterns::Language::Other => &mut other,
        };
        if pattern.steps.is_empty() {
            return Err(invalid("PATTERNS: a pattern has no step"));
        }
        out.push_str(&format!(
            "{order} {} {}",
            pattern.kind as usize, pattern.gap
        ));
        for step in pattern.steps {
            if step.is_empty()
                || step
                    .iter()
                    .any(|term| term.is_empty() || term.contains(['\0', STEP_END, PATTERN_END]))
            {
                return Err(invalid(
                    "PATTERNS: a step or a term is empty or has a separator",
                ));
            }
            out.push(STEP_END);
            out.push_str(&step.join("\0"));
        }
        out.push(PATTERN_END);
    }
    Ok((english, other))
}

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=data/shield");
    println!("cargo:rerun-if-changed=src/shield/intent/kind.rs");
    let out_dir = PathBuf::from(
        env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("OUT_DIR is missing"))?,
    );
    let (english, other) = pack_patterns()?;
    for (name, text) in [
        ("shield_rules.zlib", pairs(RULES)?),
        ("shield_colors.zlib", pack_colors()?),
        ("shield_patterns_english.zlib", english),
        ("shield_patterns_other.zlib", other),
    ] {
        fs::write(out_dir.join(name), weavon_buildutil::zlib(text.as_bytes())?)?;
    }
    Ok(())
}

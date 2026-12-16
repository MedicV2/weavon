//! End-to-end CLI tests for `weavon check`, `--sandbox`, `WEAVON_NO_SYSTEM_FONTS`,
//! and compat-mode missing-glyph diagnostics.

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, reason = "test fixtures")]

use std::fs;
use std::path::PathBuf;
use std::process::Command;

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "weavon-check-fallback-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("data")).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn weavon_check_reports_missing_glyph_with_char_script_and_font_in_sandbox_and_env() {
    let dir = TempDir::new("sandbox-env");
    let doc = dir.0.join("arabic.md");
    fs::write(&doc, "---\nlang: ar\n---\n\nمرحبا بالعالم\n").unwrap();

    // 1. `--sandbox`: no system font read, reports W_PDF_GLYPH_MISSING with char, script, font.
    let sb = Command::new(WEAVON)
        .args(["check", "--fail-on", "warning", "--sandbox", "--data-dir"])
        .arg(dir.0.join("data"))
        .arg(&doc)
        .output()
        .unwrap();
    let sb_out = String::from_utf8_lossy(&sb.stdout);
    assert_eq!(
        sb.status.code(),
        Some(1),
        "expected exit 1 on warning: {sb_out}"
    );
    assert!(sb_out.contains("W_PDF_GLYPH_MISSING"), "{sb_out}");
    assert!(sb_out.contains("Arabic"), "{sb_out}");
    assert!(sb_out.contains("U+0627"), "{sb_out}");
    assert!(sb_out.contains("missing font:"), "{sb_out}");
    let default = Command::new(WEAVON)
        .args(["check", "--sandbox", "--data-dir"])
        .arg(dir.0.join("data"))
        .arg(&doc)
        .output()
        .unwrap();
    assert_eq!(default.status.code(), Some(0), "{sb_out}");
    assert_eq!(default.stdout, sb.stdout);

    // 2. `WEAVON_NO_SYSTEM_FONTS=1`: reports the exact same warning.
    let env_run = Command::new(WEAVON)
        .args(["check", "--fail-on", "warning", "--data-dir"])
        .arg(dir.0.join("data"))
        .arg(&doc)
        .env("WEAVON_NO_SYSTEM_FONTS", "1")
        .output()
        .unwrap();
    let env_out = String::from_utf8_lossy(&env_run.stdout);
    assert!(
        !env_run.status.success(),
        "expected exit 1 on warning: {env_out}"
    );
    assert!(env_out.contains("W_PDF_GLYPH_MISSING"), "{env_out}");
    assert!(env_out.contains("Arabic"), "{env_out}");
    assert!(env_out.contains("U+0627"), "{env_out}");
    assert!(env_out.contains("missing font:"), "{env_out}");

    // 3. Clean ASCII document exits 0 with no output.
    let ascii = dir.0.join("ascii.md");
    fs::write(&ascii, "# Hello\n\nPlain Latin text.\n").unwrap();
    let ok_run = Command::new(WEAVON)
        .args(["check", "--fail-on", "warning", "--sandbox", "--data-dir"])
        .arg(dir.0.join("data"))
        .arg(&ascii)
        .output()
        .unwrap();
    assert!(
        ok_run.status.success(),
        "clean doc failed: {}",
        String::from_utf8_lossy(&ok_run.stdout)
    );
}

#[test]
fn missing_glyph_warning_is_never_silent_across_modes_and_audit() {
    let dir = TempDir::new("modes");
    let doc = dir.0.join("arabic.md");
    let out_pdf = dir.0.join("arabic.pdf");
    fs::write(&doc, "---\nlang: ar\n---\n\nمرحبا بالعالم\n").unwrap();

    // 1. Direct PDF conversion under `--sandbox`: warns on stderr with char, script, font.
    let sb = Command::new(WEAVON)
        .args(["--sandbox", "--data-dir"])
        .arg(dir.0.join("data"))
        .arg("-o")
        .arg(&out_pdf)
        .arg(&doc)
        .output()
        .unwrap();
    let sb_err = String::from_utf8_lossy(&sb.stderr);
    assert!(sb.status.success(), "{sb_err}");
    assert!(out_pdf.exists());
    assert!(sb_err.contains("W_PDF_GLYPH_MISSING"), "{sb_err}");
    assert!(sb_err.contains("Arabic"), "{sb_err}");
    assert!(sb_err.contains("U+0627"), "{sb_err}");
    assert!(sb_err.contains("missing font:"), "{sb_err}");

    // 2. `--diagnostics=json` with `WEAVON_NO_SYSTEM_FONTS=1`: emits structured warning.
    let json_run = Command::new(WEAVON)
        .args(["--diagnostics=json", "--data-dir"])
        .arg(dir.0.join("data"))
        .arg("-o")
        .arg(&out_pdf)
        .arg(&doc)
        .env("WEAVON_NO_SYSTEM_FONTS", "1")
        .output()
        .unwrap();
    let json_err = String::from_utf8_lossy(&json_run.stderr);
    assert!(json_run.status.success(), "{json_err}");
    assert!(json_err.contains("W_PDF_GLYPH_MISSING"), "{json_err}");
    assert!(json_err.contains("missing font:"), "{json_err}");

    // 3. `weavon audit --to pdf --sandbox`: includes missing glyph warning.
    let audit = Command::new(WEAVON)
        .args(["audit", "--to", "pdf", "--sandbox", "--fail-on", "never"])
        .arg(&doc)
        .output()
        .unwrap();
    let audit_out = String::from_utf8_lossy(&audit.stdout);
    assert!(audit.status.success(), "{audit_out}");
    assert!(audit_out.contains("W_PDF_GLYPH_MISSING"), "{audit_out}");
    assert!(audit_out.contains("missing font:"), "{audit_out}");
}

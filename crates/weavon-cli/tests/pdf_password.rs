//! The `--password` and `--password-env` options of encrypted PDF input.

#![allow(
    clippy::expect_used,
    reason = "a command that does not run stops the test"
)]

use std::process::{Command, Stdio};

mod eol;

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");
const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../weavon-pdf/tests/fixtures/encrypted/"
);
const SECRET: &str = "wrong-secret-42";

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn weavon(args: &[&str], env: &[(&str, &str)]) -> Run {
    let out = Command::new(WEAVON)
        .args(args)
        .current_dir(FIXTURES)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .output()
        .expect("run weavon");
    Run {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn convert(file: &str, options: &[&str], env: &[(&str, &str)]) -> Run {
    let mut args = vec!["--no-config", "-t", "plain", file];
    args.extend(options);
    weavon(&args, env)
}

fn assert_text(run: &Run, text: &str) {
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, eol::native(&format!("{text}\n")));
}

#[test]
fn no_option_opens_a_file_with_only_an_owner_password() {
    let run = convert("owner-only-rc4-128.pdf", &[], &[]);
    assert_text(&run, "Weavon opens the owner only file.");
}

#[test]
fn password_opens_a_file_with_a_user_password() {
    let run = convert("rc4-128.pdf", &["--password", "user128"], &[]);
    assert_text(&run, "Weavon reads the RC4 128 bit text.");
    let run = convert("rc4-40.pdf", &["--password=owner40"], &[]);
    assert_text(&run, "Weavon reads the RC4 40 bit text.");
}

#[test]
fn password_preserves_crlf_line_endings() {
    let run = convert("rc4-128.pdf", &["--password=user128", "--eol=crlf"], &[]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "Weavon reads the RC4 128 bit text.\r\n");
}

#[test]
fn password_env_reads_the_password_from_a_variable() {
    let env = [("WEAVON_TEST_PASSWORD", "user128")];
    let run = convert(
        "rc4-128.pdf",
        &["--password-env", "WEAVON_TEST_PASSWORD"],
        &env,
    );
    assert_text(&run, "Weavon reads the RC4 128 bit text.");
}

#[test]
fn password_env_takes_a_password_in_pdfdocencoding() {
    let env = [("WEAVON_TEST_PASSWORD", "€uro-pässwort")];
    let run = convert(
        "rc4-128-pdfdoc-password.pdf",
        &["--password-env", "WEAVON_TEST_PASSWORD"],
        &env,
    );
    assert_text(&run, "A PDFDocEncoding password opens this file.");
}

#[test]
fn password_opens_an_aes_256_file() {
    let run = convert("aes-256-r6.pdf", &["--password", "r6-owner"], &[]);
    assert_text(&run, "Weavon reads the AES-256 revision 6 text.");
    let env = [("WEAVON_TEST_PASSWORD", "r5-user")];
    let run = convert(
        "aes-256-r5.pdf",
        &["--password-env", "WEAVON_TEST_PASSWORD"],
        &env,
    );
    assert_text(&run, "Weavon reads the AES-256 revision 5 text.");
}

#[test]
fn password_env_takes_a_password_that_saslprep_normalizes() {
    let env = [(
        "WEAVON_TEST_PASSWORD",
        "\u{fb01}\u{a0}U\u{308}ni\u{308}code",
    )];
    let run = convert(
        "aes-256-r6-saslprep.pdf",
        &["--password-env", "WEAVON_TEST_PASSWORD"],
        &env,
    );
    assert_text(&run, "A SASLprep password opens this file.");
}

#[test]
fn a_missing_or_wrong_password_exits_64_and_does_not_show_the_password() {
    for file in ["aes-128.pdf", "aes-256-r6.pdf"] {
        let run = convert(file, &[], &[]);
        assert_eq!(run.code, 64, "{file}");
        assert_eq!(run.stdout, "");
        assert!(
            run.stderr
                .contains("the file is encrypted and needs a password"),
            "{}",
            run.stderr
        );
        let env = [("WEAVON_TEST_PASSWORD", SECRET)];
        for options in [
            &["--password", SECRET][..],
            &["--password-env=WEAVON_TEST_PASSWORD"],
        ] {
            let run = convert(file, options, &env);
            assert_eq!(run.code, 64, "{file} {options:?}");
            assert_eq!(run.stdout, "");
            assert!(
                run.stderr
                    .contains("the password does not open the encrypted file"),
                "{}",
                run.stderr
            );
            assert!(!run.stderr.contains(SECRET), "{}", run.stderr);
        }
    }
}

#[test]
fn perms_that_do_not_match_exit_64() {
    let run = convert(
        "aes-256-r6-bad-perms.pdf",
        &["--password", "perms-user"],
        &[],
    );
    assert_eq!(run.code, 64);
    assert_eq!(run.stdout, "");
    assert!(
        run.stderr
            .contains("the encryption dictionary of the file is not valid"),
        "{}",
        run.stderr
    );
}

#[test]
fn both_options_or_an_unset_variable_is_an_option_error() {
    let run = convert(
        "rc4-128.pdf",
        &["--password=user128", "--password-env=PATH"],
        &[],
    );
    assert_eq!(run.code, 6);
    assert_eq!(run.stderr, "Use --password or --password-env, not both.\n");
    let run = convert("rc4-128.pdf", &["--password-env=WEAVON_TEST_UNSET"], &[]);
    assert_eq!(run.code, 6);
    assert!(run.stderr.contains("'WEAVON_TEST_UNSET'"), "{}", run.stderr);
}

#[test]
fn compat_mode_refuses_the_password_options_as_pandoc_does() {
    for (option, shown) in [
        (&["--password", "user128"][..], "--password"),
        (&["--password=user128"], "--password"),
        (&["--password-env", "PATH"], "--password-env"),
    ] {
        let mut args = vec!["--compat=pandoc"];
        args.extend(option);
        args.extend(["rc4-128.pdf", "-t", "plain"]);
        let run = weavon(&args, &[]);
        assert_eq!(run.code, 6, "{option:?}");
        assert_eq!(run.stdout, "");
        assert_eq!(
            run.stderr,
            format!("Unknown option {shown}.\nTry pandoc --help for more information.\n")
        );
    }
}

#[test]
fn an_option_error_never_shows_the_password() {
    let compat_error = "Unknown option --password.\nTry pandoc --help for more information.\n";
    for (args, stderr) in [
        (
            &["--compat=pandoc", "--password", "--my-secret-pw"][..],
            compat_error,
        ),
        (
            &["--compat=pandoc", "--password", "-my-secret-pw"],
            compat_error,
        ),
        (
            &["--compat=pandoc", "--password", "--compat=my-secret-pw"],
            compat_error,
        ),
        (
            &["--compat=pandoc", "--password=my-secret-pw"],
            compat_error,
        ),
    ] {
        let run = weavon(&[args, &["rc4-128.pdf"]].concat(), &[]);
        assert_eq!(run.code, 6, "{args:?}");
        assert_eq!(run.stderr, stderr, "{args:?}");
    }
    for args in [
        &["--password", "--compat=my-secret-pw"][..],
        &["--nosuch", "--password", "--my-secret-pw"],
        &["--nosuch", "--password=--my-secret-pw"],
    ] {
        let run = weavon(&[args, &["rc4-128.pdf"]].concat(), &[]);
        assert_ne!(run.code, 0, "{args:?}");
        assert!(
            !run.stderr.contains("my-secret-pw"),
            "{args:?}: {}",
            run.stderr
        );
    }
}

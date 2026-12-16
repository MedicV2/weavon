//! Tests of CGI dispatch and response bytes.

#![cfg(all(feature = "server", unix))]

mod child_stdin;

use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

#[test]
fn cgi_program_names_serve_one_request() -> io::Result<()> {
    let body = br#"{"text":"A **test**."}"#;
    for name in ["pandoc-server.cgi", "weavon-server.cgi"] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_weavon"))
            .arg0(name)
            .env_clear()
            .env("REQUEST_METHOD", "POST")
            .env("PATH_INFO", "/")
            .env("CONTENT_TYPE", "application/json")
            .env("CONTENT_LENGTH", body.len().to_string())
            .env("HTTP_ACCEPT", "text/plain")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        if let Some(input) = child.stdin.take() {
            child_stdin::write(input, [body.as_slice(), b"ignored"].concat().as_slice());
        }
        let response = child.wait_with_output()?;
        assert!(response.status.success());
        assert_eq!(
            response.stdout,
            b"Status: 200 OK\nContent-Type: text/plain;charset=utf-8\n\n<p>A <strong>test</strong>.</p>"
        );
    }
    Ok(())
}

#[test]
fn cgi_invalid_content_length_reads_an_empty_body() -> io::Result<()> {
    for length in ["-1", "abc"] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_weavon"))
            .arg0("pandoc-server.cgi")
            .env_clear()
            .env("REQUEST_METHOD", "POST")
            .env("PATH_INFO", "/")
            .env("CONTENT_TYPE", "application/json")
            .env("CONTENT_LENGTH", length)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        if let Some(input) = child.stdin.take() {
            child_stdin::write(input, br#"{"text":"hi"}"#.as_slice());
        }
        let output = child.wait_with_output()?;
        assert!(output.status.success());
        assert_eq!(output.stdout, b"Status: 400 Bad Request\nContent-Type: text/html; charset=utf-8\n\nUnexpected end-of-input, expecting JSON value");
    }
    Ok(())
}

#[test]
fn cgi_version_argument_prints_the_version_banner() -> io::Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_weavon"))
        .arg0("pandoc-server.cgi")
        .arg("--version")
        .env_clear()
        .env("REQUEST_METHOD", "GET")
        .env("PATH_INFO", "/")
        .env("QUERY_STRING", "--version")
        .output()?;
    assert!(output.status.success());
    assert!(output.stdout.starts_with(b"pandoc 3.14\n"));
    Ok(())
}

#[test]
fn cgi_head_response_bytes() -> io::Result<()> {
    for (timeout, path, expected) in [
        (
            "2",
            "/%76ersion",
            "Status: 200 OK\nContent-Type: application/json;charset=utf-8\n\n",
        ),
        (
            "0",
            "/version",
            "Status: 503 Service Unavailable\nContent-Type: text/html; charset=utf-8\n\n",
        ),
        (
            "2",
            "/babelmark",
            "Status: 400 Bad Request\nContent-Type: text/html; charset=utf-8\n\nQuery parameter text is required",
        ),
    ] {
        let response = Command::new(env!("CARGO_BIN_EXE_weavon"))
            .arg0("pandoc-server.cgi")
            .env_clear()
            .env("REQUEST_METHOD", "HEAD")
            .env("PATH_INFO", path)
            .env("HTTP_ACCEPT", "application/json")
            .env("PANDOC_SERVER_TIMEOUT", timeout)
            .stdin(Stdio::null())
            .output()?;
        assert!(response.status.success());
        assert_eq!(response.stdout, expected.as_bytes());
    }
    Ok(())
}

/// Review Opus L7. A web server decodes `PATH_INFO` before the program
/// starts, and <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> `pandoc-server.cgi` decodes it once more. The
/// statuses are from the oracle. A malformed `CONTENT_LENGTH` reads no body,
/// so `GET /version` still succeeds.
#[test]
fn cgi_path_info_is_decoded_once_more() -> io::Result<()> {
    for (path, length, status) in [
        ("/version", "", "200 OK"),
        ("/version/", "", "200 OK"),
        ("/%76ersion", "", "200 OK"),
        ("/version", "abc", "200 OK"),
        ("/%2576ersion", "", "404 Not Found"),
        ("/version%2F", "", "404 Not Found"),
        ("/version//", "", "404 Not Found"),
    ] {
        let response = Command::new(env!("CARGO_BIN_EXE_weavon"))
            .arg0("pandoc-server.cgi")
            .env_clear()
            .env("REQUEST_METHOD", "GET")
            .env("PATH_INFO", path)
            .env("CONTENT_LENGTH", length)
            .stdin(Stdio::null())
            .output()?;
        assert!(response.status.success());
        let expected = format!("Status: {status}\n");
        assert!(
            response.stdout.starts_with(expected.as_bytes()),
            "{path}: {}",
            String::from_utf8_lossy(&response.stdout)
        );
    }
    Ok(())
}

#[test]
fn a_cgi_conversion_over_the_memory_limit_gets_413() -> io::Result<()> {
    let text = "*a* ".repeat(3_900_000);
    let body = format!(r#"{{"text":"{text}","to":"html"}}"#);
    let mut child = Command::new(env!("CARGO_BIN_EXE_weavon"))
        .arg0("pandoc-server.cgi")
        .env_clear()
        .env("REQUEST_METHOD", "POST")
        .env("PATH_INFO", "/")
        .env("CONTENT_TYPE", "application/json")
        .env("CONTENT_LENGTH", body.len().to_string())
        .env("HTTP_ACCEPT", "text/plain")
        .env("PANDOC_SERVER_TIMEOUT", "600")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let input = child.stdin.take().expect("stdin is piped");
    let writer = std::thread::spawn(move || child_stdin::write(input, body.as_bytes()));
    let response = child.wait_with_output()?;
    writer.join().expect("the writer ends");
    assert!(response.status.success());
    assert_eq!(
        String::from_utf8_lossy(&response.stdout),
        "Status: 413 Content Too Large\nContent-Type: text/plain; charset=utf-8\n\nThe conversion needs more than 512 MiB of memory."
    );
    Ok(())
}

#[test]
fn a_cgi_body_that_stops_before_its_length_gets_503_at_the_time_limit() -> io::Result<()> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_weavon"))
        .arg0("pandoc-server.cgi")
        .env_clear()
        .env("REQUEST_METHOD", "POST")
        .env("PATH_INFO", "/")
        .env("CONTENT_TYPE", "application/json")
        .env("CONTENT_LENGTH", "1000")
        .env("PANDOC_SERVER_TIMEOUT", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take();
    if let Some(input) = input.as_mut() {
        child_stdin::write(input, br#"{"text":"hi","#.as_slice());
    }
    let started = std::time::Instant::now();
    while child.try_wait()?.is_none() && started.elapsed().as_secs() < 5 {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let still_running = child.try_wait()?.is_none();
    drop(input);
    let output = child.wait_with_output()?;
    assert!(
        !still_running,
        "the CGI process waited for the body after the time limit"
    );
    assert_eq!(
        output.stdout,
        b"Status: 503 Service Unavailable\nContent-Type: text/html; charset=utf-8\n\n"
    );
    Ok(())
}

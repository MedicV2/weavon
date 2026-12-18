use super::*;
use std::fs;
use weavon_server::{ServerCliAction, parse_native_server_args, parse_server_args};

fn get(server: &ServerHandle, path: &str) -> Reply {
    request(
        server,
        format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    )
}

#[test]
fn the_ui_requires_a_native_server_and_a_directory() {
    for args in [
        vec!["--ui"],
        vec!["--ui", "Cargo.toml"],
        vec!["--ui=missing-ui-dir"],
    ] {
        let args = args.into_iter().map(String::from).collect::<Vec<_>>();
        assert_eq!(parse_native_server_args(&args).unwrap_err().exit_code(), 6);
    }
    assert_eq!(
        parse_server_args(&["--ui=.".into()])
            .unwrap_err()
            .exit_code(),
        6
    );
    let server = native_server();
    assert_eq!(get(&server, "/").status, 405);
    assert_eq!(get(&server, "/ui/app.js").status, 404);
    assert_eq!(
        raw_post_with_headers(
            &server,
            "/v1/convert",
            "Origin: http://localhost\r\n",
            b"test"
        )
        .status,
        403
    );
}

#[test]
fn the_ui_and_api_share_one_origin() {
    let parent = std::env::temp_dir().join(format!("weavon-ui-{}", std::process::id()));
    fs::create_dir(&parent).unwrap();
    let root = parent.join("web");
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join("assets")).unwrap();
    fs::write(parent.join("outside.txt"), "private").unwrap();
    fs::write(root.join("index.html"), "welcome").unwrap();
    fs::write(root.join("assets/main.js"), "local").unwrap();
    fs::create_dir(root.join("folder.css")).unwrap();
    let ServerCliAction::Run(config) =
        parse_native_server_args(&["--ui".into(), root.display().to_string(), "--port=0".into()])
            .unwrap()
    else {
        unreachable!()
    };
    assert_eq!(config.bind_addr, "127.0.0.1");
    assert!(config.cors_allow_origins.is_empty());
    assert_eq!(
        get(
            &bind_server(&config.clone().with_compat(CompatMode::Pandoc3_14)).unwrap(),
            "/"
        )
        .status,
        405
    );
    let config = config.with_compat(CompatMode::Native);
    let limits = ServerLimits {
        max_response_bytes: 4096,
        ..ServerLimits::default()
    };
    let server = bind_server_with_limits(&config, limits).unwrap();
    for (path, mime, body) in [
        ("/", "text/html; charset=utf-8", "welcome"),
        (
            "/ui/assets/main.js?v=2",
            "text/javascript; charset=utf-8",
            "local",
        ),
    ] {
        let reply = get(&server, path);
        assert_eq!((reply.status, reply.body()), (200, body));
        assert_eq!(reply.header("Content-Type"), Some(mime));
        assert_eq!(reply.header("X-Content-Type-Options"), Some("nosniff"));
        assert_eq!(reply.header("Referrer-Policy"), Some("no-referrer"));
        assert_eq!(
            reply.header("Content-Security-Policy"),
            Some(
                "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' blob: data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'"
            )
        );
        assert_eq!(reply.header("Access-Control-Allow-Origin"), None);
    }
    fs::write(root.join("large.txt"), [0; 4097]).unwrap();
    assert_eq!(get(&server, "/ui/large.txt").status, 413);
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(parent.join("outside.txt"), root.join("link.txt")).unwrap();
        symlink(&parent, root.join("escape")).unwrap();
        nix::unistd::mkfifo(&root.join("pipe.txt"), nix::sys::stat::Mode::S_IRUSR).unwrap();
        assert_eq!(get(&server, "/ui/pipe.txt").status, 404);
    }
    for path in [
        "/ui/../outside.txt",
        "/ui/%2e%2e%2foutside.txt",
        "/ui/%2e%2e/outside.txt",
        "/ui/..\\outside.txt",
        "/ui/..%5Coutside.txt",
        "/ui/index.html%00.txt",
        "/ui/index.html\0.txt",
        "/ui//outside.txt",
        "/ui/link.txt",
        "/ui/escape/outside.txt",
        "/ui/folder.css",
    ] {
        let reply = get(&server, path);
        assert_eq!(reply.status, 404, "{path}");
        assert!(reply.body.is_empty());
        assert!(!reply.headers.contains(parent.to_str().unwrap()));
    }
    assert_eq!(get(&server, "/version").body(), weavon::PANDOC_VERSION);
    assert_eq!(
        post(&server, "/", "application/json", json!({"text":"*hi*"})).json()["output"],
        "<p><em>hi</em></p>"
    );
    let convert = |headers| {
        raw_post_with_headers(
            &server,
            "/v1/convert?from=markdown&to=html",
            headers,
            b"*hi*",
        )
    };
    let reply = convert("Origin: http://localhost\r\n");
    assert_eq!(reply.body().trim(), "<p><em>hi</em></p>");
    assert_eq!(reply.header("Access-Control-Allow-Origin"), None);
    for headers in [
        "Origin: http://localhost:1\r\n",
        "Origin: https://localhost\r\n",
        "Origin: http://localhost\r\nOrigin: http://other.test\r\n",
    ] {
        assert_eq!(convert(headers).status, 403);
    }
    fs::remove_dir_all(parent).unwrap();
}

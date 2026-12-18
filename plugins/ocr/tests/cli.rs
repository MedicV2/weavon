//! The `weavon-ocr` program, run as `weavon extract --ocr` runs it: a page
//! on standard input, Pandoc JSON on standard output, and an exit code.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "a failed step stops the test with a panic"
)]

use std::ffi::OsStr;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use weavon_ast::{Block, Pandoc};
use weavon_core::byte_source::SliceSource;
use weavon_core::pack::{PackBuilder, PackIndex, PackKind, PackName, SigningKey};
use weavon_core::revision::Sha256Digest;
use weavon_ocr::image::Gray;
use weavon_ocr::selftest::text;

mod pages;

use pages::{
    COLOUR_LINE, FULL, LEFT, RIGHT, dictionary, layout_page, layout_texts, one_line_page, pgm,
    runs_page,
};

const PROGRAM: &str = env!("CARGO_BIN_EXE_weavon-ocr");
static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Work(PathBuf);

impl Work {
    fn new() -> Work {
        let root = std::env::temp_dir().join(format!(
            "weavon-ocr-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        Work(root)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn put(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(args: &[&str], input: &[u8], page: Option<&str>) -> Output {
    run_with_device(args, input, page, None)
}

fn run_with_device(
    args: &[&str],
    input: &[u8],
    page: Option<&str>,
    device: Option<&str>,
) -> Output {
    let mut command = Command::new(PROGRAM);
    command.env_remove("WEAVON_OCR_DEVICE");
    if let Some(value) = device {
        command.env("WEAVON_OCR_DEVICE", value);
    }
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match page {
        Some(page) => command.env("WEAVON_OCR_PAGE", page),
        None => command.env_remove("WEAVON_OCR_PAGE"),
    };
    let mut child = command.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let input = input.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    output
}

fn document(output: &Output) -> Pandoc {
    assert!(
        output.status.success(),
        "exit {:?}: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    weavon_ast::json::from_json(std::str::from_utf8(&output.stdout).unwrap()).unwrap()
}

fn blocks(document: &Pandoc) -> Vec<String> {
    document
        .blocks
        .iter()
        .map(|block| match block {
            Block::Header(header) => format!("h{} {}", header.0, text(&header.2)),
            Block::Div(div) => match div.1.as_slice() {
                [Block::Para(inlines)] => format!("p {}", text(inlines)),
                other => format!("div {other:?}"),
            },
            Block::Table(table) => {
                let rows: Vec<Vec<String>> = table
                    .head
                    .rows
                    .iter()
                    .chain(table.bodies.iter().flat_map(|body| &body.body))
                    .map(|row| {
                        row.cells
                            .iter()
                            .map(|cell| match cell.content.as_slice() {
                                [Block::Plain(inlines)] => text(inlines),
                                _ => String::new(),
                            })
                            .collect()
                    })
                    .collect();
                format!("t {rows:?}")
            }
            other => format!("{other:?}"),
        })
        .collect()
}

fn expected_layout() -> Vec<String> {
    vec![
        "h1 Weavon OCR".to_owned(),
        format!("p {}", LEFT.join(" ")),
        format!("p {}", RIGHT.join(" ")),
        format!("p {FULL}"),
        r#"t [["Region", "Total"], ["North", "1200"]]"#.to_owned(),
    ]
}

fn degrade(page: &Gray, degrees: f64) -> Gray {
    let turned = page.deskewed(-degrees);
    let mut out = turned.clone();
    let mut state = 0x2545_f491_u64;
    let mut random = move || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as u32
    };
    for y in 1..turned.height() - 1 {
        for x in 1..turned.width() - 1 {
            let mut sum = 0u32;
            for (dx, dy, weight) in [
                (0, 0, 4),
                (1, 0, 2),
                (0, 1, 2),
                (2, 1, 2),
                (1, 2, 2),
                (0, 0, 1),
                (2, 0, 1),
                (0, 2, 1),
                (2, 2, 1),
            ] {
                let (sx, sy) = if weight == 4 {
                    (x, y)
                } else {
                    (x + dx - 1, y + dy - 1)
                };
                sum += u32::from(turned.get(sx, sy)) * weight;
            }
            let blurred = f64::from(sum) / 16.0;
            let contrast = 70.0 + blurred * (120.0 / 255.0);
            let noise = f64::from(random() % 25) - 12.0;
            let mut value = (contrast + noise).clamp(0.0, 255.0) as u8;
            if random() % 1000 < 2 {
                value = if random() % 2 == 0 { 0 } else { 255 };
            }
            out.set(x, y, value);
        }
    }
    out
}

#[test]
fn a_page_reads_as_a_heading_two_columns_a_paragraph_and_a_table() {
    let work = Work::new();
    let (dictionary, entries) = dictionary(&layout_texts());
    let dict = work.put("dict.txt", entries);
    let output = run(
        &["--runtime", "reference", "--dict", dict.to_str().unwrap()],
        &pgm(&layout_page(&dictionary)),
        None,
    );
    let document = document(&output);
    assert_eq!(blocks(&document), expected_layout());
    let json = String::from_utf8(output.stdout).unwrap();
    assert!(
        json.contains(r#""t":"Header","c":[1,["",["ocr"],[["confidence","1.000"],["bbox","#),
        "{json}"
    );
}

#[test]
fn a_skewed_blurred_noisy_low_contrast_scan_reads_the_same() {
    let work = Work::new();
    let (dictionary, entries) = dictionary(&layout_texts());
    let dict = work.put("dict.txt", entries);
    for degrees in [-2.5, 1.75] {
        let page = degrade(&layout_page(&dictionary), degrees);
        let output = run(
            &["--runtime=reference", "--dict", dict.to_str().unwrap()],
            &pgm(&page),
            None,
        );
        assert_eq!(
            blocks(&document(&output)),
            expected_layout(),
            "{degrees} degrees"
        );
    }
}

struct Image {
    dict: String,
    data: Vec<u8>,
}

fn raw(page: &Gray) -> Image {
    Image {
        dict: format!(
            "/Width {} /Height {} /ColorSpace /DeviceGray /BitsPerComponent 8",
            page.width(),
            page.height()
        ),
        data: page.pixels().to_vec(),
    }
}

fn scanned_pdf(images: &[Image]) -> Vec<u8> {
    let mut bodies: Vec<Vec<u8>> = vec![Vec::new(), Vec::new()];
    let mut kids = Vec::new();
    for image in images {
        let id = bodies.len() + 1;
        kids.push(format!("{id} 0 R"));
        bodies.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /Im1 {} 0 R >> >> /Contents {} 0 R >>",
                id + 2,
                id + 1
            )
            .into_bytes(),
        );
        let content = b"q 612 0 0 792 0 0 cm /Im1 Do Q";
        bodies.push(
            [
                format!("<< /Length {} >>\nstream\n", content.len()).as_bytes(),
                content,
                b"\nendstream",
            ]
            .concat(),
        );
        let mut stream = format!(
            "<< /Type /XObject /Subtype /Image {} /Length {} >>\nstream\n",
            image.dict,
            image.data.len()
        )
        .into_bytes();
        stream.extend_from_slice(&image.data);
        stream.extend_from_slice(b"\nendstream");
        bodies.push(stream);
    }
    bodies[0] = b"<< /Type /Catalog /Pages 2 0 R >>".to_vec();
    bodies[1] = format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        kids.join(" "),
        images.len()
    )
    .into_bytes();
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (index, body) in bodies.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let start = pdf.len();
    pdf.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", bodies.len() + 1).as_bytes(),
    );
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n",
            bodies.len() + 1
        )
        .as_bytes(),
    );
    pdf
}

#[test]
fn a_pdf_page_follows_weavon_ocr_page_and_a_one_page_file_ignores_it() {
    let work = Work::new();
    let (dictionary, entries) = dictionary(&["first page", "second page"]);
    let dict = work.put("dict.txt", entries);
    let args = ["--runtime", "reference", "--dict", dict.to_str().unwrap()];
    let first = one_line_page(&dictionary, "first page");
    let second = one_line_page(&dictionary, "second page");
    let both = scanned_pdf(&[raw(&first), raw(&second)]);
    assert_eq!(
        blocks(&document(&run(&args, &both, Some("2")))),
        ["p second page"]
    );
    assert_eq!(
        blocks(&document(&run(&args, &both, None))),
        ["p first page"]
    );
    assert_eq!(run(&args, &both, Some("3")).status.code(), Some(3));
    let one = scanned_pdf(&[raw(&second)]);
    assert_eq!(
        blocks(&document(&run(&args, &one, Some("7")))),
        ["p second page"]
    );
    assert_eq!(run(&args, &one, Some("x")).status.code(), Some(2));
}

#[test]
fn a_malformed_input_exits_with_a_code_and_never_panics() {
    let work = Work::new();
    let (dictionary, entries) = dictionary(&["ab"]);
    let dict = work.put("dict.txt", entries);
    let args = ["--runtime", "reference", "--dict", dict.to_str().unwrap()];
    let pdf = scanned_pdf(&[raw(&one_line_page(&dictionary, "ab"))]);
    let mut cases: Vec<(Vec<u8>, i32)> = vec![
        (Vec::new(), 3),
        (b"not an image".to_vec(), 3),
        (b"P5 100000 100000 255\n".to_vec(), 4),
        (b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec(), 3),
        (
            b"%PDF-1.4\n1 0 obj << /Kids [2 0 R] >> endobj 2 0 obj << /Kids [1 0 R] >> endobj"
                .to_vec(),
            3,
        ),
    ];
    for cut in [10, pdf.len() / 3, pdf.len() / 2] {
        cases.push((pdf[..cut].to_vec(), 3));
    }
    let mut state = 7u32;
    for _ in 0..20 {
        let mut noise = b"%PDF-1.4\n".to_vec();
        noise.extend((0..2000).map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            b"0123456789 objR<>/[]()stream\n"[(state >> 16) as usize % 28]
        }));
        cases.push((noise, 3));
    }
    for (input, code) in cases {
        let output = run(&args, &input, None);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(code), "{stderr}");
        assert!(!stderr.contains("panicked"), "{stderr}");
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn a_bad_command_line_is_a_usage_failure() {
    for args in [
        &[][..],
        &["--runtime", "reference"],
        &["--pack", "a", "--dict", "b"],
        &["--bogus", "x"],
        &["pack-check"],
        &["pack-check", "x.wvpk", "--root-key", "00"],
        &["--runtime", "reference", "--dict", "/nonexistent/dict.txt"],
    ] {
        let output = run(args, b"", None);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
    }
    let work = Work::new();
    let dict = work.put("dict.txt", "a\n");
    let reference = ["--runtime", "reference", "--dict", dict.to_str().unwrap()];
    let page = b"P5 1 1 255\n\xff";
    assert_eq!(run(&reference, page, None).status.code(), Some(0));
    let with_language = [&reference[..], &["--lang", "en"]].concat();
    assert_eq!(run(&with_language, page, None).status.code(), Some(2));
    let help = run(&["--help"], b"", None);
    assert!(String::from_utf8_lossy(&help.stdout).contains("pack-check DIR"));
}

#[test]
fn the_self_test_passes() {
    let output = run(&["self-test"], b"", None);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("5 scripts"));
}

fn machine_target() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    format!("{}-test-{os}", std::env::consts::ARCH)
}

fn pack_files(dictionary: &str) -> Vec<(&'static str, Vec<u8>, &'static str, &'static str)> {
    let config = r#"{"runtime": "bin/runner", "detector": "models/det.onnx", "recognizers": [{"languages": ["en", "ja"], "model": "models/rec.onnx", "dictionary": "dicts/test.txt"}]}"#;
    let runner = "#!/bin/sh\ndir=$(dirname \"$0\")/..\nname=$(basename \"$1\" .onnx)\ncat > \"$dir/$name.in\"\ncat \"$dir/$name.out\"\n";
    vec![
        (
            "ocr.json",
            config.as_bytes().to_vec(),
            "MIT OR Apache-2.0",
            "",
        ),
        (
            "bin/runner",
            runner.as_bytes().to_vec(),
            "MIT",
            "Copyright the runner authors",
        ),
        (
            "models/det.onnx",
            b"\x08\x08:detector".to_vec(),
            "Apache-2.0",
            "Copyright the model authors",
        ),
        (
            "models/rec.onnx",
            b"\x08\x08:recognizer".to_vec(),
            "Apache-2.0",
            "Copyright the model authors",
        ),
        (
            "dicts/test.txt",
            dictionary.as_bytes().to_vec(),
            "Apache-2.0",
            "",
        ),
    ]
}

fn write_pack(work: &Work, files: &[(&str, Vec<u8>, &str, &str)]) -> PathBuf {
    let mut entries = Vec::new();
    let mut offset = 0;
    for (path, bytes, licence, notice) in files {
        work.put(&format!("pack/{path}"), bytes);
        entries.push(format!(
            r#"{{"path":"{path}","offset":{offset},"size":{},"sha256":"{}","licence":"{licence}","notice":"{notice}"}}"#,
            bytes.len(),
            Sha256Digest::of(bytes)
        ));
        offset += bytes.len();
    }
    work.put(
        "pack/manifest.json",
        format!(
            r#"{{"name":"ocr","version":"5.0.0","kind":"executable","key_id":"signer-a","target":"{}","files":[{}]}}"#,
            machine_target(),
            entries.join(",")
        ),
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(
            work.path("pack/bin/runner"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    work.path("pack")
}

#[test]
fn pack_check_accepts_a_good_pack_and_refuses_each_broken_rule() {
    let work = Work::new();
    let good = pack_files("a\nb\n");
    let dir = write_pack(&work, &good);
    let output = run(&["pack-check", dir.to_str().unwrap()], b"", None);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("ocr 5.0.0"));

    type Change = fn(&mut Vec<(&'static str, Vec<u8>, &'static str, &'static str)>);
    let changes: [(&str, Change); 9] = [
        ("a duplicate accelerator", |files| {
            files[0].1.splice(
                1..1,
                br#""accelerators":["metal","metal"],"#.iter().copied(),
            );
        }),
        ("an unknown accelerator", |files| {
            files[0]
                .1
                .splice(1..1, br#""accelerators":["mps"],"#.iter().copied());
        }),
        ("a string instead of a device array", |files| {
            files[0]
                .1
                .splice(1..1, br#""accelerators":"metal","#.iter().copied());
        }),
        ("GPL weights", |files| files[2].2 = "GPL-3.0-only"),
        ("a runner with no notice", |files| files[1].3 = ""),
        ("a duplicate dictionary entry", |files| {
            files[4].1 = b"a\na\n".to_vec()
        }),
        ("a model that is not ONNX", |files| {
            files[3].1 = b"PK\x03\x04".to_vec()
        }),
        ("no ocr.json", |files| {
            files.remove(0);
        }),
        ("a config with a missing model", |files| {
            files[0].1 = br#"{"runtime": "bin/runner", "detector": "models/none.onnx", "recognizers": [{"languages": ["en"], "model": "models/rec.onnx", "dictionary": "dicts/test.txt"}]}"#.to_vec();
        }),
    ];
    for (name, change) in changes {
        let work = Work::new();
        let mut files = pack_files("a\nb\n");
        change(&mut files);
        let dir = write_pack(&work, &files);
        let output = run(&["pack-check", dir.to_str().unwrap()], b"", None);
        assert_eq!(output.status.code(), Some(5), "{name}");
    }

    let tampered = Work::new();
    let dir = write_pack(&tampered, &good);
    fs::write(dir.join("models/rec.onnx"), b"\x08\x08:recognizes").unwrap();
    let output = run(&["pack-check", dir.to_str().unwrap()], b"", None);
    assert_eq!(output.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&output.stderr).contains("SHA-256 of models/rec.onnx"));
}

#[test]
fn pack_check_verifies_a_signed_wvpk_file_against_the_signed_index() {
    let work = Work::new();
    let files = pack_files("a\nb\n");
    let sources: Vec<SliceSource<&[u8]>> =
        files.iter().map(|f| SliceSource(f.1.as_slice())).collect();
    let mut builder = PackBuilder::new(
        PackName::new("ocr").unwrap(),
        "5.0.0",
        PackKind::Executable,
        "signer-a",
    )
    .target(machine_target());
    for (file, source) in files.iter().zip(&sources) {
        builder = builder.file(file.0, file.2, file.3, source);
    }
    let signer = SigningKey::from_seed([7; 32]);
    let root = SigningKey::from_seed([1; 32]);
    let mut pack = Vec::new();
    builder.write_to(&signer, &mut pack).unwrap();
    let index = format!(
        r#"{{"sequence":1,"keys":[{{"key_id":"signer-a","public_key":"{}","valid_from":"2026-12-01"}}],"revoked_keys":[],"revoked_packs":[],"packs":[{{"name":"ocr","version":"5.0.0","kind":"executable","url":"https://example.org/ocr.wvpk","size":{},"sha256":"{}"}}]}}"#,
        signer.public_key(),
        pack.len(),
        Sha256Digest::of(&pack)
    );
    let signature = PackIndex::sign(index.as_bytes(), &root);
    let pack_path = work.put("ocr.wvpk", &pack);
    let index_path = work.put("index.json", &index);
    let signature_path = work.put("index.json.sig", signature.to_bytes());
    let check = |pack: &Path, key: &str| {
        run(
            &[
                "pack-check",
                pack.to_str().unwrap(),
                "--root-key",
                key,
                "--index",
                index_path.to_str().unwrap(),
                "--index-sig",
                signature_path.to_str().unwrap(),
            ],
            b"",
            None,
        )
    };
    let root_key = root.public_key().to_string();
    let output = check(&pack_path, &root_key);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let other_root = SigningKey::from_seed([2; 32]).public_key().to_string();
    assert_eq!(check(&pack_path, &other_root).status.code(), Some(5));
    let mut changed = pack.clone();
    let last = changed.len() - 1;
    changed[last] ^= 1;
    let changed_path = work.put("changed.wvpk", &changed);
    assert_eq!(check(&changed_path, &root_key).status.code(), Some(5));
}

#[cfg(unix)]
fn frame(dims: &[u32], values: &[f32]) -> Vec<u8> {
    let mut out = b"WOTR\x01".to_vec();
    out.push(dims.len() as u8);
    for dim in dims {
        out.extend_from_slice(&dim.to_le_bytes());
    }
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

#[cfg(unix)]
#[test]
fn the_onnx_runtime_gets_pp_ocr_tensors_and_its_output_decodes_to_text() {
    let work = Work::new();
    let dir = write_pack(&work, &pack_files("a\nb\n"));
    let mut det = vec![0.0f32; 16];
    det[4..12].fill(0.9);
    fs::write(work.path("pack/det.out"), frame(&[1, 1, 4, 4], &det)).unwrap();
    let classes = 4;
    let path = [1usize, 1, 0, 1, 3, 2];
    let mut rec = vec![0.0f32; path.len() * classes];
    for (step, class) in path.iter().enumerate() {
        rec[step * classes + class] = 0.8;
    }
    fs::write(
        work.path("pack/rec.out"),
        frame(&[1, path.len() as u32, classes as u32], &rec),
    )
    .unwrap();
    let mut page = Gray::new(200, 100, 255);
    page.fill(
        weavon_ocr::image::Rect {
            x0: 40,
            y0: 40,
            x1: 160,
            y1: 60,
        },
        0,
    );
    let output = run(
        &["--pack", dir.to_str().unwrap(), "--lang", "ja"],
        &pgm(&page),
        None,
    );
    assert_eq!(blocks(&document(&output)), ["p aa b"]);
    let det_in = fs::read(work.path("pack/det.in")).unwrap();
    assert_eq!(&det_in[..6], b"WOTR\x01\x04");
    let dims: Vec<u32> = det_in[6..22]
        .chunks(4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect();
    assert_eq!(&dims[..2], [1, 3]);
    assert!(
        dims[2].is_multiple_of(32) && dims[3].is_multiple_of(32),
        "{dims:?}"
    );
    assert_eq!(det_in.len(), 22 + 4 * dims.iter().product::<u32>() as usize);
    let rec_in = fs::read(work.path("pack/rec.in")).unwrap();
    let rec_dims: Vec<u32> = rec_in[6..22]
        .chunks(4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect();
    assert_eq!(&rec_dims[..3], [1, 3, 48]);

    assert_eq!(
        run(
            &["--pack", dir.to_str().unwrap(), "--lang", "ko"],
            &pgm(&page),
            None
        )
        .status
        .code(),
        Some(5)
    );
    fs::write(work.path("pack/rec.out"), frame(&[1, 6, 5], &[0.0; 30])).unwrap();
    assert_eq!(
        run(&["--pack", dir.to_str().unwrap()], &pgm(&page), None)
            .status
            .code(),
        Some(6)
    );
}

fn extract(weavon: &OsStr, work: &Work, dict: &Path, scan: &Path) -> String {
    let command = format!(
        "'{PROGRAM}' --runtime reference --dict '{}'",
        dict.display()
    );
    let output = Command::new(weavon)
        .current_dir(&work.0)
        .arg("extract")
        .arg(scan)
        .args(["--ocr", &command, "--format=json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn assert_layout_extract(text: &str, first_page: &str) {
    let data = weavon_ast::json::parse_value(text, 64).unwrap();
    let root = data.root();
    assert_eq!(root.lookup("diagnostics").unwrap().len(), 0, "{text}");
    let markdown = root.lookup("markdown").unwrap().as_str().unwrap();
    assert!(markdown.starts_with(first_page), "{markdown}");
    assert!(
        markdown.contains(&format!(
            "# Weavon OCR\n\n{}\n\n{}\n\n{FULL}\n",
            LEFT.join(" "),
            RIGHT.join(" ")
        )),
        "{markdown}"
    );
    let headings = root.lookup("headings").unwrap();
    assert_eq!(headings.len(), 1);
    let tables = root.lookup("tables").unwrap();
    let table = tables.items().next().unwrap();
    let header: Vec<&str> = table
        .lookup("headers")
        .unwrap()
        .items()
        .next()
        .unwrap()
        .items()
        .map(|c| c.as_str().unwrap())
        .collect();
    assert_eq!(header, ["Region", "Total"]);
    let rows: Vec<&str> = table
        .lookup("rows")
        .unwrap()
        .items()
        .next()
        .unwrap()
        .items()
        .map(|c| c.as_str().unwrap())
        .collect();
    assert_eq!(rows, ["North", "1200"]);
}

#[test]
fn weavon_extract_reads_a_scanned_pdf_through_this_program() {
    let Some(weavon) = std::env::var_os("WEAVON_BIN") else {
        eprintln!("skipped: set WEAVON_BIN to the weavon program to run this test");
        return;
    };
    let work = Work::new();
    let (dictionary, entries) = dictionary(&layout_texts());
    let dict = work.put("dict.txt", entries);
    let page = degrade(&layout_page(&dictionary), 1.0);
    let scan = work.put(
        "scan.pdf",
        scanned_pdf(&[raw(&one_line_page(&dictionary, FULL)), raw(&page)]),
    );
    assert_layout_extract(&extract(&weavon, &work, &dict, &scan), &format!("{FULL}\n"));
}

const LAYOUT_JPEG: &str = "layout.jpg";
const LINE_JPEG: &str = "line.jpg";
const LAYOUT_G4_PDF: &str = "layout-g4.pdf";
const RUNS_G4: &str = "runs.g4";

fn fixture(name: &str) -> Vec<u8> {
    fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap()
}

fn different_pixels(a: &Gray, b: &Gray) -> usize {
    if (a.width(), a.height()) != (b.width(), b.height()) {
        return usize::MAX;
    }
    a.pixels()
        .iter()
        .zip(b.pixels())
        .filter(|(a, b)| a != b)
        .count()
}

fn mean_error(a: &Gray, b: &Gray) -> f64 {
    assert_eq!((a.width(), a.height()), (b.width(), b.height()));
    let sum: u64 = a
        .pixels()
        .iter()
        .zip(b.pixels())
        .map(|(&a, &b)| u64::from(a.abs_diff(b)))
        .sum();
    sum as f64 / a.pixels().len() as f64
}

fn decoded(input: &[u8]) -> Gray {
    weavon_ocr::decode::decode(input, 1).unwrap()
}

fn jpeg_image(page: &Gray, colour: &str, filter: &str, data: Vec<u8>) -> Image {
    Image {
        dict: format!(
            "/Width {} /Height {} /ColorSpace {colour} /BitsPerComponent 8 /Filter {filter}",
            page.width(),
            page.height()
        ),
        data,
    }
}

fn g4_image(page: &Gray, parameters: &str, data: Vec<u8>) -> Image {
    Image {
        dict: format!(
            "/Width {} /Height {} /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /CCITTFaxDecode /DecodeParms << {parameters} >>",
            page.width(),
            page.height()
        ),
        data,
    }
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

fn assert_failures(cases: Vec<(Vec<u8>, i32)>) {
    let work = Work::new();
    let dict = work.put("dict.txt", "a\n");
    let args = ["--runtime", "reference", "--dict", dict.to_str().unwrap()];
    for (index, (input, code)) in cases.into_iter().enumerate() {
        let output = run(&args, &input, None);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(code), "case {index}: {stderr}");
        assert!(!stderr.contains("panicked"), "case {index}: {stderr}");
        assert!(output.stdout.is_empty(), "case {index}");
    }
}

#[test]
fn a_jpeg_page_reads_from_a_file_and_from_each_dct_filter_chain_of_a_pdf() {
    let work = Work::new();
    let (layout_dictionary, entries) = dictionary(&layout_texts());
    let dict = work.put("layout.txt", entries);
    let layout = layout_page(&layout_dictionary);
    let gray = fixture(LAYOUT_JPEG);
    let error = mean_error(&decoded(&gray), &layout);
    assert!(error < 3.0, "mean error {error}");
    let args = ["--runtime", "reference", "--dict", dict.to_str().unwrap()];
    for input in [
        gray.clone(),
        scanned_pdf(&[jpeg_image(
            &layout,
            "/DeviceGray",
            "/DCTDecode",
            gray.clone(),
        )]),
        scanned_pdf(&[jpeg_image(&layout, "/DeviceGray", "[/DCTDecode]", gray)]),
    ] {
        assert_eq!(
            blocks(&document(&run(&args, &input, None))),
            expected_layout()
        );
    }

    let (line_dictionary, entries) = dictionary(&[COLOUR_LINE]);
    let dict = work.put("line.txt", entries);
    let line = one_line_page(&line_dictionary, COLOUR_LINE);
    let luma: Vec<u8> = line
        .pixels()
        .iter()
        .map(|&value| if value < 128 { 33 } else { 238 })
        .collect();
    let luma = Gray::from_pixels(line.width(), line.height(), luma).unwrap();
    let colour = fixture(LINE_JPEG);
    let error = mean_error(&decoded(&colour), &luma);
    assert!(error < 4.0, "mean error {error}");
    let args = ["--runtime", "reference", "--dict", dict.to_str().unwrap()];
    for input in [
        colour.clone(),
        scanned_pdf(&[jpeg_image(
            &line,
            "/DeviceRGB",
            "[/FlateDecode /DCTDecode]",
            deflate(&colour),
        )]),
    ] {
        assert_eq!(
            blocks(&document(&run(&args, &input, None))),
            [format!("p {COLOUR_LINE}")]
        );
    }
}

fn jpeg_frame(marker: u8, components: u8, width: u16, height: u16) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8, 0xFF, marker];
    out.extend_from_slice(&(8 + 3 * u16::from(components)).to_be_bytes());
    out.push(8);
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.push(components);
    for id in 1..=components {
        out.extend_from_slice(&[id, 0x11, 0]);
    }
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

fn jpeg_fixtures() -> [(Vec<u8>, Gray, &'static str); 2] {
    let (layout_dictionary, _) = dictionary(&layout_texts());
    let (line_dictionary, _) = dictionary(&[COLOUR_LINE]);
    [
        (
            fixture(LAYOUT_JPEG),
            layout_page(&layout_dictionary),
            "/DeviceGray",
        ),
        (
            fixture(LINE_JPEG),
            one_line_page(&line_dictionary, COLOUR_LINE),
            "/DeviceRGB",
        ),
    ]
}

#[test]
fn a_damaged_or_oversized_jpeg_exits_with_a_code_and_never_panics() {
    let mut cases: Vec<(Vec<u8>, i32)> = Vec::new();
    for (jpeg, page, colour) in jpeg_fixtures() {
        for cut in [3, jpeg.len() / 4, jpeg.len() / 2, jpeg.len() - 2] {
            cases.push((jpeg[..cut].to_vec(), 3));
            let image = jpeg_image(&page, colour, "/DCTDecode", jpeg[..cut].to_vec());
            cases.push((scanned_pdf(&[image]), 3));
        }
        let small = Gray::new(8, 8, 255);
        let image = jpeg_image(&small, colour, "/DCTDecode", jpeg);
        cases.push((scanned_pdf(&[image]), 4));
    }
    cases.push((jpeg_frame(0xC0, 1, 64, 64), 3));
    cases.push((jpeg_frame(0xC3, 1, 64, 64), 3));
    cases.push((jpeg_frame(0xC0, 2, 64, 64), 3));
    cases.push((jpeg_frame(0xC0, 1, 0, 64), 3));
    cases.push((jpeg_frame(0xC0, 1, 65535, 65535), 4));
    cases.push((jpeg_frame(0xC0, 4, 10000, 10000), 4));
    assert_failures(cases);
}

fn damage(clean: &[u8], state: &mut u32) -> Vec<u8> {
    let mut damaged = clean.to_vec();
    for _ in 0..8 {
        *state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let at = (*state >> 8) as usize % damaged.len();
        damaged[at] = (*state >> 24) as u8;
    }
    damaged
}

#[test]
fn a_scan_with_random_damage_never_panics() {
    let work = Work::new();
    let dict = work.put("dict.txt", "a\n");
    let args = ["--runtime", "reference", "--dict", dict.to_str().unwrap()];
    let runs = runs_page();
    let rows = format!("/K -1 /Columns {} /Rows {}", runs.width(), runs.height());
    let g4 = fixture(RUNS_G4);
    let mut state = 11u32;
    let mut inputs = Vec::new();
    for _ in 0..12 {
        for (jpeg, _, _) in jpeg_fixtures() {
            inputs.push(damage(&jpeg, &mut state));
        }
        let data = damage(&g4, &mut state);
        inputs.push(scanned_pdf(&[g4_image(&runs, &rows, data)]));
    }
    for input in inputs {
        let output = run(&args, &input, None);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stderr.contains("panicked"), "{stderr}");
        assert!(matches!(output.status.code(), Some(0 | 3 | 4)), "{stderr}");
    }
}

#[test]
fn a_ccitt_group_4_scan_decodes_to_the_same_pixels_and_reads() {
    let work = Work::new();
    let (dictionary, entries) = dictionary(&layout_texts());
    let dict = work.put("dict.txt", entries);
    let layout = layout_page(&dictionary);
    let real = fixture(LAYOUT_G4_PDF);
    assert_eq!(different_pixels(&decoded(&real), &layout), 0);
    let args = ["--runtime", "reference", "--dict", dict.to_str().unwrap()];
    assert_eq!(
        blocks(&document(&run(&args, &real, None))),
        expected_layout()
    );

    let runs = runs_page();
    let data = fixture(RUNS_G4);
    let columns = format!("/K -1 /Columns {}", runs.width());
    for parameters in [
        columns.clone(),
        format!("{columns} /Rows {}", runs.height()),
        format!("{columns} /Rows {} /EndOfBlock false", runs.height()),
    ] {
        let pdf = scanned_pdf(&[g4_image(&runs, &parameters, data.clone())]);
        assert_eq!(different_pixels(&decoded(&pdf), &runs), 0, "{parameters}");
    }
    let negative: Vec<u8> = runs.pixels().iter().map(|&value| 255 - value).collect();
    let negative = Gray::from_pixels(runs.width(), runs.height(), negative).unwrap();
    let pdf = scanned_pdf(&[g4_image(&runs, &format!("{columns} /BlackIs1 true"), data)]);
    assert_eq!(different_pixels(&decoded(&pdf), &negative), 0);
}

#[test]
fn a_damaged_ccitt_stream_exits_with_a_code_and_never_panics() {
    let runs = runs_page();
    let data = fixture(RUNS_G4);
    let rows = format!("/K -1 /Columns {} /Rows {}", runs.width(), runs.height());
    let mut cases: Vec<(Vec<u8>, i32)> = Vec::new();
    for cut in [0, 1, data.len() / 3, data.len() / 2, data.len() * 3 / 4] {
        let image = g4_image(&runs, &rows, data[..cut].to_vec());
        cases.push((scanned_pdf(&[image]), 3));
    }
    for (parameters, data, code) in [
        (rows.clone(), vec![0; 64], 3),
        (rows.clone(), vec![0x02, 0x00], 3),
        (rows.clone(), vec![0x06, 0x00], 3),
        (format!("/K 0 /Columns {}", runs.width()), data.clone(), 3),
        ("/K -1 /Columns 0".to_owned(), data.clone(), 3),
        ("/K -1 /Columns 100000000".to_owned(), data.clone(), 4),
    ] {
        cases.push((scanned_pdf(&[g4_image(&runs, &parameters, data)]), code));
    }
    assert_failures(cases);
}

#[test]
fn weavon_extract_reads_jpeg_and_ccitt_scans_through_this_program() {
    let Some(weavon) = std::env::var_os("WEAVON_BIN") else {
        eprintln!("skipped: set WEAVON_BIN to the weavon program to run this test");
        return;
    };
    let work = Work::new();
    let (dictionary, entries) = dictionary(&layout_texts());
    let dict = work.put("dict.txt", entries);
    let layout = layout_page(&dictionary);
    let jpeg = scanned_pdf(&[jpeg_image(
        &layout,
        "/DeviceGray",
        "/DCTDecode",
        fixture(LAYOUT_JPEG),
    )]);
    for (name, scan) in [("jpeg.pdf", jpeg), ("g4.pdf", fixture(LAYOUT_G4_PDF))] {
        let scan = work.put(name, scan);
        assert_layout_extract(&extract(&weavon, &work, &dict, &scan), "");
    }
}

#[cfg(unix)]
#[test]
fn the_pack_uses_only_declared_devices_and_retries_a_failed_model_on_cpu() {
    let work = Work::new();
    let mut files = pack_files("a\nb\n");
    files[0]
        .1
        .splice(1..1, br#""accelerators":["metal"],"#.iter().copied());
    files[1].1 = br#"#!/bin/sh
dir=$(dirname "$0")/..
name=$(basename "$1" .onnx)
cat > "$dir/$name.in"
echo "$name $WEAVON_OCR_DEVICE" >> "$dir/log"
if [ "$WEAVON_OCR_DEVICE" = metal ] && [ -f "$dir/$name.fail" ]; then
    [ -s "$dir/$name.fail" ] || exit 7
    cat "$dir/$name.fail"
    exit 0
fi
cat "$dir/$name.out"
"#
    .to_vec();
    let dir = write_pack(&work, &files);
    work.put("pack/det.out", frame(&[1, 1, 2, 2], &[1.0; 4]));
    work.put("pack/rec.out", frame(&[1, 1, 4], &[0.0, 1.0, 0.0, 0.0]));
    let input = pgm(&Gray::new(100, 100, 255));
    let pack = dir.to_str().unwrap();
    let invoke = |args: &[&str], device| {
        work.put("pack/log", "");
        let output = run_with_device(args, &input, None, device);
        let log = fs::read_to_string(dir.join("log")).unwrap();
        (output, log)
    };
    let read = |device: &str| invoke(&["--pack", pack, "--device", device], None);
    let from_env = |device| invoke(&["--pack", pack], Some(device));
    let (cpu, log) = read("cpu");
    assert_eq!(blocks(&document(&cpu)), ["p a"]);
    assert_eq!(log, "det cpu\nrec cpu\n");
    assert_eq!(read("coreml").1, log);
    assert_eq!(from_env("cpu").1, log);
    assert_eq!(
        invoke(&["--pack", pack, "--device=cpu"], Some("bad")).1,
        log
    );
    assert_eq!(from_env("bad").0.status.code(), Some(2));
    assert_eq!(read("bad").0.status.code(), Some(2));
    let (auto, selected) = read("auto");
    assert_eq!(auto.stdout, cpu.stdout);
    assert_eq!(from_env("metal").1, selected);
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        assert_eq!(selected, "det metal\nrec metal\n");
        for invalid in [
            Vec::new(),
            b"short".to_vec(),
            frame(&[1, 1, 3], &[0.0; 3]),
            frame(&[1, 0, 4], &[]),
            frame(&[1, 1, 4], &[f32::NAN; 4]),
            frame(&[1, 1, 4], &[1.5; 4]),
        ] {
            work.put("pack/rec.fail", invalid);
            let (fallback, log) = read("metal");
            assert_eq!(log, "det metal\nrec metal\nrec cpu\n");
            assert_eq!(fallback.stdout, cpu.stdout);
            assert!(String::from_utf8_lossy(&fallback.stderr).contains("CPU"));
        }
        work.put("pack/det.fail", frame(&[1, 1, 0, 0], &[]));
        let (fallback, log) = read("auto");
        assert_eq!(log, "det metal\ndet cpu\nrec cpu\n");
        assert_eq!(fallback.stdout, cpu.stdout);
    } else {
        assert_eq!(selected, log);
        assert_eq!(read("metal").1, log);
    }
    work.put("pack/det.out", b"broken");
    let (failure, _) = read("auto");
    assert_eq!(failure.status.code(), Some(6));
    assert!(failure.stdout.is_empty());
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn a_changed_large_model_fails_the_pack_check() {
    let work = Work::new();
    let mut files = pack_files("a\nb\n");
    files[2].1.resize(4 << 20, 0);
    let dir = write_pack(&work, &files);
    let args = ["pack-check", dir.to_str().unwrap()];
    assert!(run(&args, b"", None).status.success());
    files[2].1[1024] = 1;
    work.put("pack/models/det.onnx", &files[2].1);
    let output = run(&args, b"", None);
    assert_eq!(output.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&output.stderr).contains("SHA-256"));
}

#[test]
fn batch_pages_match_the_single_page_results_in_order() {
    let work = Work::new();
    let (dictionary, entries) = dictionary(&["first page", "second page"]);
    let dict = work.put("dict.txt", entries);
    let args = ["--runtime", "reference", "--dict", dict.to_str().unwrap()];
    let first = one_line_page(&dictionary, "first page");
    let second = one_line_page(&dictionary, "second page");
    let pages = [pgm(&first), pgm(&second)];
    let mut expected = Vec::new();
    let mut frames = Vec::new();
    for page in &pages {
        let single = run(&args, page, None);
        assert!(single.status.success());
        expected.extend(single.stdout);
        frames.extend((page.len() as u32).to_le_bytes());
        frames.extend(page);
    }
    let batch = [&args[..], &["--batch"]].concat();
    for input in [&frames, &scanned_pdf(&[raw(&first), raw(&second)])] {
        let output = run(&batch, input, None);
        assert!(output.status.success(), "{:?}", output.stderr);
        assert_eq!(output.stdout, expected);
    }
    for input in [&[][..], &[1, 0], &[0; 4], &frames[..frames.len() - 1]] {
        assert_eq!(run(&batch, input, None).status.code(), Some(3));
    }
    assert_eq!(run(&batch, &[255; 4], None).status.code(), Some(4));
}

#[cfg(unix)]
#[test]
fn a_session_reuses_models_and_restores_line_order_across_width_groups() {
    use weavon_ocr::backend::OcrBackend;
    use weavon_ocr::ctc::greedy_decode;
    use weavon_ocr::pack::check_dir;
    use weavon_ocr::tensor::LineTensor;

    let work = Work::new();
    let mut files = pack_files("a\nb\n");
    files[0].1 = br#"{"session":true,"runtime":"bin/runner","detector":"models/det.onnx","recognizers":[{"width_buckets":true,"languages":["en"],"model":"models/rec.onnx","dictionary":"dicts/test.txt"}]}"#.to_vec();
    files[1].1 = br#"#!/usr/bin/env python3
import math, os, struct, sys
from pathlib import Path
assert sys.argv[1] == "--session" and len(sys.argv) == 4
log = (Path(sys.argv[2]).parent.parent / "log").open("a")
device = os.environ["WEAVON_OCR_DEVICE"]
print(device, file=log)
read = sys.stdin.buffer.read
while model := read(1):
    assert read(6) == b"WOTR\x01\x04"
    dims = struct.unpack("<4I", read(16))
    data = read(math.prod(dims)*4)
    n, _, _, w = dims
    print(model[0], n, w, file=log)
    if model == b"\x00":
        out = struct.pack("<B4I4f", 4, 1, 1, 2, 2, *([1.0]*4))
    elif device == "metal":
        out = struct.pack("<B3I", 3, n, 2**31, 4)
    else:
        row = [0., 1., 0., 0.] if w < 100 else [0., 0., 1., 0.]
        out = struct.pack("<B3I", 3, n, 1, 4) + struct.pack("<4f", *row)*n
    sys.stdout.buffer.write(b"WOTR\x01" + out)
    sys.stdout.buffer.flush()
print("closed", file=log)
"#
    .to_vec();
    let dir = write_pack(&work, &files);
    let mut backend = check_dir(&dir).unwrap().backend(None).unwrap();
    let lines = [400, 35, 32, 400].map(|w| LineTensor::from_crop(&Gray::new(w, 48, 255)));
    let results = backend.recognize(&lines).unwrap();
    let text: Vec<_> = results
        .iter()
        .map(|p| greedy_decode(p, backend.dictionary()).unwrap().text)
        .collect();
    assert_eq!(text, ["b", "a", "a", "b"]);
    drop(backend);
    assert_eq!(
        fs::read_to_string(dir.join("log")).unwrap(),
        "cpu\n1 2 35\n1 2 400\nclosed\n"
    );

    files[0]
        .1
        .splice(1..1, br#""accelerators":["metal"],"#.iter().copied());
    let dir = write_pack(&work, &files);
    work.put("pack/log", "");
    let page = pgm(&Gray::new(100, 100, 255));
    let frame = [&(page.len() as u32).to_le_bytes()[..], &page].concat();
    let output = run(
        &["--pack", dir.to_str().unwrap(), "--batch"],
        &frame.repeat(2),
        None,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = fs::read_to_string(dir.join("log")).unwrap();
    let cpu = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        assert!(String::from_utf8_lossy(&output.stderr).contains("CPU"));
        log.strip_prefix("metal\n0 1 96\n1 1 48\nclosed\ncpu\n")
            .unwrap()
    } else {
        log.strip_prefix("cpu\n0 1 96\n").unwrap()
    };
    assert_eq!(cpu, "1 1 48\n0 1 96\n1 1 48\nclosed\n");
    let pages: Vec<_> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .collect();
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0], pages[1]);
    assert_eq!(
        blocks(&weavon_ast::json::from_json(pages[0]).unwrap()),
        ["p a"]
    );
}

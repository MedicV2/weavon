//! Drives the DOCX tools of the MCP server through `serve_stream`, as an
//! agent does.

#![allow(
    clippy::unwrap_used,
    reason = "a failed step stops the test with a panic"
)]

use std::io::{BufRead, BufReader, PipeReader, PipeWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use weavon_archive::zip::ArchiveWriter;
use weavon_core::revision::Sha256Digest;
use weavon_server::mcp::serve_stream;
use weavon_server::{McpConfig, McpServer};

const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
const RELS: &str =
    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#;
const IMAGE: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR not a real image";

fn run(text: &str, bold: bool) -> String {
    let style = if bold { "<w:rPr><w:b/></w:rPr>" } else { "" };
    format!(r#"<w:r>{style}<w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

fn paragraph(runs: &[String]) -> String {
    format!("<w:p>{}</w:p>", runs.concat())
}

fn plain(text: &str) -> String {
    paragraph(&[run(text, false)])
}

fn title(text: &str) -> String {
    format!(
        r#"<w:p><w:pPr><w:pStyle w:val="Title"/></w:pPr>{}</w:p>"#,
        run(text, false)
    )
}

fn table(rows: &[[&str; 2]]) -> String {
    let cell = |text: &str| format!("<w:tc>{}</w:tc>", plain(text));
    let rows: String = rows
        .iter()
        .map(|[a, b]| format!("<w:tr>{}{}</w:tr>", cell(a), cell(b)))
        .collect();
    format!("<w:tbl>{rows}</w:tbl>")
}

fn docx(body: &[String]) -> Vec<u8> {
    let types = concat!(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
        r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
        r#"<Default Extension="xml" ContentType="application/xml"/>"#,
        r#"<Default Extension="png" ContentType="image/png"/>"#,
        r#"<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>"#,
        r#"<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>"#,
        r#"</Types>"#,
    );
    let styles = format!(
        concat!(
            r#"<w:styles {W}>"#,
            r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>"#,
            r#"<w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/></w:style>"#,
            r#"</w:styles>"#,
        ),
        W = W
    );
    let parts = [
        ("[Content_Types].xml", types.to_owned()),
        (
            "_rels/.rels",
            format!(
                r#"{RELS}<Relationship Id="rId1" Type="{R}/officeDocument" Target="word/document.xml"/></Relationships>"#
            ),
        ),
        (
            "word/_rels/document.xml.rels",
            format!(
                r#"{RELS}<Relationship Id="rId1" Type="{R}/styles" Target="styles.xml"/><Relationship Id="rId2" Type="{R}/image" Target="media/image1.png"/></Relationships>"#
            ),
        ),
        (
            "word/document.xml",
            format!(
                "<w:document {W}><w:body>{}</w:body></w:document>",
                body.concat()
            ),
        ),
        ("word/styles.xml", styles),
        (
            "docProps/core.xml",
            r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"/>"#.to_owned(),
        ),
    ];
    let mut zip = ArchiveWriter::new();
    for (name, xml) in parts {
        zip.write_deflated(name, xml.as_bytes()).unwrap();
    }
    zip.write_stored("word/media/image1.png", IMAGE).unwrap();
    zip.finish().unwrap()
}

fn contract_with_more_paragraphs_than_blocks(buyer: &str) -> Vec<u8> {
    docx(&[
        title("Supply contract"),
        table(&[["Supplier", "Acme Tools Ltd"], ["Buyer", buyer]]),
        plain("1. Scope. The Supplier delivers the goods of Schedule A."),
        plain("2. Price. The prices of Schedule B apply."),
        plain("3. Delivery. The Supplier delivers within 14 days of each order."),
        plain("4. Payment."),
        plain("4.1 Invoices. The Supplier sends one invoice for each delivery."),
        paragraph(&[
            run(
                "4.2 Payment terms. The Buyer pays each invoice within ",
                false,
            ),
            run("30 days", true),
            run(" of receipt.", false),
        ]),
        plain("4.3 Late payment. Interest of 2 percent for each month applies."),
        "<w:p/>".to_owned(),
        plain("5. Notice. Each party can end this contract with 90 days of notice."),
    ])
}

fn sha256(bytes: &[u8]) -> String {
    Sha256Digest::of(bytes).to_string()
}

fn temp_root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("weavon-mcp-docx-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn server(root: &Path) -> McpServer {
    McpServer::new(McpConfig {
        root: Some(root.to_path_buf()),
        allow_write: true,
        timeout: Duration::from_secs(600),
        ..McpConfig::default()
    })
    .unwrap()
}

struct Exchange {
    tool: String,
    request: usize,
    response: usize,
}

struct Agent {
    requests: PipeWriter,
    replies: BufReader<PipeReader>,
    exchanges: Vec<Exchange>,
}

impl Agent {
    fn send(&mut self, message: &Value) -> Option<Value> {
        let line = format!("{message}\n");
        self.requests.write_all(line.as_bytes()).unwrap();
        message.get("id")?;
        let mut reply = String::new();
        self.replies.read_line(&mut reply).unwrap();
        let value: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(value["id"], message["id"], "{reply}");
        if message["method"] == "tools/call" {
            self.exchanges.push(Exchange {
                tool: message["params"]["name"].as_str().unwrap().to_owned(),
                request: line.len(),
                response: reply.len(),
            });
        }
        Some(value)
    }

    fn call(&mut self, tool: &str, arguments: Value) -> (bool, Value) {
        let id = self.exchanges.len() + 1;
        let request = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": tool, "arguments": arguments}});
        let mut reply = self.send(&request).unwrap();
        let result = reply["result"].take();
        let root = result["structuredContent"].clone();
        let text = result["content"][0]["text"].as_str().unwrap();
        assert_eq!(serde_json::from_str::<Value>(text).unwrap(), root);
        assert_eq!(root["untrusted"], true, "{tool}: {root}");
        assert_eq!(result["_meta"]["untrusted"], true, "{tool}: {result}");
        (result["isError"] == true, root)
    }

    fn ok(&mut self, tool: &str, arguments: Value) -> Value {
        let (failed, root) = self.call(tool, arguments.clone());
        assert!(!failed, "{tool} {arguments}: {root}");
        root
    }
}

fn session<T>(server: &McpServer, steps: impl FnOnce(&mut Agent) -> T) -> T {
    let (input, requests) = std::io::pipe().unwrap();
    let (replies, output) = std::io::pipe().unwrap();
    std::thread::scope(|scope| {
        let serving = scope.spawn(move || {
            if let Some(program) = std::env::var_os("WEAVON_BIN") {
                let status = std::process::Command::new(program)
                    .args(["mcp", "--allow-write", "--root"])
                    .arg(server.config().root.as_ref().unwrap())
                    .stdin(input)
                    .stdout(output)
                    .status()?;
                assert!(status.success(), "{status}");
                Ok(())
            } else {
                let mut output = output;
                serve_stream(server, &mut BufReader::new(input), &mut output)
            }
        });
        let mut agent = Agent {
            requests,
            replies: BufReader::new(replies),
            exchanges: Vec::new(),
        };
        let init = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "agent", "version": "1"}}});
        let reply = agent.send(&init).unwrap();
        assert_eq!(reply["result"]["protocolVersion"], "2025-06-18");
        agent.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        let out = steps(&mut agent);
        drop(agent);
        serving.join().unwrap().unwrap();
        out
    })
}

#[test]
fn find_gives_the_docx_block_addresses_that_read_and_inspect_give() {
    let root = temp_root("find");
    let deal = contract_with_more_paragraphs_than_blocks("Northwind Traders Ltd");
    std::fs::write(root.join("deal.docx"), &deal).unwrap();
    std::fs::write(
        root.join("notes.md"),
        "# Notes\n\nCheck clause 4.2 payment terms.\n",
    )
    .unwrap();
    std::fs::write(root.join("broken.docx"), b"PK\x03\x04\xff not a package").unwrap();
    let server = server(&root);
    session(&server, |agent| {
        let clause = "4.2 Payment terms. The Buyer pays each invoice within 30 days of receipt.";
        let found = agent.ok("find", json!({"query": "4.2 PAYMENT TERMS", "path": "."}));
        assert_eq!(
            found["matches"],
            json!([
                {"path": "deal.docx", "text": clause, "address": "deal.docx#b7"},
                {"path": "notes.md", "line": 3, "text": "Check clause 4.2 payment terms.", "address": "notes.md#b2"},
            ])
        );
        assert_eq!(found["truncated"], false);
        assert!(found.get("revision").is_none(), "{found}");

        let one = agent.ok(
            "find",
            json!({"query": "payment", "path": "deal.docx", "limit": 2}),
        );
        let addresses: Vec<&Value> = one["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| &m["address"])
            .collect();
        assert_eq!(addresses, ["deal.docx#b5", "deal.docx#b7"]);
        assert_eq!(one["truncated"], true);
        assert_eq!(one["revision"]["source"], "deal.docx");
        assert_eq!(one["revision"]["source_sha256"], sha256(&deal));
        let none = agent.ok(
            "find",
            json!({"query": "4.2 PAYMENT", "path": "deal.docx", "case_sensitive": true}),
        );
        assert_eq!(none["matches"], json!([]));

        let read = agent.ok("read", json!({"address": "deal.docx#b7"}));
        assert_eq!(
            read["text"],
            "4.2 Payment terms. The Buyer pays each invoice within **30 days** of receipt.\n"
        );
        assert_eq!(read["address"], "deal.docx#b7");
        assert_eq!(read["revision"], one["revision"]);
        let inspect = agent.ok("inspect", json!({"path": "deal.docx"}));
        assert_eq!(
            inspect["parts"][6],
            json!({"kind": "Para", "address": "deal.docx#b7"})
        );
        assert_eq!(inspect["parts"][0]["kind"], "Table");
        assert_eq!(inspect["revision"], one["revision"]);

        let (failed, refused) = agent.call("find", json!({"query": "x", "path": "broken.docx"}));
        assert!(failed, "{refused}");
        assert_eq!(refused["schema"], "weavon.diagnostics");
        assert_eq!(refused["diagnostics"][0]["code"], "E_PARSE", "{refused}");
    });
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_agent_finds_clause_4_2_among_300_contracts_in_few_calls() {
    let root = temp_root("contracts");
    let folder = root.join("contracts");
    std::fs::create_dir_all(&folder).unwrap();
    let target = "contracts/c-138.docx";
    let mut originals = Vec::new();
    for number in 0..300 {
        let buyer = if number == 138 {
            "Northwind Traders Ltd".to_owned()
        } else {
            format!("Buyer {number:03} GmbH")
        };
        let name = format!("contracts/c-{number:03}.docx");
        let bytes = contract_with_more_paragraphs_than_blocks(&buyer);
        std::fs::write(root.join(&name), &bytes).unwrap();
        originals.push((name, bytes));
    }
    let server = server(&root);
    let exchanges = session(&server, |agent| {
        let party = agent.ok("find", json!({"query": "Northwind", "path": "contracts"}));
        let matches = party["matches"].as_array().unwrap();
        assert_eq!(matches.len(), 1, "{party}");
        assert_eq!(matches[0]["path"], target);
        assert_eq!(matches[0]["address"], "contracts/c-138.docx#b1");

        let clause = agent.ok("find", json!({"query": "4.2", "path": target}));
        let address = "contracts/c-138.docx#b7";
        assert_eq!(
            clause["matches"],
            json!([{"path": target, "text": "4.2 Payment terms. The Buyer pays each invoice within 30 days of receipt.", "address": address}])
        );
        let source = &originals[138].1;
        assert_eq!(clause["revision"]["source_sha256"], sha256(source));

        let read = agent.ok("read", json!({"address": address}));
        assert_eq!(read["revision"], clause["revision"]);
        assert_eq!(
            read["text"],
            "4.2 Payment terms. The Buyer pays each invoice within **30 days** of receipt.\n"
        );
        std::mem::take(&mut agent.exchanges)
    });
    report(&exchanges);
    assert!(exchanges.len() <= 6, "{} calls", exchanges.len());
    for (name, bytes) in &originals {
        assert_eq!(&std::fs::read(root.join(name)).unwrap(), bytes, "{name}");
    }
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 300);
    std::fs::remove_dir_all(&root).unwrap();
}

fn report(exchanges: &[Exchange]) {
    println!(
        "{:<8} {:>9} {:>10} {:>7}",
        "tool", "request", "response", "tokens"
    );
    let (mut request, mut response) = (0, 0);
    for exchange in exchanges {
        println!(
            "{:<8} {:>9} {:>10} {:>7}",
            exchange.tool,
            exchange.request,
            exchange.response,
            (exchange.request + exchange.response).div_ceil(4)
        );
        request += exchange.request;
        response += exchange.response;
    }
    println!(
        "{:<8} {:>9} {:>10} {:>7}",
        exchanges.len(),
        request,
        response,
        (request + response).div_ceil(4)
    );
}

#[test]
fn edit_clause_4_2_in_300_mixed_contracts() {
    let root = temp_root("mixed");
    let folder = root.join("contracts");
    std::fs::create_dir_all(&folder).unwrap();
    let target = "contracts/supply-298.md";
    let clause = "4.2 Payment terms. Northwind pays each invoice within 30 days of receipt.";
    let changed = "4.2 Payment terms. Northwind pays each invoice within 45 days of receipt.";
    let mut originals = Vec::new();
    for number in 0..300 {
        let buyer = format!("Buyer {number:03} GmbH");
        let stem = format!("contracts/supply-{number:03}");
        let (name, bytes) = if number % 2 == 1 {
            (
                format!("{stem}.docx"),
                contract_with_more_paragraphs_than_blocks(&buyer),
            )
        } else {
            let name = format!("{stem}.md");
            let payment = if name == target {
                clause.to_owned()
            } else {
                format!("4.2 Payment terms. {buyer} pays each invoice within 30 days of receipt.")
            };
            let text = format!(
                "# Supply agreement {number}\r\n\r\n4.1 Delivery is due within 30 days.\r\n\r\n{payment}\r\n\r\n4.3 Either party can give 30 days of notice.\r\n"
            );
            (name, text.into_bytes())
        };
        std::fs::write(root.join(&name), &bytes).unwrap();
        originals.push((name, bytes));
    }
    let exchanges = session(&server(&root), |agent| {
        let found = agent.ok(
            "find",
            json!({"path":"contracts","query":"4.2 Payment terms. Northwind"}),
        );
        assert_eq!(found["truncated"], false);
        let hits = found["matches"].as_array().unwrap();
        assert_eq!(hits.len(), 1);
        let hit = &hits[0];
        assert_eq!(hit["path"], target);
        assert_eq!(hit["text"], clause);
        let address = &hit["address"];
        let inspected = agent.ok("inspect", json!({"address":address}));
        assert_eq!(inspected["parts"].as_array().unwrap().len(), 1);
        assert_eq!(inspected["parts"][0]["address"], *address);
        assert_eq!(inspected["parts"][0]["location"]["start_line"], 5);
        let read = agent.ok("read", json!({"address":address}));
        assert_eq!(read["text"], clause);
        assert_eq!(read["revision"], inspected["revision"]);
        let revision = &read["revision"];
        let mut edit = json!({"path":hit["path"],"address":address,"expect_sha256":revision["source_sha256"],
            "analysis_id":revision["analysis_id"], "old":"30 days", "new":"45 days"});
        let receipt = agent.ok("edit", edit.clone());
        assert_eq!(receipt["in_place"], false);
        assert_eq!(receipt["old_sha256"], sha256(&originals[298].1));
        assert_eq!(receipt["changes"], json!([{"line":5,"address":address}]));
        assert_eq!(receipt["output_path"], "contracts/supply-298.edited.md");
        let copy = agent.ok(
            "read",
            json!({"path":receipt["output_path"],"address":"b3"}),
        );
        assert_eq!(copy["text"], changed);
        assert_eq!(receipt["new_sha256"], copy["revision"]["source_sha256"]);
        edit["path"] = receipt["output_path"].clone();
        edit["address"] = copy["address"].clone();
        let (failed, stale) = agent.call("edit", edit);
        assert!(failed, "{stale}");
        assert_eq!(stale["diagnostics"][0]["code"], "E_ADDRESS_STALE");
        std::mem::take(&mut agent.exchanges)
    });
    report(&exchanges);
    assert!(exchanges.len() <= 6, "{} calls", exchanges.len());
    let expected = std::str::from_utf8(&originals[298].1)
        .unwrap()
        .replace(clause, changed);
    assert_eq!(
        std::fs::read(folder.join("supply-298.edited.md")).unwrap(),
        expected.as_bytes()
    );
    for (name, bytes) in originals {
        assert_eq!(std::fs::read(root.join(&name)).unwrap(), bytes, "{name}");
    }
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 301);
    std::fs::remove_dir_all(root).unwrap();
}

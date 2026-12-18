"use strict";

const assert = require("node:assert/strict");
const bridge = require("./bridge.js");

async function exercise(engine) {
  const doc = { input: "# Sage\n\n### Oak", from: "markdown" };
  const html = await engine.convert({ ...doc, to: "html" });
  assert.match(html, /<h1[^>]*>Sage<\/h1>/);
  assert.match(await engine.convert({ ...doc, to: "markdown" }), /### Oak/);
  const tree = JSON.parse(await engine.convert({ ...doc, to: "json" }));
  assert.equal(tree.blocks[0].t, "Header");
  const diff = await engine.diff({ old: "old", new: "new", from: doc.from });
  assert.match(diff, /<del[^>]*>old<\/del>/);
  assert.match(diff, /<ins[^>]*>new<\/ins>/);
  const [finding] = await engine.lint(doc);
  assert.equal(finding.code, "W001");
  assert.equal(finding.location.start_line, 3);
  const chunks = await engine.chunk({ ...doc, maxTokens: 64 });
  assert.deepEqual(chunks[1].heading_path, ["Sage", "Oak"]);
}

async function test() {
  const file = new URL("file:///index.html");
  await assert.rejects(bridge.connect("offline", file), /bundle/);
  const mock = bridge.offline({
    version: () => ({ version: "local", features: ["markdown"] }),
    convert: ({ input }) => input.toUpperCase(),
    convertBytes: () => new Uint8Array([0, 255]),
    sniffFormat: bytes => bytes[0] === 37 ? "pdf" : null,
    diff: options => options,
    lint: options => options,
    chunk: options => options,
  });
  assert.equal(mock.sniff([37]), "pdf");
  assert.equal(mock.convert({ input: "hi", to: "plain" }), "HI");
  assert.deepEqual(mock.convert({ to: "pdf" }), new Uint8Array([0, 255]));
  assert.equal(mock.diff({}).to, "html");
  assert.equal(mock.lint({}).format, "json");
  assert.deepEqual(mock.chunk({ maxTokens: 50 }), { maxTokens: 50, overlapTokens: 0 });

  if (process.argv[2] === "wasm") {
    require(process.argv[3]);
    const engine = await bridge.connect("offline", file);
    assert.equal(engine.sniff("ordinary text"), null);
    await exercise(engine);
  } else if (process.argv[2] === "server") {
    const engine = await bridge.connect("server", new URL(process.argv[3]));
    await exercise(engine);
    const pdf = await engine.convert({ input: "Hello", from: "markdown", to: "pdf" });
    assert.equal(Buffer.from(pdf.slice(0, 5)).toString(), "%PDF-");
    await assert.rejects(engine.convert({ input: "", from: "unknown", to: "html" }), /unknown/i);
  }
}

test().catch(error => { console.error(error); process.exitCode = 1; });

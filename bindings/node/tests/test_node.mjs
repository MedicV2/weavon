// Tests of the Weavon Node.js package against the real weavon_wasm.wasm.
//
//   WEAVON_WASM_PATH=.../weavon_wasm.wasm node --test bindings/node/tests/test_node.mjs

import { test } from "node:test";
import assert from "node:assert/strict";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import {
  CancelToken,
  MAX_INPUT_BYTES,
  MAX_REQUEST_BYTES,
  MAX_WALK_DEPTH,
  WeavonError,
  ResultCode,
  attr,
  blockQuote,
  bulletList,
  code,
  convertWithLog,
  createWeavon,
  doc,
  emph,
  header,
  link,
  loadWeavon,
  metaInlines,
  para,
  space,
  str,
  stringify,
  strong,
  table,
  plain,
  note,
  walk,
} from "../index.mjs";

function findWasmPath() {
  if (process.env.WEAVON_WASM_PATH) {
    return process.env.WEAVON_WASM_PATH;
  }
  const candidates = [
    new URL("../weavon_wasm.wasm", import.meta.url),
    new URL("../../../target/wasm32-unknown-unknown/dist/weavon_wasm.wasm", import.meta.url),
    new URL("../../../target/wasm32-unknown-unknown/dist-wasm/weavon_wasm.wasm", import.meta.url),
    new URL("../../../target/wasm32-unknown-unknown/release/weavon_wasm.wasm", import.meta.url),
    new URL("../../../target/wasm32-unknown-unknown/debug/weavon_wasm.wasm", import.meta.url),
  ];
  for (const candidate of candidates) {
    const filePath = fileURLToPath(candidate);
    if (existsSync(filePath)) {
      return filePath;
    }
  }
  throw new Error("Could not locate weavon_wasm.wasm for tests.");
}

const wasmPath = findWasmPath();
const weavon = await loadWeavon();

const RICH = `---
title: The *title*
---

# Hello

Visit *world* [a link](https://example.com "Title").[^1]

[^1]: A **note**.

| fruit | count |
|---|---|
| apple | 12 |

- one
- two

> quoted *text*

Term
:   definition
`;

const latin1 = (bytes) => new TextDecoder("latin1").decode(bytes);

test("version and sniffFormat", () => {
  const info = weavon.version();
  assert.match(info.version, /^\d+\.\d+\.\d+/);
  assert.equal(info.pandoc_version, "3.14");
  assert.ok(info.features.includes("pdf"));
  assert.equal(weavon.sniffFormat("# plain text"), null);
  assert.equal(weavon.sniffFormat("<!DOCTYPE html><html><body><p>x</p></body></html>"), "html");
});

test("createWeavon accepts bytes and loadWeavon reports a missing file", async () => {
  const client = await createWeavon(readFileSync(wasmPath));
  assert.equal(client.version().version, weavon.version().version);
  await assert.rejects(loadWeavon("/nonexistent/weavon_wasm.wasm"), (error) => {
    assert.ok(error instanceof WeavonError);
    assert.equal(error.code, ResultCode.INVALID_ARG);
    return true;
  });
});

test("convert Markdown to HTML, SVG math and PDF", () => {
  assert.match(weavon.convert({ input: "# Hi\n\n*x*", from: "markdown", to: "html" }), /<h1 id="hi">Hi<\/h1>\n<p><em>x<\/em><\/p>/);
  assert.match(weavon.convert({ input: "$x^2$", to: "html", math: "svg" }), /<svg [^>]*class="math inline"/);
  const pdf = weavon.convertBytes({ input: "# Title\n\nBody.", to: "pdf" });
  assert.equal(latin1(pdf.subarray(0, 8)), "%PDF-1.7");
  assert.ok(latin1(pdf).includes("/MarkInfo"));
  assert.ok(latin1(pdf).includes("/StructTreeRoot"));
});

test("compat mode rejects PDF output", () => {
  assert.equal(weavon.convert({ input: "*x*", to: "html", compat: "pandoc-3.14" }).trim(), "<p><em>x</em></p>");
  assert.throws(() => weavon.convertBytes({ input: "x", to: "pdf", compat: "pandoc-3.14" }), (error) => {
    assert.ok(error instanceof WeavonError);
    assert.match(error.message, /native mode/);
    return true;
  });
});

test("PDF input converts to Markdown in native mode only", () => {
  const source = "# Title\n\nHello *world* paragraph.\n\n- one\n- two\n";
  const pdf = weavon.convertBytes({ input: source, to: "pdf" });
  assert.ok(pdf instanceof Uint8Array);
  assert.equal(weavon.sniffFormat(pdf), "pdf");
  assert.equal(weavon.convert({ input: pdf, from: "pdf", to: "markdown" }), source);
  assert.equal(weavon.convert({ input: pdf, to: "markdown" }), source);
  assert.equal(
    weavon.convert({ input: pdf, to: "html" }),
    "<h1>Title</h1>\n<p>Hello <em>world</em> paragraph.</p>\n<ul>\n<li>one</li>\n<li>two</li>\n</ul>\n",
  );
  assert.throws(() => weavon.convert({ input: pdf, from: "pdf", to: "markdown", compat: "pandoc-3.14" }), (error) => {
    assert.ok(error instanceof WeavonError);
    assert.equal(error.code, ResultCode.CONVERT);
    assert.equal(error.message, "Unknown input format 'pdf'\nPandoc can convert to PDF, but not from PDF.");
    return true;
  });
});

test("diff, chunk and lint", () => {
  assert.equal(weavon.diff({ old: "a b", new: "a c" }).trim(), "a {~~b~>c~~}");
  assert.match(weavon.diff({ old: "a b", new: "a c", to: "html", author: "Ann" }), /<del[\s\S]*<ins/);
  const pdf = weavon.diff({ old: "a b", new: "a c", to: "pdf" });
  assert.ok(pdf instanceof Uint8Array);
  assert.equal(latin1(pdf.subarray(0, 8)), "%PDF-1.7");
  // This module has no office feature, so a DOCX diff is an unknown format.
  if (!weavon.version().features.includes("office")) {
    assert.throws(() => weavon.diff({ old: "a", new: "b", to: "docx" }), (error) => error.code === ResultCode.CONVERT);
  }
  const chunks = weavon.chunk({ input: "# A\n\ntext\n\n## B\n\nmore" });
  assert.deepEqual(chunks.map((c) => c.heading_path), [["A"], ["A", "B"]]);
  const sarif = weavon.lint({ input: "# A\n\n[x](#nope)", format: "sarif" });
  assert.equal(sarif.version, "2.1.0");
  assert.equal(sarif.runs[0].results[0].ruleId, "W005");
});

test("parse, walk and render with JS filters", () => {
  const ast = weavon.parse("# Hello\n\nVisit *world*.", { from: "markdown" });
  const original = structuredClone(ast);
  const out = walk(ast, {
    block(node) {
      if (node.t === "Header") return header(node.c[0] + 1, node.c[2], node.c[1]);
    },
    inline(node) {
      if (node.t === "Emph") return strong([str(stringify(node).toUpperCase())]);
    },
  });
  assert.deepEqual(ast, original, "walk does not change the input");
  const html = weavon.render(out, { to: "html" });
  assert.match(html, /<h2 id="hello">Hello<\/h2>/);
  assert.match(html, /<strong>WORLD<\/strong>/);
  assert.equal(weavon.render(out, { to: "markdown" }).trim(), "## Hello\n\nVisit **WORLD**.");
});

test("walk deletes and splices nodes", () => {
  const ast = weavon.parse("keep *drop* this\n\n---\n\nend");
  const out = walk(ast, {
    inline(node) {
      if (node.t === "Emph") return [];
      if (node.t === "Str" && node.c === "this") return [str("this"), space(), code("added")];
    },
    block(node) {
      if (node.t === "HorizontalRule") return [para([str("one")]), para([str("two")])];
    },
  });
  assert.deepEqual(out.blocks.map((b) => b.t), ["Para", "Para", "Para", "Para"]);
  const html = weavon.render(out, { to: "html" });
  assert.ok(!html.includes("drop"));
  assert.match(html, /this <code>added<\/code>/);
  assert.match(html, /<p>one<\/p>\n<p>two<\/p>/);
});

test("walk reaches tables, block quotes, notes, definitions and metadata", () => {
  const ast = weavon.parse(RICH, { from: "markdown" });
  const seen = [];
  const out = walk(ast, {
    inline(node) {
      if (node.t === "Str") {
        seen.push(node.c);
        return str(node.c.toUpperCase());
      }
    },
    meta(meta) {
      return { ...meta, subtitle: metaInlines([str("added")]) };
    },
  });
  for (const word of ["title", "Hello", "link", "note", "12", "count", "two", "text", "definition"]) {
    assert.ok(seen.includes(word), word);
  }
  const html = weavon.render(out, { to: "html" });
  for (const part of ["NOTE", "<td>12</td>", "<th>COUNT</th>", "TEXT", "DEFINITION", "LINK"]) {
    assert.ok(html.includes(part), part);
  }
  assert.equal(stringify(out.meta.title), "THE TITLE");
  assert.equal(stringify(out.meta.subtitle), "added");
});

test("identity walk is lossless", () => {
  const raw = weavon.convert({ input: RICH, from: "markdown", to: "json" });
  const ast = JSON.parse(raw);
  assert.deepEqual(walk(ast), ast);
  assert.equal(weavon.render(walk(ast), { to: "html" }), weavon.convert({ input: RICH, from: "markdown", to: "html" }));
  const unknown = doc([{ t: "FutureBlock", c: { any: [1, { t: "Str", c: "x" }] } }]);
  assert.deepEqual(walk(unknown), unknown);
});

test("builders render through the module", () => {
  const built = doc([
    header(1, [str("T")], attr("t")),
    para([emph([str("e")]), space(), link([str("l")], "https://x.org"), note([para([str("n")])])]),
    bulletList([[plain([str("a")])], [plain([str("b")])]]),
    blockQuote([para([str("q")])]),
    table([[plain([str("h")])]], [[[plain([str("v")])]]]),
  ]);
  const html = weavon.render(built, { to: "html" });
  for (const part of ['<h1 id="t">T</h1>', "<em>e</em>", 'href="https://x.org"', "<li>b</li>", "<blockquote>", "<th>h</th>", "<td>v</td>", "footnote"]) {
    assert.ok(html.includes(part), part);
  }
  assert.equal(stringify(built), "T\ne l\na\nb\nq\nh\nv");
  const pdf = weavon.renderBytes(built, { to: "pdf" });
  assert.equal(latin1(pdf.subarray(0, 8)), "%PDF-1.7");
});

test("transform runs parse, filter and render in one call", () => {
  const html = weavon.transform("# A\n\n*b*", {
    from: "markdown",
    to: "html",
    filter: [
      { block: (node) => (node.t === "Header" ? para(node.c[2]) : undefined) },
      { inline: (node) => (node.t === "Emph" ? strong(node.c) : undefined) },
    ],
  });
  assert.equal(html.trim(), "<p>A</p>\n<p><strong>b</strong></p>");
  assert.equal(weavon.transform("*x*", { to: "markdown" }).trim(), "*x*");
});

test("error paths", () => {
  assert.throws(() => weavon.convert({ input: "x", to: "nope" }), (error) => error instanceof WeavonError && error.code === ResultCode.CONVERT);
  assert.throws(() => weavon.convert({ input: "{bad", from: "json", to: "html" }), (error) => error.code === ResultCode.CONVERT);
  assert.throws(() => weavon.render({ nope: true }, { to: "html" }), (error) => error.code === ResultCode.INVALID_ARG);
  assert.throws(() => weavon.render(doc(), {}), (error) => error.code === ResultCode.INVALID_ARG);
  assert.throws(() => weavon.render(doc(), { to: "html", from: "markdown" }), (error) => error.code === ResultCode.INVALID_ARG);
  assert.throws(() => weavon.render(doc([{ t: "Para", c: "not a list" }]), { to: "html" }), WeavonError);
  assert.throws(() => walk(doc([para([str("x")])]), { block: () => "text" }), TypeError);
  assert.throws(() => walk({}, {}), TypeError);
  assert.throws(() => weavon.convert({ input: "# x", to: "pdf" }), /convertBytes/);
});

const packageDir = new URL("../", import.meta.url);
const repoFile = (path) => new URL(`../../../${path}`, import.meta.url);

test("the core module copies match crates/weavon-wasm/js byte for byte", () => {
  // Copy them again with:
  //   cp crates/weavon-wasm/js/weavon.mjs bindings/node/core.mjs
  //   cp crates/weavon-wasm/js/weavon.d.ts bindings/node/core.d.ts
  assert.deepEqual(readFileSync(new URL("core.mjs", packageDir)), readFileSync(repoFile("crates/weavon-wasm/js/weavon.mjs")));
  assert.deepEqual(readFileSync(new URL("core.d.ts", packageDir)), readFileSync(repoFile("crates/weavon-wasm/js/weavon.d.ts")));
});

test("the package imports only its own files and works from a copy", async () => {
  const pkg = JSON.parse(readFileSync(new URL("package.json", packageDir), "utf8"));
  // Each relative import names a published file of the package.
  for (const file of pkg.files.filter((name) => /\.(mjs|ts)$/.test(name))) {
    const text = readFileSync(new URL(file, packageDir), "utf8");
    for (const [, specifier] of text.matchAll(/^(?:import|export)\b[^;]*?\bfrom\s+["'](\.{1,2}\/[^"']+)["']/gm)) {
      const target = new URL(specifier, new URL(file, packageDir)).href.slice(packageDir.href.length);
      const published = target.replace(/\.js$/, ".d.ts");
      assert.ok(pkg.files.includes(target) || pkg.files.includes(published), `${file} imports ${specifier}, which is not a published file`);
    }
  }
  // Copy the published files plus the packaged weavon_wasm.wasm, as `npm install` does,
  // and verify `loadWeavon()` works with WEAVON_WASM_PATH unset.
  const dir = mkdtempSync(join(tmpdir(), "weavon-node-"));
  const savedEnv = process.env.WEAVON_WASM_PATH;
  try {
    for (const file of [...pkg.files.filter((entry) => !entry.includes("*")), "package.json"]) {
      mkdirSync(dirname(join(dir, file)), { recursive: true });
      cpSync(new URL(file, packageDir), join(dir, file), { recursive: true });
    }
    const packagedWasm = join(dir, "weavon_wasm.wasm");
    cpSync(wasmPath, packagedWasm);
    delete process.env.WEAVON_WASM_PATH;
    await import(pathToFileURL(join(dir, "src", "vite.mjs")).href);
    const installed = await import(pathToFileURL(join(dir, "index.mjs")).href);
    const copy = await installed.loadWeavon();
    assert.equal(copy.convert({ input: "*x*", from: "markdown", to: "html" }).trim(), "<p><em>x</em></p>");
    // Removing the packaged sibling wasm makes empty-env loadWeavon() fail cleanly.
    rmSync(packagedWasm);
    await assert.rejects(installed.loadWeavon(), (error) => {
      assert.equal(error.name, "WeavonError");
      assert.equal(error.code, ResultCode.INVALID_ARG);
      return true;
    });
  } finally {
    if (savedEnv === undefined) {
      delete process.env.WEAVON_WASM_PATH;
    } else {
      process.env.WEAVON_WASM_PATH = savedEnv;
    }
    rmSync(dir, { recursive: true, force: true });
  }
});

test("transform sends compat and the reader options to parse", () => {
  const pdf = weavon.convertBytes({ input: "Hello PDF", to: "pdf" });
  const failure = (call) => {
    try {
      call();
    } catch (error) {
      return error;
    }
    assert.fail("compat mode accepted PDF input");
  };
  for (const options of [{ to: "html", compat: "pandoc-3.14" }, { from: "pdf", to: "html", compat: "pandoc-3.14" }]) {
    const expected = failure(() => weavon.convert({ ...options, input: pdf }));
    const actual = failure(() => weavon.transform(pdf, options));
    assert.ok(actual instanceof WeavonError);
    assert.equal(actual.code, expected.code);
    assert.equal(actual.message, expected.message);
  }
  assert.throws(() => weavon.transform(pdf, { from: "pdf", to: "html", compat: "pandoc-3.14" }), {
    message: "Unknown input format 'pdf'\nPandoc can convert to PDF, but not from PDF.",
  });
  const html = "<html><body><nav>Menu</nav><main><p>Body text</p></main></body></html>";
  assert.equal(
    weavon.transform(html, { from: "html", to: "markdown", mainContent: true }),
    weavon.convert({ input: html, from: "html", to: "markdown", mainContent: true }),
  );
});

test("deep documents and large tables give WeavonError, not RangeError", () => {
  let block = para([str("x")]);
  for (let index = 0; index < MAX_WALK_DEPTH; index += 1) block = blockQuote([block]);
  for (const call of [() => walk(doc([block]), {}), () => stringify(doc([block]))]) {
    assert.throws(call, (error) => error instanceof WeavonError && error.code === ResultCode.INVALID_ARG);
  }
  const rows = Array.from({ length: 200_000 }, () => [[plain([str("a")])]]);
  assert.equal(table([[plain([str("h")])]], rows).c[4][0][3].length, 200_000);
});

test("WeavonClient handles cancelToken cleanly and returns ResultCode.CANCELLED", () => {
  const active = new CancelToken();
  assert.equal(
    weavon.convert({ input: "*hi*", from: "markdown", to: "html", cancelToken: active }),
    "<p><em>hi</em></p>\n",
  );
  assert.ok(weavon.convertBytes({ input: "# Title", to: "pdf", cancelToken: active }).length > 0);
  assert.equal(weavon.diff({ old: "a b", new: "a c", cancelToken: active }).trim(), "a {~~b~>c~~}");
  assert.ok(weavon.chunk({ input: "# A\n\nBody.", cancelToken: active }).length >= 1);
  assert.ok(Array.isArray(weavon.lint({ input: "# A\n\nBody.", cancelToken: active })));
  const parsed = weavon.parse("*hi*", { from: "markdown", cancelToken: active });
  assert.equal(weavon.render(parsed, { to: "html", cancelToken: active }), "<p><em>hi</em></p>\n");
  assert.equal(
    weavon.transform("*hi*", { from: "markdown", to: "html", cancelToken: active }),
    "<p><em>hi</em></p>\n",
  );

  const cancelled = new CancelToken();
  cancelled.cancel();
  const isCancelled = (err) => err instanceof WeavonError && err.code === ResultCode.CANCELLED;
  assert.throws(() => weavon.convert({ input: "*hi*", to: "html", cancelToken: cancelled }), isCancelled);
  assert.throws(() => weavon.convertBytes({ input: "*hi*", to: "html", cancelToken: cancelled }), isCancelled);
  assert.throws(() => weavon.diff({ old: "a", new: "b", cancelToken: cancelled }), isCancelled);
  assert.throws(() => weavon.chunk({ input: "a", cancelToken: cancelled }), isCancelled);
  assert.throws(() => weavon.lint({ input: "a", cancelToken: cancelled }), isCancelled);
  assert.throws(() => weavon.parse("a", { cancelToken: cancelled }), isCancelled);
  assert.throws(() => weavon.render(parsed, { to: "html", cancelToken: cancelled }), isCancelled);
  assert.throws(() => weavon.transform("a", { to: "html", cancelToken: cancelled }), isCancelled);
});

test("WASM limits, standalone HTML generator metadata, and 80-deep HTML nesting", () => {
  assert.equal(MAX_INPUT_BYTES, 16 * 1024 * 1024);
  assert.equal(MAX_REQUEST_BYTES, 32 * 1024 * 1024);

  const nativeHtml = weavon.convert({ input: "# Title\n\nBody.", to: "html", standalone: true });
  assert.ok(nativeHtml.includes(`<meta name="generator" content="weavon ${weavon.version().version}" />`), nativeHtml);
  assert.ok(!nativeHtml.includes('content="pandoc "'), nativeHtml);

  const compatHtml = weavon.convert({
    input: "# Title\n\nBody.",
    to: "html",
    standalone: true,
    compat: "pandoc-3.14",
  });
  assert.ok(compatHtml.includes('<meta name="generator" content="pandoc 3.14" />'), compatHtml);

  const deepHtml = `${"<div>".repeat(80)}<p>nested</p>${"</div>".repeat(80)}`;
  const md = weavon.convert({ input: deepHtml, from: "html", to: "markdown" });
  assert.ok(md.includes("nested"), md);
});

test("convertWithLog and convertBytesWithLog return Pandoc-compatible warnings and binary output", () => {
  const clean = weavon.convertWithLog({ input: "*hi*", to: "html" });
  assert.equal(clean.output, "<p><em>hi</em></p>\n");
  assert.deepEqual(clean.log, []);

  const warned = weavon.convertWithLog({
    input: "[dup]: https://a.example\n[dup]: https://b.example\n\n[dup]\n",
    from: "markdown",
    to: "html",
  });
  assert.ok(warned.output.includes("https://b.example"), warned.output);
  assert.equal(warned.log.length, 1);
  assert.equal(warned.log[0].type, "DuplicateLinkReference");
  assert.equal(warned.log[0].verbosity, "WARNING");
  assert.equal(warned.log[0].contents, "[dup]");
  assert.equal(warned.log[0].line, 2);
  assert.equal(warned.log[0].column, 1);
  assert.match(warned.log[0].pretty, /Duplicate link reference/);

  const topLevel = convertWithLog("[dup]: https://a.example\n[dup]: https://b.example\n", {
    from: "markdown",
    to: "html",
  });
  assert.equal(topLevel.log[0].type, "DuplicateLinkReference");

  const pdfWithLog = weavon.convertWithLog({
    input: "[dup]: https://a.example\n[dup]: https://b.example\n\n# PDF\n",
    to: "pdf",
    sourceDateEpoch: 0,
  });
  assert.ok(pdfWithLog.output instanceof Uint8Array);
  assert.equal(latin1(pdfWithLog.output.subarray(0, 8)), "%PDF-1.7");
  assert.ok(pdfWithLog.log.some((entry) => entry.type === "DuplicateLinkReference"));

  const asBytes = weavon.convertBytesWithLog({ input: "*hi*", to: "html" });
  assert.ok(asBytes.output instanceof Uint8Array);
  assert.equal(new TextDecoder().decode(asBytes.output), "<p><em>hi</em></p>\n");
  assert.deepEqual(asBytes.log, []);

  const cancelled = new CancelToken();
  cancelled.cancel();
  assert.throws(
    () => weavon.convertWithLog({ input: "*hi*", to: "html", cancelToken: cancelled }),
    (err) => err instanceof WeavonError && err.code === ResultCode.CANCELLED,
  );
});

test("the WebAssembly client returns PDF diagnostics alongside its Pandoc log", async () => {
  const client = await loadWeavon(wasmPath);
  const options = { input: "<p>你好</p>", from: "html", to: "pdf", standalone: true };
  const result = client.convertBytesWithLog(options);
  assert.ok(result.output instanceof Uint8Array);
  assert.deepEqual(result.log, []);
  assert.ok(result.diagnostics.some((entry) => entry.code === "W_PDF_GLYPH_MISSING"));
});

test("extended Pandoc ConvertOptions work through WeavonClient", () => {
  const html = weavon.convert({
    input: "# One\n\n## Two\n\n<!-- secret -->\n\ncafé $x^2$\n",
    to: "html",
    standalone: true,
    toc: true,
    tocDepth: 2,
    numberSections: true,
    shiftHeadingLevelBy: 1,
    sectionDivs: true,
    idPrefix: "sec-",
    stripComments: true,
    ascii: true,
    htmlMathMethod: "mathjax",
    metadata: { title: "Injected" },
    variables: { lang: "es" },
    titlePrefix: "Docs",
  });
  assert.ok(html.includes('id="sec-TOC"'), html);
  assert.ok(html.includes('<section id="sec-one"'), html);
  assert.ok(html.includes("<h2"), html);
  assert.ok(!html.includes("secret"), html);
  assert.ok(!html.includes("café"), html);
  assert.ok(html.includes("\\(x^2\\)"), html);
  assert.ok(html.includes('lang="es"'), html);
  assert.ok(html.includes("<title>Docs &#x2013; Injected</title>"), html);

  const md = weavon.convert({
    input: "# Title\n\nVisit [site](https://example.com).\n",
    from: "markdown",
    to: "markdown",
    referenceLinks: true,
    setextHeaders: true,
    wrap: "none",
  });
  assert.ok(md.includes("Title\n====="), md);
  assert.ok(md.includes("[site]: https://example.com"), md);
});

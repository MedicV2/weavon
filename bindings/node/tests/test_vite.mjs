// Tests of the Vite and Rollup plugin against the real weavon_wasm.wasm.
//
//   WEAVON_WASM_PATH=.../weavon_wasm.wasm node --test bindings/node/tests/test_vite.mjs

import { test } from "node:test";
import assert from "node:assert/strict";
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { loadWeavon, ResultCode, WeavonError } from "../index.mjs";
import weavonDefault, { DEFAULT_FORMATS, metaToJson, weavonPlugin } from "../src/vite.mjs";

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

// Builds a minimal valid WebAssembly module exporting all required Weavon symbols
// where `weavon_wasm_convert` traps via `unreachable` (poisoning the instance).
function buildTrappingWasm() {
  const encodeU32 = (value) => {
    const out = [];
    let v = value >>> 0;
    do {
      let byte = v & 0x7f;
      v >>>= 7;
      if (v !== 0) byte |= 0x80;
      out.push(byte);
    } while (v !== 0);
    return out;
  };
  const encodeVec = (items) => [...encodeU32(items.length), ...items.flat()];
  const encodeStr = (text) => {
    const bytes = [...new TextEncoder().encode(text)];
    return [...encodeU32(bytes.length), ...bytes];
  };
  const section = (id, payload) => [id, ...encodeU32(payload.length), ...payload];

  // Type indices:
  // 0: () -> i32
  // 1: (i32) -> i32
  // 2: (i32, i32) -> i32
  // 3: (i32) -> ()
  // 4: (i32, i32) -> ()
  const types = [
    [0x60, 0x00, 0x01, 0x7f],
    [0x60, 0x01, 0x7f, 0x01, 0x7f],
    [0x60, 0x02, 0x7f, 0x7f, 0x01, 0x7f],
    [0x60, 0x01, 0x7f, 0x00],
    [0x60, 0x02, 0x7f, 0x7f, 0x00],
  ];
  const funcs = [
    ["weavon_wasm_alloc", 1, [0x41, 0x10, 0x0b]], // returns pointer 16
    ["weavon_wasm_dealloc", 4, [0x0b]], // noop
    ["weavon_wasm_result_code", 1, [0x00, 0x0b]], // unreachable
    ["weavon_wasm_result_ptr", 1, [0x00, 0x0b]],
    ["weavon_wasm_result_len", 1, [0x00, 0x0b]],
    ["weavon_wasm_result_free", 3, [0x0b]], // noop
    ["weavon_wasm_version", 0, [0x00, 0x0b]],
    ["weavon_wasm_sniff_format", 2, [0x00, 0x0b]],
    ["weavon_wasm_convert", 2, [0x00, 0x0b]], // traps!
    ["weavon_wasm_diff", 2, [0x00, 0x0b]],
    ["weavon_wasm_chunk", 2, [0x00, 0x0b]],
    ["weavon_wasm_lint", 2, [0x00, 0x0b]],
    ["weavon_wasm_inspect", 2, [0x00, 0x0b]],
    ["weavon_wasm_extract", 2, [0x00, 0x0b]],
    ["weavon_wasm_check", 2, [0x00, 0x0b]],
  ];

  const typeSection = section(1, encodeVec(types));
  const funcSection = section(3, encodeVec(funcs.map(([, typeIdx]) => [typeIdx])));
  const memorySection = section(5, encodeVec([[0x00, 0x01]]));
  const exports = [
    [...encodeStr("memory"), 0x02, 0x00],
    ...funcs.map(([name], index) => [...encodeStr(name), 0x00, ...encodeU32(index)]),
  ];
  const exportSection = section(7, encodeVec(exports));
  const bodies = funcs.map(([, , body]) => {
    const code = [0x00, ...body]; // 0 locals + instructions
    return [...encodeU32(code.length), ...code];
  });
  const codeSection = section(10, encodeVec(bodies));

  return new Uint8Array([
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
    ...typeSection,
    ...funcSection,
    ...memorySection,
    ...exportSection,
    ...codeSection,
  ]);
}

const POST = `---
title: The *first* post
tags: [one, two]
draft: false
author:
  name: Ada
---

# Hello

Some *text*.
`;

// Imports the generated module code, as Vite and Rollup would.
async function importModule(result) {
  return import(`data:text/javascript;base64,${Buffer.from(result.code).toString("base64")}`);
}

test("the default export is the plugin factory", () => {
  assert.equal(weavonDefault, weavonPlugin);
  const plugin = weavonPlugin();
  assert.equal(plugin.name, "weavon");
  assert.equal(plugin.enforce, "pre");
  assert.deepEqual(Object.keys(DEFAULT_FORMATS), [".md", ".markdown", ".html"]);
});

test("a Markdown file becomes a module with html, meta and source", async () => {
  const plugin = weavonPlugin();
  const result = await plugin.transform(POST, "/site/posts/first.md");
  const module = await importModule(result);
  const weavon = await loadWeavon();
  assert.equal(module.html, weavon.convert({ input: POST, from: "markdown", to: "html" }));
  assert.match(module.html, /<h1 id="hello">Hello<\/h1>/);
  assert.deepEqual(module.meta, {
    title: "The first post",
    tags: ["one", "two"],
    draft: false,
    author: { name: "Ada" },
  });
  assert.equal(module.source, POST);
  assert.deepEqual(module.default, { html: module.html, meta: module.meta, source: POST });
  assert.deepEqual(result.map, { mappings: "" });
});

test("an imported HTML file becomes a module, and an HTML entry page does not", async () => {
  const plugin = weavonPlugin();
  const page = "<h2>Title</h2><p>Body</p>";
  const module = await importModule(await plugin.transform(page, "/site/part.html"));
  assert.match(module.html, /<h2 id="title">Title<\/h2>/);
  const context = { getModuleInfo: (id) => ({ isEntry: id === "/site/index.html" }) };
  assert.equal(await plugin.transform.call(context, page, "/site/index.html"), null);
  assert.notEqual(await plugin.transform.call(context, page, "/site/part.html"), null);
});

test("other files and Vite queries are left alone", async () => {
  const plugin = weavonPlugin();
  assert.equal(await plugin.transform("x", "/site/main.js"), null);
  assert.equal(await plugin.transform("# A", "/site/a.md?raw"), null);
  assert.equal(await plugin.transform("# A", "/site/a.md?url"), null);
  assert.equal(await plugin.transform("# A", "/site/notes"), null);
  assert.notEqual(await plugin.transform("# A", "/site/a.MD?weavon"), null);
});

test("formats replaces the extension map", async () => {
  const plugin = weavonPlugin({ formats: { ".cmark": "commonmark" } });
  assert.equal(await plugin.transform("# A", "/site/a.md"), null);
  const module = await importModule(await plugin.transform("# Title\n", "C:\\site\\a.cmark"));
  assert.equal(module.html, "<h1>Title</h1>\n");
});

test("render passes writer options to the HTML output", async () => {
  const plugin = weavonPlugin({ render: { compat: "pandoc-3.14" } });
  const module = await importModule(await plugin.transform('"q"', "/a.md"));
  assert.equal(module.html, "<p>“q”</p>\n");
});

test("wasm takes the bytes of the module", async () => {
  const plugin = weavonPlugin({ wasm: readFileSync(wasmPath) });
  const module = await importModule(await plugin.transform("*a*", "/a.md"));
  assert.equal(module.html, "<p><em>a</em></p>\n");
});

test("rejected loadWeavon promise is cleared so later transforms recover", async () => {
  const dir = mkdtempSync(join(tmpdir(), "weavon-vite-retry-"));
  const targetWasm = join(dir, "weavon_wasm.wasm");
  try {
    const plugin = weavonPlugin({ wasm: targetWasm });
    await assert.rejects(plugin.transform("*a*", "/a.md"), (error) => {
      assert.ok(error instanceof WeavonError);
      assert.equal(error.code, ResultCode.INVALID_ARG);
      return true;
    });
    cpSync(wasmPath, targetWasm);
    const module = await importModule(await plugin.transform("*a*", "/a.md"));
    assert.equal(module.html, "<p><em>a</em></p>\n");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("WASM trap / PANIC resets the cached instance so the next transform reloads cleanly", async () => {
  const dir = mkdtempSync(join(tmpdir(), "weavon-vite-trap-"));
  const targetWasm = join(dir, "weavon_wasm.wasm");
  try {
    writeFileSync(targetWasm, buildTrappingWasm());
    const plugin = weavonPlugin({ wasm: targetWasm });
    await assert.rejects(plugin.transform("*a*", "/a.md"), (error) => {
      assert.ok(error instanceof WeavonError);
      assert.equal(error.code, ResultCode.PANIC);
      return true;
    });
    cpSync(wasmPath, targetWasm);
    const module = await importModule(await plugin.transform("*a*", "/a.md"));
    assert.equal(module.html, "<p><em>a</em></p>\n");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("bad options throw when the plugin is made", () => {
  assert.throws(() => weavonPlugin({ formats: { md: "markdown" } }), /lower case extensions/);
  assert.throws(() => weavonPlugin({ formats: { ".MD": "markdown" } }), /lower case extensions/);
  assert.throws(() => weavonPlugin({ render: { to: "latex" } }), /cannot set to/);
});

test("metaToJson keeps lists, maps and booleans and turns text into strings", () => {
  assert.deepEqual(
    metaToJson({
      t: "MetaMap",
      c: {
        a: { t: "MetaString", c: "x" },
        b: { t: "MetaList", c: [{ t: "MetaBool", c: true }] },
        c: { t: "MetaBlocks", c: [{ t: "Para", c: [{ t: "Str", c: "p" }] }] },
      },
    }),
    { a: "x", b: [true], c: "p" },
  );
});

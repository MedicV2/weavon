// Regression tests for weavon/ast declarations, WEAVON_NATIVE_PATH errors,
// and default WASM loader caching.

import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import * as astModule from "../ast.mjs";

const PKG_DIR = dirname(dirname(fileURLToPath(import.meta.url)));

test("weavon/ast package export points to ast.d.ts matching ast.mjs runtime exports", () => {
  const pkg = JSON.parse(readFileSync(join(PKG_DIR, "package.json"), "utf8"));
  assert.equal(pkg.exports["./ast"].types, "./ast.d.ts");
  assert.ok(pkg.files.includes("ast.d.ts"));

  const astDts = readFileSync(join(PKG_DIR, "ast.d.ts"), "utf8");
  const declaredValues = new Set(
    [...astDts.matchAll(/^export declare (?:const|function) (\w+)/gm)].map((m) => m[1]),
  );
  const runtimeExports = new Set(Object.keys(astModule));

  assert.deepEqual([...declaredValues].sort(), [...runtimeExports].sort());
  assert.equal("Document" in astModule, false);
  assert.equal("convert" in astModule, false);
  assert.equal("loadWeavon" in astModule, false);
});

test("each .d.ts declares each runtime export of its module", async () => {
  const modules = ["index", "src/adapters/records", "src/adapters/langchain", "src/adapters/llamaindex", "src/adapters/vercel"];
  for (const path of modules) {
    const runtime = await import(`../${path}.mjs`);
    const dts = readFileSync(join(PKG_DIR, `${path}.d.ts`), "utf8");
    const declared = new Set(
      [...dts.matchAll(/^export declare (?:const|function|class) (\w+)/gm)].map((m) => m[1]),
    );
    for (const [, names] of dts.matchAll(/^export \{([^}]*)\} from/gm)) {
      for (const name of names.split(",").map((part) => part.trim()).filter(Boolean)) {
        declared.add(name);
      }
    }
    assert.deepEqual([...declared].sort(), Object.keys(runtime).sort(), path);
  }
});

test("invalid explicit WEAVON_NATIVE_PATH fails with WeavonError and cause instead of falling back", () => {
  const indexUrl = pathToFileURL(join(PKG_DIR, "index.mjs")).href;
  const script = `
    try {
      await import(${JSON.stringify(indexUrl)});
      console.error("UNEXPECTED_SUCCESS");
      process.exit(2);
    } catch (err) {
      if (err?.name !== "WeavonError" || err?.code !== 1 || !err?.cause) {
        console.error("BAD_ERROR", err);
        process.exit(3);
      }
      console.log(err.message);
    }
  `;
  const stdout = execFileSync(process.execPath, ["--input-type=module", "-e", script], {
    env: { ...process.env, WEAVON_NATIVE_PATH: "/nonexistent/weavon-invalid.node" },
    encoding: "utf8",
  });
  assert.match(stdout, /WEAVON_NATIVE_PATH/);
});

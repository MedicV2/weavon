import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";

import {
  CancelToken,
  ResultCode,
  WeavonError,
  check,
  checkAsync,
  chunk,
  chunkAsync,
  convert,
  convertAsync,
  diff,
  diffAsync,
  extract,
  extractAsync,
  inspect,
  inspectAsync,
  loadWeavon,
  version,
} from "../index.mjs";

const DOC = "# Title\n\nSome text.\n\n- item\n";
const DOC_SHA256 = createHash("sha256").update(DOC).digest("hex");
const MAX_LATENCY_MS = 50;
const CANCEL_DELAY_MS = 5;
const TIMED_RUNS = 5;

function revision(source, sha256 = DOC_SHA256) {
  return { source, source_sha256: sha256, analysis_id: `weavon-${version().version}/blocks` };
}

function markdownSections(size) {
  const parts = [];
  let total = 0;
  for (let index = 0; total < size; index += 1) {
    const part =
      `# Section ${index}\n\nParagraph ${index} has *emphasis*, **strong text** and \`code\`.\n\n` +
      `- item with *emphasis*\n- item with \`code\`\n  - nested item ${index}\n\n` +
      `> A quote with **strong** text in section ${index}.\n\n` +
      `| Name | Value |\n|------|------:|\n| a | ${index} |\n\n`;
    parts.push(part);
    total += part.length;
  }
  return parts.join("");
}

function paragraphs(count) {
  const parts = [];
  for (let index = 0; index < count; index += 1) {
    if (index % 10 === 0) {
      parts.push(`## Part ${index}\n\n`);
    }
    for (let sentence = 0; sentence < 3; sentence += 1) {
      parts.push(
        `Paragraph ${index} sentence ${sentence} has *emphasis*, **strong text**, ` +
          `\`code ${sentence}\` and a [link](https://example.com/${index}). `,
      );
    }
    parts.push("\n\n");
  }
  return parts.join("");
}

const LARGE = markdownSections(2_000_000);
const OLD = paragraphs(1000);
const NEW = OLD.replaceAll("sentence 1", "line 1");

test("inspect gives each top-level block an address", () => {
  assert.deepEqual(inspect(DOC, { from: "markdown", source: "notes.md" }), {
    format: "markdown",
    blocks: 3,
    metadata: [],
    outline: [{ level: 1, id: "title", text: "Title", address: "notes.md#b1" }],
    revision: revision("notes.md"),
    parts: [
      { kind: "Header", address: "notes.md#b1" },
      { kind: "Para", address: "notes.md#b2" },
      { kind: "BulletList", address: "notes.md#b3" },
    ],
  });
});

test("a document with no source name has the source dash", () => {
  const inspected = inspect(new TextEncoder().encode(DOC), { from: "markdown" });
  assert.equal(inspected.revision.source, "-");
  assert.equal(inspected.parts[1].address, "-#b2");
});

test("extract gives one block or the whole document", () => {
  const whole = extract(DOC, { from: "markdown", source: "notes.md" });
  assert.equal(whole.text, DOC);
  assert.equal(whole.address, "notes.md");
  assert.equal(whole.truncated, false);
  const block = extract({ input: DOC, from: "markdown", source: "notes.md", address: "b2" });
  assert.equal(block.text, "Some text.");
  assert.equal(block.address, "notes.md#b2");
});

test("extract with a cap of 0 tokens gives an empty text", () => {
  const { text, tokens, truncated } = extract(DOC, { from: "markdown", tokens: 0 });
  assert.deepEqual({ text, tokens, truncated }, { text: "", tokens: 0, truncated: true });
});

test("extract gives the address errors of the MCP server", () => {
  assert.throws(
    () => extract(DOC, { from: "markdown", source: "notes.md", address: "b9" }),
    (error) =>
      error instanceof WeavonError &&
      error.code === ResultCode.INVALID_ARG &&
      error.message === "the document has no block b9; its blocks are b1 to b3",
  );
});

test("check gives each finding its address", () => {
  const text = "# A\n\nSee [x](#nowhere).\n";
  const checked = check(text, { from: "markdown", source: "a.md" });
  assert.deepEqual(checked.findings.map((finding) => finding.code), ["W005"]);
  assert.equal(checked.findings[0].address, "a.md#b2");
  assert.deepEqual(checked.revision, revision("a.md", createHash("sha256").update(text).digest("hex")));
});

test("the client gives the results of the module functions", async () => {
  const client = await loadWeavon();
  const options = { input: DOC, from: "markdown", source: "notes.md" };
  assert.deepEqual(client.inspect(options), inspect(options));
  assert.deepEqual(client.extract({ ...options, address: "b2" }), extract({ ...options, address: "b2" }));
  assert.deepEqual(client.check(options), check(options));
});

test("the async calls give the results of the sync calls", async () => {
  const token = new CancelToken();
  const options = { from: "markdown", source: "notes.md", cancelToken: token };
  assert.deepEqual(await inspectAsync(DOC, options), inspect(DOC, options));
  assert.deepEqual(await extractAsync(DOC, { ...options, address: "b2" }), extract(DOC, { ...options, address: "b2" }));
  assert.deepEqual(await checkAsync(DOC, options), check(DOC, options));
  const signal = new AbortController().signal;
  assert.deepEqual(await chunkAsync(DOC, { from: "markdown", signal }), chunk(DOC, { from: "markdown" }));
  assert.deepEqual(
    await diffAsync("old text", "new text", { signal }),
    diff("old text", "new text"),
  );
  assert.equal(
    await convertAsync(DOC, { from: "markdown", to: "html", signal }),
    convert(DOC, { from: "markdown", to: "html" }),
  );
});

const CALLS = {
  inspect: (stop) => inspectAsync(LARGE, { from: "markdown", ...stop }),
  extract: (stop) => extractAsync(LARGE, { from: "markdown", ...stop }),
  check: (stop) => checkAsync(LARGE, { from: "markdown", ...stop }),
  chunk: (stop) => chunkAsync(LARGE, { from: "markdown", ...stop }),
  diff: (stop) => diffAsync(OLD, NEW, { from: "markdown", ...stop }),
  convert: (stop) => convertAsync(LARGE, { from: "markdown", to: "html", ...stop }),
};

function isCancelled(error) {
  return error instanceof WeavonError && error.code === ResultCode.CANCELLED;
}

async function cancelLatency(call, delay, kind = "token") {
  for (;;) {
    const controller = new AbortController();
    const token = new CancelToken();
    const stop = kind === "token" ? { cancelToken: token } : { signal: controller.signal };
    let cancelledAt;
    const timer = setTimeout(() => {
      cancelledAt = performance.now();
      if (kind === "token") {
        token.cancel();
      } else {
        controller.abort();
      }
    }, delay);
    try {
      await call(stop);
    } catch (error) {
      const returnedAt = performance.now();
      clearTimeout(timer);
      assert.ok(isCancelled(error), String(error));
      assert.ok(cancelledAt !== undefined, "the call stopped before the cancel");
      return returnedAt - cancelledAt;
    }
    clearTimeout(timer);
    assert.ok(delay > 1, "the call ended before each cancel");
    delay /= 2;
  }
}

test("a cancelled token or an aborted signal stops each async call", async () => {
  const token = new CancelToken();
  token.cancel();
  for (const [name, call] of Object.entries(CALLS)) {
    await assert.rejects(call({ cancelToken: token }), isCancelled, name);
    await assert.rejects(call({ signal: AbortSignal.abort() }), isCancelled, name);
  }
});

test("a cancel stops each async call while it runs", async () => {
  for (const call of Object.values(CALLS)) {
    await cancelLatency(call, CANCEL_DELAY_MS, "token");
    await cancelLatency(call, CANCEL_DELAY_MS, "signal");
  }
});

test(
  `each async call returns within ${MAX_LATENCY_MS} ms of a cancel`,
  { skip: process.env.WEAVON_TIMING ? false : "set WEAVON_TIMING to measure the time" },
  async () => {
    for (const [name, call] of Object.entries(CALLS)) {
      const started = performance.now();
      await call({ cancelToken: new CancelToken() });
      const full = performance.now() - started;
      let worst = 0;
      for (let point = 1; point <= TIMED_RUNS; point += 1) {
        worst = Math.max(worst, await cancelLatency(call, (full * point) / (TIMED_RUNS + 1)));
      }
      assert.ok(worst < MAX_LATENCY_MS, `${name} returned ${worst.toFixed(1)} ms after the cancel`);
    }
  },
);

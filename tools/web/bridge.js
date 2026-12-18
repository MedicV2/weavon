"use strict";

const WeavonBridge = (() => {
  const binary = new Set(["pdf", "docx", "odt", "epub", "pptx"]);

  async function server(base) {
    const endpoint = path => new URL(path, base);
    const health = await fetch(endpoint("/healthz"), { redirect: "error" });
    if (!health.ok) throw new Error("The server is unavailable.");
    const info = await health.json();
    if (info.mode !== "native") throw new Error("Start a native Weavon server.");

    async function post(path, params, body) {
      const url = endpoint("/v1/" + path);
      url.search = new URLSearchParams(params);
      const response = await fetch(url, {
        method: "POST",
        headers: { "Content-Type": path === "diff" ? "application/json" : "application/octet-stream" },
        body,
        redirect: "error",
      });
      if (!response.ok) {
        const reason = await response.json().catch(() => null);
        throw new Error(reason?.error || "The server returned HTTP " + response.status + ".");
      }
      return response;
    }

    return {
      version: info.version,
      async convert({ input, from, to }) {
        const response = await post("convert", { from, to }, input);
        return binary.has(to) ? new Uint8Array(await response.arrayBuffer()) : response.text();
      },
      async diff({ old, new: revision, from }) {
        const body = JSON.stringify({ old, new: revision, old_from: from, new_from: from, to: "html" });
        return (await post("diff", {}, body)).text();
      },
      async lint({ input, from }) {
        return (await post("lint", { from, format: "json" }, input)).json();
      },
      async chunk({ input, from, maxTokens }) {
        const response = await post("chunk", { from, max_tokens: maxTokens, overlap: 0 }, input);
        return (await response.text()).split("\n").filter(Boolean).map(line => JSON.parse(line));
      },
    };
  }

  function offline(wasm) {
    const { version, features } = wasm.version();
    return {
      version,
      features,
      sniff: input => wasm.sniffFormat(input),
      convert: options => binary.has(options.to) ? wasm.convertBytes(options) : wasm.convert(options),
      diff: options => wasm.diff({ ...options, to: "html" }),
      lint: options => wasm.lint({ ...options, format: "json" }),
      chunk: options => wasm.chunk({ ...options, overlapTokens: 0 }),
    };
  }

  async function connect(mode, url) {
    if (mode === "server") return server(url);
    if (globalThis.loadWeavon) return offline(await globalThis.loadWeavon());
    if (url.protocol !== "file:") {
      const { createWeavon } = await import("./weavon.mjs");
      return offline(await createWeavon(fetch(new URL("weavon_wasm.wasm", url), { redirect: "error" })));
    }
    throw new Error("The local WebAssembly bundle is missing.");
  }

  return { connect, offline, server, binary };
})();

if (typeof module !== "undefined") module.exports = WeavonBridge;

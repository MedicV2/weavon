// Weavon for Node.js and browsers. It converts documents in the process, with
// no subprocess and no npm dependency (ADR 29).
//
// In Node.js, when the compiled N-API native addon (`weavon.node`) is present,
// operations run zero-copy in-process via Rust. Otherwise, Weavon falls back
// seamlessly to the WebAssembly module (`weavon_wasm.wasm`).
//
//   import { backend, Document, CancelToken, convertAsync, loadWeavon, walk } from "weavon";
//   const doc = Document.parse("# Hi\n\n*world*", { from: "markdown" });
//   doc.walk({ Str: (n) => ({ t: "Str", c: n.c.toUpperCase() }) });
//   const html = doc.toFormat("html");

import {
  createWeavon as createCoreWeavon,
  MAX_INPUT_BYTES,
  MAX_REQUEST_BYTES,
  WeavonWasm,
  WeavonError,
  ResultCode,
} from "./core.mjs";
import { walk, stringify } from "./ast.mjs";

export * from "./ast.mjs";
export { MAX_INPUT_BYTES, MAX_REQUEST_BYTES, WeavonError, ResultCode };

const strictDecoder = new TextDecoder("utf-8", { fatal: true });
const textDecoder = new TextDecoder("utf-8");

const BLOCK_TYPES = new Set([
  "Plain", "Para", "LineBlock", "CodeBlock", "RawBlock", "BlockQuote", "OrderedList",
  "BulletList", "DefinitionList", "Header", "HorizontalRule", "Table", "Figure", "Div",
]);
const INLINE_TYPES = new Set([
  "Str", "Emph", "Underline", "Strong", "Strikeout", "Superscript", "Subscript",
  "SmallCaps", "Quoted", "Cite", "Code", "Space", "SoftBreak", "LineBreak", "Math",
  "RawInline", "Link", "Image", "Note", "Span",
]);
const BINARY_OUTPUT_FORMATS = new Set(["pdf", "docx", "odt", "epub", "epub2", "epub3", "pptx"]);

// ---------------------------------------------------------------------------
// Native N-API addon auto-detection (Node.js only; skipped cleanly in browsers)

function tryLoadNativeAddon(req) {
  const envPath = globalThis.process?.env?.WEAVON_NATIVE_PATH;
  if (envPath) {
    let mod;
    try {
      mod = req(envPath);
    } catch (cause) {
      const detail = cause instanceof Error ? cause.message : String(cause);
      throw new WeavonError(
        `could not load the native addon from WEAVON_NATIVE_PATH (${envPath}): ${detail}`,
        ResultCode.INVALID_ARG,
        { cause },
      );
    }
    if (!mod || typeof mod.Document !== "function" || typeof mod.convert !== "function") {
      throw new WeavonError(
        `WEAVON_NATIVE_PATH (${envPath}) did not export a valid Weavon native addon.`,
        ResultCode.INVALID_ARG,
      );
    }
    return mod;
  }
  const candidates = ["./weavon.node"];
  if (globalThis.process?.platform && globalThis.process?.arch) {
    candidates.push(`./weavon.${globalThis.process.platform}-${globalThis.process.arch}.node`);
  }
  for (const candidate of candidates) {
    try {
      const mod = req(candidate);
      if (mod && typeof mod.Document === "function" && typeof mod.convert === "function") {
        return mod;
      }
    } catch {
      // Candidate absent or incompatible; try next.
    }
  }
  return null;
}

let nativeAddon = null;
if (
  typeof globalThis.process !== "undefined" &&
  globalThis.process.versions?.node &&
  import.meta.url.startsWith("file:")
) {
  try {
    const { createRequire } = await import("node:module");
    nativeAddon = tryLoadNativeAddon(createRequire(import.meta.url));
  } catch (error) {
    if (error instanceof WeavonError && globalThis.process?.env?.WEAVON_NATIVE_PATH) {
      throw error;
    }
    nativeAddon = null;
  }
}

/** Returns `"native"` when the N-API addon is loaded, or `"wasm"` for the WebAssembly fallback. */
export function backend() {
  return nativeAddon !== null ? "native" : "wasm";
}

function wrapNativeError(error) {
  if (error instanceof WeavonError) {
    return error;
  }
  if (error && typeof error === "object" && typeof error.code === "string") {
    switch (error.code) {
      case "InvalidArg":
        return new WeavonError(error.message, ResultCode.INVALID_ARG);
      case "StringExpected":
        return new WeavonError(error.message, ResultCode.UTF8);
      case "Cancelled":
        return new WeavonError(error.message, ResultCode.CANCELLED);
      case "Timeout":
        return new WeavonError(error.message, ResultCode.TIMEOUT);
      case "GenericFailure":
        return new WeavonError(error.message, ResultCode.CONVERT);
      default:
        break;
    }
  }
  return error;
}

function callNative(fn) {
  try {
    return fn();
  } catch (error) {
    throw wrapNativeError(error);
  }
}

// ---------------------------------------------------------------------------
// CancelToken (native N-API class or pure-JS fallback)

class FallbackCancelToken {
  #cancelled = false;

  cancel() {
    this.#cancelled = true;
  }

  get isCancelled() {
    return this.#cancelled;
  }
}

/** Cooperative cancellation token for sync and async Weavon conversions. */
export const CancelToken = nativeAddon !== null ? nativeAddon.CancelToken : FallbackCancelToken;

function checkNotCancelled(token) {
  if (token && token.isCancelled) {
    throw new WeavonError("The conversion was cancelled.", ResultCode.CANCELLED);
  }
}

function emitProgress(progress, stage) {
  if (typeof progress === "function") {
    try {
      progress({ stage, fileIndex: undefined, fileTotal: undefined, message: undefined });
    } catch (error) {
      const msg = error instanceof Error ? error.message : String(error);
      throw new WeavonError(`progress callback failed: ${msg}`, ResultCode.CONVERT);
    }
  }
}

const DOC_BUSY_MSG = "Document is busy (active operation or walk in progress)";

/**
 * Normalizes `ArrayBuffer` and any `ArrayBufferView` (`DataView`, `Int8Array`,
 * `Uint16Array`, `Uint8Array`, `Buffer`, etc.) into a `Uint8Array` view before
 * passing binary input into the N-API addon.
 */
function normalizeNativeInput(input) {
  if (typeof input === "string" || input instanceof Uint8Array) {
    return input;
  }
  if (input instanceof ArrayBuffer) {
    return new Uint8Array(input);
  }
  if (ArrayBuffer.isView(input)) {
    return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
  }
  return input;
}

// ---------------------------------------------------------------------------
// Synchronous WASM loader for Node fallback APIs (`Document.parse`, `convert`, etc.)

const DEV_WASM_PATHS = [
  "../../target/wasm32-unknown-unknown/dist/weavon_wasm.wasm",
  "../../target/wasm32-unknown-unknown/dist-wasm/weavon_wasm.wasm",
  "../../target/wasm32-unknown-unknown/release/weavon_wasm.wasm",
  "../../target/wasm32-unknown-unknown/debug/weavon_wasm.wasm",
];

let syncWasmModule = null;
let syncWasmClient = null;
let nodeFsSync = null;
let workerThreads = null;
if (
  typeof globalThis.process !== "undefined" &&
  globalThis.process.versions?.node &&
  import.meta.url.startsWith("file:")
) {
  try {
    nodeFsSync = await import("node:fs");
    workerThreads = await import("node:worker_threads");
  } catch {
    nodeFsSync = null;
    workerThreads = null;
  }
}

function placeholderImports(module) {
  const imports = {};
  for (const { module: name, name: field, kind } of WebAssembly.Module.imports(module)) {
    if (kind !== "function" || !name.startsWith("__wbindgen")) {
      throw new WeavonError(
        `the module needs the import ${name}.${field}, and weavon does not have it.`,
        ResultCode.INVALID_ARG,
      );
    }
    imports[name] ??= {};
    imports[name][field] = () => {
      throw new WeavonError(`the module called ${name}.${field}, which is not available.`, ResultCode.PANIC);
    };
  }
  return imports;
}

function resolveDefaultWasmPathSync() {
  const envPath = globalThis.process?.env?.WEAVON_WASM_PATH;
  if (envPath) {
    return envPath;
  }
  if (nodeFsSync && import.meta.url.startsWith("file:")) {
    const candidates = [
      new URL("./weavon_wasm.wasm", import.meta.url),
      ...DEV_WASM_PATHS.map((relative) => new URL(relative, import.meta.url)),
    ];
    for (const candidate of candidates) {
      try {
        if (nodeFsSync.statSync(candidate).isFile()) {
          return candidate;
        }
      } catch {
        // Candidate absent; try next.
      }
    }
  }
  throw new WeavonError(
    "could not find weavon_wasm.wasm next to the package or in WEAVON_WASM_PATH.",
    ResultCode.INVALID_ARG,
  );
}

function getSyncWasmClient() {
  if (syncWasmClient !== null) {
    return syncWasmClient;
  }
  if (!nodeFsSync) {
    throw new WeavonError(
      "synchronous WASM fallback requires Node.js; use await createWeavon(...) in browsers.",
      ResultCode.INVALID_ARG,
    );
  }
  const wasmPath = resolveDefaultWasmPathSync();
  let bytes;
  try {
    bytes = nodeFsSync.readFileSync(wasmPath);
  } catch (error) {
    throw new WeavonError(`could not read the module at ${String(wasmPath)}: ${error.message}`, ResultCode.INVALID_ARG);
  }
  const module = new WebAssembly.Module(bytes);
  const instance = new WebAssembly.Instance(module, placeholderImports(module));
  syncWasmClient = new WeavonClient(new WeavonWasm(instance));
  syncWasmModule = module;
  return syncWasmClient;
}

function cancelledError(cause) {
  return new WeavonError("The conversion was cancelled.", ResultCode.CANCELLED, { cause });
}

function checkNotStopped(cancelToken, signal) {
  checkNotCancelled(cancelToken);
  if (signal?.aborted) {
    throw cancelledError(signal.reason);
  }
}

function runStoppable(operation, request, cancelToken, signal) {
  checkNotStopped(cancelToken, signal);
  if (workerThreads === null) {
    throw new WeavonError("a call that can stop needs Node.js worker threads.", ResultCode.INVALID_ARG);
  }
  getSyncWasmClient();
  const worker = new workerThreads.Worker(new URL("./src/worker.mjs", import.meta.url), {
    workerData: { module: syncWasmModule, operation, request },
  });
  return new Promise((resolve, reject) => {
    let done = false;
    let stopping = false;
    let poll;
    const finish = (settle, value) => {
      if (done) {
        return;
      }
      done = true;
      clearInterval(poll);
      signal?.removeEventListener("abort", stop);
      settle(value);
    };
    const stop = () => {
      if (stopping) {
        return;
      }
      stopping = true;
      clearInterval(poll);
      const error = cancelledError(signal?.aborted ? signal.reason : undefined);
      worker.terminate().then(
        () => finish(reject, error),
        () => finish(reject, error),
      );
    };
    if (cancelToken) {
      poll = setInterval(() => cancelToken.isCancelled && stop(), 1);
    }
    signal?.addEventListener("abort", stop, { once: true });
    worker.once("message", ({ result, error }) => {
      if (error) {
        finish(reject, new WeavonError(error.message, error.code));
      } else {
        finish(resolve, result);
      }
    });
    worker.once("error", (error) => finish(reject, new WeavonError(error.message, ResultCode.PANIC, { cause: error })));
    worker.once("exit", (code) => {
      if (!stopping) {
        finish(reject, new WeavonError(`the worker stopped with exit code ${code}.`, ResultCode.PANIC));
      }
    });
  });
}

// ---------------------------------------------------------------------------
// Selective-conversion walker fallback (for WASM mode)

function metaValueToPlain(value) {
  switch (value?.t) {
    case "MetaMap":
      return Object.fromEntries(Object.entries(value.c).map(([k, v]) => [k, metaValueToPlain(v)]));
    case "MetaList":
      return value.c.map(metaValueToPlain);
    case "MetaBool":
      return Boolean(value.c);
    case "MetaString":
      return String(value.c);
    default:
      return stringify(value);
  }
}

function applySelectiveWalkWasm(astDoc, callbacks) {
  if (callbacks === null || typeof callbacks !== "object" || Array.isArray(callbacks)) {
    throw new WeavonError("walk callbacks must be an object.", ResultCode.INVALID_ARG);
  }
  const blockCbs = new Map();
  const inlineCbs = new Map();
  let anyBlock = null;
  let anyInline = null;

  for (const [key, fn] of Object.entries(callbacks)) {
    if (fn === undefined || fn === null) continue;
    if (typeof fn !== "function") {
      throw new WeavonError(`callback for '${key}' must be a function.`, ResultCode.INVALID_ARG);
    }
    if (key === "Block" || key === "block") {
      anyBlock = fn;
    } else if (key === "Inline" || key === "inline") {
      anyInline = fn;
    } else if (BLOCK_TYPES.has(key)) {
      blockCbs.set(key, fn);
    } else if (INLINE_TYPES.has(key)) {
      inlineCbs.set(key, fn);
    } else {
      throw new WeavonError(`unknown AST node type '${key}' in walk callbacks.`, ResultCode.INVALID_ARG);
    }
  }

  if (blockCbs.size === 0 && inlineCbs.size === 0 && !anyBlock && !anyInline) {
    return astDoc;
  }

  const normalizeResult = (res, kindSet, label) => {
    if (res === undefined || res === null) return undefined;
    if (Array.isArray(res)) {
      for (const item of res) {
        if (!item || typeof item !== "object" || !kindSet.has(item.t)) {
          throw new WeavonError(`expected ${label} node in returned array.`, ResultCode.INVALID_ARG);
        }
      }
      return res;
    }
    if (typeof res === "object" && kindSet.has(res.t)) {
      return res;
    }
    throw new WeavonError(`expected ${label} node or array from callback.`, ResultCode.INVALID_ARG);
  };

  return walk(astDoc, {
    block:
      blockCbs.size > 0 || anyBlock
        ? (node) => {
            const cb = blockCbs.get(node.t) ?? anyBlock;
            if (!cb) return undefined;
            return normalizeResult(cb(node), BLOCK_TYPES, "Block");
          }
        : undefined,
    inline:
      inlineCbs.size > 0 || anyInline
        ? (node) => {
            const cb = inlineCbs.get(node.t) ?? anyInline;
            if (!cb) return undefined;
            return normalizeResult(cb(node), INLINE_TYPES, "Inline");
          }
        : undefined,
  });
}

function toBuffer(bytes) {
  if (typeof globalThis.Buffer === "function") {
    return globalThis.Buffer.isBuffer(bytes) ? bytes : globalThis.Buffer.from(bytes);
  }
  return bytes;
}

function baseFormat(name) {
  return String(name).split(/[+-]/, 1)[0].toLowerCase();
}

// ---------------------------------------------------------------------------
// Managed Document class (zero-copy Rust AST on native, AST+WASM on fallback)

/**
 * In-memory Weavon document. On the native backend, holds the Rust `Pandoc` AST
 * directly (`Arc<Mutex<Option<Pandoc>>>`) with zero-copy selective-conversion `walk()`.
 */
export class Document {
  #native;
  #ast;
  #busy = false;

  constructor(nativeDoc, astDoc) {
    this.#native = nativeDoc;
    this.#ast = astDoc;
  }

  #assertNotBusy() {
    if (this.#busy) {
      throw new WeavonError(DOC_BUSY_MSG, ResultCode.CONVERT);
    }
  }

  /** Parses text or binary input into a managed `Document`. */
  static parse(input, options) {
    if (nativeAddon !== null) {
      const inner = callNative(() =>
        nativeAddon.Document.parse(normalizeNativeInput(input), normalizeNativeMedia(options)),
      );
      return new Document(inner, null);
    }
    const opts = options ?? {};
    checkNotCancelled(opts.cancelToken);
    emitProgress(opts.progress, "read");
    const client = getSyncWasmClient();
    const { cancelToken, progress, ...parseOpts } = opts;
    void cancelToken;
    void progress;
    const astDoc = client.parse(input, parseOpts);
    checkNotCancelled(opts.cancelToken);
    return new Document(null, astDoc);
  }

  /** Renders this document to `to` format (`string` for text, `Buffer` for binary). */
  toFormat(to, options) {
    if (this.#native !== null) {
      return callNative(() => this.#native.toFormat(to, normalizeNativeMedia(options)));
    }
    this.#assertNotBusy();
    const opts = options ?? {};
    checkNotCancelled(opts.cancelToken);
    emitProgress(opts.progress, "write");
    const { cancelToken, progress, ...renderOpts } = opts;
    void cancelToken;
    void progress;
    const client = getSyncWasmClient();
    const bytes = client.renderBytes(this.#ast, { ...renderOpts, to });
    checkNotCancelled(opts.cancelToken);
    if (BINARY_OUTPUT_FORMATS.has(baseFormat(to))) {
      return toBuffer(bytes);
    }
    try {
      return strictDecoder.decode(bytes);
    } catch {
      return toBuffer(bytes);
    }
  }

  /** Renders this document to PDF bytes using the embedded PDF engine. */
  toPdf(options) {
    if (this.#native !== null) {
      return callNative(() => this.#native.toPdf(normalizeNativeMedia(options)));
    }
    this.#assertNotBusy();
    const opts = options ?? {};
    checkNotCancelled(opts.cancelToken);
    emitProgress(opts.progress, "layout");
    let target = this.#ast;
    if (opts.preset !== undefined || opts.standard !== undefined || opts.css !== undefined) {
      target = structuredClone(this.#ast);
      target.meta ??= {};
      if (opts.preset !== undefined) {
        target.meta["pdf-preset"] = { t: "MetaString", c: String(opts.preset) };
      }
      if (opts.standard !== undefined) {
        target.meta["pdf-standard"] = Array.isArray(opts.standard)
          ? { t: "MetaList", c: opts.standard.map((s) => ({ t: "MetaString", c: String(s) })) }
          : { t: "MetaString", c: String(opts.standard) };
      }
      if (opts.css !== undefined) {
        target.meta["pdf-css"] = { t: "MetaString", c: String(opts.css) };
      }
    }
    emitProgress(opts.progress, "write");
    const bytes = getSyncWasmClient().renderBytes(target, {
      to: "pdf",
      sourceDateEpoch: opts.sourceDateEpoch,
    });
    checkNotCancelled(opts.cancelToken);
    return toBuffer(bytes);
  }

  /** Serializes this document to Pandoc JSON text. */
  toJson() {
    if (this.#native !== null) {
      return callNative(() => this.#native.toJson());
    }
    this.#assertNotBusy();
    return JSON.stringify(this.#ast);
  }

  /** Returns the number of top-level blocks in this document. */
  blockCount() {
    if (this.#native !== null) {
      return callNative(() => this.#native.blockCount());
    }
    this.#assertNotBusy();
    return this.#ast.blocks.length;
  }

  /** Returns document metadata as a plain JS object. */
  meta() {
    if (this.#native !== null) {
      return callNative(() => this.#native.meta());
    }
    this.#assertNotBusy();
    return Object.fromEntries(
      Object.entries(this.#ast.meta ?? {}).map(([k, v]) => [k, metaValueToPlain(v)]),
    );
  }

  /**
   * Walks the document in-process, converting ONLY AST nodes whose type name
   * appears in `callbacks`, and applies returned edits atomically.
   */
  walk(callbacks) {
    if (this.#native !== null) {
      callNative(() => this.#native.walk(callbacks));
      return this;
    }
    this.#assertNotBusy();
    this.#busy = true;
    try {
      this.#ast = applySelectiveWalkWasm(this.#ast, callbacks);
    } finally {
      this.#busy = false;
    }
    return this;
  }

  /** Splits this document into RAG chunks. */
  chunks(options) {
    if (this.#native !== null) {
      return callNative(() => this.#native.chunks(options));
    }
    this.#assertNotBusy();
    const opts = options ?? {};
    checkNotCancelled(opts.cancelToken);
    return getSyncWasmClient().chunk({
      input: JSON.stringify(this.#ast),
      from: "json",
      maxTokens: opts.maxTokens,
      overlapTokens: opts.overlapTokens ?? opts.overlap ?? 0,
      clean: opts.clean,
    });
  }

  /** Lints this document and returns findings (or SARIF/human output). */
  lint(options) {
    if (this.#native !== null) {
      return callNative(() => this.#native.lint(options));
    }
    this.#assertNotBusy();
    const opts = options ?? {};
    checkNotCancelled(opts.cancelToken);
    return getSyncWasmClient().lint({
      input: JSON.stringify(this.#ast),
      from: "json",
      format: opts.format,
    });
  }
}

// ---------------------------------------------------------------------------
// Top-level convenience functions (auto-dispatching native vs WASM)

function splitInputAndOptions(inputOrOptions, maybeOptions) {
  if (
    maybeOptions === undefined &&
    inputOrOptions !== null &&
    typeof inputOrOptions === "object" &&
    !ArrayBuffer.isView(inputOrOptions) &&
    !(inputOrOptions instanceof ArrayBuffer) &&
    ("input" in inputOrOptions || "inputBase64" in inputOrOptions)
  ) {
    const { input, inputBase64, ...rest } = inputOrOptions;
    if (input !== undefined && inputBase64 !== undefined) {
      throw new WeavonError("give input or inputBase64, not both.", ResultCode.INVALID_ARG);
    }
    const resolved =
      input !== undefined
        ? input
        : typeof globalThis.Buffer === "function"
          ? globalThis.Buffer.from(inputBase64, "base64")
          : Uint8Array.from(atob(inputBase64), (c) => c.charCodeAt(0));
    return [resolved, rest];
  }
  return [inputOrOptions, maybeOptions ?? {}];
}

function normalizeNativeMedia(options) {
  if (!options?.media || typeof options.media !== "object") {
    return options;
  }
  if (Array.isArray(options.media) || ArrayBuffer.isView(options.media) || options.media instanceof ArrayBuffer) {
    throw new WeavonError(
      "the media option must be an object that maps paths to files.",
      ResultCode.INVALID_ARG,
    );
  }
  const media = {};
  for (const [path, value] of Object.entries(options.media)) {
    if (typeof value === "string" && typeof globalThis.Buffer === "function") {
      media[path] = globalThis.Buffer.from(value, "base64");
    } else {
      media[path] = normalizeNativeInput(value);
    }
  }
  return { ...options, media };
}

/** Returns version metadata (`version`, `pandoc_version`, `features`). */
export function version() {
  if (nativeAddon !== null) {
    return callNative(() => nativeAddon.version());
  }
  return getSyncWasmClient().version();
}

/** Synchronously converts a document (`string` for text formats, `Buffer` for binary formats). */
export function convert(input, options) {
  const [data, opts] = splitInputAndOptions(input, options);
  if (nativeAddon !== null) {
    return callNative(() =>
      nativeAddon.convert(normalizeNativeInput(data), normalizeNativeMedia(opts)),
    );
  }
  checkNotCancelled(opts.cancelToken);
  emitProgress(opts.progress, "read");
  const { cancelToken, progress, ...wasmOpts } = opts;
  void cancelToken;
  void progress;
  const bytes = getSyncWasmClient().convertBytes({ ...wasmOpts, input: data });
  emitProgress(opts.progress, "write");
  checkNotCancelled(opts.cancelToken);
  if (BINARY_OUTPUT_FORMATS.has(baseFormat(wasmOpts.to ?? "html"))) {
    return toBuffer(bytes);
  }
  try {
    return strictDecoder.decode(bytes);
  } catch {
    return toBuffer(bytes);
  }
}

/**
 * Synchronously converts a document and returns `{ output, log }`, where
 * `output` is a `string` for text formats or a `Buffer` (or `Uint8Array` in
 * browsers) for binary formats, and `log` is the Pandoc-compatible structured
 * warning/info log array. The WebAssembly backend also returns `diagnostics`.
 */
export function convertWithLog(input, options) {
  const [data, opts] = splitInputAndOptions(input, options);
  if (nativeAddon !== null) {
    if (typeof nativeAddon.convertWithLog !== "function") {
      throw new WeavonError(
        "the loaded native addon does not support convertWithLog.",
        ResultCode.INVALID_ARG,
      );
    }
    return callNative(() =>
      nativeAddon.convertWithLog(normalizeNativeInput(data), normalizeNativeMedia(opts)),
    );
  }
  checkNotCancelled(opts.cancelToken);
  emitProgress(opts.progress, "read");
  const { cancelToken, progress, ...wasmOpts } = opts;
  void cancelToken;
  void progress;
  const { output, log, diagnostics } = getSyncWasmClient().convertWithLog({ ...wasmOpts, input: data });
  emitProgress(opts.progress, "write");
  checkNotCancelled(opts.cancelToken);
  return {
    output: typeof output === "string" ? output : toBuffer(output),
    log,
    diagnostics,
  };
}

let defaultAsyncClientKey = null;
let defaultAsyncClientPromise = null;

function getDefaultAsyncClient() {
  const key = globalThis.process?.env?.WEAVON_WASM_PATH ?? "";
  if (defaultAsyncClientPromise === null || defaultAsyncClientKey !== key) {
    defaultAsyncClientKey = key;
    defaultAsyncClientPromise = loadWeavon().catch((error) => {
      if (defaultAsyncClientKey === key) {
        defaultAsyncClientPromise = null;
      }
      throw error;
    });
  }
  return defaultAsyncClientPromise;
}

/**
 * Asynchronously converts a document. On the native backend this runs on the libuv
 * thread pool off the JS event loop so `CancelToken.cancel()` can cancel in-flight work.
 */
export async function convertAsync(input, options) {
  const [data, { signal, ...opts }] = splitInputAndOptions(input, options);
  if (nativeAddon !== null) {
    checkNotStopped(opts.cancelToken, signal);
    const cancelToken = opts.cancelToken ?? (signal ? new CancelToken() : undefined);
    const cancel = () => cancelToken.cancel();
    signal?.addEventListener("abort", cancel, { once: true });
    try {
      return await nativeAddon.convertAsync(
        normalizeNativeInput(data),
        normalizeNativeMedia(cancelToken === undefined ? opts : { ...opts, cancelToken }),
      );
    } catch (error) {
      throw wrapNativeError(error);
    } finally {
      signal?.removeEventListener("abort", cancel);
    }
  }
  checkNotStopped(opts.cancelToken, signal);
  const stoppable = opts.cancelToken !== undefined || signal !== undefined;
  const client = stoppable ? null : await getDefaultAsyncClient();
  checkNotCancelled(opts.cancelToken);
  emitProgress(opts.progress, "read");
  const { cancelToken, progress, ...wasmOpts } = opts;
  void progress;
  const request = { ...wasmOpts, input: data };
  const bytes = stoppable
    ? await runStoppable("convertBytes", request, cancelToken, signal)
    : client.convertBytes(request);
  emitProgress(opts.progress, "write");
  checkNotCancelled(opts.cancelToken);
  if (BINARY_OUTPUT_FORMATS.has(baseFormat(wasmOpts.to ?? "html"))) {
    return toBuffer(bytes);
  }
  try {
    return strictDecoder.decode(bytes);
  } catch {
    return toBuffer(bytes);
  }
}

/** Compares two documents block-by-block and word-by-word. */
export function diff(oldInput, newInput, options) {
  const [oldData, newData, opts] = diffArguments(oldInput, newInput, options);
  if (nativeAddon !== null) {
    return callNative(() =>
      nativeAddon.diff(normalizeNativeInput(oldData), normalizeNativeInput(newData), opts),
    );
  }
  checkNotCancelled(opts.cancelToken);
  return getSyncWasmClient().diff(diffRequest(oldData, newData, opts));
}

function diffArguments(oldInput, newInput, options) {
  if (
    newInput === undefined &&
    oldInput !== null &&
    typeof oldInput === "object" &&
    !ArrayBuffer.isView(oldInput) &&
    !(oldInput instanceof ArrayBuffer) &&
    "old" in oldInput &&
    "new" in oldInput
  ) {
    const { old, new: next, ...rest } = oldInput;
    return [old, next, rest];
  }
  return [oldInput, newInput, options ?? {}];
}

function diffRequest(oldData, newData, { cancelToken, signal, progress, ...wasmOpts }) {
  return {
    ...wasmOpts,
    old: typeof oldData === "string" ? oldData : textDecoder.decode(oldData),
    new: typeof newData === "string" ? newData : textDecoder.decode(newData),
  };
}

/**
 * Compares two documents. With `cancelToken` or `signal`, the WebAssembly
 * module runs in a worker thread, and a cancel stops the worker.
 */
export async function diffAsync(oldInput, newInput, options) {
  const [oldData, newData, opts] = diffArguments(oldInput, newInput, options);
  if (opts.cancelToken === undefined && opts.signal === undefined) {
    return diff(oldData, newData, opts);
  }
  return runStoppable("diff", diffRequest(oldData, newData, opts), opts.cancelToken, opts.signal);
}

/** Splits a document into RAG chunks. */
export function chunk(input, options) {
  const [data, opts] = splitInputAndOptions(input, options);
  if (nativeAddon !== null) {
    return callNative(() => nativeAddon.chunk(normalizeNativeInput(data), opts));
  }
  checkNotCancelled(opts.cancelToken);
  return getSyncWasmClient().chunk(chunkRequest(data, opts));
}

function chunkRequest(data, { cancelToken, signal, progress, overlap, ...wasmOpts }) {
  return { ...wasmOpts, input: data, overlapTokens: wasmOpts.overlapTokens ?? overlap };
}

/**
 * Splits a document into RAG chunks. With `cancelToken` or `signal`, the
 * WebAssembly module runs in a worker thread, and a cancel stops the worker.
 */
export async function chunkAsync(input, options) {
  const [data, opts] = splitInputAndOptions(input, options);
  if (opts.cancelToken === undefined && opts.signal === undefined) {
    return chunk(data, opts);
  }
  return runStoppable("chunk", chunkRequest(data, opts), opts.cancelToken, opts.signal);
}

function documentRequest(data, { cancelToken, signal, progress, ...wasmOpts }) {
  return { ...wasmOpts, input: data };
}

function documentCall(operation, input, options) {
  const [data, opts] = splitInputAndOptions(input, options);
  checkNotStopped(opts.cancelToken, opts.signal);
  return getSyncWasmClient()[operation](documentRequest(data, opts));
}

async function documentCallAsync(operation, input, options) {
  const [data, opts] = splitInputAndOptions(input, options);
  if (opts.cancelToken === undefined && opts.signal === undefined) {
    return documentCall(operation, data, opts);
  }
  return runStoppable(operation, documentRequest(data, opts), opts.cancelToken, opts.signal);
}

/**
 * Returns the format, the metadata keys, the outline and the address of each
 * top-level block. An address is `SOURCE#bN`, where `N` counts the top-level
 * blocks from 1. `source` sets SOURCE, and its default is `-`. These calls
 * run on the WebAssembly module, also when the native addon is loaded.
 */
export function inspect(input, options) {
  return documentCall("inspect", input, options);
}

/** Returns the text of the document, or of the block at `address`. */
export function extract(input, options) {
  return documentCall("extract", input, options);
}

/** Checks a document and returns each finding with the address of its block. */
export function check(input, options) {
  return documentCall("check", input, options);
}

/** `inspect` that `cancelToken` or `signal` can stop. With either, it runs in a worker thread. */
export function inspectAsync(input, options) {
  return documentCallAsync("inspect", input, options);
}

/** `extract` that `cancelToken` or `signal` can stop. With either, it runs in a worker thread. */
export function extractAsync(input, options) {
  return documentCallAsync("extract", input, options);
}

/** `check` that `cancelToken` or `signal` can stop. With either, it runs in a worker thread. */
export function checkAsync(input, options) {
  return documentCallAsync("check", input, options);
}

/** Lints a document and returns findings (or SARIF/human output). */
export function lint(input, options) {
  const [data, opts] = splitInputAndOptions(input, options);
  if (nativeAddon !== null) {
    return callNative(() => nativeAddon.lint(normalizeNativeInput(data), opts));
  }
  checkNotCancelled(opts.cancelToken);
  const { cancelToken, progress, ...wasmOpts } = opts;
  void cancelToken;
  void progress;
  return getSyncWasmClient().lint({
    ...wasmOpts,
    input: typeof data === "string" ? data : textDecoder.decode(data),
  });
}

// ---------------------------------------------------------------------------
// Native core adapter for `WeavonClient` (full parity with `WeavonWasm`)

function createNativeCoreAdapter(addon) {
  const extractConvert = (options) => {
    if (options === null || typeof options !== "object" || Array.isArray(options)) {
      throw new WeavonError("the options must be an object.", ResultCode.INVALID_ARG);
    }
    const { input, inputBase64, ...rest } = options;
    if (input !== undefined && inputBase64 !== undefined) {
      throw new WeavonError("give input or inputBase64, not both.", ResultCode.INVALID_ARG);
    }
    if (input === undefined && inputBase64 === undefined) {
      throw new WeavonError("give input or inputBase64.", ResultCode.INVALID_ARG);
    }
    const data =
      input !== undefined
        ? normalizeNativeInput(input)
        : globalThis.Buffer.from(inputBase64, "base64");
    return [data, normalizeNativeMedia(rest)];
  };

  return {
    version() {
      return callNative(() => addon.version());
    },
    sniffFormat(input) {
      return callNative(() => addon.sniffFormat(normalizeNativeInput(input)));
    },
    convertBytes(options) {
      const [data, opts] = extractConvert(options);
      return callNative(() => addon.convertBytes(data, opts));
    },
    convert(options) {
      const bytes = this.convertBytes(options);
      try {
        return strictDecoder.decode(bytes);
      } catch {
        throw new WeavonError(
          `the "${options.to}" output is binary. Use convertBytes for binary output.`,
          ResultCode.INVALID_ARG,
        );
      }
    },
    convertWithLog(options) {
      if (typeof addon.convertWithLog !== "function") {
        throw new WeavonError(
          "the loaded native addon does not support convertWithLog.",
          ResultCode.INVALID_ARG,
        );
      }
      const [data, opts] = extractConvert(options);
      return callNative(() => addon.convertWithLog(data, opts));
    },
    convertBytesWithLog(options) {
      const { output, log } = this.convertWithLog(options);
      return {
        output: typeof output === "string" ? new TextEncoder().encode(output) : output,
        log,
      };
    },
    diff(options) {
      if (options === null || typeof options !== "object" || Array.isArray(options)) {
        throw new WeavonError("the options must be an object.", ResultCode.INVALID_ARG);
      }
      const { old, new: next, ...rest } = options;
      return callNative(() =>
        addon.diff(normalizeNativeInput(old), normalizeNativeInput(next), rest),
      );
    },
    chunk(options) {
      const [data, opts] = extractConvert(options);
      return callNative(() => addon.chunk(data, opts));
    },
    lint(options) {
      const [data, opts] = extractConvert(options);
      return callNative(() => addon.lint(data, opts));
    },
    inspect: (options) => getSyncWasmClient().inspect(options),
    extract: (options) => getSyncWasmClient().extract(options),
    check: (options) => getSyncWasmClient().check(options),
  };
}

// ---------------------------------------------------------------------------
// WeavonClient, createWeavon, loadWeavon (100% backward compatible!)

/** One loaded Weavon module, with the AST methods. Make it with `createWeavon` or `loadWeavon`. */
export class WeavonClient {
  #core;

  constructor(core) {
    this.#core = core;
  }

  /** Returns the version, the Pandoc version and the Cargo features. */
  version() {
    return this.#core.version();
  }

  /** Returns the input format of the bytes, or `null` when no signature matches. */
  sniffFormat(input) {
    return this.#core.sniffFormat(input);
  }

  #prepareWasmOptions(options) {
    if (
      !(this.#core instanceof WeavonWasm) ||
      options === null ||
      typeof options !== "object" ||
      Array.isArray(options) ||
      !("cancelToken" in options)
    ) {
      return [options, undefined];
    }
    const { cancelToken, ...clean } = options;
    checkNotCancelled(cancelToken);
    return [clean, cancelToken];
  }

  /** Converts a document and returns the output text. */
  convert(options) {
    const [clean, cancelToken] = this.#prepareWasmOptions(options);
    const out = this.#core.convert(clean);
    checkNotCancelled(cancelToken);
    return out;
  }

  /** Converts a document and returns the output bytes. */
  convertBytes(options) {
    const [clean, cancelToken] = this.#prepareWasmOptions(options);
    const out = this.#core.convertBytes(clean);
    checkNotCancelled(cancelToken);
    return out;
  }

  /**
   * Converts a document and returns `{ output, log }`, where `output` is a
   * string for text formats or a `Uint8Array` for binary formats, and `log` is
   * the Pandoc-compatible structured warning/info log array. The WebAssembly
   * backend also returns `diagnostics`.
   */
  convertWithLog(options) {
    const [clean, cancelToken] = this.#prepareWasmOptions(options);
    const out = this.#core.convertWithLog(clean);
    checkNotCancelled(cancelToken);
    return out;
  }

  /** Converts a document and returns `{ output, log }` with `output` always as `Uint8Array`. */
  convertBytesWithLog(options) {
    const [clean, cancelToken] = this.#prepareWasmOptions(options);
    const out = this.#core.convertBytesWithLog(clean);
    checkNotCancelled(cancelToken);
    return out;
  }

  /** Compares two documents. A PDF or DOCX diff gives bytes, other formats give text. */
  diff(options) {
    const [clean, cancelToken] = this.#prepareWasmOptions(options);
    const out = this.#core.diff(clean);
    checkNotCancelled(cancelToken);
    return out;
  }

  /** Splits a document into chunks for retrieval. */
  chunk(options) {
    const [clean, cancelToken] = this.#prepareWasmOptions(options);
    const out = this.#core.chunk(clean);
    checkNotCancelled(cancelToken);
    return out;
  }

  /** Checks a document. */
  lint(options) {
    const [clean, cancelToken] = this.#prepareWasmOptions(options);
    const out = this.#core.lint(clean);
    checkNotCancelled(cancelToken);
    return out;
  }

  /** Returns the format, the outline and the address of each top-level block. */
  inspect(options) {
    const [clean] = this.#prepareWasmOptions(options);
    return this.#core.inspect(clean);
  }

  /** Returns the text of the document, or of the block at `address`. */
  extract(options) {
    const [clean] = this.#prepareWasmOptions(options);
    return this.#core.extract(clean);
  }

  /** Checks a document and returns each finding with the address of its block. */
  check(options) {
    const [clean] = this.#prepareWasmOptions(options);
    return this.#core.check(clean);
  }

  /** Reads a document into the Pandoc JSON AST in the process. */
  parse(input, options = {}) {
    const [clean, cancelToken] = this.#prepareWasmOptions(options);
    const out = JSON.parse(this.#core.convert({ ...clean, input, to: "json" }));
    checkNotCancelled(cancelToken);
    return out;
  }

  /** Writes a Pandoc JSON AST document and returns the output text. */
  render(doc, options) {
    const [clean, cancelToken] = this.#prepareWasmOptions(options);
    const out = this.#core.convert(renderRequest(doc, clean));
    checkNotCancelled(cancelToken);
    return out;
  }

  /** Writes a Pandoc JSON AST document and returns the output bytes, for example PDF. */
  renderBytes(doc, options) {
    const [clean, cancelToken] = this.#prepareWasmOptions(options);
    const out = this.#core.convertBytes(renderRequest(doc, clean));
    checkNotCancelled(cancelToken);
    return out;
  }

  /**
   * Reads a document, applies a filter and writes the result, all in the
   * process. `filter` is a visitors object for `walk`, or an array of
   * visitors objects that run in order. The reader options (`from`,
   * `mainContent`, `clean` and `baseUrl`) go to `parse`. `compat` goes to
   * `parse` and `render`, so compat mode refuses the same input as
   * `convert`. The other options go to `render`.
   */
  transform(input, options) {
    const {
      from,
      filter,
      mainContent,
      clean,
      baseUrl,
      stripComments,
      preserveTabs,
      defaultImageExtension,
      trackChanges,
      indentedCodeClasses,
      cancelToken,
      ...renderOptions
    } = options ?? {};
    checkNotCancelled(cancelToken);
    const parseOptions = Object.fromEntries(
      Object.entries({
        from,
        compat: renderOptions.compat,
        compatMode: renderOptions.compatMode,
        mainContent,
        clean,
        baseUrl,
        stripComments,
        preserveTabs,
        defaultImageExtension,
        trackChanges,
        indentedCodeClasses,
        tabStop: renderOptions.tabStop,
        columns: renderOptions.columns,
        cancelToken,
      }).filter(([, value]) => value !== undefined),
    );
    let doc = this.parse(input, parseOptions);
    for (const visitors of filter === undefined ? [] : [filter].flat()) {
      checkNotCancelled(cancelToken);
      doc = walk(doc, visitors);
    }
    const finalRenderOptions = cancelToken !== undefined ? { ...renderOptions, cancelToken } : renderOptions;
    return this.render(doc, finalRenderOptions);
  }
}

function renderRequest(doc, options) {
  if (doc === null || typeof doc !== "object" || !Array.isArray(doc.blocks)) {
    throw new WeavonError("render needs a Pandoc document with a blocks array.", ResultCode.INVALID_ARG);
  }
  if (options === null || typeof options !== "object" || typeof options.to !== "string") {
    throw new WeavonError('render needs options with a "to" format.', ResultCode.INVALID_ARG);
  }
  if ("from" in options || "input" in options || "inputBase64" in options) {
    throw new WeavonError("render reads the document as JSON. Remove from, input and inputBase64.", ResultCode.INVALID_ARG);
  }
  return { ...options, input: JSON.stringify(doc), from: "json" };
}

/**
 * Loads the module and returns a `WeavonClient`.
 *
 * `source` is the bytes of the `.wasm` file, a compiled `WebAssembly.Module`,
 * a `Response`, or a promise of one of them. This function does not read
 * files, so it also runs in browsers.
 */
export async function createWeavon(source) {
  return new WeavonClient(await createCoreWeavon(source));
}

async function resolveDefaultWasmPath() {
  const envPath = globalThis.process?.env?.WEAVON_WASM_PATH;
  if (envPath) {
    return envPath;
  }
  if (import.meta.url.startsWith("file:")) {
    const { stat } = await import("node:fs/promises");
    const candidates = [
      new URL("./weavon_wasm.wasm", import.meta.url),
      ...DEV_WASM_PATHS.map((relative) => new URL(relative, import.meta.url)),
    ];
    for (const candidate of candidates) {
      try {
        if ((await stat(candidate)).isFile()) {
          return candidate;
        }
      } catch {
        // Candidate does not exist; try the next location.
      }
    }
  }
  throw new WeavonError(
    "loadWeavon could not find weavon_wasm.wasm next to the package or in WEAVON_WASM_PATH. " +
      "Give the path, set WEAVON_WASM_PATH, or build the module with " +
      "`cargo build -p weavon-wasm --target wasm32-unknown-unknown --profile dist --features pdf`.",
    ResultCode.INVALID_ARG,
  );
}

/**
 * Loads the module in Node.js and returns a `WeavonClient`.
 *
 * When `source` is omitted and the native N-API addon (`weavon.node`) is present,
 * returns a native-backed client with zero WASM overhead. Otherwise loads the
 * WebAssembly module from `source`, `WEAVON_WASM_PATH`, packaged `weavon_wasm.wasm`,
 * or workspace build outputs.
 */
export async function loadWeavon(source) {
  let resolved = await source;
  if (resolved === undefined || resolved === null) {
    if (nativeAddon !== null) {
      return new WeavonClient(createNativeCoreAdapter(nativeAddon));
    }
    resolved = await resolveDefaultWasmPath();
  }
  if (typeof resolved === "string" || resolved instanceof URL) {
    const { readFile } = await import("node:fs/promises");
    try {
      resolved = await readFile(resolved);
    } catch (error) {
      throw new WeavonError(`could not read the module at ${String(resolved)}: ${error.message}`, ResultCode.INVALID_ARG);
    }
  }
  return createWeavon(resolved);
}

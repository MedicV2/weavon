// Type declarations for the Weavon Node.js package (`index.mjs`).

import type {
  BinaryInput,
  BinaryOutputFormat,
  CheckResult,
  ChunkOptions,
  ConvertOptions,
  ConversionDiagnostic,
  DiffOptions,
  DocumentOptions,
  ExtractOptions,
  ExtractResult,
  HtmlMathMethod,
  InspectResult,
  LintFinding,
  LintOptions,
  LogEntry,
  WeavonChunk,
  WeavonVersion,
  WasmSource,
} from "./core.js";
import type { Block, Document as AstDoc, Inline, VisitResult, WalkVisitors } from "./ast.js";

export { MAX_INPUT_BYTES, MAX_REQUEST_BYTES, WeavonError, ResultCode } from "./core.js";
export type {
  BinaryInput,
  BinaryOutputFormat,
  BlockAddress,
  CaptionPosition,
  CheckFinding,
  CheckResult,
  ChunkOptions,
  CiteMethod,
  ConvertOptions,
  ConversionDiagnostic,
  DiagnosticLocation,
  DiffOptions,
  DocumentOptions,
  EmailObfuscation,
  ExtractOptions,
  ExtractResult,
  HighlightStyle,
  HtmlMathMethod,
  InspectResult,
  OutlineEntry,
  Revision,
  LintFinding,
  LintLocation,
  LintOptions,
  LogEntry,
  LogSourcePos,
  LogVerbosity,
  ReferenceLocation,
  TopLevelDivision,
  TrackChanges,
  WeavonChunk,
  WeavonVersion,
  WrapMode,
  ResultCodeValue,
  WasmSource,
} from "./core.js";
export type {
  Alignment,
  AstDocument,
  Attr,
  Block,
  Caption,
  Cell,
  Citation,
  CitationMode,
  ColSpec,
  ColWidth,
  Format,
  Inline,
  ListAttributes,
  ListNumberDelim,
  ListNumberStyle,
  MathType,
  MetaValue,
  PandocDocument,
  QuoteType,
  Row,
  TableBody,
  TableFoot,
  TableHead,
  Target,
  VisitResult,
  WalkVisitors,
} from "./ast.js";
export {
  MAX_WALK_DEPTH,
  PANDOC_API_VERSION,
  attr,
  blockQuote,
  bulletList,
  code,
  codeBlock,
  definitionList,
  div,
  doc,
  emph,
  figure,
  header,
  horizontalRule,
  image,
  lineBreak,
  link,
  math,
  metaBlocks,
  metaBool,
  metaInlines,
  metaList,
  metaMap,
  metaString,
  note,
  orderedList,
  para,
  plain,
  quoted,
  rawBlock,
  rawInline,
  smallCaps,
  softBreak,
  space,
  span,
  str,
  strikeout,
  stringify,
  strong,
  subscript,
  superscript,
  table,
  underline,
  walk,
} from "./ast.js";

// Zero-copy native N-API + seamless WASM fallback API.

/** Active backend identifier: `"native"` for the N-API addon, `"wasm"` for WebAssembly fallback. */
export type BackendKind = "native" | "wasm";

/** Returns `"native"` when the N-API addon is loaded, or `"wasm"` otherwise. */
export declare function backend(): BackendKind;

/** Progress event emitted during conversion stages. */
export interface ProgressEvent {
  stage: string;
  fileIndex?: number;
  fileTotal?: number;
  message?: string;
}

/** Cooperative cancellation token for sync and async conversions. */
export declare class CancelToken {
  constructor();
  cancel(): void;
  readonly isCancelled: boolean;
}

/** Selective-conversion AST callbacks keyed by Pandoc node type name. */
export type SelectiveWalkCallbacks = {
  [K in Block["t"]]?: (node: Extract<Block, { t: K }>) => VisitResult<Block>;
} & {
  [K in Inline["t"]]?: (node: Extract<Inline, { t: K }>) => VisitResult<Inline>;
} & {
  Block?: (node: Block) => VisitResult<Block>;
  Inline?: (node: Inline) => VisitResult<Inline>;
  block?: (node: Block) => VisitResult<Block>;
  inline?: (node: Inline) => VisitResult<Inline>;
};

export interface NativeParseOptions extends ParseOptions {
  cancelToken?: CancelToken;
  progress?: (event: ProgressEvent) => void;
}

export interface ToFormatOptions {
  compat?: "native" | "pandoc-3.14" | "pandoc-3.13";
  standalone?: boolean;
  math?: HtmlMathMethod;
  sourceDateEpoch?: number;
  media?: Record<string, string | BinaryInput>;
  cancelToken?: CancelToken;
  progress?: (event: ProgressEvent) => void;
}

export interface ToPdfOptions {
  preset?: "article" | "report" | "book" | "letter" | "resume" | "slides";
  standard?: string | string[];
  css?: string;
  sourceDateEpoch?: number;
  media?: Record<string, string | BinaryInput>;
  cancelToken?: CancelToken;
  progress?: (event: ProgressEvent) => void;
}

export interface DocChunkOptions {
  maxTokens?: number;
  overlap?: number;
  overlapTokens?: number;
  clean?: boolean;
  cancelToken?: CancelToken;
  progress?: (event: ProgressEvent) => void;
}

export interface DocLintOptions {
  format?: "json" | "sarif" | "human";
  cancelToken?: CancelToken;
  progress?: (event: ProgressEvent) => void;
}

export interface NativeConvertOptions extends Omit<ConvertOptions, "input" | "inputBase64"> {
  cancelToken?: CancelToken;
  progress?: (event: ProgressEvent) => void;
}

/**
 * In-memory managed Weavon document returned by `Document.parse(...)`.
 *
 * On the native backend this holds the Rust `Pandoc` AST directly (`Arc<Mutex<Option<Pandoc>>>`)
 * with zero-copy selective-conversion `walk()`. On the WASM fallback it wraps the AST transparently.
 */
export interface NativeDocument {
  toFormat(to: string, options?: ToFormatOptions): string | Buffer;
  toPdf(options?: ToPdfOptions): Buffer;
  toJson(): string;
  blockCount(): number;
  meta(): Record<string, unknown>;
  walk(callbacks: SelectiveWalkCallbacks): this;
  chunks(options?: DocChunkOptions): WeavonChunk[];
  lint(options?: DocLintOptions & { format: "human" }): string;
  lint(options?: DocLintOptions & { format: "sarif" }): Record<string, unknown>;
  lint(options?: DocLintOptions): LintFinding[];
}

/** Alias for `NativeDocument`. */
export type WeavonDocument = NativeDocument;

/** Runtime constructor/namespace for managed Weavon documents (`Document.parse(...)`). */
export interface NativeDocumentConstructor {
  readonly prototype: NativeDocument;
  new (internal: never): NativeDocument;
  parse(input: string | BinaryInput, options?: NativeParseOptions): NativeDocument;
}

/**
 * Runtime value for managed in-memory documents (`Document.parse(...)` and `x instanceof Document`).
 *
 * In TypeScript type position, `Document` preserves backward compatibility as the plain Pandoc
 * JSON AST interface (`AstDocument`); use `NativeDocument` / `WeavonDocument` to annotate
 * instances returned by `Document.parse(...)`.
 */
export interface Document extends AstDoc {}
export declare const Document: NativeDocumentConstructor;

export declare function version(): WeavonVersion;
export declare function convert(input: string | BinaryInput, options?: NativeConvertOptions): string | Buffer;
export declare function convert(options: ConvertOptions & { cancelToken?: CancelToken; progress?: (event: ProgressEvent) => void }): string | Buffer;
/** Result of a conversion with its Pandoc log and, on WebAssembly, native diagnostics. */
export interface ConvertWithLogResult<TOutput = string | Uint8Array> {
  output: TOutput;
  log: LogEntry[];
  diagnostics?: ConversionDiagnostic[];
}

export declare function convertWithLog(
  input: string | BinaryInput,
  options?: NativeConvertOptions,
): ConvertWithLogResult<string | Buffer>;
export declare function convertWithLog(
  options: ConvertOptions & { cancelToken?: CancelToken; progress?: (event: ProgressEvent) => void },
): ConvertWithLogResult<string | Buffer>;
/**
 * The options that stop an async call. A stopped call rejects with the code
 * `ResultCode.CANCELLED`. With `cancelToken` or `signal`, the call runs the
 * WebAssembly module in a worker thread, and a cancel stops the worker. The
 * exception is `convertAsync` on the native addon, which runs on the libuv
 * thread pool. With neither option, the call runs on the calling thread.
 */
export interface StopOptions {
  /** A token whose `cancel()` stops the call. */
  cancelToken?: CancelToken;
  /** A signal whose abort stops the call. */
  signal?: AbortSignal;
}

/**
 * Asynchronously converts a document. On the native N-API addon this runs on
 * the libuv thread pool off the JS event loop so `CancelToken.cancel()` can
 * interrupt in-flight work. On the WebAssembly backend, with `cancelToken` or
 * `signal`, the conversion runs in a worker thread, and a cancel stops the
 * worker. With neither, it runs on the calling thread.
 */
export declare function convertAsync(input: string | BinaryInput, options?: NativeConvertOptions & StopOptions): Promise<string | Buffer>;
export declare function convertAsync(options: ConvertOptions & StopOptions & { progress?: (event: ProgressEvent) => void }): Promise<string | Buffer>;
/** Diff formats supported by the default npm WebAssembly bundle (`--features pdf`). */
export type WasmDiffFormat = "criticmarkup" | "html" | "html5" | "markdown" | "md" | "json" | "pdf";
/** Diff formats including `docx` (requires the native N-API addon or a custom WASM build with `--features office`). */
export type NativeDiffFormat = WasmDiffFormat | "docx";
export declare function diff(
  oldInput: string | BinaryInput,
  newInput: string | BinaryInput,
  options?: Omit<DiffOptions, "old" | "new"> & { oldFormat?: string; newFormat?: string; cancelToken?: CancelToken },
): string | Uint8Array;
export declare function diff(options: DiffOptions & { cancelToken?: CancelToken }): string | Uint8Array;
export declare function chunk(
  input: string | BinaryInput,
  options?: Omit<ChunkOptions, "input"> & { overlap?: number; cancelToken?: CancelToken },
): WeavonChunk[];
export declare function chunk(options: ChunkOptions & { overlap?: number; cancelToken?: CancelToken }): WeavonChunk[];
export declare function lint(
  input: string | BinaryInput,
  options?: Omit<LintOptions, "input"> & { cancelToken?: CancelToken },
): LintFinding[] | Record<string, unknown> | string;
export declare function lint(options: LintOptions & { cancelToken?: CancelToken }): LintFinding[] | Record<string, unknown> | string;

/** The options of the module functions `inspect` and `check`, without the input. */
export type DocumentCallOptions = Omit<DocumentOptions, "input" | "inputBase64"> & StopOptions;
/** The options of the module function `extract`, without the input. */
export type ExtractCallOptions = Omit<ExtractOptions, "input" | "inputBase64"> & StopOptions;

/**
 * Returns the format, the metadata keys, the outline and the address of each
 * top-level block. An address is `SOURCE#bN`, where `N` counts the top-level
 * blocks from 1. `source` sets SOURCE, and its default is `-`. The document
 * calls run on the WebAssembly module, also when the native addon is loaded.
 */
export declare function inspect(input: string | BinaryInput, options?: DocumentCallOptions): InspectResult;
export declare function inspect(options: DocumentOptions & StopOptions): InspectResult;
/** Returns the text of the document, or of the block at `address`, with at most `tokens` tokens. */
export declare function extract(input: string | BinaryInput, options?: ExtractCallOptions): ExtractResult;
export declare function extract(options: ExtractOptions & StopOptions): ExtractResult;
/** Checks a document and returns each finding with the address of its block. */
export declare function check(input: string | BinaryInput, options?: DocumentCallOptions): CheckResult;
export declare function check(options: DocumentOptions & StopOptions): CheckResult;

export declare function inspectAsync(input: string | BinaryInput, options?: DocumentCallOptions): Promise<InspectResult>;
export declare function inspectAsync(options: DocumentOptions & StopOptions): Promise<InspectResult>;
export declare function extractAsync(input: string | BinaryInput, options?: ExtractCallOptions): Promise<ExtractResult>;
export declare function extractAsync(options: ExtractOptions & StopOptions): Promise<ExtractResult>;
export declare function checkAsync(input: string | BinaryInput, options?: DocumentCallOptions): Promise<CheckResult>;
export declare function checkAsync(options: DocumentOptions & StopOptions): Promise<CheckResult>;
export declare function chunkAsync(
  input: string | BinaryInput,
  options?: Omit<ChunkOptions, "input"> & { overlap?: number } & StopOptions,
): Promise<WeavonChunk[]>;
export declare function chunkAsync(options: ChunkOptions & { overlap?: number } & StopOptions): Promise<WeavonChunk[]>;
export declare function diffAsync(
  oldInput: string | BinaryInput,
  newInput: string | BinaryInput,
  options?: Omit<DiffOptions, "old" | "new"> & StopOptions,
): Promise<string | Uint8Array>;
export declare function diffAsync(options: DiffOptions & StopOptions): Promise<string | Uint8Array>;

// The client.

/** The reader options of `parse`. They are the convert options without `input` and `to`. */
export type ParseOptions = Omit<ConvertOptions, "input" | "inputBase64" | "to"> & {
  cancelToken?: CancelToken;
};
/** The writer options of `render`. They are the convert options without the input fields. */
export type RenderOptions = Omit<ConvertOptions, "input" | "inputBase64" | "from"> & {
  cancelToken?: CancelToken;
};
/**
 * The options of `transform`. `from`, `mainContent`, `clean` and `baseUrl`
 * go to `parse`. `compat` goes to `parse` and `render`. The other options
 * go to `render`.
 */
export interface TransformOptions extends RenderOptions {
  /** The input format. The default finds it from the input. */
  from?: string;
  /** The visitors, or an array of visitors that run in order. */
  filter?: WalkVisitors | WalkVisitors[];
}

/**
 * One loaded Weavon module. Each method runs in the process in a sandbox,
 * with no subprocess, and throws a `WeavonError` on failure.
 *
 * The default npm WebAssembly bundle supports Markdown, HTML, Pandoc JSON, and
 * PDF (read and write). Additional formats such as DOCX, LaTeX, and EPUB
 * require the native Node-API addon, a custom WASM build with extra Cargo
 * features, or the Weavon CLI.
 */
export declare class WeavonClient {
  private constructor();
  version(): WeavonVersion;
  sniffFormat(input: string | BinaryInput): string | null;
  convert(options: ConvertOptions & { cancelToken?: CancelToken }): string;
  convertBytes(options: ConvertOptions & { cancelToken?: CancelToken }): Uint8Array;
  convertWithLog(options: ConvertOptions & { to: BinaryOutputFormat; cancelToken?: CancelToken }): ConvertWithLogResult<Uint8Array>;
  convertWithLog(options: ConvertOptions & { cancelToken?: CancelToken }): ConvertWithLogResult<string | Uint8Array>;
  convertBytesWithLog(options: ConvertOptions & { cancelToken?: CancelToken }): ConvertWithLogResult<Uint8Array>;
  diff(options: DiffOptions & { to: "pdf" | "docx"; cancelToken?: CancelToken }): Uint8Array;
  diff(options: DiffOptions & { cancelToken?: CancelToken }): string;
  chunk(options: ChunkOptions & { cancelToken?: CancelToken }): WeavonChunk[];
  lint(options: LintOptions & { format: "human"; cancelToken?: CancelToken }): string;
  lint(options: LintOptions & { format: "sarif"; cancelToken?: CancelToken }): Record<string, unknown>;
  lint(options: LintOptions & { cancelToken?: CancelToken }): LintFinding[];
  /** Returns the format, the outline and the address of each top-level block. */
  inspect(options: DocumentOptions & { cancelToken?: CancelToken }): InspectResult;
  /** Returns the text of the document, or of the block at `address`. */
  extract(options: ExtractOptions & { cancelToken?: CancelToken }): ExtractResult;
  /** Checks a document and returns each finding with the address of its block. */
  check(options: DocumentOptions & { cancelToken?: CancelToken }): CheckResult;
  /** Reads a document into the Pandoc JSON AST. */
  parse(input: string | BinaryInput, options?: ParseOptions): AstDoc;
  /** Writes a document and returns the output text. */
  render(doc: AstDoc, options: RenderOptions): string;
  /** Writes a document and returns the output bytes, for example PDF. */
  renderBytes(doc: AstDoc, options: RenderOptions): Uint8Array;
  /** Reads a document, applies the filter and writes the result. */
  transform(input: string | BinaryInput, options: TransformOptions): string;
}

/** Loads the module from bytes, a `WebAssembly.Module` or a `Response`. */
export declare function createWeavon(source: WasmSource): Promise<WeavonClient>;
/** Loads the module from a path, a `file:` URL, any `createWeavon` source, or `WEAVON_WASM_PATH`. */
export declare function loadWeavon(source?: string | URL | WasmSource): Promise<WeavonClient>;

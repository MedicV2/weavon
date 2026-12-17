// Type declarations for `weavon.mjs`.

/** The result codes of the module. */
export declare const ResultCode: Readonly<{
  OK: 0;
  INVALID_ARG: 1;
  CONVERT: 2;
  PANIC: 3;
  UTF8: 4;
  CANCELLED: 5;
  TIMEOUT: 6;
}>;

/** One of the `ResultCode` values. */
export type ResultCodeValue = (typeof ResultCode)[keyof typeof ResultCode];

/** The largest single input document plus media in bytes (16 MiB). */
export declare const MAX_INPUT_BYTES: number;

/**
 * The largest serialized request buffer in bytes that the module allocates
 * (32 MiB, covering base64 expansion or two 16 MiB diff inputs).
 */
export declare const MAX_REQUEST_BYTES: number;

/** An error of the module. */
export declare class WeavonError extends Error {
  readonly name: "WeavonError";
  /** One of the `ResultCode` values. */
  readonly code: ResultCodeValue;
  constructor(message: string, code: ResultCodeValue, options?: ErrorOptions);
}

/** Binary data: the bytes of a `.docx` file, an image or another file. */
export type BinaryInput = ArrayBuffer | ArrayBufferView;

/** The sources that `createWeavon` accepts. */
export type WasmSource =
  | BinaryInput
  | WebAssembly.Module
  | Response
  | PromiseLike<BinaryInput | WebAssembly.Module | Response>;

/** The result of `WeavonWasm.version`. */
export interface WeavonVersion {
  /** The Weavon version. */
  version: string;
  /** The Pandoc version that compat mode matches. */
  pandoc_version: string;
  /** The Cargo features of the module. */
  features: Array<"markdown" | "html" | "pdf" | "latex" | "office" | "epub" | "academic" | "all-formats">;
}

/** The HTML math rendering method. `svg`/`mathsvg` require native mode. */
export type HtmlMathMethod =
  | "plain"
  | "mathml"
  | "mathjax"
  | `mathjax:${string}`
  | "katex"
  | `katex:${string}`
  | "webtex"
  | `webtex:${string}`
  | "gladtex"
  | "svg"
  | "mathsvg";

/** Text wrapping mode for writers. */
export type WrapMode = "auto" | "none" | "preserve";

/** E-mail obfuscation mode for HTML writers. */
export type EmailObfuscation = "none" | "references" | "javascript";

/** Top-level heading division type. */
export type TopLevelDivision = "default" | "section" | "chapter" | "part";

/** Placement of footnotes and reference links. */
export type ReferenceLocation = "block" | "section" | "document";

/** Handling of tracked changes in DOCX/ODT readers. */
export type TrackChanges = "accept" | "reject" | "all";

/** Citation output method for LaTeX/ConTeXt writers. */
export type CiteMethod = "citeproc" | "natbib" | "biblatex";

/** Caption placement for figures and tables. */
export type CaptionPosition = "above" | "below";

/** Built-in syntax highlighting modes and themes. */
export type HighlightStyle =
  | "breezedark"
  | "default"
  | "espresso"
  | "haddock"
  | "idiomatic"
  | "kate"
  | "monochrome"
  | "none"
  | "pygments"
  | "tango"
  | "zenburn";

/** Binary output format names. */
export type BinaryOutputFormat =
  | "pdf"
  | "docx"
  | "odt"
  | "epub"
  | "epub2"
  | "epub3"
  | "pptx"
  | "xlsx"
  | "chunkedhtml";

/** Verbosity level of a Pandoc-compatible log entry. */
export type LogVerbosity = "ERROR" | "WARNING" | "INFO";

/** Source location inside a structured log entry (e.g. `UnclosedDiv`). */
export interface LogSourcePos {
  source: string;
  line: number;
  column: number;
}

/**
 * One Pandoc-compatible structured log entry (matching `weavon --log` /
 * `pandoc --log`).
 */
export interface LogEntry {
  /** The Pandoc log message type, e.g. `"DuplicateLinkReference"` or `"CouldNotConvertTeXMath"`. */
  type: string;
  /** The severity level: `"ERROR"`, `"WARNING"`, or `"INFO"`. */
  verbosity: LogVerbosity;
  /** The human-readable formatted message text. */
  pretty: string;
  /** Variant-specific detail message, when present. */
  message?: string;
  /**
   * Variant-specific content text, when present. For `InlineNotRendered` and
   * `BlockNotRendered`, the node in Pandoc JSON.
   */
  contents?: string | { t: string; c?: unknown };
  /** File or resource path, when present. */
  path?: string;
  /** Input source name, when present. */
  source?: string;
  /** 1-based line number, when present. */
  line?: number;
  /** 1-based column number, when present. */
  column?: number;
  /** Additional Pandoc log fields specific to the message type. */
  [key: string]: unknown;
}

/** Source location with one-based lines and character columns. */
export interface DiagnosticLocation {
  file: string;
  start_line: number;
  start_col: number;
  end_line: number;
  end_col: number;
}

/** A Weavon diagnostic recorded during conversion. */
export interface ConversionDiagnostic {
  code: string;
  severity: string;
  message: string;
  location: DiagnosticLocation | null;
  secondary: { location: DiagnosticLocation | null; label: string }[];
  help: string | null;
  suggestion: string | null;
}

/** Result of `convertWithLog` / `convertBytesWithLog`. */
export interface ConvertWithLogResult<TOutput = string | Uint8Array> {
  /** The converted document (`string` for text formats, `Uint8Array` for binary formats). */
  output: TOutput;
  /** The Pandoc-compatible structured warning/info log entries recorded during conversion. */
  log: LogEntry[];
  /** Weavon diagnostics, including PDF glyph and shaping warnings. */
  diagnostics: ConversionDiagnostic[];
}

/** The options of `WeavonWasm.convert`, `convertBytes`, `convertWithLog`, and `convertBytesWithLog`. */
export interface ConvertOptions {
  /**
   * The document: text, or bytes for a binary format such as PDF (or DOCX/EPUB
   * in a custom build with the `office` or `epub` feature).
   */
  input?: string | BinaryInput;
  /** The document bytes as base64 text. Give `input` or `inputBase64`, not both. */
  inputBase64?: string;
  /**
   * The input format, for example `markdown`, `html`, or `pdf` (other formats
   * such as `docx` require the corresponding Cargo feature or native addon).
   * With no format, native mode finds the format from the bytes and compat mode
   * uses `markdown`.
   */
  from?: string;
  /** The output format, for example `html`, `markdown`, `json` or `pdf`. */
  to: string;
  /** Writes a complete document with the default template. The default is `false`. */
  standalone?: boolean;
  /** `native` (the default) or `pandoc-3.14` (alias `pandoc-3.13`) for output that is the same as Pandoc 3.14. */
  compat?: "native" | "pandoc-3.14" | "pandoc-3.13";
  /** Alias for `compat`. Give `compat` or `compatMode`, not both. */
  compatMode?: "native" | "pandoc-3.14" | "pandoc-3.13";
  /** The HTML math method. `svg`/`mathsvg` need native mode. The default is `mathml`. */
  math?: HtmlMathMethod;
  /** Alias for `math`. Give `math` or `htmlMathMethod`, not both. */
  htmlMathMethod?: HtmlMathMethod;
  /** The time for reproducible output, in seconds since 1970-01-01 00:00:00 UTC. */
  sourceDateEpoch?: number;
  /** The PDF engine. Only `embedded` exists, and it needs the `pdf` feature and native mode. */
  pdfEngine?: "embedded";
  /**
   * Files that the document refers to, by relative path, for example
   * `{ "img/logo.png": bytes }`. A string value is base64 text.
   */
  media?: Record<string, string | BinaryInput>;
  /** Keeps only the main article of HTML input. */
  mainContent?: boolean;
  /** Cleans the document for a language model. */
  clean?: boolean;
  /** The base URL for relative links and images. */
  baseUrl?: string;
  /** Include a table of contents. The default is `false`. */
  toc?: boolean;
  /** Alias for `toc`. Give `toc` or `tableOfContents`, not both. */
  tableOfContents?: boolean;
  /** Maximum heading depth shown in the generated table of contents (1 to 6). */
  tocDepth?: number;
  /** Prefix headings with hierarchical numbers (defaults to `false`, or `true` with `numberOffset`). */
  numberSections?: boolean;
  /** Initial numbering offsets for each heading depth. */
  numberOffset?: number[];
  /** Adjust every heading level up or down by this delta. */
  shiftHeadingLevelBy?: number;
  /** Line-wrapping policy (`auto`, `none`, or `preserve`). */
  wrap?: WrapMode;
  /** Target line width in characters for wrapped text and tables. */
  columns?: number;
  /** Tab expansion width in spaces (defaults to 4). */
  tabStop?: number;
  /** Omit raw HTML comments while reading (defaults to `false`). */
  stripComments?: boolean;
  /** Keep literal tab characters rather than expanding them to spaces (defaults to `false`). */
  preserveTabs?: boolean;
  /** Restrict writer output to ASCII characters where possible (defaults to `false`). */
  ascii?: boolean;
  /** Metadata key/value overrides (equivalent to Pandoc `-M`). */
  metadata?: Record<string, unknown>;
  /** Template variable key/value overrides (equivalent to Pandoc `-V` / `--variable-json`). */
  variables?: Record<string, unknown>;
  /** Syntax highlighting style or mode (`none`, `default`, `idiomatic`, or a built-in theme name). */
  highlightStyle?: HighlightStyle;
  /** Alias for `highlightStyle`. Give `highlightStyle` or `syntaxHighlighting`, not both. */
  syntaxHighlighting?: HighlightStyle;
  /** Emit LaTeX code blocks with the `listings` package (defaults to `false`). */
  listings?: boolean;
  /** Resolution in dots per inch used for image sizing (defaults to 96). */
  dpi?: number;
  /** Fallback file extension appended to extensionless image paths. */
  defaultImageExtension?: string;
  /** Group HTML sections inside `<section>` containers (defaults to `false`). */
  sectionDivs?: boolean;
  /** HTML email address masking strategy (`none`, `references`, or `javascript`). */
  emailObfuscation?: EmailObfuscation;
  /** String prepended to generated anchor identifiers. */
  idPrefix?: string;
  /** Alias for `idPrefix`. Give `idPrefix` or `identifierPrefix`, not both. */
  identifierPrefix?: string;
  /** Leading text prepended to the HTML `<title>` tag; implies `standalone: true`. */
  titlePrefix?: string;
  /** LaTeX/DocBook container for top-level headings (`default`, `section`, `chapter`, or `part`). */
  topLevelDivision?: TopLevelDivision;
  /** Emit Markdown/reST links as reference definitions rather than inline URLs. */
  referenceLinks?: boolean;
  /** Where reference definitions and footnotes appear (`block`, `section`, or `document`). */
  referenceLocation?: ReferenceLocation;
  /** Render level 1 and 2 Markdown headings with underlines instead of `#`. */
  setextHeaders?: boolean;
  /** Emit HTML `<q>` tags for quoted inlines. */
  htmlQTags?: boolean;
  /** Reveal slide list items one by one. */
  incremental?: boolean;
  /** Heading depth that begins a new slide (0 to 6). */
  slideLevel?: number;
  /** Emit a figure index when supported by the output format. */
  listOfFigures?: boolean;
  /** Emit a table index when supported by the output format. */
  listOfTables?: boolean;
  /** Policy for DOCX/ODT tracked revisions (`accept`, `reject`, or `all`). */
  trackChanges?: TrackChanges;
  /** Default classes attached to indented Markdown code blocks. */
  indentedCodeClasses?: string[];
  /** LaTeX/ConTeXt citation output mode (`citeproc`, `natbib`, or `biblatex`). */
  citeMethod?: CiteMethod;
  /** Render reStructuredText tables with the `list-table` directive. */
  listTables?: boolean;
  /** Figure caption placement (`above` or `below`). */
  figureCaptionPosition?: CaptionPosition;
  /** Table caption placement (`above` or `below`). */
  tableCaptionPosition?: CaptionPosition;
}

/** The options of `WeavonWasm.diff`. */
export interface DiffOptions {
  /** The old document. */
  old: string;
  /** The new document. */
  new: string;
  /** The input format of the two documents. The default finds it from the text. */
  from?: string;
  /**
   * The output format. The default is `criticmarkup`. `pdf` requires the `pdf`
   * feature; `docx` requires a build with the `office` feature or the native
   * N-API addon.
   */
  to?: "criticmarkup" | "html" | "html5" | "markdown" | "md" | "json" | "docx" | "pdf";
  /** The author of each change mark. */
  author?: string;
  /** The date of each change mark. */
  date?: string;
  /** The time for reproducible output, in seconds since 1970-01-01 00:00:00 UTC. */
  sourceDateEpoch?: number;
}

/** The options of `WeavonWasm.chunk`. */
export interface ChunkOptions {
  /** The document: text, or bytes for a binary format. */
  input?: string | BinaryInput;
  /** The document bytes as base64 text. Give `input` or `inputBase64`, not both. */
  inputBase64?: string;
  /** The input format. The default finds it from `source` and the bytes. */
  from?: string;
  /** The file name of the input, for example `notes.docx`. */
  source?: string;
  /** The largest token estimate of a chunk. The default is 512. */
  maxTokens?: number;
  /** The tokens that a chunk repeats from the previous chunk. The default is 64. */
  overlapTokens?: number;
  /** Keeps only the main article of HTML input. */
  mainContent?: boolean;
  /** Cleans the document for a language model. */
  clean?: boolean;
}

/** One chunk of a document. */
export interface WeavonChunk {
  /** The position of the chunk, from 0. */
  index: number;
  /** The heading texts from the top level down to the section of the chunk. */
  heading_path: string[];
  /** The text of the chunk as clean Markdown. */
  markdown: string;
  /** The token estimate of `markdown`. */
  token_estimate: number;
  /** The number of characters of `markdown`. */
  char_count: number;
  /** The index of the first top-level block of the chunk. */
  block_start: number;
  /** The index after the last top-level block of the chunk. */
  block_end: number;
  /** The plain-text document metadata, for example `title`. */
  metadata: Record<string, string>;
}

/** The options of `WeavonWasm.lint`. */
export interface LintOptions {
  /** The document. */
  input: string;
  /** The input format. The default finds it from the text. */
  from?: string;
  /** The output form. The default is `json`. */
  format?: "json" | "sarif" | "human";
}

/** A place in the document. Lines and columns start at 1. */
export interface LintLocation {
  file: string;
  start_line: number;
  start_col: number;
  end_line: number;
  end_col: number;
}

/** One finding of `WeavonWasm.lint` in the `json` format. */
export interface LintFinding {
  code: string;
  severity: "error" | "warning" | "info" | "hint";
  message: string;
  location: LintLocation | null;
  secondary: Array<{ location: LintLocation | null; label: string }>;
  help: string | null;
  suggestion: string | null;
}

/** The options of `WeavonWasm.inspect` and `WeavonWasm.check`. */
export interface DocumentOptions {
  /** The document: text, or bytes for a binary format. */
  input?: string | BinaryInput;
  /** The document bytes as base64 text. Give `input` or `inputBase64`, not both. */
  inputBase64?: string;
  /** The input format. The default finds it from `source` and the bytes. */
  from?: string;
  /** The source name of the addresses and the revision, for example `notes.md`. The default is `-`. */
  source?: string;
  /** Keeps only the main article of HTML input. */
  mainContent?: boolean;
  /** Cleans the document for a language model. */
  clean?: boolean;
}

/** The options of `WeavonWasm.extract`. */
export interface ExtractOptions extends DocumentOptions {
  /** A block address, for example `b2` or `notes.md#b2`. The default is the whole document. */
  address?: string;
  /** The largest token estimate of the text. The default is 4000. */
  tokens?: number;
  /** Puts the text in an untrusted-content envelope. */
  envelope?: boolean;
}

/** The source, the SHA-256 of the input bytes and the analysis of a result. */
export interface Revision {
  source: string;
  source_sha256: string;
  analysis_id: string;
}

/**
 * The block address `SOURCE#bN`, where `N` counts the top-level blocks from 1.
 * PDF, PPTX and XLSX documents have no addresses.
 */
export type BlockAddress = string;

/** One heading of the outline. */
export interface OutlineEntry {
  level: number;
  id: string;
  text: string;
  address?: BlockAddress;
}

/** The result of `WeavonWasm.inspect`. */
export interface InspectResult {
  format: string;
  blocks: number;
  /** The metadata keys. */
  metadata: string[];
  outline: OutlineEntry[];
  revision: Revision;
  /** The kind and the address of each top-level block. */
  parts: Array<{ kind: string; address?: BlockAddress }>;
}

/** The result of `WeavonWasm.extract`. */
export interface ExtractResult {
  text: string;
  revision: Revision;
  /** The token estimate of `text`. */
  tokens: number;
  /** `true` when the token limit cut the text. */
  truncated: boolean;
  /** The block address, or the source name for the whole document. */
  address?: string;
}

/** One finding of `WeavonWasm.check`. Lines and columns start at 1. */
export interface CheckFinding {
  code: string;
  severity: "error" | "warning" | "info" | "hint";
  message: string;
  address?: BlockAddress;
  location?: { start_line: number; start_col: number; end_line: number; end_col: number };
  fix?: { text: string; kind?: "edit"; replace?: string };
}

/** The result of `WeavonWasm.check`. */
export interface CheckResult {
  findings: CheckFinding[];
  revision: Revision;
}

/** Loads the module and returns a `WeavonWasm` instance. */
export declare function createWeavon(source: WasmSource): Promise<WeavonWasm>;

/**
 * One loaded Weavon module. Each method runs in a sandbox with no files,
 * no network and no environment, and throws a `WeavonError` on failure.
 * After an internal error, the instance refuses later calls: make a new one.
 */
export declare class WeavonWasm {
  private constructor();
  /** Returns the version, the Pandoc version and the Cargo features. */
  version(): WeavonVersion;
  /**
   * Returns the detected input format of the bytes, or `null` when no format
   * signature matches (plain text and Markdown return `null`; `convert` defaults
   * to `"markdown"`).
   */
  sniffFormat(input: string | BinaryInput): string | null;
  /** Converts a document and returns the output text. Use `convertBytes` for binary output. */
  convert(options: ConvertOptions): string;
  /** Converts a document and returns the output bytes. */
  convertBytes(options: ConvertOptions): Uint8Array;
  /** Converts a document to a binary format and returns `{ output, log, diagnostics }`. */
  convertWithLog(options: ConvertOptions & { to: BinaryOutputFormat }): ConvertWithLogResult<Uint8Array>;
  /**
   * Converts a document and returns `{ output, log, diagnostics }`. The output
   * is a string for text formats or a `Uint8Array` for binary formats.
   */
  convertWithLog(options: ConvertOptions): ConvertWithLogResult<string | Uint8Array>;
  /** Converts a document and returns `{ output, log, diagnostics }` with byte output. */
  convertBytesWithLog(options: ConvertOptions): ConvertWithLogResult<Uint8Array>;
  /** Compares two documents and returns the PDF or DOCX bytes. */
  diff(options: DiffOptions & { to: "pdf" | "docx" }): Uint8Array;
  /** Compares two documents and returns the output text. */
  diff(options: DiffOptions): string;
  /** Splits a document into chunks for retrieval. */
  chunk(options: ChunkOptions): WeavonChunk[];
  /** Checks a document and returns the report text. */
  lint(options: LintOptions & { format: "human" }): string;
  /** Checks a document and returns the SARIF 2.1.0 log. */
  lint(options: LintOptions & { format: "sarif" }): Record<string, unknown>;
  /** Checks a document and returns the findings. */
  lint(options: LintOptions): LintFinding[];
  /** Returns the format, the outline and the address of each top-level block. */
  inspect(options: DocumentOptions): InspectResult;
  /** Returns the text of the document, or of the block at `address`. */
  extract(options: ExtractOptions): ExtractResult;
  /** Checks a document and returns each finding with its block address. */
  check(options: DocumentOptions): CheckResult;
}

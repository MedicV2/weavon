// The Weavon extension for VS Code. It runs the weavon program with
// child_process.execFile and an argument array, so no shell reads a file name.
"use strict";

const vscode = require("vscode");
const { execFile } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");

// The Weavon input format of each VS Code language.
const INPUT_FORMATS = Object.freeze({
  markdown: "markdown",
  restructuredtext: "rst",
  org: "org",
  latex: "latex",
  tex: "latex",
  html: "html",
});

// `standalone` adds -s, so HTML and LaTeX outputs are complete documents.
const OUTPUT_FORMATS = Object.freeze([
  { label: "HTML", to: "html", ext: "html", standalone: true },
  { label: "PDF", description: "built-in engine, no TeX", to: "pdf", ext: "pdf", pdf: true },
  { label: "Word", description: "DOCX", to: "docx", ext: "docx" },
  { label: "LaTeX", to: "latex", ext: "tex", standalone: true },
  { label: "EPUB", to: "epub", ext: "epub" },
  { label: "OpenDocument", description: "ODT", to: "odt", ext: "odt" },
  { label: "PowerPoint", description: "PPTX", to: "pptx", ext: "pptx" },
  { label: "CommonMark", to: "commonmark", ext: "md" },
  { label: "GitHub Markdown", to: "gfm", ext: "md" },
  { label: "LLM Markdown", description: "clean Markdown for language models", to: "llm-markdown", ext: "md" },
  { label: "reStructuredText", to: "rst", ext: "rst" },
  { label: "Typst", to: "typst", ext: "typ" },
  { label: "Plain text", to: "plain", ext: "txt" },
]);

const DIFF_FORMATS = Object.freeze([
  { label: "HTML redline", to: "html", ext: "html", standalone: true },
  { label: "Word redline", description: "DOCX with tracked changes", to: "docx", ext: "docx" },
  { label: "PDF redline", to: "pdf", ext: "pdf" },
  { label: "CriticMarkup", to: "criticmarkup", ext: "md" },
]);

const BINARY_EXTENSIONS = new Set(["pdf", "docx", "pptx", "xlsx", "odt", "ods", "epub"]);
const MAX_OUTPUT_BYTES = 256 * 1024 * 1024;
const running = new Set();

function runWeavon(args, { cwd, input, token } = {}) {
  const program = vscode.workspace.getConfiguration("weavon").get("binaryPath") || "weavon";
  return new Promise((resolve, reject) => {
    if (token?.isCancellationRequested) {
      reject(new vscode.CancellationError());
      return;
    }
    const child = execFile(
      program,
      args,
      { cwd, maxBuffer: MAX_OUTPUT_BYTES, encoding: "utf8", windowsHide: true },
      (error, stdout, stderr) => {
        running.delete(child);
        if (child.killed) {
          reject(new vscode.CancellationError());
          return;
        }
        if (error && typeof error.code !== "number") {
          reject(
            error.code === "ENOENT"
              ? new Error(`Weavon could not start ${program}. Install weavon or set weavon.binaryPath.`)
              : error,
          );
          return;
        }
        resolve({ code: error ? error.code : 0, stdout, stderr });
      },
    );
    running.add(child);
    token?.onCancellationRequested(() => child.kill());
    child.stdin.on("error", () => {});
    child.stdin.end(input ?? "");
  });
}

/** Returns the arguments and the standard input that read `document`. */
function sourceOf(document) {
  const from = INPUT_FORMATS[document.languageId];
  if (document.isUntitled || document.isDirty) {
    return {
      args: from ? ["-f", from, "-"] : ["-"],
      input: document.getText(),
      cwd: document.isUntitled ? workspaceFolder() : path.dirname(document.uri.fsPath),
    };
  }
  return { args: [document.uri.fsPath], input: undefined, cwd: path.dirname(document.uri.fsPath) };
}

function workspaceFolder() {
  const uri = vscode.window.activeTextEditor?.document.uri;
  return ((uri && vscode.workspace.getWorkspaceFolder(uri)) ?? vscode.workspace.workspaceFolders?.[0])?.uri.fsPath;
}

function failure(result) {
  const text = (result.stderr || result.stdout).trim();
  return new Error(text || `weavon stopped with exit code ${result.code}.`);
}

const SEVERITIES = Object.freeze({
  error: vscode.DiagnosticSeverity.Error,
  warning: vscode.DiagnosticSeverity.Warning,
  info: vscode.DiagnosticSeverity.Information,
  note: vscode.DiagnosticSeverity.Information,
  help: vscode.DiagnosticSeverity.Hint,
});

/** Turns the JSON findings of weavon lint into VS Code diagnostics. */
function toDiagnostics(findings) {
  return findings.map((finding) => {
    const loc = finding.location ?? {};
    const line = Math.max((loc.start_line ?? 1) - 1, 0);
    const col = Math.max((loc.start_col ?? 1) - 1, 0);
    const endLine = Math.max((loc.end_line ?? loc.start_line ?? 1) - 1, line);
    const endCol = Math.max((loc.end_col ?? loc.start_col ?? 1) - 1, endLine === line ? col + 1 : 0);
    const message = finding.help ? `${finding.message}\n${finding.help}` : finding.message;
    const diagnostic = new vscode.Diagnostic(
      new vscode.Range(line, col, endLine, endCol),
      message,
      SEVERITIES[finding.severity] ?? vscode.DiagnosticSeverity.Warning,
    );
    diagnostic.source = "weavon";
    diagnostic.code = finding.code;
    return diagnostic;
  });
}

const CHECKS = Object.freeze({
  lint: {
    args: ["lint", "--diagnostics=json", "--fail-on", "never"],
    untitled: ["--no-check-files"],
    clean: "Weavon found no problems.",
  },
  injection: {
    args: ["check", "--checks", "injection", "--format", "json", "--fail-on", "never"],
    untitled: [],
    clean: "Weavon found no prompt injection.",
  },
});

const generations = new Map(Object.values(CHECKS).map((check) => [check, new Map()]));
const closedUris = new Set();

function docKey(document) {
  return document.uri?.toString ? document.uri.toString() : String(document.uri?.fsPath ?? "");
}

function nextGeneration(check, key) {
  const runs = generations.get(check);
  const generation = (runs.get(key) ?? 0) + 1;
  runs.set(key, generation);
  return generation;
}

function markDocumentClosed(document) {
  const key = docKey(document);
  closedUris.add(key);
  for (const check of generations.keys()) nextGeneration(check, key);
}

async function diagnose(check, document, collection, runner = runWeavon) {
  const key = docKey(document);
  closedUris.delete(key);
  const generation = nextGeneration(check, key);
  const version = document.version;
  const source = sourceOf(document);
  const extra = document.isUntitled ? check.untitled : [];
  const result = await runner([...check.args, ...extra, ...source.args], source);
  if (
    document.isClosed ||
    closedUris.has(key) ||
    generations.get(check).get(key) !== generation ||
    (version !== undefined && document.version !== version)
  ) {
    return;
  }
  if (result.code !== 0) throw failure(result);
  collection.set(document.uri, toDiagnostics(JSON.parse(result.stdout || "[]")));
}

/** Returns the formatted text of a Markdown document, or the error of weavon fmt. */
async function formatText(document, originalText = document.getText(), runner = runWeavon) {
  const result = await runner(["fmt", "-"], {
    input: originalText,
    cwd: document.isUntitled ? workspaceFolder() : path.dirname(document.uri.fsPath),
  });
  if (result.code !== 0) throw failure(result);
  return result.stdout;
}

function fullRange(document, text = document.getText()) {
  return new vscode.Range(document.positionAt(0), document.positionAt(text.length));
}

async function formatEdits(document, runner = runWeavon) {
  const version = document.version;
  const originalText = document.getText();
  const range = fullRange(document, originalText);
  const text = await formatText(document, originalText, runner);
  if (document.isClosed || (version !== undefined && document.version !== version)) {
    return [];
  }
  return text === originalText ? [] : [vscode.TextEdit.replace(range, text)];
}

/** Returns the output file next to `document`, or asks for one. */
async function outputFile(document, ext, suffix = "", ask = true) {
  const base = document.isUntitled
    ? path.join(workspaceFolder() ?? "", `untitled${suffix}.${ext}`)
    : path.join(
        path.dirname(document.uri.fsPath),
        `${path.basename(document.uri.fsPath, path.extname(document.uri.fsPath))}${suffix}.${ext}`,
      );
  if (!ask && !document.isUntitled && base !== document.uri.fsPath) return base;
  const uri = await vscode.window.showSaveDialog({ defaultUri: vscode.Uri.file(base) });
  return uri?.fsPath;
}

async function announce(file) {
  const ext = path.extname(file).slice(1);
  const choice = await vscode.window.showInformationMessage(
    `Weavon wrote ${path.basename(file)}.`,
    "Open",
    "Show in Folder",
  );
  const uri = vscode.Uri.file(file);
  if (choice === "Open") {
    await openFile(uri, ext);
  } else if (choice === "Show in Folder") {
    await vscode.commands.executeCommand("revealFileInOS", uri);
  }
}

async function convertTo(document, format, file) {
  const source = sourceOf(document);
  const args = [...source.args, "-t", format.to, "-o", file];
  if (format.standalone) args.push("-s");
  if (format.to === "pdf") args.push("--pdf-engine=embedded");
  const result = await vscode.window.withProgress(
    { location: vscode.ProgressLocation.Window, title: `Weavon is writing ${path.basename(file)}` },
    () => runWeavon(args, source),
  );
  if (result.code !== 0) throw failure(result);
  await announce(file);
}

async function openFile(uri, ext) {
  if (BINARY_EXTENSIONS.has(ext)) await vscode.env.openExternal(uri);
  else await vscode.window.showTextDocument(uri);
}

async function buildProject(folder, runner = runWeavon) {
  const result = await vscode.window.withProgress(
    { location: vscode.ProgressLocation.Notification, title: "Weavon is building the project", cancellable: true },
    (_progress, token) => runner(["build"], { cwd: folder, token }),
  );
  if (result.code !== 0) throw failure(result);
  const summary = (result.stderr.trim() || result.stdout.trim()).split("\n").at(-1);
  vscode.window.showInformationMessage(summary || "Weavon built the project.");
}

const FAMILIES = Object.freeze({ pdf: "fixed", pptx: "fixed", xlsx: "spreadsheet", ods: "spreadsheet" });
const NO_PAGES = Object.freeze({
  flow: "This format has no fixed pages. Use `bM` or `hNUMBER`.",
  spreadsheet: "A spreadsheet has no fixed pages. Use `SHEET/CELL:CELL`.",
});
const NO_CELLS = "A cell range is valid only on a spreadsheet.";
const REFUSALS = Object.freeze({
  page: NO_PAGES,
  pageBlock: NO_PAGES,
  block: { fixed: "This format has fixed pages. Use `pN/bM`.", spreadsheet: "A spreadsheet has no `bM`. Use `SHEET/CELL:CELL`." },
  heading: { spreadsheet: "A spreadsheet has no headings. Use `SHEET/CELL:CELL`." },
  range: { fixed: NO_CELLS, flow: NO_CELLS },
});
const UNKNOWN_FORM = "Not a valid part. Use `pN`, `pN/bM`, `bM`, `hNUMBER` or `SHEET/CELL:CELL`.";
const MAX_NUMBER = 4294967295;
const MAX_COLUMN = 16384;
const MAX_ROW = 1048576;

function number(text, zero) {
  if (!/^[0-9]+$/.test(text)) throw new Error(/[^\x00-\x7f]/.test(text) ? "A number has ASCII digits only." : UNKNOWN_FORM);
  if (text.startsWith("0")) throw new Error(text === "0" ? zero : "A number has no leading zero.");
  const value = Number(text);
  if (value > MAX_NUMBER) throw new Error(`A number is at most ${MAX_NUMBER}.`);
  return value;
}

function decodeName(text) {
  return text.replace(/%2[35]/g, (escape) => (escape === "%23" ? "#" : "%"));
}

function encodeName(text) {
  return text.replace(/%/g, "%25").replace(/#/g, "%23");
}

function pdfPage(rest) {
  if (rest.includes("/")) throw new Error("`page=N` does not take `/bM`.");
  const [page, ...parameters] = rest.split("&");
  if (parameters.some((parameter) => !/^[%0-9A-Za-z=,.-]+$/.test(parameter))) {
    throw new Error("Not a valid part. A parameter after `&` has letters, digits and `%=,.-` only.");
  }
  return { kind: "page", text: `p${number(page, "Page numbers count from 1.")}` };
}

function heading(clause) {
  if (!/^[0-9.]+$/.test(clause)) throw new Error("Not a valid part. A clause number has digits and dots only.");
  if (clause.endsWith(".")) throw new Error("A clause number does not end with a dot.");
  const parts = clause.split(".");
  if (parts.includes("")) throw new Error("A clause number has a number before and after each dot.");
  return { kind: "heading", text: `h${parts.map((part) => number(part, "Each part of a clause number starts at 1.")).join(".")}` };
}

function cell(text) {
  if (text.includes("$")) throw new Error("A cell has no `$`.");
  const parts = text.match(/^([A-Za-z]+)([0-9]+)$/);
  if (!parts) throw new Error("A cell has a column and a row, for example `B4`.");
  const [, letters, digits] = parts;
  if (letters !== letters.toUpperCase()) throw new Error("Column letters are upper case.");
  const column = [...letters].reduce((sum, letter) => sum * 26 + letter.charCodeAt(0) - 64, 0);
  if (letters.length > 3 || column > MAX_COLUMN) throw new Error("The last column is `XFD`.");
  const row = number(digits, "Row numbers count from 1.");
  if (row > MAX_ROW) throw new Error(`The last row is ${MAX_ROW}.`);
  return { column, row, text: `${letters}${row}` };
}

function range(part) {
  const slash = part.indexOf("/");
  const sheet = decodeName(part.slice(0, slash));
  if (sheet === "") throw new Error("A sheet name has at least one character.");
  const refused = sheet.match(/[\\?*[\]:]/);
  if (refused) throw new Error(`A sheet name holds no \`${refused[0]}\`.`);
  const ends = part.slice(slash + 1).split(":");
  if (ends.length !== 2) throw new Error("A cell has a column and a row, for example `B4`.");
  const [from, to] = ends.map(cell);
  if (from.column > to.column || from.row > to.row) throw new Error("The first cell is the top-left cell.");
  return { kind: "range", text: `${encodeName(sheet)}/${from.text}:${to.text}` };
}

function parsePart(part) {
  if (part === "") throw new Error("Not a valid part. The part is empty.");
  if (part.startsWith("page=")) return pdfPage(part.slice("page=".length));
  if (part.includes("/")) {
    const block = part.match(/^p([^/:]*)\/b([^/:]*)$/);
    if (!block) return range(part);
    const page = number(block[1], "Page numbers count from 1.");
    return { kind: "pageBlock", text: `p${page}/b${number(block[2], "Block numbers count from 1.")}` };
  }
  const form = part[0];
  const rest = part.slice(1);
  if (form === "p") return { kind: "page", text: `p${number(rest, "Page numbers count from 1.")}` };
  if (form === "b") return { kind: "block", text: `b${number(rest, "Block numbers count from 1.")}` };
  if (form === "h") return heading(rest);
  if (/^[PBH][0-9]/.test(part)) throw new Error("Not a valid part. The forms `pN`, `bM` and `hNUMBER` use lower case.");
  if (part.includes("!")) throw new Error("Not a valid part. A range uses `/`, not `!`.");
  throw new Error(UNKNOWN_FORM);
}

function parseAddress(text) {
  const trimmed = text.replace(/^ +| +$/g, "");
  const bound = trimmed.match(/^(.*[^ ]) +([0-9a-fA-F]{64})$/s);
  const locator = bound ? bound[1] : trimmed;
  const sha256 = bound?.[2].toLowerCase();
  if (!locator.includes("#")) return { path: locator, part: null, sha256 };
  if (/[\u0000-\u001f\u007f]/.test(locator)) throw new Error("A locator holds no control character.");
  const [file, rawPart, ...more] = locator.split("#");
  if (more.length) throw new Error("A locator holds exactly one `#`. Write `#` in a name as `%23`.");
  if (file === "") throw new Error("A locator has a path before the `#`.");
  const decoded = decodeName(file);
  const part = parsePart(rawPart);
  const ext = extensionOf(decoded);
  const refusal = REFUSALS[part.kind][FAMILIES[ext] ?? (ext ? "flow" : undefined)];
  if (refusal) throw new Error(refusal);
  return { path: decoded, part, sha256 };
}

function extensionOf(file) {
  return path.extname(file).slice(1).toLowerCase();
}

function mcpError(text) {
  try {
    const first = JSON.parse(text).diagnostics?.[0];
    if (first) return `${first.code}: ${first.message}`;
  } catch {}
  return text;
}

async function inspectFile(file, runner = runWeavon) {
  const root = path.dirname(file);
  const requests = [
    {
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "weavon-vscode", version: "1" } },
    },
    { jsonrpc: "2.0", method: "notifications/initialized" },
    { jsonrpc: "2.0", id: 2, method: "tools/call", params: { name: "inspect", arguments: { path: path.basename(file) } } },
  ];
  const input = requests.map((request) => `${JSON.stringify(request)}\n`).join("");
  const result = await runner(["mcp", "--root", root], { cwd: root, input });
  if (result.code !== 0) throw failure(result);
  const reply = result.stdout
    .split("\n")
    .filter((line) => line.trim())
    .map((line) => JSON.parse(line))
    .find((message) => message.id === 2);
  if (reply?.error) throw new Error(reply.error.message);
  if (!reply?.result || reply.result.isError) {
    const text = reply?.result?.content?.[0]?.text;
    throw new Error(text === undefined ? "weavon mcp gave no revision." : mcpError(text));
  }
  return reply.result.structuredContent ?? {};
}

async function openAddressedFile(text, base, runner = runWeavon) {
  const address = parseAddress(text);
  if (!path.isAbsolute(address.path) && !base) throw new Error("Open a folder first, or give the full path of the file.");
  const file = path.resolve(base ?? "", address.path);
  if (!fs.statSync(file, { throwIfNoEntry: false })?.isFile()) throw new Error(`Weavon cannot find ${file}.`);
  const ext = extensionOf(file);
  const navigate = address.part && !BINARY_EXTENSIONS.has(ext);
  const inspected = address.sha256 || navigate ? await inspectFile(file, runner) : undefined;
  if (address.sha256) {
    const current = inspected.revision?.source_sha256;
    if (!current) throw new Error("weavon mcp gave no revision.");
    if (current !== address.sha256) {
      throw new Error(
        `E_ADDRESS_STALE: ${path.basename(file)} changed after the address was made. ` +
          `The address is for SHA-256 ${address.sha256}, and the file has ${current}.`,
      );
    }
  }
  const uri = vscode.Uri.file(file);
  if (!navigate) return openFile(uri, ext);
  const suffix = `#${address.part.text}`;
  const matches = (item) => item.address?.endsWith(suffix) && item.location;
  const item = inspected.parts?.find(matches) ?? inspected.outline?.find(matches);
  const editor = await vscode.window.showTextDocument(uri);
  const line = (item?.location.start_line ?? 1) - 1;
  const column = (item?.location.start_col ?? 1) - 1;
  const row = line >= 0 && line < editor.document.lineCount ? line : 0;
  let character = 0;
  let remaining = column;
  for (const point of editor.document.lineAt(row).text) {
    if (remaining-- <= 0) break;
    character += point.length;
  }
  editor.selection = new vscode.Selection(row, character, row, character);
  editor.revealRange(editor.selection);
}

function activeDocument() {
  const document = vscode.window.activeTextEditor?.document;
  if (!document) throw new Error("Open a document first.");
  return document;
}

/** Wraps a command so that each error shows as one error message. */
function command(run) {
  return async (...args) => {
    try {
      await run(...args);
    } catch (error) {
      if (!(error instanceof vscode.CancellationError)) vscode.window.showErrorMessage(error.message);
    }
  };
}

async function showFindings(check, collection) {
  const document = activeDocument();
  await diagnose(check, document, collection);
  if (collection.get(document.uri)?.length) await vscode.commands.executeCommand("workbench.actions.view.problems");
  else vscode.window.showInformationMessage(check.clean);
}

function activate(context) {
  const collection = vscode.languages.createDiagnosticCollection("weavon");
  const injections = vscode.languages.createDiagnosticCollection("weavon-injection");
  context.subscriptions.push(collection, injections);

  context.subscriptions.push(
    vscode.commands.registerCommand(
      "weavon.convert",
      command(async () => {
        const document = activeDocument();
        const format = await vscode.window.showQuickPick(OUTPUT_FORMATS, { placeHolder: "Pick the output format" });
        if (!format) return;
        const file = await outputFile(document, format.ext);
        if (file) await convertTo(document, format, file);
      }),
    ),
    vscode.commands.registerCommand(
      "weavon.exportPdf",
      command(async () => {
        const document = activeDocument();
        const file = await outputFile(document, "pdf", "", false);
        if (file) await convertTo(document, OUTPUT_FORMATS.find((f) => f.to === "pdf"), file);
      }),
    ),
    vscode.commands.registerCommand(
      "weavon.lint",
      command(() => showFindings(CHECKS.lint, collection)),
    ),
    vscode.commands.registerCommand(
      "weavon.checkInjection",
      command(() => showFindings(CHECKS.injection, injections)),
    ),
    vscode.commands.registerCommand(
      "weavon.build",
      command(async () => {
        const folder = workspaceFolder();
        if (!folder) throw new Error("Open a folder first.");
        await buildProject(folder);
      }),
    ),
    vscode.commands.registerCommand(
      "weavon.openAddress",
      command(async () => {
        const text = await vscode.window.showInputBox({ placeHolder: "notes.md#b12" });
        if (!text) return;
        const document = vscode.window.activeTextEditor?.document;
        const folder = document && !document.isUntitled ? path.dirname(document.uri.fsPath) : undefined;
        await openAddressedFile(text, workspaceFolder() ?? folder);
      }),
    ),
    vscode.commands.registerCommand(
      "weavon.format",
      command(async () => {
        const editor = vscode.window.activeTextEditor;
        if (!editor || editor.document.languageId !== "markdown") throw new Error("Open a Markdown document first.");
        const version = editor.document.version;
        const edits = await formatEdits(editor.document);
        if (
          edits.length === 0 ||
          editor.document.isClosed ||
          (version !== undefined && editor.document.version !== version)
        ) {
          return;
        }
        const change = new vscode.WorkspaceEdit();
        change.set(editor.document.uri, edits);
        await vscode.workspace.applyEdit(change);
      }),
    ),
    vscode.commands.registerCommand(
      "weavon.diff",
      command(async () => {
        const document = activeDocument();
        const picked = await vscode.window.showOpenDialog({
          canSelectMany: false,
          openLabel: "Compare",
          title: "Pick the older version of the document",
          defaultUri: document.isUntitled ? undefined : vscode.Uri.file(path.dirname(document.uri.fsPath)),
        });
        if (!picked?.length) return;
        const format = await vscode.window.showQuickPick(DIFF_FORMATS, { placeHolder: "Pick the redline format" });
        if (!format) return;
        const file = await outputFile(document, format.ext, ".diff");
        if (!file) return;
        // -f would set the format of both files, so the new text uses --from-new.
        const source = sourceOf(document);
        const newArgs = source.args[0] === "-f" ? ["--from-new", ...source.args.slice(1)] : source.args;
        const args = ["diff", picked[0].fsPath, ...newArgs, "-t", format.to, "-o", file];
        if (format.standalone) args.push("-s");
        const result = await runWeavon(args, source);
        if (result.code !== 0) throw failure(result);
        await announce(file);
      }),
    ),
    vscode.languages.registerDocumentFormattingEditProvider(
      { language: "markdown" },
      {
        async provideDocumentFormattingEdits(document) {
          try {
            return await formatEdits(document);
          } catch (error) {
            vscode.window.showErrorMessage(error.message);
            return [];
          }
        },
      },
    ),
    vscode.workspace.onDidSaveTextDocument((document) => {
      const enabled = vscode.workspace.getConfiguration("weavon", document.uri).get("lintOnSave");
      if (!enabled || !(document.languageId in INPUT_FORMATS)) return;
      diagnose(CHECKS.lint, document, collection).catch((error) => {
        collection.delete(document.uri);
        console.error(`weavon lint failed for ${document.uri.fsPath}. ${error.message}`);
      });
    }),
    vscode.workspace.onDidCloseTextDocument((document) => {
      markDocumentClosed(document);
      collection.delete(document.uri);
      injections.delete(document.uri);
    }),
  );
}

function deactivate() {
  for (const child of running) child.kill();
}

module.exports = {
  activate,
  deactivate,
  toDiagnostics,
  sourceOf,
  runWeavon,
  CHECKS,
  diagnose,
  buildProject,
  parseAddress,
  openAddressedFile,
  formatEdits,
  markDocumentClosed,
  OUTPUT_FORMATS,
  DIFF_FORMATS,
};

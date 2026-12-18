"use strict";

const MAX_INPUT_MIB = 16;
const byId = id => document.getElementById(id);
const input = byId("input");
const revision = byId("revision");
const from = byId("from");
const to = byId("to");
const mode = byId("mode");
const inspect = byId("inspect");
const output = byId("output");
const statusLine = byId("status");
const tabs = [...byId("tools").querySelectorAll("button")];
const tools = {
  convert: ["Output", "Drop a file into the editor or type to convert."],
  diff: ["Redline", "Enter two texts in the same format. Underlines mark additions. Strikes mark deletions."],
  lint: ["Diagnostics", "Select a line number to locate the finding in the document."],
  format: ["Markdown", "Rewrite the document as Markdown with consistent spacing."],
  chunk: ["Chunks", "Expand a chunk to see its text and estimated token count."],
};
const rules = {
  W001: "Heading level skipped", W002: "Missing alternative text", W003: "Unclear link text",
  W004: "Duplicate identifier", W005: "Broken internal link", W006: "Missing local file",
  W007: "Missing table header", W008: "Unresolved cross-reference",
  W009: "Unknown citation", W010: "Unquoted decimal",
};
const extensions = { markdown: "md", gfm: "md", latex: "tex", plain: "txt" };
let tool = "convert";
let engine, bytes, result, timer;
let generation = 0;
let connection = 0;

function element(tag, text) {
  const node = document.createElement(tag);
  node.textContent = text;
  return node;
}

function preview(html) {
  const template = document.createElement("template");
  template.innerHTML = html;
  const article = document.createElement("article");
  const allowed = new Set("h1 h2 h3 h4 h5 h6 p strong em b i code pre ul ol li del ins s sub sup blockquote hr br table thead tbody tr th td caption dl dt dd div span".split(" "));
  function append(parent, node) {
    if (node.nodeType === Node.TEXT_NODE) {
      parent.append(node.data);
    } else if (allowed.has(node.localName)) {
      const clean = document.createElement(node.localName);
      for (const child of node.childNodes) append(clean, child);
      parent.append(clean);
    } else if (node.localName === "img") {
      parent.append(node.getAttribute("alt") || "");
    } else if (node.localName === "a") {
      parent.append(node.textContent);
    }
  }
  for (const node of template.content.childNodes) append(article, node);
  return article;
}

function offset(line, column) {
  const lines = input.value.split("\n");
  const before = lines.slice(0, line - 1).join("\n");
  const prefix = [...(lines[line - 1] || "")].slice(0, column - 1).join("");
  return before.length + Number(line > 1) + prefix.length;
}

function finding(item) {
  const card = document.createElement("div");
  card.className = "finding";
  const label = element("b", [item.severity, item.code, rules[item.code]].filter(Boolean).join(" · "));
  label.className = item.severity;
  card.append(label, element("p", item.message));
  if (item.help) card.append(element("p", item.help));
  if (item.location && !bytes) {
    const { start_line: line, start_col: col, end_line: end, end_col: last } = item.location;
    const jump = element("button", `Line ${line}, column ${col} to line ${end}, column ${last}`);
    jump.addEventListener("click", () => {
      input.focus();
      input.setSelectionRange(offset(line, col), offset(end, last));
    });
    card.append(jump);
  }
  return card;
}

function chunk(item) {
  const card = document.createElement("details");
  const title = item.heading_path.join(" / ") || "Document";
  card.open = item.index === 0;
  card.append(element("summary", `${item.index + 1}. ${title} · ~${item.token_estimate} tokens`),
    element("pre", item.markdown));
  return card;
}

function display(source = false) {
  const { data, format } = result;
  output.replaceChildren();
  byId("view").hidden = format !== "html";
  byId("view").textContent = source ? "Preview" : "Source";
  if (data instanceof Uint8Array) {
    output.append(element("p", format.toUpperCase() + " file ready. Download it to view the document."));
  } else if (format === "html" && !source) {
    output.append(preview(data));
  } else if (tool === "chunk" && inspect.value === "tree") {
    const doc = JSON.parse(data);
    for (const [index, block] of doc.blocks.entries()) {
      const card = document.createElement("details");
      card.open = index === 0;
      card.append(element("summary", `${index + 1}. ${block.t}`), element("pre", JSON.stringify(block, null, 2)));
      output.append(card);
    }
    if (!doc.blocks.length) output.append(element("p", "No blocks."));
  } else if (Array.isArray(data)) {
    if (!data.length) output.append(element("p", tool === "lint" ? "No findings." : "No chunks."));
    for (const item of data) output.append(tool === "lint" ? finding(item) : chunk(item));
  } else {
    output.append(element("pre", data));
  }
  output.scrollTop = 0;
}

function reset() {
  clearTimeout(timer);
  generation++;
  result = null;
  output.replaceChildren();
  output.classList.remove("error");
  byId("save").disabled = byId("copy").disabled = byId("view").hidden = true;
  byId("size").textContent = "";
  statusLine.textContent = "";
}

function showError(error) {
  output.classList.add("error");
  output.textContent = error.message;
  statusLine.textContent = "Could not complete the request.";
}

async function run() {
  reset();
  if (!engine) return;
  const request = generation;
  const options = { input: bytes || input.value, from: from.value };
  const format = { convert: to.value, diff: "html", format: "markdown", chunk: "json", lint: "json" }[tool];
  statusLine.textContent = "Working…";
  try {
    let data;
    const chunks = tool === "chunk" && inspect.value === "chunks";
    const textOnly = tool === "diff" || (engine.features && (tool === "lint" || chunks));
    if (bytes && textOnly) {
      throw new Error("Convert the file to text before you use this tool.");
    }
    if (tool === "diff") {
      data = await engine.diff({ old: input.value, new: revision.value, from: from.value });
    } else if (tool === "lint") {
      data = await engine.lint(options);
    } else if (chunks) {
      const tokens = byId("tokens");
      if (!tokens.value || !tokens.checkValidity()) throw new Error("Enter a token limit from 1 to 32768.");
      data = await engine.chunk({ ...options, maxTokens: tokens.valueAsNumber });
    } else {
      data = await engine.convert({ ...options, to: format });
    }
    if (request !== generation) return;
    const content = Array.isArray(data) ? JSON.stringify(data, null, 2) : data;
    result = { data, format, content };
    display();
    byId("save").disabled = false;
    byId("copy").disabled = typeof content !== "string";
    byId("size").textContent = new Blob([content]).size.toLocaleString() + " bytes";
    if (Array.isArray(data)) {
      const unit = tool === "lint" ? "finding" : "chunk";
      statusLine.textContent = data.length + " " + unit + (data.length === 1 ? "" : "s");
    } else {
      statusLine.textContent = "Ready";
    }
  } catch (error) {
    if (request === generation) showError(error);
  }
}

function changed() {
  reset();
  const size = bytes ? bytes.length + " bytes" : input.value.length.toLocaleString() + " characters";
  byId("count").textContent = size;
  byId("budget").hidden = tool !== "chunk" || inspect.value === "tree";
  byId("hint").textContent = tool === "chunk" && inspect.value === "tree"
    ? "Expand a block to see its structure in Pandoc JSON." : tools[tool][1];
  byId("stamp").textContent = tool === "convert" ? (extensions[to.value] || to.value).toUpperCase() : tool.toUpperCase();
  if (engine && byId("live").checked && !(tool === "convert" && WeavonBridge.binary.has(to.value))) {
    timer = setTimeout(run, 180);
  } else if (engine) {
    statusLine.textContent = "Run to update the result.";
  }
}

function choose(button) {
  tool = button.value;
  for (const tab of tabs) {
    tab.setAttribute("aria-checked", String(tab === button));
    tab.tabIndex = tab === button ? 0 : -1;
  }
  motion.select(tabs.indexOf(button));
  byId("action").textContent = button.textContent;
  byId("resultTitle").textContent = tools[tool][0];
  to.hidden = tool !== "convert";
  inspect.hidden = tool !== "chunk";
  byId("resultTitle").hidden = !inspect.hidden;
  byId("original").textContent = tool === "diff" ? "Original" : "Document";
  byId("original").classList.toggle("sr", tool !== "diff");
  revision.hidden = byId("revised").hidden = tool !== "diff";
  changed();
}

async function connect() {
  const ticket = ++connection;
  const selected = mode.value;
  engine = null;
  reset();
  byId("run").disabled = true;
  const connectionLabel = byId("connection");
  connectionLabel.classList.remove("ready");
  connectionLabel.textContent = "Connecting";
  byId("notice").hidden = true;
  try {
    const next = await WeavonBridge.connect(selected, new URL(location.href));
    if (ticket !== connection) return;
    engine = next;
    for (const option of document.querySelectorAll("[data-feature]")) {
      option.disabled = !!engine.features && !engine.features.includes("all-formats") &&
        !engine.features.includes(option.dataset.feature);
    }
    if (to.selectedOptions[0].disabled) to.value = "html";
    if (from.selectedOptions[0].disabled && !bytes) from.value = "markdown";
    connectionLabel.textContent = "v" + next.version;
    connectionLabel.classList.add("ready");
    byId("run").disabled = false;
    changed();
  } catch (error) {
    if (ticket !== connection) return;
    connectionLabel.textContent = "Unavailable";
    byId("notice").hidden = false;
    byId("notice").textContent = selected === "offline"
      ? "WebAssembly is unavailable. Open the offline bundle or select Server. " + error.message
      : "Start weavon serve --ui tools/web or select WebAssembly.";
  }
}

async function openFile(file) {
  if (!file) return;
  reset();
  const request = generation;
  try {
    if (file.size > MAX_INPUT_MIB * 1024 * 1024) {
      throw new Error(`Choose a file of at most ${MAX_INPUT_MIB} MiB.`);
    }
    const buffer = new Uint8Array(await file.arrayBuffer());
    if (request !== generation) return;
    const ext = file.name.split(".").pop().toLowerCase();
    const detected = engine?.sniff?.(buffer) || ({ md: "markdown", htm: "html", tex: "latex" })[ext] || ext;
    const format = [...from.options].find(option => option.value === detected);
    if (format?.disabled || (!format && WeavonBridge.binary.has(detected))) throw new Error("This engine cannot read that format.");
    const binary = WeavonBridge.binary.has(detected);
    const text = binary ? file.name : new TextDecoder("utf-8", { fatal: true }).decode(buffer);
    from.value = format?.value || "markdown";
    bytes = binary ? buffer : null;
    input.value = text;
    input.readOnly = from.disabled = binary;
    byId("fileName").textContent = file.name;
    if (binary) choose(tabs[0]);
    else changed();
  } catch (error) {
    if (request === generation) showError(error);
  }
}

for (const tab of tabs) tab.addEventListener("click", () => choose(tab));
byId("tools").addEventListener("keydown", event => {
  const i = tabs.indexOf(event.target);
  const next = { ArrowLeft: i - 1, ArrowRight: i + 1, ArrowUp: i - 1, ArrowDown: i + 1, Home: 0, End: tabs.length - 1 }[event.key];
  if (next === undefined) return;
  event.preventDefault();
  const tab = tabs[(next + tabs.length) % tabs.length];
  tab.focus();
  choose(tab);
});
byId("open").onclick = () => byId("file").click();
byId("file").onchange = event => {
  openFile(event.target.files[0]);
  event.target.value = "";
};
input.ondragover = event => event.preventDefault();
input.ondrop = event => {
  event.preventDefault();
  openFile(event.dataTransfer.files[0]);
};
byId("clear").onclick = () => {
  bytes = null;
  input.value = "";
  input.readOnly = from.disabled = false;
  byId("fileName").textContent = "Untitled";
  input.focus();
  changed();
};
byId("save").onclick = () => {
  const link = document.createElement("a");
  link.href = URL.createObjectURL(new Blob([result.content]));
  link.download = "weavon-" + tool + "." + (extensions[result.format] || result.format);
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 1000);
};
byId("copy").onclick = async () => {
  try {
    await navigator.clipboard.writeText(result.content);
    statusLine.textContent = "Copied";
  } catch {
    statusLine.textContent = "Clipboard unavailable. Select the text to copy it.";
  }
};
byId("view").onclick = () => display(byId("view").textContent === "Source");
byId("run").onclick = run;
document.addEventListener("keydown", event => {
  if ((event.metaKey || event.ctrlKey) && event.key === "Enter") {
    event.preventDefault();
    run();
  }
});
for (const control of [input, revision, from, to, inspect, byId("tokens"), byId("live")]) {
  control.addEventListener("input", changed);
}
function theme(dark) {
  document.documentElement.dataset.theme = dark ? "dark" : "light";
  byId("theme").setAttribute("aria-pressed", String(dark));
}
theme(matchMedia("(prefers-color-scheme: dark)").matches);
if (/Mac|iPhone|iPad/.test(navigator.platform)) byId("shortcut").querySelector("kbd").textContent = "⌘";
byId("theme").onclick = () => theme(document.documentElement.dataset.theme !== "dark");
mode.onchange = connect;
if (location.protocol === "file:" || globalThis.loadWeavon || location.search === "?offline") mode.value = "offline";
revision.value = input.value.replace("Two pairs", "Three pairs").replace("tall grass", "sand");
connect();

--   luajit plugins/weavon.nvim/tests/test_weavon.lua   (from the repository root)
local root = arg[0]:match("^(.*)/tests/[^/]+$") or "."
package.path = root .. "/lua/?.lua;" .. root .. "/lua/?/init.lua;" .. package.path

local buffer = { name = "/docs/notes.md", filetype = "markdown", modified = false, lines = { "# A", "", "text" } }

local diagnostic_sets, quickfix, ex_commands, opened, encoded, decode_opts = {}, {}, {}, {}, {}, {}
local user_commands, files = {}, {}
local ex_error, cursor
local decoded = { ["[]"] = {} }

local function list_extend(dst, src)
  for _, value in ipairs(src) do
    table.insert(dst, value)
  end
  return dst
end

_G.vim = {
  log = { levels = { INFO = 2, WARN = 3, ERROR = 4 } },
  diagnostic = {
    severity = { ERROR = 1, WARN = 2, INFO = 3, HINT = 4 },
    set = function(ns, buf, items) table.insert(diagnostic_sets, { ns = ns, buf = buf, items = items }) end,
    setqflist = function(opts) table.insert(quickfix, opts) end,
  },
  api = {
    nvim_create_namespace = function(name) return name end,
    nvim_create_augroup = function() return 1 end,
    nvim_create_user_command = function(name, fn) user_commands[name] = fn end,
    nvim_buf_get_name = function() return buffer.name end,
    nvim_buf_get_lines = function() return buffer.lines end,
    nvim_buf_is_valid = function() return true end,
    nvim_get_current_buf = function() return 7 end,
  },
  json = {
    encode = function(value)
      table.insert(encoded, value)
      return "JSON" .. #encoded
    end,
    decode = function(text, opts)
      table.insert(decode_opts, opts)
      return decoded[text] or error("not JSON")
    end,
  },
  empty_dict = function() return {} end,
  trim = function(text) return (text:gsub("^%s+", ""):gsub("%s+$", "")) end,
  uv = { fs_stat = function(path) return files[path] and { type = files[path] } end },
  cmd = function(command)
    if ex_error then error(ex_error, 0) end
    table.insert(ex_commands, command)
  end,
  ui = { open = function(path) table.insert(opened, path) return {} end },
  bo = setmetatable({}, { __index = function() return buffer end }),
  fs = {
    dirname = function(path) return (path:match("^(.*)/[^/]*$")) end,
    basename = function(path) return (path:match("[^/]*$")) end,
  },
  fn = {
    getcwd = function() return "/work" end,
    getline = function(line) return buffer.lines[line] or "" end,
    byteidxcomp = function(text, index) return text == "😃 Text" and index == 2 and 5 or index end,
    cursor = function(line, column) cursor = { line, column } end,
    fnameescape = function(path) return (path:gsub("[ #%%\\]", "\\%0")) end,
    fnamemodify = function(path, modifier)
      if modifier == ":r" then return (path:gsub("%.[^./]*$", "")) end
      if modifier == ":p" then return path:sub(1, 1) == "/" and path or "/work/" .. path end
      return path
    end,
  },
  list_extend = list_extend,
  notify = function(message, level)
    _G.last_notice = message
    _G.last_level = level
  end,
}

local weavon = require("weavon")
local locator = require("weavon.locator")
local calls, replies = {}, {}
weavon.run = function(args, opts, on_exit)
  table.insert(calls, { args = args, opts = opts })
  local result = table.remove(replies, 1)
  if result then on_exit(result) end
end
local function reply(result)
  table.insert(replies, { code = result.code or 0, stdout = result.stdout or "", stderr = result.stderr or "" })
end
local function last(list) return list[#list] end

local failures = 0
local function check(name, ok)
  print((ok and "ok " or "not ok ") .. name)
  if not ok then failures = failures + 1 end
end
local function group(name, run)
  for i = #replies, 1, -1 do replies[i] = nil end
  ex_error = nil
  local ok, err = pcall(run)
  if not ok then check(name .. ": " .. tostring(err), false) end
end
local function same(a, b)
  if #a ~= #b then return false end
  for i = 1, #a do
    if a[i] ~= b[i] then return false end
  end
  return true
end

local items = weavon.to_diagnostics({
  { code = "W001", severity = "warning", message = "skip", help = "use H2",
    location = { start_line = 3, start_col = 5, end_line = 3, end_col = 6 } },
  { code = "E1", severity = "error", message = "bad", location = { start_line = 1, start_col = 1 } },
})
check("to_diagnostics makes 0-based positions", items[1].lnum == 2 and items[1].col == 4 and items[1].end_col == 5)
check("to_diagnostics keeps the code and the help", items[1].code == "W001" and items[1].message == "skip\nuse H2")
check("to_diagnostics maps the severity", items[1].severity == 2 and items[2].severity == 1)

check("output_path puts the output next to the source", weavon.output_path("/docs/notes.md", "html") == "/docs/notes.html")
check("output_path never returns the source file", weavon.output_path("/docs/notes.md", "md") == "/docs/notes.out.md")

weavon.convert("pdf")
check("convert reads a saved buffer by path", same(calls[1].args,
  { "/docs/notes.md", "-t", "pdf", "-o", "/docs/notes.pdf", "--pdf-engine=embedded" }))
check("convert runs in the folder of the file", calls[1].opts.cwd == "/docs")

buffer.modified = true
weavon.convert("html")
check("convert sends a modified buffer on standard input", same(calls[2].args,
  { "-f", "markdown", "-", "-t", "html", "-o", "/docs/notes.html", "-s" }) and calls[2].opts.stdin == "# A\n\ntext\n")

weavon.diff("old.md")
check("diff gives the format of the unsaved text with --from-new", same(calls[3].args,
  { "diff", "/work/old.md", "--from-new", "markdown", "-", "-t", "html", "-o", "/docs/notes.diff.html", "-s" }))

weavon.convert("nope")
check("convert refuses an unknown format", #calls == 3 and _G.last_notice:find("nope", 1, true) ~= nil)

local INJECTION_ARGS = { "check", "--checks", "injection", "--format", "json", "--fail-on", "never" }

group("check injection", function()
  buffer.modified = false
  decoded.FINDINGS = {
    { code = "W_SHIELD_INJECTION", severity = "warning",
      message = "The rule SHIELD-ROLE-OVERRIDE found text that tells a model to change its role.",
      location = { file = "/docs/notes.md", start_line = 3, start_col = 1, end_line = 4, end_col = 1 } },
    { code = "W_SHIELD_HIDDEN_CHANNEL", severity = "error",
      message = "Invisible Unicode tag characters hide text. The rule SHIELD-UNI-TAG found decoded tag text.",
      location = { file = "/docs/notes.md", start_line = 2, start_col = 3, end_line = 2, end_col = 9 } },
    { code = "W_SHIELD_INCOMPLETE", severity = "warning", message = "The scan stopped before the end of the input." },
  }
  reply({ stdout = "FINDINGS" })
  weavon.check("injection", 0, true)
  local run = last(calls)
  check("check injection reads the saved file", same(run.args, list_extend(list_extend({}, INJECTION_ARGS), { "/docs/notes.md" }))
    and run.opts.cwd == "/docs")
  local opts = last(decode_opts)
  check("check reads a JSON null as nil", opts.luanil.object == true and opts.luanil.array == true)
  local set = last(diagnostic_sets)
  check("check puts the injection findings in their own namespace", set.ns == "weavon-injection" and set.buf == 7 and #set.items == 3)
  local role, hidden, incomplete = set.items[1], set.items[2], set.items[3]
  check("check keeps the code, the rule and the place of a finding", role.code == "W_SHIELD_INJECTION"
    and role.message:find("SHIELD-ROLE-OVERRIDE", 1, true) ~= nil and role.lnum == 2 and role.col == 0 and role.end_lnum == 3)
  check("check keeps the error severity of a hidden channel", hidden.severity == 1 and hidden.lnum == 1 and hidden.col == 2 and hidden.end_col == 8)
  check("check puts a finding with no location on the first line", incomplete.code == "W_SHIELD_INCOMPLETE"
    and incomplete.lnum == 0 and incomplete.col == 0 and incomplete.severity == 2)
  check("check opens the quickfix list of its namespace", #quickfix == 1 and quickfix[1].namespace == "weavon-injection" and quickfix[1].open == true)
end)

group("check an unsaved buffer", function()
  buffer.name, buffer.modified = "", true
  reply({ stdout = "[]" })
  weavon.check("lint", 0, false)
  local lint = last(calls)
  check("lint of an unsaved buffer leaves out the file checks", same(lint.args,
    { "lint", "--diagnostics=json", "--fail-on", "never", "--no-check-files", "-f", "markdown", "-" }))
  check("lint puts its findings in the weavon namespace", last(diagnostic_sets).ns == "weavon")
  reply({ stdout = "[]" })
  weavon.check("injection", 0, true)
  local injection = last(calls)
  check("check injection sends an unsaved buffer on standard input", same(injection.args,
    list_extend(list_extend({}, INJECTION_ARGS), { "-f", "markdown", "-" })) and injection.opts.stdin == "# A\n\ntext\n"
    and injection.opts.cwd == "/work")
  check("check with no findings says so and opens no list", _G.last_notice == "Weavon found no prompt injection." and #quickfix == 1)
  buffer.name, buffer.modified = "/docs/notes.md", false
end)

group("check failures", function()
  local sets = #diagnostic_sets
  reply({ code = 1, stderr = "error: cannot read /docs/notes.md: no such file\n" })
  weavon.check("injection", 0, true)
  check("a failed check shows the error and keeps the findings",
    _G.last_notice == "error: cannot read /docs/notes.md: no such file" and _G.last_level == 4 and #diagnostic_sets == sets)
  reply({ stdout = "Usage: weavon check" })
  weavon.check("injection", 0, true)
  check("a check that prints no JSON shows an error",
    _G.last_notice == "weavon check --checks injection printed text that is not JSON." and #diagnostic_sets == sets)
end)

group("build", function()
  reply({ stderr = "Reading weavon.yaml\nBuilt the book into /work/book/dist\n" })
  weavon.build({ "--target", "pdf" })
  check("build runs weavon build in the current folder", same(last(calls).args, { "build", "--target", "pdf" })
    and last(calls).opts.cwd == "/work")
  check("build shows the last line that weavon prints", _G.last_notice == "Built the book into /work/book/dist")
  reply({})
  weavon.build()
  check("build with no output says that the project is built", same(last(calls).args, { "build" })
    and _G.last_notice == "Weavon built the project.")
  reply({ code = 6, stderr = "weavon: the batch has no input files.\nhint: add chapters to weavon.yaml\n" })
  weavon.build({})
  check("a failed build shows the error of weavon", _G.last_notice:find("the batch has no input files", 1, true) ~= nil
    and _G.last_level == 4)
end)

local function adr_vectors()
  local file = assert(io.open(root .. "/../../docs/adr/0002-locators.md"))
  local section = file:read("*a"):match("### Test vectors(.-)## Reasons")
  file:close()
  local function unquote(cell)
    return ((cell:match("^`(.*)`$") or cell):gsub("\\u(%x%x%x%x)", function(hex)
      local code = tonumber(hex, 16)
      if code < 128 then return string.char(code) end
      return string.char(192 + math.floor(code / 64), 128 + code % 64)
    end))
  end
  local vectors = {}
  for line in section:gmatch("[^\n]+") do
    line = line:match("^%s*(.-)%s*$")
    if line:sub(1, 3) == "| `" then
      local cells = {}
      for cell in line:gmatch("|([^|]*)") do table.insert(cells, cell:match("^%s*(.-)%s*$")) end
      table.insert(vectors, { input = unquote(cells[1]), path = unquote(cells[2]), part = unquote(cells[3]), error = cells[4] })
    end
  end
  return vectors
end

group("locator.parse", function()
  assert(type(locator.parse) == "function", "weavon.locator.parse is missing")
  local vectors = adr_vectors()
  check("the ADR has the locator test vectors", #vectors >= 50)
  local wrong = {}
  for _, vector in ipairs(vectors) do
    local ok, address = pcall(locator.parse, vector.input)
    local good = not ok and type(address) == "string" and not address:find("%.lua:%d+:")
    if vector.error == "" then
      good = ok and address.path == vector.path and (address.part and address.part.text or "") == vector.part
    end
    if not good then table.insert(wrong, vector.input) end
  end
  check("locator.parse gives the result of each ADR test vector" .. (#wrong > 0 and ": " .. table.concat(wrong, ", ") or ""),
    #wrong == 0)
  check("locator.parse gives the error text with no Lua position",
    select(2, pcall(locator.parse, "report.pdf#b12")) == "This format has fixed pages. Use `pN/bM`.")
  local sha = "6C8CA125EBCF84778F03A39E971A53DF3F886ADF2A6C1759F64107F8347D51A7"
  local ok, bound = pcall(locator.parse, "book.xlsx#Sales Q1 2026/A1:Z99 " .. sha)
  check("locator.parse takes a SHA-256 after the address", ok and bound.path == "book.xlsx"
    and bound.part.text == "Sales Q1 2026/A1:Z99" and bound.sha256 == sha:lower())
  local short_ok, short = pcall(locator.parse, "notes.md#b3 abc123")
  check("locator.parse reads a short digest as part of the part", not short_ok and short:find("Not a valid part", 1, true) == 1)
end)

group("open_addressed_file", function()
  files["/work/a#1.md"], files["/work/report.pdf"], files["/work/folder.md"] = "file", "file", "directory"
  decoded.LOCATED = { id = 2, result = { structuredContent = { parts = {
    { address = "a%231.md#b1", location = { start_line = 1, start_col = 1 } },
    { address = "a%231.md#b2", location = { start_line = 3, start_col = 3 } },
  } } } }
  reply({ stdout = "LOCATED\n" })
  buffer.lines[3] = "😃 Text"
  weavon.open_addressed_file("a%231.md#b2")
  buffer.lines[3] = "text"
  check("open_addressed_file moves to the byte column of the requested block", same(cursor, { 3, 6 }))
  check("open_addressed_file edits a text file", last(ex_commands) == "edit /work/a\\#1.md")
  decoded.OUTLINE = { id = 2, result = { structuredContent = { outline = {
    { address = "a%231.md#b1", location = { start_line = 2, start_col = 1 } },
  } } } }
  reply({ stdout = "OUTLINE\n" })
  weavon.open_addressed_file("a%231.md#b1")
  check("open_addressed_file uses a heading location", same(cursor, { 2, 1 }))
  weavon.open_addressed_file("report.pdf#page=2&zoom=50")
  check("open_addressed_file gives a PDF to the program of the system", last(opened) == "/work/report.pdf")
  local edits = #ex_commands
  weavon.open_addressed_file("missing.md#b1")
  check("open_addressed_file says when the file is missing", _G.last_notice == "Weavon cannot find /work/missing.md." and _G.last_level == 4)
  weavon.open_addressed_file("folder.md")
  check("open_addressed_file refuses a folder", _G.last_notice == "Weavon cannot find /work/folder.md.")
  weavon.open_addressed_file("report.pdf#b1")
  check("open_addressed_file shows why a locator is not valid", _G.last_notice == "This format has fixed pages. Use `pN/bM`." and _G.last_level == 4)
  check("open_addressed_file edits no file after an error", #ex_commands == edits)
  ex_error = "Vim:E37: No write since last change (add ! to override)"
  reply({ stdout = "LOCATED\n" })
  weavon.open_addressed_file("a%231.md#b1")
  ex_error = nil
  check("open_addressed_file shows the error of :edit", _G.last_notice == "Vim:E37: No write since last change (add ! to override)" and _G.last_level == 4)
end)

group("open_addressed_file with a revision", function()
  files["/work/notes.md"] = "file"
  local digest, other = ("ab"):rep(32), ("cd"):rep(32)
  local function inspected(sha256)
    return { jsonrpc = "2.0", id = 2, result = { isError = false,
      structuredContent = { revision = { source = "notes.md", source_sha256 = sha256, analysis_id = "weavon-test/blocks" } } } }
  end
  decoded.INIT = { jsonrpc = "2.0", id = 1, result = {} }
  decoded.CURRENT, decoded.CHANGED = inspected(digest), inspected(other)
  decoded.REFUSED = { jsonrpc = "2.0", id = 2,
    result = { isError = true, content = { { type = "text", text = "E_UNSUPPORTED: weavon cannot inspect this file." } } } }
  local first = #encoded + 1
  reply({ stdout = "INIT\nCURRENT\n" })
  weavon.open_addressed_file("notes.md#b2 " .. digest)
  local mcp = last(calls)
  check("open_addressed_file asks weavon mcp for the revision", same(mcp.args, { "mcp", "--root", "/work" }) and mcp.opts.cwd == "/work")
  local inspect = encoded[first + 2]
  check("open_addressed_file sends initialize, initialized and inspect", encoded[first].method == "initialize"
    and encoded[first + 1].method == "notifications/initialized" and inspect.params.name == "inspect"
    and inspect.params.arguments.path == "notes.md")
  check("open_addressed_file sends one request on each line", mcp.opts.stdin == ("JSON%d\nJSON%d\nJSON%d\n"):format(first, first + 1, first + 2))
  check("open_addressed_file starts at the top when a server gives no locations", same(cursor, { 1, 1 }))
  check("open_addressed_file edits the file of a current address", last(ex_commands) == "edit /work/notes.md")
  local edits = #ex_commands
  reply({ stdout = "INIT\nCHANGED\n" })
  weavon.open_addressed_file("notes.md#b2 " .. digest)
  check("open_addressed_file refuses a stale address", _G.last_notice == ("E_ADDRESS_STALE: notes.md changed after the address was made. "
    .. "The address is for SHA-256 %s, and the file has %s."):format(digest, other) and #ex_commands == edits)
  reply({ stdout = "INIT\nREFUSED\n" })
  weavon.open_addressed_file("notes.md#b2 " .. digest)
  check("open_addressed_file shows the error of weavon mcp", _G.last_notice == "E_UNSUPPORTED: weavon cannot inspect this file."
    and #ex_commands == edits)
  decoded.DIAGNOSTICS = { schema = "weavon.diagnostics", diagnostics = {
    { code = "E_UTF8_DECODING", severity = "error", message = "UTF-8 decoding error in notes.md at byte offset 0." } } }
  decoded.UNREADABLE = { jsonrpc = "2.0", id = 2, result = { isError = true, content = { { type = "text", text = "DIAGNOSTICS" } } } }
  reply({ stdout = "INIT\nUNREADABLE\n" })
  weavon.open_addressed_file("notes.md#b2 " .. digest)
  check("open_addressed_file shows the code and the message of a diagnostic of weavon mcp",
    _G.last_notice == "E_UTF8_DECODING: UTF-8 decoding error in notes.md at byte offset 0." and #ex_commands == edits)
end)

group("commands", function()
  weavon.create_commands()
  files["/work/book.xlsx"] = "file"
  user_commands.WeavonOpen({ args = "book.xlsx#Sales Q1 2026/A1:Z99", fargs = { "book.xlsx#Sales", "Q1", "2026/A1:Z99" } })
  check(":WeavonOpen reads an address with spaces", last(opened) == "/work/book.xlsx")
  reply({})
  user_commands.WeavonBuild({ fargs = { "--target", "html" } })
  check(":WeavonBuild passes its arguments to weavon build", same(last(calls).args, { "build", "--target", "html" }))
  reply({ stdout = "[]" })
  user_commands.WeavonCheck({ fargs = {} })
  check(":WeavonCheck runs the prompt injection check", same(last(calls).args, list_extend(list_extend({}, INJECTION_ARGS), { "/docs/notes.md" })))
  reply({ stdout = "[]" })
  user_commands.WeavonLint({ fargs = {} })
  check(":WeavonLint runs weavon lint", last(calls).args[1] == "lint" and last(diagnostic_sets).ns == "weavon")
end)

if failures > 0 then
  os.exit(1)
end

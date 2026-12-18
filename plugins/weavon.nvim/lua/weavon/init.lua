-- Weavon for Neovim. Each command runs the weavon program with vim.system and
-- an argument list, so no shell reads a file name.
local locator = require("weavon.locator")
local M = {}

M.config = {
  -- The weavon program. A plain name is looked up on the PATH.
  cmd = "weavon",
  -- Check a document with weavon lint after each write.
  lint_on_save = true,
}

-- The Weavon input format of each Neovim file type.
M.input_formats = {
  markdown = "markdown",
  rst = "rst",
  org = "org",
  tex = "latex",
  plaintex = "latex",
  html = "html",
}

-- The file extension of each output format.
M.output_extensions = {
  html = "html",
  pdf = "pdf",
  docx = "docx",
  latex = "tex",
  epub = "epub",
  odt = "odt",
  pptx = "pptx",
  commonmark = "md",
  gfm = "md",
  ["llm-markdown"] = "md",
  rst = "rst",
  typst = "typ",
  plain = "txt",
}

local standalone = { html = true, latex = true }
local checks = {
  lint = {
    args = { "lint", "--diagnostics=json", "--fail-on", "never" },
    untitled = { "--no-check-files" },
    namespace = vim.api.nvim_create_namespace("weavon"),
    title = "weavon lint",
    clean = "Weavon found no problems.",
  },
  injection = {
    args = { "check", "--checks", "injection", "--format", "json", "--fail-on", "never" },
    untitled = {},
    namespace = vim.api.nvim_create_namespace("weavon-injection"),
    title = "weavon check --checks injection",
    clean = "Weavon found no prompt injection.",
  },
}
local json_nil = { luanil = { object = true, array = true } }
local binary_extensions = { pdf = true, docx = true, pptx = true, xlsx = true, odt = true, ods = true, epub = true }
local group = vim.api.nvim_create_augroup("weavon", { clear = true })

local function notify(message, level)
  vim.notify(message, level or vim.log.levels.INFO, { title = "Weavon" })
end

--- Runs weavon with `args` and calls `on_exit` with the result on the main loop.
function M.run(args, opts, on_exit)
  local cmd = { M.config.cmd }
  vim.list_extend(cmd, args)
  local ok, err = pcall(vim.system, cmd, { cwd = opts.cwd, stdin = opts.stdin or false, text = true }, function(result)
    vim.schedule(function()
      on_exit(result)
    end)
  end)
  if not ok then
    notify(("Weavon could not start %s. Install weavon or set cmd in setup(). %s"):format(M.config.cmd, err), vim.log.levels.ERROR)
  end
end

local function failed(result)
  local text = vim.trim(result.stderr ~= "" and result.stderr or (result.stdout or ""))
  if text == "" then
    text = ("weavon stopped with exit code %d."):format(result.code)
  end
  notify(text, vim.log.levels.ERROR)
end

--- Returns the arguments, the standard input and the folder that read buffer `buf`.
function M.source(buf)
  local file = vim.api.nvim_buf_get_name(buf)
  local from = M.input_formats[vim.bo[buf].filetype]
  local cwd = file ~= "" and vim.fs.dirname(file) or vim.fn.getcwd()
  if file == "" or vim.bo[buf].modified then
    local args = from and { "-f", from, "-" } or { "-" }
    local text = table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, false), "\n") .. "\n"
    return { args = args, stdin = text, cwd = cwd, file = file }
  end
  return { args = { file }, stdin = nil, cwd = cwd, file = file }
end

local severities = {
  error = vim.diagnostic.severity.ERROR,
  warning = vim.diagnostic.severity.WARN,
  info = vim.diagnostic.severity.INFO,
  note = vim.diagnostic.severity.INFO,
  help = vim.diagnostic.severity.HINT,
}

--- Turns the JSON findings of weavon lint into vim.diagnostic items.
function M.to_diagnostics(findings)
  local items = {}
  for _, finding in ipairs(findings) do
    local loc = finding.location or {}
    local lnum = math.max((loc.start_line or 1) - 1, 0)
    local col = math.max((loc.start_col or 1) - 1, 0)
    local message = finding.message
    if type(finding.help) == "string" and finding.help ~= "" then
      message = message .. "\n" .. finding.help
    end
    table.insert(items, {
      lnum = lnum,
      col = col,
      end_lnum = math.max((loc.end_line or loc.start_line or 1) - 1, lnum),
      end_col = math.max((loc.end_col or loc.start_col or 1) - 1, col),
      severity = severities[finding.severity] or vim.diagnostic.severity.WARN,
      message = message,
      code = finding.code,
      source = "weavon",
    })
  end
  return items
end

function M.check(name, buf, open_quickfix)
  local check = checks[name]
  buf = (buf == nil or buf == 0) and vim.api.nvim_get_current_buf() or buf
  local src = M.source(buf)
  local args = vim.list_extend({}, check.args)
  if src.file == "" then
    vim.list_extend(args, check.untitled)
  end
  vim.list_extend(args, src.args)
  M.run(args, src, function(result)
    if result.code ~= 0 then
      return failed(result)
    end
    local ok, findings = pcall(vim.json.decode, result.stdout ~= "" and result.stdout or "[]", json_nil)
    if not ok then
      return notify(("%s printed text that is not JSON."):format(check.title), vim.log.levels.ERROR)
    end
    if not vim.api.nvim_buf_is_valid(buf) then
      return
    end
    local items = M.to_diagnostics(findings)
    vim.diagnostic.set(check.namespace, buf, items)
    if open_quickfix then
      if #items == 0 then
        notify(check.clean)
      else
        vim.diagnostic.setqflist({ namespace = check.namespace, open = true, title = check.title })
      end
    end
  end)
end

function M.build(args)
  M.run(vim.list_extend({ "build" }, args or {}), { cwd = vim.fn.getcwd() }, function(result)
    if result.code ~= 0 then
      return failed(result)
    end
    local summary = vim.trim(result.stderr ~= "" and result.stderr or (result.stdout or "")):match("[^\n]*$")
    notify(summary ~= "" and summary or "Weavon built the project.")
  end)
end

local function mcp_error(text)
  local ok, report = pcall(vim.json.decode, text, json_nil)
  local first = ok and type(report) == "table" and type(report.diagnostics) == "table" and report.diagnostics[1]
  return first and ("%s: %s"):format(first.code, first.message) or text
end

local function inspect(file, on_result)
  local root = vim.fs.dirname(file)
  local requests = {
    { jsonrpc = "2.0", id = 1, method = "initialize", params = {
      protocolVersion = "2025-06-18", capabilities = vim.empty_dict(), clientInfo = { name = "weavon.nvim", version = "1" },
    } },
    { jsonrpc = "2.0", method = "notifications/initialized" },
    { jsonrpc = "2.0", id = 2, method = "tools/call", params = { name = "inspect", arguments = { path = vim.fs.basename(file) } } },
  }
  local lines = {}
  for _, request in ipairs(requests) do
    table.insert(lines, vim.json.encode(request) .. "\n")
  end
  M.run({ "mcp", "--root", root }, { cwd = root, stdin = table.concat(lines) }, function(result)
    if result.code ~= 0 then
      return failed(result)
    end
    local reply
    for line in result.stdout:gmatch("[^\n]+") do
      local ok, message = pcall(vim.json.decode, line, json_nil)
      if ok and type(message) == "table" and message.id == 2 then
        reply = message
      end
    end
    local answer = reply and reply.result
    if reply and reply.error then
      return notify(reply.error.message, vim.log.levels.ERROR)
    end
    if not answer or answer.isError then
      local content = answer and answer.content and answer.content[1]
      return notify(content and mcp_error(content.text) or "weavon mcp gave no revision.", vim.log.levels.ERROR)
    end
    on_result(answer.structuredContent or {})
  end)
end

local function show(file, location)
  local ok, err
  if binary_extensions[locator.extension(file)] then
    ok, err = vim.ui.open(file)
  else
    ok, err = pcall(vim.cmd, "edit " .. vim.fn.fnameescape(file))
    if ok and location then
      local line = location.start_line or 1
      local column = vim.fn.byteidxcomp(vim.fn.getline(line), (location.start_col or 1) - 1)
      vim.fn.cursor(line, math.max(0, column) + 1)
    end
  end
  if not ok then
    notify(err, vim.log.levels.ERROR)
  end
end

function M.open_addressed_file(text)
  local ok, address = pcall(locator.parse, text)
  if not ok then
    return notify(address, vim.log.levels.ERROR)
  end
  local file = vim.fn.fnamemodify(address.path, ":p")
  local stat = vim.uv.fs_stat(file)
  if not stat or stat.type ~= "file" then
    return notify(("Weavon cannot find %s."):format(file), vim.log.levels.ERROR)
  end
  local navigate = address.part and not binary_extensions[locator.extension(file)]
  if not address.sha256 and not navigate then
    return show(file)
  end
  inspect(file, function(result)
    local current = result.revision
    if address.sha256 and not (current and current.source_sha256) then
      return notify("weavon mcp gave no revision.", vim.log.levels.ERROR)
    end
    if address.sha256 and current.source_sha256 ~= address.sha256 then
      return notify(("E_ADDRESS_STALE: %s changed after the address was made. The address is for SHA-256 %s, and the file has %s.")
        :format(vim.fs.basename(file), address.sha256, current.source_sha256), vim.log.levels.ERROR)
    end
    if navigate then
      local suffix = "#" .. address.part.text
      for _, items in ipairs({ result.parts or {}, result.outline or {} }) do
        for _, item in ipairs(items) do
          if item.location and item.address and item.address:sub(-#suffix) == suffix then
            return show(file, item.location)
          end
        end
      end
    end
    show(file, navigate and {} or nil)
  end)
end

--- Formats the Markdown buffer `buf` with weavon fmt.
function M.fmt(buf)
  buf = (buf == nil or buf == 0) and vim.api.nvim_get_current_buf() or buf
  local lines = vim.api.nvim_buf_get_lines(buf, 0, -1, false)
  local text = table.concat(lines, "\n") .. "\n"
  local file = vim.api.nvim_buf_get_name(buf)
  local cwd = file ~= "" and vim.fs.dirname(file) or vim.fn.getcwd()
  M.run({ "fmt", "-" }, { stdin = text, cwd = cwd }, function(result)
    if result.code ~= 0 then
      return failed(result)
    end
    if result.stdout == text or not vim.api.nvim_buf_is_valid(buf) then
      return
    end
    local formatted = vim.split((result.stdout:gsub("\n$", "")), "\n", { plain = true })
    local view = vim.fn.winsaveview()
    vim.api.nvim_buf_set_lines(buf, 0, -1, false, formatted)
    vim.fn.winrestview(view)
  end)
end

--- Returns the output path next to the source file, never the source file itself.
function M.output_path(file, ext, suffix)
  local stem = file ~= "" and vim.fn.fnamemodify(file, ":r") or (vim.fn.getcwd() .. "/untitled")
  local out = ("%s%s.%s"):format(stem, suffix or "", ext)
  if out == file then
    out = ("%s.out.%s"):format(stem, ext)
  end
  return out
end

local function wrote(out)
  notify(("Weavon wrote %s."):format(vim.fn.fnamemodify(out, ":~:.")))
end

--- Converts the current buffer to `to`. `output` is optional.
function M.convert(to, output)
  local ext = M.output_extensions[to]
  if not ext then
    return notify(("%s is not an output format of :WeavonConvert."):format(to), vim.log.levels.ERROR)
  end
  local src = M.source(vim.api.nvim_get_current_buf())
  local out = output or M.output_path(src.file, ext)
  local args = vim.list_extend({}, src.args)
  vim.list_extend(args, { "-t", to, "-o", out })
  if standalone[to] then
    table.insert(args, "-s")
  end
  if to == "pdf" then
    table.insert(args, "--pdf-engine=embedded")
  end
  M.run(args, src, function(result)
    if result.code ~= 0 then
      return failed(result)
    end
    wrote(out)
  end)
end

--- Writes a redline that compares `other` (the older file) with the current buffer.
function M.diff(other, to, output)
  to = to or "html"
  local ext = ({ html = "html", docx = "docx", pdf = "pdf", criticmarkup = "md", markdown = "md", json = "json" })[to]
  if not ext then
    return notify(("%s is not an output format of :WeavonDiff."):format(to), vim.log.levels.ERROR)
  end
  local src = M.source(vim.api.nvim_get_current_buf())
  local out = output or M.output_path(src.file, ext, ".diff")
  -- -f would set the format of both files, so the new text uses --from-new.
  local new_args = src.args[1] == "-f" and { "--from-new", src.args[2], "-" } or src.args
  local args = { "diff", vim.fn.fnamemodify(other, ":p") }
  vim.list_extend(args, new_args)
  vim.list_extend(args, { "-t", to, "-o", out })
  if to == "html" then
    table.insert(args, "-s")
  end
  M.run(args, src, function(result)
    if result.code ~= 0 then
      return failed(result)
    end
    wrote(out)
  end)
end

local function formats()
  local names = vim.tbl_keys(M.output_extensions)
  table.sort(names)
  return names
end

--- Makes the user commands. Calling it again replaces them.
function M.create_commands()
  local command = vim.api.nvim_create_user_command
  command("WeavonConvert", function(opts)
    if opts.fargs[1] then
      return M.convert(opts.fargs[1], opts.fargs[2])
    end
    vim.ui.select(formats(), { prompt = "Weavon output format" }, function(choice)
      if choice then
        M.convert(choice)
      end
    end)
  end, {
    nargs = "*",
    desc = "Convert the buffer with Weavon",
    complete = function(lead, line)
      if #vim.split(line, "%s+", { trimempty = true }) > (lead == "" and 1 or 2) then
        return vim.fn.getcompletion(lead, "file")
      end
      return vim.tbl_filter(function(name)
        return vim.startswith(name, lead)
      end, formats())
    end,
  })
  command("WeavonPdf", function(opts)
    M.convert("pdf", opts.fargs[1])
  end, { nargs = "?", complete = "file", desc = "Write a PDF with the built-in engine, with no TeX" })
  command("WeavonLint", function()
    M.check("lint", 0, true)
  end, { desc = "Check the buffer with weavon lint" })
  command("WeavonCheck", function()
    M.check("injection", 0, true)
  end, { desc = "Check the buffer for prompt injection" })
  command("WeavonBuild", function(opts)
    M.build(opts.fargs)
  end, { nargs = "*", complete = "file", desc = "Build the project of weavon.yaml in the current folder" })
  command("WeavonOpen", function(opts)
    M.open_addressed_file(opts.args)
  end, { nargs = "+", complete = "file", desc = "Open the file of a Weavon address, as PATH#PART [SHA256]" })
  command("WeavonFmt", function()
    M.fmt(0)
  end, { desc = "Format the Markdown buffer with weavon fmt" })
  command("WeavonDiff", function(opts)
    M.diff(opts.fargs[1], opts.fargs[2], opts.fargs[3])
  end, { nargs = "+", complete = "file", desc = "Write a redline of OTHER_FILE and the buffer" })
end

--- Sets the options and makes the commands. lazy.nvim calls it with `opts`.
function M.setup(opts)
  M.config = vim.tbl_deep_extend("force", M.config, opts or {})
  M.create_commands()
  vim.api.nvim_clear_autocmds({ group = group })
  if M.config.lint_on_save then
    vim.api.nvim_create_autocmd("BufWritePost", {
      group = group,
      callback = function(event)
        if M.input_formats[vim.bo[event.buf].filetype] then
          M.check("lint", event.buf, false)
        end
      end,
    })
  end
end

return M

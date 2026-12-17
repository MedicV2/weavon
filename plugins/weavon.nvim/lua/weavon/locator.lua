local M = {}

local families = { pdf = "fixed", pptx = "fixed", xlsx = "spreadsheet", ods = "spreadsheet" }
local no_pages = {
  flow = "This format has no fixed pages. Use `bM` or `hNUMBER`.",
  spreadsheet = "A spreadsheet has no fixed pages. Use `SHEET/CELL:CELL`.",
}
local no_cells = "A cell range is valid only on a spreadsheet."
local refusals = {
  page = no_pages,
  page_block = no_pages,
  block = { fixed = "This format has fixed pages. Use `pN/bM`.", spreadsheet = "A spreadsheet has no `bM`. Use `SHEET/CELL:CELL`." },
  heading = { spreadsheet = "A spreadsheet has no headings. Use `SHEET/CELL:CELL`." },
  range = { fixed = no_cells, flow = no_cells },
}
local unknown_form = "Not a valid part. Use `pN`, `pN/bM`, `bM`, `hNUMBER` or `SHEET/CELL:CELL`."
local max_number, max_column, max_row = 4294967295, 16384, 1048576

local function fail(message)
  error(message, 0)
end

local function number(text, zero)
  if not text:match("^[0-9]+$") then
    fail(text:find("[\128-\255]") and "A number has ASCII digits only." or unknown_form)
  end
  if text:sub(1, 1) == "0" then
    fail(text == "0" and zero or "A number has no leading zero.")
  end
  local value = tonumber(text)
  if value > max_number then
    fail("A number is at most 4294967295.")
  end
  return value
end

local function decode_name(text)
  return (text:gsub("%%2[35]", { ["%23"] = "#", ["%25"] = "%" }))
end

local function encode_name(text)
  return (text:gsub("%%", "%%25"):gsub("#", "%%23"))
end

local function pdf_page(rest)
  if rest:find("/", 1, true) then
    fail("`page=N` does not take `/bM`.")
  end
  local page = rest:match("^[^&]*")
  for parameter in rest:sub(#page + 1):gmatch("&([^&]*)") do
    if not parameter:match("^[%%0-9A-Za-z=,.-]+$") then
      fail("Not a valid part. A parameter after `&` has letters, digits and `%=,.-` only.")
    end
  end
  number(page, "Page numbers count from 1.")
  return { kind = "page", text = "p" .. page }
end

local function heading(clause)
  if not clause:match("^[0-9.]+$") then
    fail("Not a valid part. A clause number has digits and dots only.")
  end
  if clause:sub(-1) == "." then
    fail("A clause number does not end with a dot.")
  end
  if clause:sub(1, 1) == "." or clause:find("..", 1, true) then
    fail("A clause number has a number before and after each dot.")
  end
  for part in clause:gmatch("[0-9]+") do
    number(part, "Each part of a clause number starts at 1.")
  end
  return { kind = "heading", text = "h" .. clause }
end

local function cell(text)
  if text:find("$", 1, true) then
    fail("A cell has no `$`.")
  end
  local letters, digits = text:match("^([A-Za-z]+)([0-9]+)$")
  if not letters then
    fail("A cell has a column and a row, for example `B4`.")
  end
  if letters ~= letters:upper() then
    fail("Column letters are upper case.")
  end
  local column = 0
  for i = 1, #letters do
    column = column * 26 + letters:byte(i) - 64
  end
  if #letters > 3 or column > max_column then
    fail("The last column is `XFD`.")
  end
  local row = number(digits, "Row numbers count from 1.")
  if row > max_row then
    fail("The last row is 1048576.")
  end
  return { column = column, row = row, text = letters .. digits }
end

local function range(part)
  local slash = part:find("/", 1, true)
  local sheet = decode_name(part:sub(1, slash - 1))
  if sheet == "" then
    fail("A sheet name has at least one character.")
  end
  local refused = sheet:match("[\\?*%[%]:]")
  if refused then
    fail(("A sheet name holds no `%s`."):format(refused))
  end
  local from_text, to_text = part:sub(slash + 1):match("^([^:]*):([^:]*)$")
  if not from_text then
    fail("A cell has a column and a row, for example `B4`.")
  end
  local from, to = cell(from_text), cell(to_text)
  if from.column > to.column or from.row > to.row then
    fail("The first cell is the top-left cell.")
  end
  return { kind = "range", text = ("%s/%s:%s"):format(encode_name(sheet), from.text, to.text) }
end

local function parse_part(part)
  if part == "" then
    fail("Not a valid part. The part is empty.")
  end
  if part:sub(1, 5) == "page=" then
    return pdf_page(part:sub(6))
  end
  if part:find("/", 1, true) then
    local page, block = part:match("^p([^/:]*)/b([^/:]*)$")
    if not page then
      return range(part)
    end
    number(page, "Page numbers count from 1.")
    number(block, "Block numbers count from 1.")
    return { kind = "page_block", text = ("p%s/b%s"):format(page, block) }
  end
  local form, rest = part:sub(1, 1), part:sub(2)
  if form == "p" then
    number(rest, "Page numbers count from 1.")
    return { kind = "page", text = "p" .. rest }
  end
  if form == "b" then
    number(rest, "Block numbers count from 1.")
    return { kind = "block", text = "b" .. rest }
  end
  if form == "h" then
    return heading(rest)
  end
  if part:match("^[PBH][0-9]") then
    fail("Not a valid part. The forms `pN`, `bM` and `hNUMBER` use lower case.")
  end
  if part:find("!", 1, true) then
    fail("Not a valid part. A range uses `/`, not `!`.")
  end
  fail(unknown_form)
end

function M.extension(path)
  local ext = path:match("[^/]*$"):match("^.+%.([^.]+)$")
  return ext and ext:lower()
end

function M.parse(text)
  local trimmed = text:match("^ *(.-) *$")
  local locator, sha256 = trimmed:match("^(.*[^ ]) +(" .. ("%x"):rep(64) .. ")$")
  locator = locator or trimmed
  sha256 = sha256 and sha256:lower()
  if not locator:find("#", 1, true) then
    return { path = locator, sha256 = sha256 }
  end
  if locator:find("%c") then
    fail("A locator holds no control character.")
  end
  local file, raw_part, more = locator:match("^([^#]*)#([^#]*)(.*)$")
  if more ~= "" then
    fail("A locator holds exactly one `#`. Write `#` in a name as `%23`.")
  end
  if file == "" then
    fail("A locator has a path before the `#`.")
  end
  local path = decode_name(file)
  local part = parse_part(raw_part)
  local ext = M.extension(path)
  local refusal = refusals[part.kind][families[ext] or (ext and "flow")]
  if refusal then
    fail(refusal)
  end
  return { path = path, part = part, sha256 = sha256 }
end

return M

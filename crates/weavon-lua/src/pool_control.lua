
local native, sample_objects, tracked_files = ...

local raw_next = next
local raw_type = type
local raw_rawget = rawget
local raw_rawset = rawset
local raw_pcall = pcall
local raw_collectgarbage = collectgarbage
local raw_G = _G
local raw_getmt = debug.getmetatable
local raw_setmt = debug.setmetatable
local raw_getreg = debug.getregistry
local raw_io_type = io.type
local raw_io_close = io.close
local raw_io_input = io.input
local raw_io_output = io.output
local raw_randomseed = math.randomseed

local orig_stdin = raw_io_input()
local orig_stdout = raw_io_output()

local healthy = true

local snapshots = {}
local snapshot_order = {}
local skipped_tables = {}
skipped_tables[native] = true
skipped_tables[tracked_files] = true

local DYNAMIC_GLOBALS = {
  FORMAT = true,
  PANDOC_SCRIPT_FILE = true,
  PANDOC_STATE = true,
  PANDOC_READER_OPTIONS = true,
  PANDOC_WRITER_OPTIONS = true,
  PANDOC_VERSION = true,
  PANDOC_API_VERSION = true,
}

local function snapshot_table(t, skip_keys)
  if raw_type(t) ~= "table" or snapshots[t] or skipped_tables[t] then
    return
  end
  local entries = {}
  local mt = raw_getmt(t)
  snapshots[t] = { entries = entries, mt = mt }
  snapshot_order[#snapshot_order + 1] = t
  for k, v in raw_next, t do
    if not (skip_keys and skip_keys[k]) then
      entries[k] = v
    end
  end
  for k, v in raw_next, entries do
    if raw_type(k) == "table" then snapshot_table(k, nil) end
    if raw_type(v) == "table" then snapshot_table(v, nil) end
  end
  if raw_type(mt) == "table" then
    snapshot_table(mt, nil)
  end
end

snapshot_table(raw_G, DYNAMIC_GLOBALS)
snapshot_table(raw_getmt(""), nil)

for _, key in raw_next, { "metatables", "typed" } do
  if raw_type(native[key]) == "table" then
    for _, mt in raw_next, native[key] do
      snapshot_table(mt, nil)
    end
  end
end
snapshot_table(native.metamethods, nil)
snapshot_table(native.sources_mt, nil)

local orig_reg_keys = {}
do
  local reg = raw_getreg()
  for k, v in raw_next, reg do
    -- Never record or touch integer keys (luaL_ref / mlua handle slots) or
    -- lightuserdata keys (mlua and Weavon internal pointers).
    if raw_type(k) ~= "number" and raw_type(k) ~= "userdata" then
      orig_reg_keys[k] = v
      if raw_type(k) == "string" and k ~= "weavon.sandbox"
          and raw_type(v) == "table" and v ~= native and v ~= raw_G then
        snapshot_table(v, nil)
      end
    end
  end
end

-- Snapshot userdata metatables directly via sample objects (AST nodes, options).
if raw_type(sample_objects) == "table" then
  for i = 1, #sample_objects do
    snapshot_table(raw_getmt(sample_objects[i]), nil)
  end
end

local function restore_table(t, snap)
  local entries = snap.entries
  local to_remove = {}
  for k in raw_next, t do
    if entries[k] == nil then
      to_remove[#to_remove + 1] = k
    end
  end
  for i = 1, #to_remove do
    raw_rawset(t, to_remove[i], nil)
  end
  for k, v in raw_next, entries do
    if raw_rawget(t, k) ~= v then
      raw_rawset(t, k, v)
    end
  end
  if raw_getmt(t) ~= snap.mt and not raw_pcall(raw_setmt, t, snap.mt) then
    healthy = false
  end
end

local function reset(tainted)
  raw_pcall(raw_io_input, orig_stdin)
  raw_pcall(raw_io_output, orig_stdout)
  local to_close = {}
  for f in raw_next, tracked_files do
    to_close[#to_close + 1] = f
  end
  for i = 1, #to_close do
    local f = to_close[i]
    tracked_files[f] = nil
    if raw_io_type(f) == "file" then
      raw_pcall(raw_io_close, f)
    end
  end

  if tainted then
    return false
  end

  for i = 1, #snapshot_order do
    local t = snapshot_order[i]
    restore_table(t, snapshots[t])
  end

  -- An integer key is a `luaL_ref` slot, and a light userdata key belongs to
  -- `mlua` or to `bridge.c`. `_CLIBS` holds the C libraries of `package.loadlib`
  -- (loadlib.c).
  local reg = raw_getreg()
  local to_remove = {}
  for k in raw_next, reg do
    if raw_type(k) ~= "number" and raw_type(k) ~= "userdata"
        and orig_reg_keys[k] == nil
        and k ~= "_CLIBS"
        and k ~= "weavon.pool.chunk" and k ~= "weavon.pool.reset" then
      to_remove[#to_remove + 1] = k
    end
  end
  for i = 1, #to_remove do
    raw_rawset(reg, to_remove[i], nil)
  end
  for k, v in raw_next, orig_reg_keys do
    if raw_rawget(reg, k) ~= v then
      raw_rawset(reg, k, v)
    end
  end

  raw_randomseed()
  native.turn_warnings_off()
  raw_pcall(raw_collectgarbage, "restart")
  -- LUAI_GCPAUSE, LUAI_GCMUL and LUAI_GCSTEPSIZE of lgc.h.
  raw_pcall(raw_collectgarbage, "incremental", 200, 100, 13)

  return healthy
end

return reset

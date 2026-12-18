
local loadfile_checked, searcher_lua, searcher_c, loadlib_checked = ...
local error = error
local searchers = package.searchers

local function raise(ok, ...)
  if ok then return ... end
  error((...), 0)
end

loadfile = loadfile_checked

dofile = function(filename)
  local chunk, message = loadfile_checked(filename)
  if not chunk then error(message, 0) end
  return chunk()
end

searchers[2] = function(name) return raise(searcher_lua(name)) end

for index = 3, 4 do
  if searchers[index] then
    searchers[index] = function(name) return raise(searcher_c(index, name)) end
  end
end

package.loadlib = loadlib_checked

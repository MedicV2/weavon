use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use mlua::{Function, Lua, LuaString, MultiValue, Table, Value};

use crate::peek::LuaText;

/// What a code loader does with a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadDecision {
    /// The file is outside the guarded folders. The standard loader opens
    /// it.
    Outside,
    /// The loader runs these bytes, which the guard read and checked.
    Load(Vec<u8>),
    /// The loader stops with this message.
    Refuse(String),
}

/// The kind of a file that a code loader opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadKind {
    /// A Lua file of `require`, `dofile` or `loadfile`.
    Lua,
    /// A native library of `require` or `package.loadlib`. The guard never
    /// gives its bytes, because the system loads it from its path.
    Native,
}

/// The check of each file that a code loader opens.
pub type LoadCheck = dyn Fn(&str, LoadKind) -> LoadDecision + Send + Sync;

/// A guard of the code loaders `require`, `dofile`, `loadfile` and
/// `package.loadlib`. It does not stop a script that reads a file with
/// `io.open` and runs the text with `load`. The identity names the rule of
/// the guard, so that a state pool never gives a state of one guard to a
/// script of another.
#[derive(Clone)]
pub struct LoaderGuard {
    identity: [u8; 32],
    check: Arc<LoadCheck>,
}

impl LoaderGuard {
    /// Returns a guard. `identity` must change when the rule of `check`
    /// changes.
    pub fn new(identity: [u8; 32], check: Arc<LoadCheck>) -> LoaderGuard {
        LoaderGuard { identity, check }
    }

    /// Returns the identity of the guard.
    pub fn identity(&self) -> [u8; 32] {
        self.identity
    }

    /// Decides what a loader does with the Lua file `path`.
    pub fn lua_file(&self, path: &str) -> LoadDecision {
        (self.check)(path, LoadKind::Lua)
    }
}

impl fmt::Debug for LoaderGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoaderGuard")
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

const NATIVE: &str =
    "Weavon does not load a native library from the folder of a trusted weavon.yaml";

struct Standard {
    load: Function,
    loadfile: Function,
    loadlib: Function,
    searchpath: Function,
    lua_searcher: Function,
    c_searchers: [Option<Function>; 2],
    package: Table,
}

impl Standard {
    fn read(lua: &Lua) -> mlua::Result<Standard> {
        let globals = lua.globals();
        let package: Table = globals.get("package")?;
        let searchers: Table = package.get("searchers")?;
        Ok(Standard {
            load: globals.get("load")?,
            loadfile: globals.get("loadfile")?,
            loadlib: package.get("loadlib")?,
            searchpath: package.get("searchpath")?,
            lua_searcher: searchers.get(2)?,
            c_searchers: [searchers.get(3)?, searchers.get(4)?],
            package,
        })
    }

    fn search(&self, name: &str, field: &str) -> mlua::Result<Option<LuaString>> {
        let Value::String(template) = self.package.get::<Value>(field)? else {
            return Ok(None);
        };
        match self.searchpath.call::<Value>((name, template))? {
            Value::String(path) => Ok(Some(path)),
            _ => Ok(None),
        }
    }
}

fn decide(check: &LoadCheck, path: &LuaString, kind: LoadKind) -> LoadDecision {
    match std::str::from_utf8(&path.as_bytes()) {
        Ok(path) => match check(path, kind) {
            LoadDecision::Load(_) | LoadDecision::Refuse(_) if kind == LoadKind::Native => {
                LoadDecision::Refuse(NATIVE.to_owned())
            }
            decision => decision,
        },
        Err(_) => {
            LoadDecision::Refuse("the path is not UTF-8, so Weavon cannot check it".to_owned())
        }
    }
}

/// The name that `loadfile`, `dofile` and `package.loadlib` take from a
/// string or a number, as `luaL_checkstring` does.
fn file_name(lua: &Lua, value: Option<&Value>) -> mlua::Result<Option<LuaString>> {
    match value {
        Some(value @ (Value::String(_) | Value::Integer(_) | Value::Number(_))) => {
            lua.coerce_string(value.clone())
        }
        _ => Ok(None),
    }
}

fn module_error(name: &LuaString, path: &LuaString, message: &str) -> String {
    format!(
        "error loading module '{}' from file '{}':\n\t{message}",
        name.text(),
        path.text()
    )
}

fn passed(mut values: MultiValue) -> MultiValue {
    values.push_front(Value::Boolean(true));
    values
}

fn failed(lua: &Lua, message: &str) -> mlua::Result<MultiValue> {
    Ok(MultiValue::from_vec(vec![
        Value::Boolean(false),
        Value::String(lua.create_string(message)?),
    ]))
}

pub(crate) fn install(lua: &Lua, guard: &LoaderGuard) -> mlua::Result<()> {
    let standard = Rc::new(Standard::read(lua)?);

    let (check, std) = (Arc::clone(&guard.check), Rc::clone(&standard));
    let loadfile = lua.create_function(move |lua, args: MultiValue| {
        let Some(name) = file_name(lua, args.front())? else {
            return std.loadfile.call::<MultiValue>(args);
        };
        match decide(check.as_ref(), &name, LoadKind::Lua) {
            LoadDecision::Outside => std.loadfile.call::<MultiValue>(args),
            LoadDecision::Load(bytes) => {
                let mut call = vec![
                    Value::String(lua.create_string(bytes)?),
                    Value::String(lua.create_string([b"@", &name.as_bytes()[..]].concat())?),
                    args.get(1).cloned().unwrap_or(Value::Nil),
                ];
                call.extend(args.into_iter().skip(2));
                std.load.call::<MultiValue>(MultiValue::from_vec(call))
            }
            LoadDecision::Refuse(message) => Ok(MultiValue::from_vec(vec![
                Value::Nil,
                Value::String(lua.create_string(message)?),
            ])),
        }
    })?;

    let (check, std) = (Arc::clone(&guard.check), Rc::clone(&standard));
    let searcher_lua = lua.create_function(move |lua, name: Value| {
        let standard_search = || {
            std.lua_searcher
                .call::<MultiValue>(name.clone())
                .map(passed)
        };
        let Value::String(module) = &name else {
            return standard_search();
        };
        let Some(path) = std.search(module.text().as_str(), "path")? else {
            return standard_search();
        };
        match decide(check.as_ref(), &path, LoadKind::Lua) {
            LoadDecision::Outside => standard_search(),
            LoadDecision::Load(bytes) => {
                let chunk_name = [b"@", &path.as_bytes()[..]].concat();
                let (chunk, message): (Value, Value) = std
                    .load
                    .call((lua.create_string(bytes)?, lua.create_string(chunk_name)?))?;
                match chunk {
                    Value::Function(chunk) => Ok(MultiValue::from_vec(vec![
                        Value::Boolean(true),
                        Value::Function(chunk),
                        Value::String(path),
                    ])),
                    _ => {
                        let message = lua
                            .coerce_string(message)?
                            .map(|text| text.text().into_string())
                            .unwrap_or_default();
                        failed(lua, &module_error(module, &path, &message))
                    }
                }
            }
            LoadDecision::Refuse(message) => failed(lua, &module_error(module, &path, &message)),
        }
    })?;

    let (check, std) = (Arc::clone(&guard.check), Rc::clone(&standard));
    let searcher_c = lua.create_function(move |lua, (index, name): (usize, Value)| {
        let Some(searcher) = index
            .checked_sub(3)
            .and_then(|slot| std.c_searchers.get(slot))
            .and_then(Option::as_ref)
        else {
            return failed(lua, "no such searcher");
        };
        if let Value::String(module) = &name {
            let module_text = module.text();
            let base = if index == 4 {
                module_text.split('.').next().unwrap_or_default()
            } else {
                module_text.as_str()
            };
            if let Some(path) = std.search(base, "cpath")?
                && decide(check.as_ref(), &path, LoadKind::Native) != LoadDecision::Outside
            {
                return failed(lua, &module_error(module, &path, NATIVE));
            }
        }
        searcher.call::<MultiValue>(name).map(passed)
    })?;

    let (check, std) = (Arc::clone(&guard.check), Rc::clone(&standard));
    let loadlib = lua.create_function(move |lua, args: MultiValue| {
        if let Some(path) = file_name(lua, args.front())?
            && decide(check.as_ref(), &path, LoadKind::Native) != LoadDecision::Outside
        {
            return Ok(MultiValue::from_vec(vec![
                Value::Nil,
                Value::String(lua.create_string(NATIVE)?),
                Value::String(lua.create_string("open")?),
            ]));
        }
        std.loadlib.call::<MultiValue>(args)
    })?;

    lua.load(crate::chunks::guard_wrappers())
        .set_name("=weavon-loader-guard")
        .call::<()>((loadfile, searcher_lua, searcher_c, loadlib))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(name: &str) -> (crate::runtime::LuaRuntime, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("weavon-guard-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for file in ["a.lua", "b.lua", "c.lua"] {
            std::fs::write(dir.join(file), "return 'disk'").unwrap();
        }
        let check = |path: &str, kind: LoadKind| match (path.rsplit(['/', '\\']).next(), kind) {
            (Some("a.lua"), LoadKind::Lua) => LoadDecision::Load(b"return 'checked'".to_vec()),
            (Some("a.lua" | "b.lua"), _) => LoadDecision::Refuse("b.lua changed".to_owned()),
            _ => LoadDecision::Outside,
        };
        let runtime = crate::runtime::LuaRuntime::new(crate::Mode::Full).unwrap();
        let lua = runtime.lua();
        install(lua, &LoaderGuard::new([0; 32], Arc::new(check))).unwrap();
        let folder = dir.to_string_lossy().replace('\\', "/");
        lua.globals().set("folder", folder.as_str()).unwrap();
        lua.load("package.path = folder .. '/?.lua'")
            .exec()
            .unwrap();
        (runtime, dir)
    }

    fn run(lua: &Lua, code: &str) -> Result<String, String> {
        lua.load(code)
            .eval::<String>()
            .map_err(|error| error.to_string())
    }

    #[test]
    fn each_code_loader_runs_the_checked_bytes_and_stops_at_a_refused_file() {
        let (runtime, dir) = state("loaders");
        let lua = runtime.lua();
        assert_eq!(run(lua, "return require 'a'"), Ok("checked".to_owned()));
        assert_eq!(
            run(lua, "return dofile(folder .. '/a.lua')"),
            Ok("checked".to_owned())
        );
        assert_eq!(
            run(lua, "return loadfile(folder .. '/a.lua')()"),
            Ok("checked".to_owned())
        );
        for code in [
            "return require 'b'",
            "return dofile(folder .. '/b.lua')",
            "return assert(loadfile(folder .. '/b.lua'))()",
        ] {
            let error = run(lua, code).unwrap_err();
            assert!(error.contains("b.lua changed"), "{code}: {error}");
        }
        let (ok, message): (Option<mlua::Function>, String) = lua
            .load("return package.loadlib(folder .. '/a.lua', 'f')")
            .eval()
            .unwrap();
        assert!(ok.is_none());
        assert!(message.contains("native library"), "{message}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_number_as_a_file_name_gets_the_check_of_its_text() {
        let lua = Lua::new();
        let check = |path: &str, _: LoadKind| {
            if path == "123" {
                LoadDecision::Refuse("123 changed".to_owned())
            } else {
                LoadDecision::Outside
            }
        };
        install(&lua, &LoaderGuard::new([0; 32], Arc::new(check))).unwrap();
        for (code, refusal) in [
            ("return dofile(123)", "123 changed"),
            ("return assert(loadfile(123))()", "123 changed"),
            (
                "return assert(package.loadlib(123, 'f'))()",
                "does not load a native library",
            ),
        ] {
            let error = run(&lua, code).unwrap_err();
            assert!(error.contains(refusal), "{code}: {error}");
        }
    }

    #[test]
    fn no_function_that_a_script_can_reach_loads_a_refused_file() {
        let (runtime, dir) = state("reach");
        let lua = runtime.lua();
        let code = r#"
            local seen, found = {}, {}
            local function scan(fn, label, depth)
              if seen[fn] or depth > 4 then return end
              seen[fn] = true
              for _, argument in ipairs({ folder .. '/b.lua', 'b' }) do
                local ok, result = pcall(fn, argument)
                if ok and type(result) == 'function' then
                  local run, text = pcall(result)
                  if run and text == 'disk' then found[#found + 1] = label end
                elseif ok and result == 'disk' then
                  found[#found + 1] = label
                end
              end
              for index = 1, 255 do
                local name, value = debug.getupvalue(fn, index)
                if name == nil then break end
                if type(value) == 'function' then scan(value, label .. '/' .. index, depth + 1) end
              end
            end
            scan(loadfile, 'loadfile', 0)
            scan(dofile, 'dofile', 0)
            scan(package.loadlib, 'loadlib', 0)
            for index = 1, #package.searchers do
              scan(package.searchers[index], 'searcher' .. index, 0)
            end
            return table.concat(found, ' ')
        "#;
        assert_eq!(run(lua, code), Ok(String::new()));
        let error = run(
            lua,
            "package.searchpath = function() return '/missing.lua' end return require 'b'",
        )
        .unwrap_err();
        assert!(error.contains("b.lua changed"), "{error}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn no_value_that_a_script_can_reach_is_a_standard_loader() {
        let runtime = crate::runtime::LuaRuntime::new(crate::Mode::Full).unwrap();
        let lua = runtime.lua();
        let standard: mlua::Table = lua
            .load("return { loadfile, dofile, package.loadlib, package.searchers[2], package.searchers[3], package.searchers[4] }")
            .eval()
            .unwrap();
        let check = |_: &str, _: LoadKind| LoadDecision::Outside;
        install(lua, &LoaderGuard::new([0; 32], Arc::new(check))).unwrap();
        let found: String = lua
            .load(
                r#"
                local standard = ...
                local wanted, seen, found = {}, {}, {}
                for index = 1, 6 do wanted[standard[index]] = index end
                local function walk(value, depth)
                  if value == nil or seen[value] or depth > 8 then return end
                  seen[value] = true
                  if wanted[value] then found[#found + 1] = wanted[value] end
                  local kind = type(value)
                  if kind == 'table' then
                    for key, item in next, value do walk(key, depth + 1) walk(item, depth + 1) end
                  elseif kind == 'function' then
                    for index = 1, 255 do
                      local name, item = debug.getupvalue(value, index)
                      if name == nil then break end
                      walk(item, depth + 1)
                    end
                  elseif kind == 'userdata' then
                    walk(debug.getuservalue(value), depth + 1)
                  end
                  if kind ~= 'string' then walk(debug.getmetatable(value), depth + 1) end
                end
                walk(debug.getregistry(), 0)
                walk(_G, 0)
                return table.concat(found, ' ')
                "#,
            )
            .call(standard)
            .unwrap();
        assert_eq!(found, "");
    }

    #[test]
    fn a_script_keeps_debug_traceback_and_its_own_package_path() {
        let (runtime, dir) = state("traceback");
        let lua = runtime.lua();
        assert_eq!(
            run(lua, "return debug.traceback('start'):match('^start')"),
            Ok("start".to_owned())
        );
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::write(dir.join("lib/c2.lua"), "return 'moved'").unwrap();
        assert_eq!(
            run(
                lua,
                "package.path = folder .. '/lib/?.lua;' .. package.path return require 'c2'"
            ),
            Ok("moved".to_owned())
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_outside_the_guarded_folders_uses_the_standard_loader() {
        let (runtime, dir) = state("outside");
        let lua = runtime.lua();
        assert_eq!(run(lua, "return require 'c'"), Ok("disk".to_owned()));
        assert_eq!(
            run(lua, "return dofile(folder .. '/c.lua')"),
            Ok("disk".to_owned())
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}

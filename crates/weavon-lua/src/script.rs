//! The entrances for Lua scripts that are not filters: a custom reader
//! (`pandoc -f FILE.lua`), a custom writer (`pandoc -t FILE.lua`) and the
//! interpreter (`pandoc lua FILE ARGS`).
//!
//! A [`CustomScript`] keeps one Lua state, as Pandoc does: the top-level
//! code of the script runs one time, and the globals of the script stay
//! from one read or write to the next. A Lua state is neither `Send` nor
//! `Sync`, so the program uses the script directly and not as a reader or
//! writer object of `weavon-core`.

use mlua::{Function, MultiValue, Value};
use weavon_ast::SortCold as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Pandoc, Text};

use weavon_core::{
    Context, Error, Extension, Extensions, Output, ReaderOptions, Sources, WriterOptions,
};

use crate::filter::{
    FilterEnvironment, Globals, LuaFilter, fatal_or, in_scope, load_chunk, new_state, open_error,
    with_state,
};
use crate::peek::{Cx, LuaText, Peek, PeekError};
use crate::runtime::LuaRuntime;
use crate::{options, push};

/// Registry key of the `pcall`-wrapped classic writer runner from the prelude.
pub(crate) const WRITE_CLASSIC: &str = "weavon.write_classic";

/// Reads a script file of at most `max_bytes` bytes, with the error text
/// of Pandoc for a file that cannot be read (exit code 84). The read stops
/// after the limit, so a large file or an endless stream does not fill the
/// memory.
pub fn read_script(path: &str, max_bytes: usize) -> Result<Vec<u8>, Error> {
    weavon_core::read_real_file_limited(path, max_bytes).map_err(|error| {
        let message = if error.kind() == std::io::ErrorKind::FileTooLarge {
            weavon_ast::join_text!("cannot read ", path, ": ", error)
        } else {
            open_error(path, &error)
        };
        Error::Lua(weavon_core::shared::text_owned(message))
    })
}

/// The kind of a custom reader or writer, by the global that the script
/// defines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptKind {
    /// `Reader` or `Writer`: the script reads or writes text.
    Text,
    /// `ByteStringReader` or `ByteStringWriter`: the script reads or
    /// writes bytes.
    Binary,
}

/// A custom reader or writer script with its Lua state.
pub struct CustomScript {
    runtime: LuaRuntime,
    path: Text,
    environment: FilterEnvironment,
}

impl CustomScript {
    /// Runs the top-level code of a script in a new state, as Pandoc loads
    /// a custom reader or writer: without `FORMAT` and the option globals.
    /// An error of the script is [`Error::Lua`] (exit code 84).
    pub fn load(
        script: &LuaFilter,
        environment: FilterEnvironment,
        context: &mut Context,
    ) -> Result<Self, Error> {
        let script_file = if environment.mode == crate::Mode::Sandboxed {
            crate::filter::sandbox_display_name(script.path)
        } else {
            script.path
        };
        let globals = Globals {
            format: None,
            script_file: Some(script_file),
            options: false,
        };
        let runtime = new_state(&environment, globals, &context.limits)
            .map_err(|error| Error::Lua(weavon_core::shared::text_owned(error.text())))?;
        in_scope(&runtime, &environment, context, |cx| {
            crate::filter::run_init(cx, &environment)?;
            let chunk = load_chunk(cx, script.path, script.source, environment.mode)?;
            traced(cx, &chunk, MultiValue::new())?;
            Ok(())
        })
        .map_err(|error| {
            fatal_or(
                &error,
                context,
                Error::Lua(weavon_core::shared::text_owned(error.text())),
            )
        })?;
        Ok(CustomScript {
            runtime,
            path: weavon_core::shared::text_from(script.path),
            environment,
        })
    }

    /// The path of the script as the user gave it.
    pub fn path(&self) -> &str {
        &self.path
    }

    fn global(&self, name: &str) -> Result<Value, Error> {
        self.runtime
            .lua()
            .globals()
            .raw_get(name)
            .map_err(|error| Error::Lua(weavon_core::shared::text_owned(error.to_string())))
    }

    fn kind(&self, names: [&str; 2]) -> Result<Option<ScriptKind>, Error> {
        for (name, kind) in names
            .into_iter()
            .zip([ScriptKind::Text, ScriptKind::Binary])
        {
            if !matches!(self.global(name)?, Value::Nil) {
                return Ok(Some(kind));
            }
        }
        Ok(None)
    }

    /// The reader kind of the script: `Reader` before `ByteStringReader`.
    /// A script without either global gives [`Error::App`] with the text
    /// of Pandoc (exit code 4).
    pub fn reader_kind(&self) -> Result<ScriptKind, Error> {
        self.kind(["Reader", "ByteStringReader"])?.ok_or_else(|| {
            Error::App(weavon_core::shared::text_owned(weavon_ast::join_text!(
                self.path,
                " does not contain a custom reader"
            )))
        })
    }

    /// The writer kind of the script: `Writer`, `ByteStringWriter`, or a
    /// classic custom writer (global function `Doc`). The errors are those of
    /// [`CustomScript::reader_kind`].
    pub fn writer_kind(&self) -> Result<ScriptKind, Error> {
        if let Some(kind) = self.kind(["Writer", "ByteStringWriter"])? {
            return Ok(kind);
        }
        if matches!(self.global("Doc")?, Value::Function(_)) {
            return Ok(ScriptKind::Text);
        }
        Err(Error::App(weavon_core::shared::text_owned(
            weavon_ast::join_text!(self.path, " does not contain a custom writer"),
        )))
    }

    /// The extensions of the format `FILE.lua+a-b`: the defaults of the
    /// global `Extensions` table with the `changes` of the format applied.
    /// The result is the names that `opts.extensions` shows, the known
    /// ones in the order of Pandoc and then the others in sorted order, and
    /// the known ones as a set. A change of a name that the table does not
    /// have is [`Error::UnsupportedExtension`] for `format` (exit code 23);
    /// a script without the table has no extensions.
    pub fn extensions(
        &self,
        changes: &[(bool, Text)],
        format: &str,
    ) -> Result<(Vec<Text>, Extensions), Error> {
        let mut supported: Vec<Text> = Vec::new();
        let mut enabled: Vec<Text> = Vec::new();
        let cx = Cx {
            lua: self.runtime.lua(),
            max_depth: 0,
        };
        let tf = weavon_core::shared::text_from;
        let to = weavon_core::shared::text_owned;
        let table = match self.global("Extensions")? {
            Value::Nil => None,
            Value::Table(table) => Some(table),
            other => {
                return Err(Error::Lua(
                    to(crate::peek::mismatch("table", &other).text()),
                ));
            }
        };
        if let Some(table) = table {
            for pair in table.pairs::<Value, Value>() {
                let (name, on) = pair.map_err(|error| Error::Lua(to(error.to_string())))?;
                let name = cx.text(&name).map_err(|error| {
                    Error::Lua(to(weavon_ast::join_text!(
                        error.text(),
                        "\n\twhile retrieving key\n\twhile retrieving key-value pair"
                    )))
                })?;
                let name = if name == "lhs" {
                    tf("literate_haskell")
                } else {
                    name
                };
                let default_on = match on {
                    Value::Boolean(flag) => flag,
                    Value::String(text) => match text.text().as_str() {
                        "enable" => true,
                        "disable" => false,
                        _ => {
                            return Err(Error::Lua(tf("expected 'disable' or 'enable'\n\
                                     \twhile retrieving value\n\
                                     \twhile retrieving key-value pair")));
                        }
                    },
                    _ => {
                        return Err(Error::Lua(tf("expected boolean or string\n\
                                 \twhile retrieving value\n\
                                 \twhile retrieving key-value pair")));
                    }
                };
                if default_on && !enabled.contains(&name) {
                    enabled.push(name.clone());
                }
                if !supported.contains(&name) {
                    supported.push(name);
                }
            }
        }
        // Pandoc collects disables and enables into sets and applies disables
        // before enables, so repeated toggles like `+other-other` or `-a+a-a`
        // leave the extension enabled.
        let mut to_enable: Vec<Text> = Vec::new();
        let mut to_disable: Vec<Text> = Vec::new();
        for (on, name) in changes {
            if !supported.contains(name) {
                return Err(Error::UnsupportedExtension {
                    extension: name.clone(),
                    format: tf(format),
                });
            }
            if *on {
                if !to_enable.contains(name) {
                    to_enable.push(name.clone());
                }
            } else if !to_disable.contains(name) {
                to_disable.push(name.clone());
            }
        }
        enabled.retain(|name| !to_disable.contains(name));
        for name in to_enable {
            if !enabled.contains(&name) {
                enabled.push(name);
            }
        }
        enabled.sort_cold();
        let mut known = Extensions::empty();
        let mut custom = Vec::new();
        for name in enabled {
            match Extension::from_name(&name) {
                Some(extension) => known.enable(extension),
                None => custom.push(name),
            }
        }
        let mut names: Vec<Text> = crate::formats::extension_names(known)
            .into_iter()
            .map(Text::from)
            .collect();
        names.extend(custom);
        Ok((names, known))
    }

    /// Reads the global `Template` (a string or a function returning a string)
    /// and returns its text, or `None` when the script has no `Template`.
    pub fn template(&mut self, context: &mut Context) -> Result<Option<Text>, Error> {
        match self.global("Template")? {
            Value::Nil => Ok(None),
            Value::String(text) => Ok(Some(text.text())),
            _ => self.run(context, |cx| {
                let result = call(cx, "Template", MultiValue::new())?;
                Ok(Some(cx.text(&result)?))
            }),
        }
    }

    /// Calls `Reader` with the sources. `extensions` are the names that
    /// `opts.extensions` shows.
    pub fn read_text(
        &mut self,
        sources: &Sources,
        options: &ReaderOptions,
        extensions: &[Text],
        context: &mut Context,
    ) -> Result<Pandoc, Error> {
        self.read(options, extensions, context, "Reader", |cx| {
            push_sources(cx, sources)
        })
    }

    /// Calls `ByteStringReader` with the bytes of one input.
    pub fn read_binary(
        &mut self,
        bytes: &[u8],
        options: &ReaderOptions,
        extensions: &[Text],
        context: &mut Context,
    ) -> Result<Pandoc, Error> {
        self.read(options, extensions, context, "ByteStringReader", |cx| {
            Ok(Value::String(cx.lua.create_string(bytes)?))
        })
    }

    /// Calls `Writer`, `ByteStringWriter`, or the classic writer globals
    /// (`Doc`, `Blocksep`, element functions), as `kind` gives: text output
    /// or bytes. `extensions` are the names that `opts.extensions` shows.
    pub fn write(
        &mut self,
        kind: ScriptKind,
        doc: &Pandoc,
        options: &WriterOptions,
        extensions: &[Text],
        context: &mut Context,
    ) -> Result<Output, Error> {
        let classic = kind == ScriptKind::Text && matches!(self.global("Writer")?, Value::Nil);
        let name = match kind {
            ScriptKind::Text => "Writer",
            ScriptKind::Binary => "ByteStringWriter",
        };
        self.environment.writer_options = options.clone();
        let bytes = self.run(context, |cx| {
            let doc = push::pandoc(cx.lua, doc)?;
            let options = options::writer_object(cx, options, Some(extensions))?;
            let result = if classic {
                let runner: Function = cx.lua.named_registry_value(WRITE_CLASSIC)?;
                let (ok, value): (bool, Value) = runner.call((doc, options))?;
                if !ok {
                    let message = match &value {
                        Value::String(text) => text.text().into_string(),
                        other => cx.text(other).unwrap_or_default().into_string(),
                    };
                    return Err(PeekError::throw(message));
                }
                value
            } else {
                call(cx, name, MultiValue::from_iter([doc, options]))?
            };
            match &result {
                Value::String(text) => Ok(text.as_bytes().to_vec()),
                Value::Integer(_) | Value::Number(_) => {
                    Ok(cx.text(&result)?.into_string().into_bytes())
                }
                other => Err(crate::peek::mismatch("string", other).thrown()),
            }
        })?;
        Ok(match kind {
            ScriptKind::Text => Output::Text(crate::peek::text_from_bytes(&bytes)),
            ScriptKind::Binary => Output::Binary(bytes),
        })
    }

    fn read(
        &mut self,
        options: &ReaderOptions,
        extensions: &[Text],
        context: &mut Context,
        name: &str,
        input: impl FnOnce(&Cx) -> Peek<Value>,
    ) -> Result<Pandoc, Error> {
        self.environment.reader_options = options.clone();
        self.run(context, |cx| {
            let input = input(cx)?;
            let options = options::reader_object(cx, options, Some(extensions))?;
            let result = call(cx, name, MultiValue::from_iter([input, options]))?;
            cx.pandoc(&result).map_err(PeekError::thrown)
        })
    }

    fn run<T>(&self, context: &mut Context, body: impl FnOnce(&Cx) -> Peek<T>) -> Result<T, Error> {
        in_scope(&self.runtime, &self.environment, context, body).map_err(|error| {
            fatal_or(
                &error,
                context,
                Error::Lua(weavon_core::shared::text_owned(error.text())),
            )
        })
    }
}

/// Calls the global `name` with `arguments` and a traceback for an error.
fn call(cx: &Cx, name: &str, arguments: MultiValue) -> Peek<Value> {
    let function = crate::push::raw_get_value(&cx.lua.globals(), name)?;
    let results = traced_value(cx, function, arguments)?;
    Ok(results.into_iter().next().unwrap_or(Value::Nil))
}

/// Calls `function` through the traceback handler of the prelude.
fn traced(cx: &Cx, function: &Function, arguments: MultiValue) -> Peek<MultiValue> {
    traced_value(cx, Value::Function(function.clone()), arguments)
}

fn traced_value(cx: &Cx, function: Value, arguments: MultiValue) -> Peek<MultiValue> {
    crate::bridge::pcall_traced(cx.lua, function, arguments)?.map_err(PeekError::throw)
}

/// The `Sources` value of a custom reader: a `Sources` list of `Source`
/// userdata values with `pandoc.List` methods and `__tostring`.
fn push_sources(cx: &Cx, sources: &Sources) -> Peek<Value> {
    Ok(crate::source::push_sources(cx.lua, sources)?)
}

/// The command line of `pandoc lua`, which gives the global `arg`.
#[derive(Debug, Clone, Copy)]
pub struct Invocation<'a> {
    /// The program name: `pandoc lua`, or the name of a program called
    /// `pandoc-lua`.
    pub program: &'a str,
    /// The arguments before the script, for example `--`.
    pub options: &'a [String],
    /// The script argument as the user gave it (`-` for standard input),
    /// or `None` when the command line names no script.
    pub script: Option<&'a str>,
    /// The arguments after the script.
    pub arguments: &'a [String],
}

/// One `-e` or `-l` action of `pandoc lua`, kept in command-line order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterpreterAction {
    /// `-e stat`: execute Lua chunk `stat`.
    Exec(String),
    /// `-l mod` or `-l g=mod`: require `module` and optionally assign global `global`.
    Load {
        /// Global variable name (`None` for `-l =mod`).
        global: Option<String>,
        /// Module name passed to `require`.
        module: String,
    },
}

/// Parsed command-line options and arguments of `pandoc lua`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterpreterRequest {
    /// Program name (`pandoc lua` or `pandoc-lua`).
    pub program: String,
    /// Raw option arguments before the script (used for `arg`).
    pub raw_options: Vec<String>,
    /// `-e` and `-l` actions in command-line order.
    pub actions: Vec<InterpreterAction>,
    /// `-i`: enter the interactive REPL after actions and any script.
    pub interactive: bool,
    /// `-v`: print Lua and Pandoc version information.
    pub show_version: bool,
    /// `-W`: enable Lua warnings (`warn('@on')`).
    pub warnings: bool,
    /// `-E`: ignore `LUA_INIT_5_4` and `LUA_INIT`.
    pub ignore_env: bool,
    /// Script argument (`Some("-")` for explicit stdin, `None` when omitted).
    pub script: Option<String>,
    /// Arguments following the script.
    pub arguments: Vec<String>,
}

const LUA_USAGE: &str = "\
Usage: pandoc lua [options] [script [args]]
  -e stat    execute string 'stat'
  -i         interactive mode
  -l mod     require library 'mod' into global 'mod';
             if 'mod' has the pattern 'g=module', then
             require library 'module' into global 'g'
  -v         show version information
  -E         ignore environment variables -- partially supported
  -W         turn warnings on -- currently not supported";

fn lua_option_error(reason: &str) -> Error {
    Error::Fatal(weavon_core::shared::text_owned(weavon_ast::join_text!(
        "pandoc: user error (",
        reason,
        "\n",
        LUA_USAGE,
        "\n)"
    )))
}

fn parse_load_spec(spec: &str) -> InterpreterAction {
    match spec.split_once('=') {
        Some(("", module)) => InterpreterAction::Load {
            global: None,
            module: module.to_owned(),
        },
        Some((global, module)) => InterpreterAction::Load {
            global: Some(global.to_owned()),
            module: module.to_owned(),
        },
        None => InterpreterAction::Load {
            global: Some(spec.to_owned()),
            module: spec.to_owned(),
        },
    }
}

/// Parses the arguments after `pandoc lua` (or `pandoc-lua`) according to
/// Pandoc 3.14's `pandoc lua` option rules.
pub fn parse_interpreter_args(
    program: &str,
    arguments: &[String],
) -> Result<InterpreterRequest, Error> {
    let mut request = InterpreterRequest {
        program: program.to_owned(),
        raw_options: Vec::new(),
        actions: Vec::new(),
        interactive: false,
        show_version: false,
        warnings: false,
        ignore_env: false,
        script: None,
        arguments: Vec::new(),
    };
    let mut index = 0;
    while let Some(arg) = arguments.get(index) {
        if arg == "--" {
            request.raw_options.push(arg.clone());
            index += 1;
            if let Some(script) = arguments.get(index) {
                request.script = Some(script.clone());
                request.arguments = arguments.get(index + 1..).unwrap_or_default().to_vec();
            }
            break;
        }
        if arg == "-" || !arg.starts_with('-') {
            request.script = Some(arg.clone());
            request.arguments = arguments.get(index + 1..).unwrap_or_default().to_vec();
            break;
        }
        if arg.starts_with("--") {
            return Err(lua_option_error(&weavon_ast::join_text!(
                "unrecognized option `",
                arg,
                "'"
            )));
        }
        request.raw_options.push(arg.clone());
        let cluster = arg.at(1..);
        let chars = cluster.char_indices();
        for (pos, ch) in chars {
            match ch {
                'v' => request.show_version = true,
                'i' => request.interactive = true,
                'W' => request.warnings = true,
                'E' => request.ignore_env = true,
                'e' | 'l' => {
                    let rest = cluster.at(pos + ch.len_utf8()..);
                    let value = if !rest.is_empty() {
                        rest.to_owned()
                    } else {
                        index += 1;
                        let Some(next) = arguments.get(index) else {
                            let label = if ch == 'e' { "stat" } else { "mod" };
                            return Err(lua_option_error(&weavon_ast::join_text!(
                                "option `-",
                                ch,
                                "' requires an argument ",
                                label
                            )));
                        };
                        request.raw_options.push(next.clone());
                        next.clone()
                    };
                    if ch == 'e' {
                        request.actions.push(InterpreterAction::Exec(value));
                    } else {
                        request.actions.push(parse_load_spec(&value));
                    }
                    break;
                }
                other => {
                    return Err(lua_option_error(&weavon_ast::join_text!(
                        "unrecognized option `-",
                        other,
                        "'"
                    )));
                }
            }
        }
        index += 1;
    }
    Ok(request)
}

impl InterpreterRequest {
    /// Returns `true` when the interpreter should read standard input as a
    /// script (either `-` was passed, or no script/options were passed on a
    /// non-terminal stdin).
    pub fn reads_stdin_as_script(&self, stdin_is_terminal: bool) -> bool {
        match self.script.as_deref() {
            Some("-") => true,
            Some(_) => false,
            None => {
                self.actions.is_empty()
                    && !self.show_version
                    && !self.interactive
                    && !stdin_is_terminal
            }
        }
    }

    /// Returns `true` when the interpreter should enter the interactive REPL.
    pub fn enters_repl(&self, stdin_is_terminal: bool) -> bool {
        self.interactive
            || (self.script.is_none()
                && self.actions.is_empty()
                && !self.show_version
                && stdin_is_terminal)
    }
}

/// Populates the Lua global `arg` table for `pandoc lua`.
fn set_arg_table(
    lua: &mlua::Lua,
    program: &str,
    options: &[String],
    script: Option<&str>,
    arguments: &[String],
) -> Peek<()> {
    let arg = lua.create_table()?;
    let mut all: Vec<&str> = vec![program];
    all.extend(options.iter().map(String::as_str));
    let script_index = match script {
        Some(name) => {
            all.push(name);
            all.len() - 1
        }
        None => 0,
    };
    all.extend(arguments.iter().map(String::as_str));
    for (index, text) in all.into_iter().enumerate() {
        let key =
            i64::try_from(index).unwrap_or(i64::MAX) - i64::try_from(script_index).unwrap_or(0);
        arg.raw_set(Value::Integer(key), push::text(lua, text)?)?;
    }
    push::raw_set_value(&lua.globals(), "arg", Value::Table(arg))?;
    Ok(())
}

/// Runs a parsed `pandoc lua` invocation: version banner, `-W`, `LUA_INIT`,
/// `-e` / `-l` actions in order, optional script, and interactive REPL.
pub fn run_interpreter(
    request: &InterpreterRequest,
    script: Option<&LuaFilter>,
    environment: &FilterEnvironment,
    context: &mut Context,
    stdin_is_terminal: bool,
) -> Result<(), Error> {
    let globals = Globals {
        format: None,
        script_file: None,
        options: false,
    };
    with_state(environment, globals, context, |cx| {
        let lua = cx.lua;
        set_arg_table(
            lua,
            &request.program,
            &request.raw_options,
            request.script.as_deref(),
            &request.arguments,
        )?;
        let enter_repl = request.enters_repl(stdin_is_terminal);
        if request.show_version || enter_repl {
            crate::repl::write_banner_stdout(lua, crate::repl::PANDOC_BANNER);
        }
        if request.warnings {
            let warn = push::raw_get_value(&lua.globals(), "warn")?;
            traced_value(cx, warn, MultiValue::from_iter([push::text(lua, "@on")?]))?;
        }
        if !request.ignore_env && environment.mode == crate::runtime::Mode::Full {
            let init = std::env::var("LUA_INIT_5_4")
                .map(|v| ("=LUA_INIT_5_4", v))
                .or_else(|_| std::env::var("LUA_INIT").map(|v| ("=LUA_INIT", v)));
            if let Ok((chunk_name, init)) = init
                && !init.is_empty()
            {
                if let Some(path) = init.strip_prefix('@') {
                    let bytes = read_script(path, usize::MAX)
                        .map_err(|e| PeekError::throw(e.to_string()))?;
                    let chunk = load_chunk(cx, path, &bytes, environment.mode)?;
                    traced(cx, &chunk, MultiValue::new())?;
                } else {
                    let chunk = crate::runtime::load_code(lua, environment.mode, init.as_bytes())
                        .set_name(chunk_name)
                        .into_function()?;
                    traced(cx, &chunk, MultiValue::new())?;
                }
            }
        }
        for action in &request.actions {
            match action {
                InterpreterAction::Exec(stat) => {
                    let chunk = crate::runtime::load_code(lua, environment.mode, stat.as_bytes())
                        .set_name(stat.as_str())
                        .into_function()?;
                    traced(cx, &chunk, MultiValue::new())?;
                }
                InterpreterAction::Load { global, module } => {
                    let require = push::raw_get_value(&lua.globals(), "require")?;
                    let results = traced_value(
                        cx,
                        require,
                        MultiValue::from_iter([push::text(lua, module)?]),
                    )?;
                    if let Some(name) = global {
                        let value = results.into_iter().next().unwrap_or(Value::Nil);
                        lua.globals().set(name.as_str(), value)?;
                    }
                }
            }
        }
        if let Some(script) = script {
            let chunk = load_chunk(cx, script.path, script.source, environment.mode)?;
            let mut values = Vec::with_capacity(request.arguments.len());
            for argument in &request.arguments {
                values.push(push::text(lua, argument)?);
            }
            traced(cx, &chunk, MultiValue::from_vec(values))?;
        }
        if enter_repl {
            lua.set_app_data(crate::repl::SkipNextReplBanner);
            let pandoc = push::raw_get_table(&lua.globals(), "pandoc")?;
            let cli = push::raw_get_table(&pandoc, "cli")?;
            let repl = push::raw_get_value(&cli, "repl")?;
            traced_value(cx, repl, MultiValue::new())?;
        }
        Ok(())
    })
    .map_err(|error| {
        fatal_or(
            &error,
            context,
            Error::Lua(weavon_core::shared::text_owned(error.text())),
        )
    })
}

/// Runs a script as `pandoc lua SCRIPT ARGS` does. `script.path` names the
/// chunk in error messages (Pandoc names standard input `stdin`). `arg`
/// is the table of the standalone Lua interpreter: `arg[0]` is the script
/// argument, the arguments before it have negative indices and the program
/// comes first (oracle: `pandoc lua -- a.lua x` gives `arg[-2]` `pandoc
/// lua`, `arg[-1]` `--` and `arg[1]` `x`). The arguments after the script
/// are also `...` of the chunk. Without a script argument, `arg[0]` is the
/// program.
///
/// An error is [`Error::Lua`] with the text of Pandoc (exit code 84).
pub fn run_script(
    script: &LuaFilter,
    invocation: &Invocation,
    environment: &FilterEnvironment,
    context: &mut Context,
) -> Result<(), Error> {
    let request = InterpreterRequest {
        program: invocation.program.to_owned(),
        raw_options: invocation.options.to_vec(),
        actions: Vec::new(),
        interactive: false,
        show_version: false,
        warnings: false,
        ignore_env: true,
        script: invocation.script.map(str::to_owned),
        arguments: invocation.arguments.to_vec(),
    };
    run_interpreter(&request, Some(script), environment, context, false)
}

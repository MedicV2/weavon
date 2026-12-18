//! The application of one Lua filter file to a document.

use mlua::{Function, Lua, MultiValue, Table, Value, Variadic};
use weavon_ast::{Pandoc, Text};
use weavon_core::{
    CompatMode, Context, Error, LogMessage, ReaderOptions, SourcePos, StandardStream, WriterOptions,
};

use std::cell::RefCell;

use crate::construct::Call;
use crate::convert::{self, ReaderLookup, WriterLookup};
use crate::host::{self, Host};
use crate::module;
use crate::options::{
    default_reader_options, default_writer_options, default_writer_options_sandboxed,
};
use crate::os::Os;
use crate::peek::{Cx, LuaText, Peek, PeekError, mismatch, retrieving};
use crate::push;
use crate::runtime::{self, LuaRuntime, Mode, RuntimeLimits};
use crate::simple_table::TableCellLimit;
use crate::system;
use crate::walk::{Filter, apply_fully, check_document};

/// One Lua filter file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LuaFilter<'a> {
    /// The path as the user gave it. It is the value of
    /// `PANDOC_SCRIPT_FILE`, and Lua shows it in each error position.
    pub path: &'a str,
    /// The content of the file.
    pub source: &'a [u8],
}

/// Runs the citation filter with the conversion's resource lookup and reader options.
pub(crate) type Citeproc =
    fn(&mut Context, &mut Pandoc, &FilterEnvironment) -> weavon_core::Result<()>;

/// Runs a JSON filter program with its arguments and input document.
pub type JsonFilter =
    fn(&mut Context, &Pandoc, &str, &[Text], &FilterEnvironment) -> weavon_core::Result<Pandoc>;

/// Collects the references of a document for `pandoc.utils.references`.
pub type References = fn(
    &mut Context,
    &Pandoc,
    &FilterEnvironment,
) -> weavon_core::Result<
    Vec<weavon_citeproc::reference::Reference<Vec<weavon_citeproc::markup::Markup>>>,
>;

/// What a filter can see of the conversion that runs it.
#[derive(Debug, Clone)]
pub struct FilterEnvironment {
    /// The output format: the value of the global `FORMAT`.
    pub format: Text,
    /// The input files: `PANDOC_STATE.input_files`.
    pub input_files: Vec<Text>,
    /// The output file: `PANDOC_STATE.output_file`.
    pub output_file: Option<Text>,
    /// The resource path: `PANDOC_STATE.resource_path`.
    pub resource_path: Vec<Text>,
    /// The base URL of the input: `PANDOC_STATE.source_url`.
    pub source_url: Option<Text>,
    /// The user data directory: `PANDOC_STATE.user_data_dir`.
    pub user_data_dir: Option<Text>,
    /// The headers of each HTTP request: `PANDOC_STATE.request_headers`.
    pub request_headers: Vec<(Text, Text)>,
    /// The value of the option `--trace`: `PANDOC_STATE.trace`.
    pub trace: bool,
    /// The verbosity: `PANDOC_STATE.verbosity`, one of `INFO`, `WARNING`
    /// and `ERROR`.
    pub verbosity: Text,
    /// The Lua libraries and the limits of the state that runs the filter.
    pub mode: Mode,
    /// The limits of the Lua state.
    pub limits: RuntimeLimits,
    /// `PANDOC_READER_OPTIONS`.
    pub reader_options: ReaderOptions,
    /// `PANDOC_WRITER_OPTIONS`.
    pub writer_options: WriterOptions,
    /// The readers of `pandoc.read` and `pandoc.readers`. The program gives
    /// `weavon::formats::reader`; the default knows no reader.
    pub readers: ReaderLookup,
    /// The writers of `pandoc.write` and `pandoc.writers`. The program
    /// gives `weavon::formats::writer`; the default knows no writer.
    pub writers: WriterLookup,
    /// The citation filter used by `pandoc.utils.citeproc`.
    pub citeproc: Option<Citeproc>,
    /// The runner for `pandoc.utils.run_json_filter`.
    pub json_filter: Option<JsonFilter>,
    /// The reference collector for `pandoc.utils.references`.
    pub references: Option<References>,
    /// The conversion uses a restricted host for `--sandbox`.
    pub sandbox: bool,
    /// The system functions of full mode use the host of the conversion,
    /// so each conversion of a parallel build keeps its own working
    /// directory. When it is off, they use `NativeHost`, as Pandoc permits
    /// them also with `--sandbox` (row I-CONTRACTS-03).
    pub context_system_host: bool,
    /// The guard of the code loaders of a state with the full libraries:
    /// `require`, `dofile`, `loadfile` and `package.loadlib` ask it before
    /// they load a file.
    pub loader_guard: Option<crate::guard::LoaderGuard>,
    /// The code of `init.lua` of the data folder. Each filter, custom reader
    /// and custom writer runs it first, as Pandoc does. `pandoc lua` does
    /// not.
    pub init: Option<std::sync::Arc<[u8]>>,
}

impl FilterEnvironment {
    /// Returns an environment that runs filters with the sandboxed host and
    /// limits, without exposing the host working directory in `variables.curdir`.
    pub fn sandboxed(format: impl Into<Text>) -> Self {
        let format = format.into();
        let writer_options = default_writer_options_sandboxed(&format);
        Self {
            writer_options,
            mode: Mode::Sandboxed,
            limits: RuntimeLimits::for_mode(Mode::Sandboxed),
            sandbox: true,
            ..Self::new(format)
        }
    }

    /// Returns the environment of a conversion to `format` with the
    /// defaults of Pandoc: full mode, no input file, the resource path `.`,
    /// the request header `User-Agent: pandoc/3.14`, the verbosity
    /// `WARNING`, the reader options of the input format `json` and the
    /// writer options of `format`.
    pub fn new(format: impl Into<Text>) -> Self {
        Self::new_inner(format.into())
    }

    #[inline(never)]
    fn new_inner(format: Text) -> Self {
        let tf = weavon_core::shared::text_from;
        FilterEnvironment {
            reader_options: default_reader_options("json"),
            writer_options: default_writer_options(&format),
            format,
            input_files: Vec::new(),
            output_file: None,
            resource_path: vec![tf(".")],
            source_url: None,
            user_data_dir: None,
            request_headers: vec![(
                tf("User-Agent"),
                weavon_core::shared::text_owned(format!("pandoc/{}", weavon_core::PANDOC_VERSION)),
            )],
            trace: false,
            verbosity: tf("WARNING"),
            mode: Mode::Full,
            limits: RuntimeLimits::for_mode(Mode::Full),
            readers: convert::no_reader,
            writers: convert::no_writer,
            citeproc: None,
            json_filter: None,
            references: None,
            sandbox: false,
            context_system_host: false,
            loader_guard: None,
            init: None,
        }
    }
}

/// Applies one Lua filter file to a document.
///
/// The filter runs in a new Lua state, as in Pandoc ([`LuaRuntime`] sets
/// the character locale of the process). An error of the
/// filter is [`Error::Filter`], which has the exit code 83. After an error
/// the document can hold a part of the changes.
///
/// The function takes the document by reference so that it never drops a
/// document: a document that is nested deeper than
/// `context.limits.max_nesting_depth` gives an error, and the caller owns
/// the tree.
pub fn apply_filter(
    doc: &mut Pandoc,
    filter: &LuaFilter,
    environment: &FilterEnvironment,
    context: &mut Context,
) -> Result<(), Error> {
    let script_file = if environment.mode == Mode::Sandboxed {
        sandbox_display_name(filter.path)
    } else {
        filter.path
    };
    let globals = Globals {
        format: Some(&environment.format),
        script_file: Some(script_file),
        options: true,
    };
    let run = if environment.mode == Mode::Full && crate::pool::is_enabled() {
        crate::pool::apply_pooled(doc, filter, environment, globals, context)
    } else {
        with_state(environment, globals, context, |cx| {
            check_document(cx, doc)?;
            run_init(cx, environment)?;
            let mut sdoc = crate::tree::SPandoc::from_ast(cx.lua, doc)?;
            for filter in load_filters(cx, filter, environment.mode)? {
                apply_fully(cx, &filter, &mut sdoc)?;
            }
            *doc = sdoc.to_ast();
            Ok(())
        })
    };
    run.map_err(|error| {
        let mut message = error.text();
        // Native mode explains a failed version check of
        // `Version:must_be_at_least` with its default message.
        if context.compat_mode().is_native() && is_version_check(&message) {
            message.push_str(&version_hint());
        }
        fatal_or(
            &error,
            context,
            Error::Filter {
                filter: weavon_core::shared::text_from(filter.path),
                message: weavon_core::shared::text_owned(message),
            },
        )
    })
}

/// Returns `true` for the error of a failed `must_be_at_least` check with
/// its default message: `expected version 3.15 or newer, got 3.14`.
pub(crate) fn is_version_check(message: &str) -> bool {
    message
        .lines()
        .next()
        .and_then(|line| line.find("expected version "))
        .is_some_and(|at| {
            message
                .get(at..)
                .is_some_and(|s| s.contains(" or newer, got "))
        })
}

/// The note that native mode adds to a failed version check.
pub(crate) fn version_hint() -> String {
    format!(
        "\nWeavon runs Lua filters as Pandoc {}: PANDOC_VERSION is {} and \
         PANDOC_API_VERSION is {}. The filter needs a newer version; use a \
         version of the filter for Pandoc {}.",
        weavon_core::PANDOC_VERSION,
        weavon_core::PANDOC_VERSION,
        weavon_ast::json::show_version(&weavon_ast::API_VERSION),
        weavon_core::PANDOC_VERSION,
    )
}

/// Returns [`Error::Fatal`] when `error` is a fatal OS/process error, else
/// [`Error::Cancelled`] / timeout when stopped, else `fallback`.
pub(crate) fn fatal_or(error: &PeekError, context: &Context, fallback: Error) -> Error {
    if error.is_fatal() {
        return if context.compat_mode().is_compat() {
            Error::uncaught(&error.text(), weavon_core::Uncaught::Io)
        } else {
            Error::Fatal(weavon_core::shared::text_owned(error.text()))
        };
    }
    stopped_or(context, fallback)
}

/// Returns [`Error::Cancelled`] or the deadline error of the context when
/// the cancel token or the deadline stopped a script, else `error`.
pub(crate) fn stopped_or(context: &Context, error: Error) -> Error {
    match context.check_deadline() {
        Err(stop) => stop,
        Ok(()) => error,
    }
}

/// The globals that differ between the kinds of scripts.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Globals<'a> {
    /// `FORMAT`; a reader, a writer and the interpreter have none.
    pub(crate) format: Option<&'a str>,
    /// `PANDOC_SCRIPT_FILE`; the interpreter has none.
    pub(crate) script_file: Option<&'a str>,
    /// `PANDOC_READER_OPTIONS` and `PANDOC_WRITER_OPTIONS`.
    pub(crate) options: bool,
}

/// Runs `body` in a new Lua state with what Pandoc gives each script: the
/// `pandoc` module, the globals, `warn`, `pandoc.read`, `pandoc.write` and
/// (in full mode) the system functions.
pub(crate) fn with_state<T>(
    environment: &FilterEnvironment,
    globals: Globals,
    context: &mut Context,
    body: impl FnOnce(&Cx) -> Peek<T>,
) -> Peek<T> {
    let runtime = new_state(environment, globals, &context.limits)?;
    in_scope(&runtime, environment, context, body)
}

/// Computes the effective Lua runtime limits for `environment` and `limits`.
pub(crate) fn effective_limits(
    environment: &FilterEnvironment,
    limits: &weavon_core::Limits,
) -> RuntimeLimits {
    let mut runtime_limits = environment.limits;
    if limits.max_filter_steps != usize::MAX {
        let steps = u64::try_from(limits.max_filter_steps).unwrap_or(u64::MAX);
        runtime_limits.max_instructions = Some(
            runtime_limits
                .max_instructions
                .map_or(steps, |instructions| instructions.min(steps)),
        );
    }
    runtime_limits
}

/// Makes a Lua state with the `pandoc` module and the globals. The
/// instruction limit is the lower of the limit of `environment` and
/// `limits.max_filter_steps`.
pub(crate) fn new_state(
    environment: &FilterEnvironment,
    globals: Globals,
    limits: &weavon_core::Limits,
) -> Peek<LuaRuntime> {
    let max_depth = limits.max_nesting_depth;
    let runtime_limits = effective_limits(environment, limits);
    let runtime = LuaRuntime::with_limits(environment.mode, runtime_limits)
        .map_err(|error| PeekError::throw(lua_error_text(&error)))?;
    runtime.run_uncounted(|| -> Peek<()> {
        module::install(runtime.lua(), max_depth)?;
        install_guard(runtime.lua(), environment)?;
        set_globals(runtime.lua(), globals, environment, max_depth)?;
        Ok(())
    })?;
    Ok(runtime)
}

/// The globals that Pandoc sets after `init.lua`: they are `nil` while it
/// runs, and a value that it gives them does not stay.
const SET_AFTER_INIT: [&str; 4] = [
    "FORMAT",
    "PANDOC_SCRIPT_FILE",
    "PANDOC_READER_OPTIONS",
    "PANDOC_WRITER_OPTIONS",
];

/// Runs `init.lua` of the data folder as Pandoc does. The chunk has its
/// code up to the first NUL byte as its name, and an error has no
/// traceback.
pub(crate) fn run_init(cx: &Cx, environment: &FilterEnvironment) -> Peek<()> {
    let Some(source) = &environment.init else {
        return Ok(());
    };
    let name = source.split(|&byte| byte == 0).next().unwrap_or_default();
    let globals = cx.lua.globals();
    let mut saved = Vec::with_capacity(SET_AFTER_INIT.len());
    for name in SET_AFTER_INIT {
        saved.push(globals.raw_get::<Value>(name)?);
        globals.raw_set(name, Value::Nil)?;
    }
    let error = match runtime::load_code(cx.lua, environment.mode, source)
        .set_name(String::from_utf8_lossy(name))
        .into_function()
    {
        Ok(chunk) => {
            let pcall: Function = globals.raw_get("pcall")?;
            let (ok, error): (bool, Value) = pcall.call(chunk)?;
            runtime::check_stopped(cx.lua)?;
            (!ok).then(|| error.to_string()).transpose()?
        }
        Err(error) => Some(runtime::message(&error)),
    };
    for (name, value) in SET_AFTER_INIT.into_iter().zip(saved) {
        globals.raw_set(name, value)?;
    }
    match error {
        Some(message) => Err(PeekError::throw(weavon_ast::join_text!(
            "Couldn't load 'init.lua':\n",
            message
        ))),
        None => Ok(()),
    }
}

pub(crate) fn install_guard(lua: &Lua, environment: &FilterEnvironment) -> Peek<()> {
    if let (Mode::Full, Some(guard)) = (environment.mode, &environment.loader_guard) {
        crate::guard::install(lua, guard)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum ScopedOp {
    Read,
    Write,
    Citeproc,
    CompileTemplate,
    Host,
    Warn,
    Print,
    Vfs,
    System,
}

#[inline(never)]
fn run_scoped_op(
    op: ScopedOp,
    lua: &Lua,
    max_depth: usize,
    environment: &FilterEnvironment,
    context: &RefCell<&mut Context>,
    os: &RefCell<Os>,
    arguments: Variadic<Value>,
) -> mlua::Result<MultiValue> {
    if let (ScopedOp::Print, Some(Value::String(text))) = (op, arguments.first()) {
        crate::vfs::charge_bytes(lua, text.as_bytes().len())?;
    }
    if matches!(op, ScopedOp::Warn) {
        if let Some(Value::String(message)) = arguments.first()
            && let Ok(mut context) = context.try_borrow_mut()
        {
            let position = caller_position(lua);
            crate::log::keep_log_message(
                lua,
                environment.mode,
                message.as_bytes().len(),
                position.as_ref(),
            )?;
            if matches!(arguments.get(1), Some(Value::Boolean(true))) {
                let mut line = b"Lua warning: ".to_vec();
                line.extend_from_slice(&message.as_bytes());
                line.push(b'\n');
                if environment.mode == Mode::Full {
                    let _ = std::io::Write::write_all(&mut std::io::stderr(), &line);
                } else {
                    context
                        .host()
                        .write_standard_stream(StandardStream::Error, &line);
                }
            }
            context.report(LogMessage::ScriptingWarning(message.text(), position));
        }
        return Ok(MultiValue::new());
    }
    if matches!(op, ScopedOp::Print) {
        if let Some(Value::String(line)) = arguments.first()
            && let Ok(mut context) = context.try_borrow_mut()
        {
            context
                .host()
                .write_standard_stream(StandardStream::Output, &line.as_bytes());
        }
        return Ok(MultiValue::new());
    }
    if matches!(op, ScopedOp::Vfs) {
        crate::runtime::charge_host_work(lua, 1_000)
            .map_err(|error| mlua::Error::runtime(error.text()))?;
        let mut context = context
            .try_borrow_mut()
            .map_err(|_| mlua::Error::runtime(SANDBOX_BUSY))?;
        return crate::vfs::call(lua, &mut context, arguments);
    }
    if matches!(
        op,
        ScopedOp::Read
            | ScopedOp::Write
            | ScopedOp::Citeproc
            | ScopedOp::CompileTemplate
            | ScopedOp::Host
    ) {
        crate::runtime::charge_host_work(lua, 1_000)
            .map_err(|error| mlua::Error::runtime(error.text()))?;
    }
    let arguments = arguments.as_slice();
    let cx = Cx { lua, max_depth };
    let result = match op {
        ScopedOp::Read | ScopedOp::Write => {
            let name = match op {
                ScopedOp::Read => "read",
                _ => "write",
            };
            let call = Call {
                cx: &cx,
                name,
                arguments,
            };
            context
                .try_borrow_mut()
                .map_err(|_| PeekError::throw(BUSY.into()))
                .and_then(|mut context| {
                    convert::without_system_access(environment.mode, &mut context, |context| {
                        match op {
                            ScopedOp::Read => convert::read(&call, environment.readers, context),
                            _ => convert::write(&call, environment.writers, context),
                        }
                    })
                })
                .map(|value| vec![value])
        }
        ScopedOp::Citeproc => (|| {
            let call = Call {
                cx: &cx,
                name: "citeproc",
                arguments,
            };
            let sdoc = call.spandoc(0, "doc")?;
            let stats = sdoc.stats();
            crate::runtime::charge_host_work(
                lua,
                10_000u64
                    .saturating_add((stats.expanded_nodes as u64).saturating_mul(128))
                    .saturating_add((stats.expanded_bytes as u64).saturating_mul(4)),
            )?;
            let mut doc = sdoc.to_ast();
            let process = environment
                .citeproc
                .ok_or_else(|| PeekError::throw("pandoc.utils.citeproc is not available".into()))?;
            let mut context = context
                .try_borrow_mut()
                .map_err(|_| PeekError::throw(BUSY.into()))?;
            convert::without_system_access(environment.mode, &mut context, |context| {
                process(context, &mut doc, environment)
            })
            .map_err(|error| PeekError::throw(error.to_string()))?;
            Ok(vec![crate::push::pandoc(lua, &doc)?])
        })(),
        ScopedOp::CompileTemplate => {
            let call = Call {
                cx: &cx,
                name: "compile",
                arguments,
            };
            let host = Host::new(&cx, environment, context);
            host.system(|context| {
                crate::template::compile_userdata(&call, context).map(|value| vec![value])
            })
        }
        ScopedOp::Host => (|| {
            let module = module::name_argument(arguments, 0)?;
            let name = module::name_argument(arguments, 1)?;
            let call = Call {
                cx: &cx,
                name: &name,
                arguments: arguments.get(2..).unwrap_or_default(),
            };
            host::call(&Host::new(&cx, environment, context), &module, &call)
        })(),
        ScopedOp::System => (|| {
            let (name, rest) = match arguments.split_first() {
                Some((Value::String(name), rest)) => (name.text(), rest),
                _ => (weavon_ast::Text::default(), &arguments[..0]),
            };
            let mut context = context
                .try_borrow_mut()
                .map_err(|_| PeekError::throw(BUSY.into()))?;
            let guard = context.start_guard();
            let mut os = os
                .try_borrow_mut()
                .map_err(|_| PeekError::throw(BUSY.into()))?;
            let mut native = weavon_core::NativeHost;
            let host: &mut dyn weavon_core::Host = if environment.context_system_host {
                context.host()
            } else {
                &mut native
            };
            system::call(&cx, host, &mut os, guard.as_deref(), &name, rest)
        })(),
        ScopedOp::Warn | ScopedOp::Print | ScopedOp::Vfs => Ok(Vec::new()),
    };
    system_result(lua, result)
}

/// Runs `body` in a state of [`new_state`] with the functions that use the
/// context: `warn`, `pandoc.read`, `pandoc.write` and (in full mode) the
/// system functions. They work only during `body`; each call installs
/// them again, so one state can serve many calls.
pub(crate) fn in_scope<T>(
    runtime: &LuaRuntime,
    environment: &FilterEnvironment,
    context: &mut Context,
    body: impl FnOnce(&Cx) -> Peek<T>,
) -> Peek<T> {
    let mut body = Some(body);
    let mut out = None;
    in_scope_dyn(runtime, environment, context, &mut |cx| {
        if let Some(body) = body.take() {
            out = Some(body(cx)?);
        }
        Ok(())
    })?;
    out.ok_or_else(|| PeekError::throw("internal error: scope did not run".into()))
}

#[inline(never)]
fn in_scope_dyn(
    runtime: &LuaRuntime,
    environment: &FilterEnvironment,
    context: &mut Context,
    body: &mut dyn FnMut(&Cx) -> Peek<()>,
) -> Peek<()> {
    let max_depth = context.limits.max_nesting_depth;
    runtime
        .set_interrupt(context.deadline(), context.cancel_token().cloned())
        .map_err(|error| PeekError::throw(lua_error_text(&error)))?;
    let lua = runtime.lua();
    let cx = Cx { lua, max_depth };
    let previous_budget = lua.set_app_data(crate::peek::Budget::new(
        environment.mode,
        environment.limits,
        &context.limits,
    ));
    let previous_limit = lua.set_app_data(TableCellLimit(context.limits.max_table_cells));
    // Native-only option values, such as the `mathsvg` math method, need
    // the compatibility mode of the run.
    let previous_compat = lua.set_app_data(context.compat_mode());
    // `warn`, `pandoc.read` and `pandoc.write` share the context. None of
    // them runs Lua code while it holds the context.
    let context = RefCell::new(context);
    let os = RefCell::new(Os::default());
    let result = lua.scope(|scope| {
        let native: Table = lua.named_registry_value(module::NATIVE)?;
        let make_op = |op: ScopedOp| {
            let context = &context;
            let os = &os;
            scope.create_function(move |lua, arguments: Variadic<Value>| {
                run_scoped_op(op, lua, max_depth, environment, context, os, arguments)
            })
        };
        let report = make_op(ScopedOp::Warn)?;
        push::call_void(&native, "install_warn", vec![Value::Function(report)])?;
        if environment.mode != Mode::Full {
            let set_output: Function = lua.named_registry_value(crate::runtime::PRINT_OUTPUT)?;
            set_output.call::<()>(make_op(ScopedOp::Print)?)?;
        }
        let read = make_op(ScopedOp::Read)?;
        let write = make_op(ScopedOp::Write)?;
        push::call_void(
            &native,
            "convert_functions",
            vec![
                Value::Function(read),
                Value::Function(write),
                Value::Table(convert::readers_table(lua, environment.readers)?),
                Value::Table(convert::writers_table(lua, environment.writers)?),
            ],
        )?;
        let citeproc = make_op(ScopedOp::Citeproc)?;
        let compile_template = make_op(ScopedOp::CompileTemplate)?;
        push::call_void(
            &native,
            "document_functions",
            vec![Value::Function(citeproc), Value::Function(compile_template)],
        )?;

        let host_call = make_op(ScopedOp::Host)?;
        push::call_void(&native, "host_functions", vec![Value::Function(host_call)])?;

        // ADR 30: the `io`, `os` and `package` libraries of sandboxed mode
        // call the host of the conversion through this function.
        let sandboxed = environment.mode == Mode::Sandboxed;
        if sandboxed {
            let vfs = make_op(ScopedOp::Vfs)?;
            crate::sandbox::activate(lua, Some(vfs))?;
        }

        // ADR 11: restricted mode has no function with file access. In
        // full mode the system functions use a native host of their own,
        // also when the conversion has a restricted host, because Pandoc
        // permits them with `--sandbox` (row I-CONTRACTS-03).
        if environment.mode == Mode::Full {
            let system = make_op(ScopedOp::System)?;
            push::call_void(&native, "system_functions", vec![Value::Function(system)])?;
        }
        let mut result = body(&cx).and_then(|()| cx.check_budget());
        if let Some(fatal) = crate::runtime::take_fatal(lua) {
            result = Err(PeekError::fatal(fatal));
        }
        if sandboxed {
            // Write each open file while the host is still available. After
            // a failed script, the error of the script is the result.
            let closed = crate::sandbox::close_all(lua);
            let _ = crate::sandbox::activate(lua, None);
            if result.is_ok() {
                closed?;
            }
        }
        Ok(result)
    });
    if let Some(budget) = previous_budget {
        lua.set_app_data(budget);
    } else {
        lua.remove_app_data::<crate::peek::Budget>();
    }
    if let Some(limit) = previous_limit {
        lua.set_app_data(limit);
    } else {
        lua.remove_app_data::<TableCellLimit>();
    }
    if let Some(mode) = previous_compat {
        lua.set_app_data(mode);
    } else {
        lua.remove_app_data::<CompatMode>();
    }
    result?
}

/// The error of `pandoc.read` or `pandoc.write` inside a reader or writer
/// that the same state runs.
pub(crate) const BUSY: &str =
    "pandoc.read and pandoc.write cannot run inside a reader or writer of the same script";

/// The error of a file operation of sandboxed mode while Rust code uses the
/// context.
const SANDBOX_BUSY: &str = "the host is busy: a file operation cannot run here";

/// The message of an error of the runtime, without the prefix of its kind.
fn lua_error_text(error: &Error) -> String {
    match error {
        Error::Lua(message) => message.to_string(),
        other => other.to_string(),
    }
}

/// The position of the Lua code that called `warn`, as Pandoc shows it:
/// the chunk name without its `@`, the line, and column 1. Level 0 is the
/// Rust function and level 1 the `warn` of the prelude.
pub(crate) fn caller_position(lua: &Lua) -> Option<SourcePos> {
    lua.inspect_stack(2, |debug| {
        let debug_src = debug.source();
        let raw = debug_src.source?.into_owned();
        let line = u32::try_from(debug.current_line()?).ok()?;
        let source = if let Some(path) = raw.strip_prefix('@') {
            path.to_owned()
        } else if let Some(exact) = raw.strip_prefix('=') {
            exact.to_owned()
        } else {
            debug_src
                .short_src
                .map_or(raw, std::borrow::Cow::into_owned)
        };
        Some(SourcePos::new(source, line, 1))
    })
    .flatten()
}

/// Applies Lua filter files to a document in their order, as
/// `pandoc --lua-filter FILE ...` does. This is the entrance of the command
/// line.
///
/// Each file runs in a new Lua state with the globals of `environment`;
/// `PANDOC_SCRIPT_FILE` is the path as given. The function reads each file
/// with the file system of the process, not with the host of `context`,
/// because Pandoc reads a filter file also with `--sandbox`. A file that is
/// missing, that does not compile or that fails at run time gives
/// [`Error::Filter`] with the text of Pandoc and the exit code 83; the
/// filters after it do not run.
///
pub fn apply_filter_files(
    doc: &mut Pandoc,
    paths: &[&str],
    environment: &FilterEnvironment,
    context: &mut Context,
) -> Result<(), Error> {
    for path in paths {
        let source = std::fs::read(path).map_err(|error| Error::Filter {
            filter: weavon_core::shared::text_from(path),
            message: weavon_core::shared::text_owned(open_error(path, &error)),
        })?;
        let filter = LuaFilter {
            path,
            source: &source,
        };
        apply_filter(doc, &filter, environment, context)?;
    }
    Ok(())
}

/// The message of Lua (`luaL_loadfilex`) for a filter file that it cannot
/// read.
pub(crate) fn open_error(path: &str, error: &std::io::Error) -> String {
    let is_dir = error.kind() == std::io::ErrorKind::IsADirectory
        || (cfg!(windows)
            && error.kind() == std::io::ErrorKind::PermissionDenied
            && std::path::Path::new(path).is_dir());
    if is_dir {
        return weavon_ast::join_text!("cannot read ", path, ": Is a directory");
    }
    let reason = match error.kind() {
        std::io::ErrorKind::NotFound => "No such file or directory".to_owned(),
        _ => {
            let shown = error.to_string();
            shown
                .split(" (os error")
                .next()
                .unwrap_or_default()
                .to_owned()
        }
    };
    weavon_ast::join_text!("cannot open ", path, ": ", reason)
}

/// The result of a system function for the Lua wrapper of the prelude:
/// `true` and the values, or `false` and the message.
#[inline(never)]
fn system_result(lua: &Lua, result: Peek<Vec<Value>>) -> mlua::Result<MultiValue> {
    let values = match result {
        Ok(rest) => {
            let mut out = Vec::with_capacity(rest.len() + 1);
            out.push(Value::Boolean(true));
            out.extend(rest);
            out
        }
        Err(error) => vec![Value::Boolean(false), error.to_lua_value(lua)?],
    };
    Ok(MultiValue::from_vec(values))
}

fn opt_text_value(lua: &Lua, value: Option<&str>) -> mlua::Result<Value> {
    match value {
        Some(text) => crate::push::text(lua, text),
        None => Ok(Value::Nil),
    }
}

/// Sets the globals that Pandoc gives a filter.
#[inline(never)]
pub(crate) fn set_globals(
    lua: &Lua,
    kind: Globals,
    environment: &FilterEnvironment,
    max_depth: usize,
) -> mlua::Result<()> {
    use crate::push::{seq, set_value, str_list_words, text};
    let globals = lua.globals();
    set_value(&globals, "FORMAT", opt_text_value(lua, kind.format)?)?;
    if kind.options {
        crate::options::set_globals(
            lua,
            &environment.reader_options,
            &environment.writer_options,
            max_depth,
        )?;
    } else {
        set_value(&globals, "PANDOC_READER_OPTIONS", Value::Nil)?;
        set_value(&globals, "PANDOC_WRITER_OPTIONS", Value::Nil)?;
    }
    set_value(
        &globals,
        "PANDOC_SCRIPT_FILE",
        opt_text_value(lua, kind.script_file)?,
    )?;
    let state = lua.create_table()?;
    set_value(
        &state,
        "input_files",
        module::string_list(lua, &environment.input_files)?,
    )?;
    set_value(
        &state,
        "output_file",
        opt_text_value(lua, environment.output_file.as_deref())?,
    )?;
    let getters = lua.create_table()?;
    let native: Table = lua.named_registry_value(module::NATIVE)?;
    set_value(
        &getters,
        "log",
        crate::push::get_value(&native, "state_log")?,
    )?;
    let mut header_values = Vec::with_capacity(environment.request_headers.len());
    for (name, value) in &environment.request_headers {
        header_values.push(Value::Table(seq(
            lua,
            vec![text(lua, name)?, text(lua, value)?],
        )?));
    }
    let headers = crate::push::list_of(lua, "List", header_values)?;
    set_value(&state, "request_headers", headers)?;
    set_value(
        &state,
        "resource_path",
        module::string_list(lua, &environment.resource_path)?,
    )?;
    set_value(
        &state,
        "source_url",
        opt_text_value(lua, environment.source_url.as_deref())?,
    )?;
    set_value(
        &state,
        "user_data_dir",
        opt_text_value(lua, environment.user_data_dir.as_deref())?,
    )?;
    set_value(&state, "trace", Value::Boolean(environment.trace))?;
    set_value(
        &state,
        "verbosity",
        text(lua, environment.verbosity.as_str())?,
    )?;
    // Pandoc makes each value again at each read, so a change to a list
    // that a script read does not change the state.
    let metatable = crate::push::metatable(lua, "CommonStateInterface")?;
    let index: Function = lua
        .load(crate::chunks::state_index())
        .set_name("=[weavon]")
        .call((
            state,
            str_list_words(lua, crate::chunks::state_keys())?,
            getters,
            crate::push::get_function(&native, "state_override")?,
            crate::push::get_function(&native, "pandoc_error")?,
        ))?;
    set_value(&metatable, "__index", Value::Function(index))?;
    let proxy = lua.create_table()?;
    proxy.set_metatable(Some(metatable))?;
    set_value(&globals, "PANDOC_STATE", Value::Table(proxy))
}

/// Returns the display name of `path` exposed to sandboxed Lua scripts: the
/// final file name component without any host directory prefix.
pub(crate) fn sandbox_display_name(path: &str) -> &str {
    if path.is_empty() || path == "-" {
        return path;
    }
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Compiles a script file as Pandoc does: without a byte order mark and
/// without a first line that starts with `#`, so that a script can be a
/// program of a Unix shell. The line end stays for the line count.
pub(crate) fn load_chunk(cx: &Cx, path: &str, source: &[u8], mode: Mode) -> Peek<Function> {
    let source = source.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(source);
    let source = match source {
        [b'#', ..] => {
            let end = source
                .iter()
                .position(|byte| *byte == b'\n')
                .unwrap_or(source.len());
            source.get(end..).unwrap_or_default()
        }
        other => other,
    };
    let display = if mode == Mode::Sandboxed {
        sandbox_display_name(path)
    } else {
        path
    };
    runtime::load_code(cx.lua, mode, source)
        .set_name(weavon_ast::join_text!("@", display))
        .into_function()
        .map_err(|error| PeekError::throw(runtime::message(&error)))
}

/// Runs the filter file and returns its filters: the tables of the list
/// that the file returns, the one table that it returns, or the global
/// functions when it returns nothing.
fn load_filters(cx: &Cx, filter: &LuaFilter, mode: Mode) -> Peek<Vec<Filter>> {
    let chunk = load_chunk(cx, filter.path, filter.source, mode)?;
    run_chunk(cx, chunk, cx.lua.globals())
}

pub(crate) fn run_chunk(cx: &Cx, chunk: Function, env: Table) -> Peek<Vec<Filter>> {
    let results = crate::bridge::pcall_traced(cx.lua, Value::Function(chunk), MultiValue::new())?
        .map_err(PeekError::throw)?;
    // A file that returns no value defines global functions.
    let Some(last) = results.into_iter().last() else {
        return Ok(vec![Filter::peek(&Value::Table(env))?]);
    };
    // Pandoc reads the last value as a list of filters when its raw
    // length is not 0, and as one filter in each other case. The raw
    // length of a string is its size, and that of a userdata value is the
    // size of its memory, so these two always give the error of a list.
    match &last {
        Value::Table(table) if table.raw_len() > 0 => {
            let mut filters = Vec::new();
            for index in 1..=table.raw_len() {
                filters.push(Filter::peek(&crate::push::raw_get_index(table, index)?)?);
            }
            Ok(filters)
        }
        Value::String(text) if text.as_bytes().is_empty() => Ok(vec![Filter::peek(&last)?]),
        Value::String(_) | Value::UserData(_) => Err(retrieving::<Vec<Filter>>(
            "list",
            Err(mismatch("table", &last)),
        )
        .err()
        .unwrap_or_else(|| PeekError::failure("table expected"))),
        other => Ok(vec![Filter::peek(other)?]),
    }
}

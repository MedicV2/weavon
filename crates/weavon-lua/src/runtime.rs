//! The Lua state of Weavon and its two modes.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;
use weavon_ast::slicing::CellExt as _;

use mlua::{HookTriggers, Lua, LuaOptions, StdLib, VmState};
use weavon_core::{CancelToken, Error};

/// How much of the Lua standard library a script gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    /// The libraries of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->: `io`, `os`, `debug` and `package` with
    /// `package.loadlib`. A script has the access of the program itself, as
    /// in Pandoc, also when Pandoc runs with `--sandbox`. This mode is not a
    /// security boundary.
    Full,
    /// For a server that runs scripts from the network: no `io`, `os`,
    /// `debug` or `package`, no `dofile`, `loadfile` or `string.dump`, and
    /// `load` accepts only text.
    Restricted,
    /// For scripts that are not trusted but need files (ADR 30): the
    /// libraries of restricted mode, and `io`, `os`, `package`, `require`,
    /// `loadfile` and `dofile` as Lua code that uses the [`Host`] of the
    /// conversion for each file, the environment and the clock. The host
    /// is the security boundary, for example a
    /// [`PolicyHost`](weavon_core::PolicyHost). There is no `debug`,
    /// `package.loadlib`, `io.popen`, `os.execute`, `os.exit` or binary
    /// chunk. The system functions of `pandoc.system` are those of
    /// restricted mode and `cputime`, which reads the clock of `os.clock`.
    /// The readers, the writers and `pandoc.mediabag` use
    /// the host of the conversion.
    ///
    /// [`Host`]: weavon_core::Host
    Sandboxed,
}

/// The resource limits of a Lua state.
///
/// Pandoc has no such limits. A limit of `None` means "no limit". The
/// memory limit counts the Lua heap together with host allocations caused by
/// the script (shared Rust AST nodes, mediabag entries, layout documents, and
/// LPeg capture buffers). In `--sandbox` mode on the command line, scripts
/// run with 500 million work steps (VM instructions, C loops, and host calls;
/// exit code 83), 256 MiB of combined Lua and host memory (exit code 83), and
/// a 30-second wall-clock deadline (exit code 4). The deadline starts again
/// for each Lua filter file and each custom reader or writer call, and only
/// when the caller set no deadline of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RuntimeLimits {
    /// The largest number of steps that the state can run.
    ///
    /// A Lua VM instruction is one step. Lua VM instructions are checked
    /// every 1000 instructions, and long C loops in `string.*`, `table.*`,
    /// `lpeg`, and `re` are polled every 1024 iterations against the same
    /// budget, deadline, and cancel token. The work inside one instruction
    /// is steps too, for example a compare, a hash or a copy of a long
    /// string, the conversion of a string to a number, a move of many
    /// values, or the parse of a chunk. The next instruction, poll or token
    /// of a parse charges it.
    pub max_instructions: Option<u64>,
    /// The largest number of bytes that the state (Lua heap plus shared Rust
    /// AST nodes) can allocate.
    pub max_memory: Option<usize>,
}

impl RuntimeLimits {
    /// Returns the default limits of a mode.
    ///
    /// Pandoc has no limit. The limits of full mode are values that an
    /// ordinary filter does not reach: 100,000 million instructions and
    /// 1 GiB of memory. Restricted and sandboxed mode permit 500 million
    /// instructions and 256 MiB of memory.
    pub fn for_mode(mode: Mode) -> Self {
        match mode {
            Mode::Full => RuntimeLimits {
                max_instructions: Some(100_000_000_000),
                max_memory: Some(1 << 30),
            },
            Mode::Restricted | Mode::Sandboxed => RuntimeLimits {
                max_instructions: Some(500_000_000),
                max_memory: Some(256 << 20),
            },
        }
    }
}

/// The number of VM instructions between two checks of the budget.
const HOOK_INTERVAL: u32 = 1000;

/// The message of the error that stops a script at the instruction limit.
pub const INSTRUCTION_LIMIT_MESSAGE: &str = "the script reached the Lua instruction limit";

/// The error when a Lua pattern can exceed the work limit.
pub const PATTERN_LIMIT_MESSAGE: &str = "the Lua string pattern exceeds the work limit";

/// The message of the error that stops a script at the conversion deadline.
pub const DEADLINE_MESSAGE: &str = "The conversion deadline passed.";

/// The message of the error that stops a script after a cancellation.
pub const CANCELLED_MESSAGE: &str = "The conversion was cancelled.";

/// Shared preemption, instruction-budget, and fatal-error control block for
/// one Lua state.
///
/// Stored both in `lua.app_data` (for Rust hooks, `LuaRuntime::set_interrupt`,
/// and fatal OS errors) and in Lua's registry via `crate::bridge::install_control`
/// so instrumented C loops in Lua (`lstrlib.c`, `ltablib.c`) and LPeg (`lpvm.c`,
/// `lpcap.c`) poll the exact same state across the main thread and coroutines.
pub(crate) struct VmControl {
    deadline: Cell<Option<Instant>>,
    cancel: RefCell<Option<CancelToken>>,
    remaining_instructions: Cell<Option<u64>>,
    stopped: Cell<Option<&'static str>>,
    fatal: RefCell<Option<String>>,
    max_memory: Cell<Option<usize>>,
    host_used: RefCell<Option<Rc<Cell<usize>>>>,
    tainted: Cell<bool>,
    #[cfg(test)]
    steps_charged: Cell<u64>,
}

impl VmControl {
    fn new() -> Self {
        Self {
            deadline: Cell::new(None),
            cancel: RefCell::new(None),
            remaining_instructions: Cell::new(None),
            stopped: Cell::new(None),
            fatal: RefCell::new(None),
            max_memory: Cell::new(None),
            host_used: RefCell::new(None),
            tainted: Cell::new(false),
            #[cfg(test)]
            steps_charged: Cell::new(0),
        }
    }

    #[cfg(test)]
    pub(crate) fn steps_charged(&self) -> u64 {
        self.steps_charged.get()
    }

    fn set_memory(&self, limit: Option<usize>, host_used: Rc<Cell<usize>>) {
        self.max_memory.set(limit);
        *self.host_used.write_ref() = Some(host_used);
    }

    /// Returns `true` when `lua_used + host_used + extra_bytes` fits inside
    /// `max_memory` (or when no memory limit is set).
    pub(crate) fn check_alloc(&self, lua_used: usize, extra_bytes: usize) -> bool {
        let Some(limit) = self.max_memory.get() else {
            return true;
        };
        let host = self
            .host_used
            .try_borrow()
            .ok()
            .and_then(|slot| slot.as_ref().map(|c| c.get()))
            .unwrap_or(0);
        lua_used.saturating_add(host).saturating_add(extra_bytes) <= limit
    }

    fn set_max_instructions(&self, budget: Option<u64>) {
        self.remaining_instructions.set(budget);
    }

    fn set_interrupt(&self, deadline: Option<Instant>, cancel: Option<CancelToken>) {
        self.deadline.set(deadline);
        *self.cancel.write_ref() = cancel;
    }

    /// Charges `steps` against any instruction budget and checks fatal error,
    /// cancellation, and deadline. Returns `Some(message)` when execution must stop.
    pub(crate) fn tick(&self, steps: u64) -> Option<String> {
        if let Ok(fatal) = self.fatal.try_borrow()
            && let Some(msg) = fatal.as_ref()
        {
            return Some(msg.clone());
        }
        if let Some(msg) = self.stopped.get() {
            return Some(msg.to_string());
        }
        if let Ok(cancel) = self.cancel.try_borrow()
            && cancel.as_ref().is_some_and(CancelToken::is_cancelled)
        {
            self.stopped.set(Some(CANCELLED_MESSAGE));
            return Some(CANCELLED_MESSAGE.to_string());
        }
        if self
            .deadline
            .get()
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.stopped.set(Some(DEADLINE_MESSAGE));
            return Some(DEADLINE_MESSAGE.to_string());
        }
        if let Some(left) = self.remaining_instructions.get() {
            #[cfg(test)]
            self.steps_charged
                .set(self.steps_charged.get().saturating_add(steps));
            let next = left.saturating_sub(steps);
            self.remaining_instructions.set(Some(next));
            if next == 0 {
                self.stopped.set(Some(INSTRUCTION_LIMIT_MESSAGE));
                return Some(INSTRUCTION_LIMIT_MESSAGE.to_string());
            }
        }
        None
    }

    /// Returns `true` once a terminal stop (instruction budget, deadline,
    /// cancellation, or fatal OS error) has been recorded.
    pub(crate) fn is_stopped(&self) -> bool {
        if self.stopped.get().is_some() {
            return true;
        }
        self.fatal.try_borrow().is_ok_and(|fatal| fatal.is_some())
    }

    fn has_fatal(&self) -> bool {
        self.fatal.try_borrow().is_ok_and(|fatal| fatal.is_some())
    }

    /// Returns any already-recorded stop or fatal message.
    pub(crate) fn stopped_message(&self) -> Option<String> {
        if let Ok(fatal) = self.fatal.try_borrow()
            && let Some(msg) = fatal.as_ref()
        {
            return Some(msg.clone());
        }
        self.stopped.get().map(str::to_string)
    }

    fn record_fatal(&self, message: String) -> bool {
        let mut slot = self.fatal.write_ref();
        if slot.is_some() {
            return false;
        }
        *slot = Some(message);
        true
    }

    fn take_fatal(&self) -> Option<String> {
        self.fatal.write_ref().take()
    }

    pub(crate) fn taint(&self) {
        self.tainted.set(true);
    }

    fn take_taint(&self) -> bool {
        self.tainted.replace(false)
    }

    pub(crate) fn reset(&self, budget: Option<u64>) {
        self.deadline.set(None);
        *self.cancel.write_ref() = None;
        self.remaining_instructions.set(budget);
        self.stopped.set(None);
        *self.fatal.write_ref() = None;
    }
}

/// Removes what restricted mode must not have and that `Lua::new_with`
/// always loads with the base library.
/// The message of the error when a script of restricted or sandboxed mode
/// gives a table a metatable with a `__gc` field.
pub const FINALIZER_MESSAGE: &str =
    "a __gc metamethod is not permitted in restricted and sandboxed mode";

/// The marker of a state that refuses `__gc` metamethods.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NoFinalizers;

/// Returns an error when `metatable` has a `__gc` field and the state
/// refuses `__gc` metamethods.
pub(crate) fn check_finalizer(lua: &Lua, metatable: &mlua::Table) -> mlua::Result<()> {
    if lua.app_data_ref::<NoFinalizers>().is_some()
        && !matches!(
            crate::push::raw_get_value(metatable, "__gc")?,
            mlua::Value::Nil
        )
    {
        return Err(mlua::Error::runtime(FINALIZER_MESSAGE));
    }
    Ok(())
}

/// Sets the character locale of the process (`LC_CTYPE`) from the
/// environment, one time, before the first state of full mode exists.
/// Pandoc runs Lua in that locale, so the character classes,
/// `string.upper`, `string.lower` and `%q` agree with Pandoc for bytes from
/// 128 (row I-LUA-13). The other categories stay `C`, so the number format
/// of Lua does not change. The Rust code of Weavon does not read the C
/// locale.
fn use_environment_locale() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // A failure keeps the C locale, as a program without the call has.
        let _ = crate::c_os::setlocale(Some(""), "ctype");
    });
}

pub(crate) const PRINT_OUTPUT: &str = "weavon.print_output";

/// One Lua 5.4.8 state.
///
/// The first state of full mode in a process sets the character locale of
/// the whole process (`LC_CTYPE`) from the environment, as Pandoc runs Lua
/// in that locale. A program that embeds the crate gets that change.
/// Restricted mode does not change the locale of the process, because
/// `setlocale` is not safe while other threads of a server run C code.
pub struct LuaRuntime {
    lua: Lua,
    mode: Mode,
    control: Rc<VmControl>,
    /// `true` when the state has the hook that counts instructions and
    /// checks the interrupt.
    hooked: Cell<bool>,
    host_hook: Cell<crate::bridge::HookState>,
    locale: Option<String>,
}

impl Drop for LuaRuntime {
    fn drop(&mut self) {
        crate::bridge::close_finalizers(&self.lua);
        self.restore_locale_if_changed();
    }
}

impl LuaRuntime {
    /// Makes a Lua state with the libraries and the limits of `mode`.
    pub fn new(mode: Mode) -> Result<Self, Error> {
        Self::with_limits(mode, RuntimeLimits::for_mode(mode))
    }

    /// Makes a Lua state with the libraries of `mode` and the given limits.
    pub fn with_limits(mode: Mode, limits: RuntimeLimits) -> Result<Self, Error> {
        let locale = (mode == Mode::Full)
            .then(|| {
                use_environment_locale();
                crate::c_os::setlocale(None, "all")
            })
            .flatten();
        let lua = match mode {
            Mode::Full => full_state(),
            Mode::Restricted | Mode::Sandboxed => {
                let libs = StdLib::COROUTINE
                    | StdLib::TABLE
                    | StdLib::STRING
                    | StdLib::UTF8
                    | StdLib::MATH;
                Lua::new_with(libs, LuaOptions::default()).map_err(|e| to_error(&e))?
            }
        };
        if mode != Mode::Full {
            let set_output: mlua::Function = lua
                .load(crate::chunks::restrict())
                .set_name("=weavon setup")
                .call(PATTERN_LIMIT_MESSAGE)
                .map_err(|e| to_error(&e))?;
            lua.set_named_registry_value(PRINT_OUTPUT, set_output)
                .map_err(|e| to_error(&e))?;
        }
        let file_metatable = if mode == Mode::Sandboxed {
            Some(crate::sandbox::install(&lua).map_err(|e| to_error(&e))?)
        } else {
            None
        };
        if mode != Mode::Full {
            crate::bridge::refuse_finalizers(&lua, FINALIZER_MESSAGE, file_metatable)
                .map_err(|e| to_error(&e))?;
            lua.set_app_data(NoFinalizers);
        }
        let control = Rc::new(VmControl::new());
        let ast_memory = crate::tree::AstMemory::new(limits.max_memory);
        control.set_memory(limits.max_memory, ast_memory.used_rc());
        lua.set_app_data(ast_memory);
        lua.set_app_data(Rc::clone(&control));
        crate::bridge::install_control(&lua, Rc::clone(&control)).map_err(|e| to_error(&e))?;
        lua.set_app_data(limits);
        lua.set_app_data(mode);
        crate::lpeg::install(&lua, mode).map_err(|e| to_error(&e))?;
        if let Some(bytes) = limits.max_memory {
            lua.set_memory_limit(bytes).map_err(|e| to_error(&e))?;
        }
        control.set_max_instructions(limits.max_instructions);
        if limits.max_instructions.is_some() {
            set_instruction_hook(&lua, Rc::clone(&control)).map_err(|e| to_error(&e))?;
        }
        let host_hook = Cell::new(crate::bridge::hook_state(&lua));
        Ok(LuaRuntime {
            lua,
            mode,
            control,
            hooked: Cell::new(limits.max_instructions.is_some()),
            host_hook,
            locale,
        })
    }

    pub(crate) fn restore_locale_if_changed(&self) -> bool {
        let Some(start) = &self.locale else {
            return false;
        };
        if crate::c_os::setlocale(None, "all").as_ref() == Some(start) {
            return false;
        }
        crate::c_os::setlocale(Some(start), "all");
        true
    }

    /// Stops each running script of the state when `deadline` passes or
    /// when `cancel` is cancelled, including inside endless Lua loops and
    /// long C calls (`string.find`, `string.gsub`, `string.rep`, `table.concat`,
    /// `table.sort`, `table.move`, `lpeg`, and `re`). Lua VM instructions are
    /// checked every 1000 instructions and C loops every 1024 iterations. The
    /// error has the message [`DEADLINE_MESSAGE`] or [`CANCELLED_MESSAGE`].
    /// `None` and `None` remove the check.
    ///
    /// After the check stops a script, each next instruction of the state
    /// fails. So do not use the state again after a stop.
    pub fn set_interrupt(
        &self,
        deadline: Option<Instant>,
        cancel: Option<CancelToken>,
    ) -> Result<(), Error> {
        let active = deadline.is_some() || cancel.is_some();
        self.control.set_interrupt(deadline, cancel);
        if !active {
            return Ok(());
        }
        if !self.hooked.get() {
            set_instruction_hook(&self.lua, Rc::clone(&self.control)).map_err(|e| to_error(&e))?;
            self.hooked.set(true);
            self.host_hook.set(crate::bridge::hook_state(&self.lua));
        }
        Ok(())
    }

    /// Returns the mode of the state.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Returns the `mlua` handle of the state.
    pub fn lua(&self) -> &Lua {
        &self.lua
    }

    /// Returns `true` when this state stopped on a limit, deadline, cancel, or fatal error.
    pub(crate) fn is_stopped(&self) -> bool {
        self.control.is_stopped()
    }

    pub(crate) fn take_taint(&self) -> bool {
        self.control.take_taint()
    }

    pub(crate) fn clear_taint(&self) {
        self.control.tainted.set(false);
    }

    pub(crate) fn keeps_host_hook(&self) -> bool {
        crate::bridge::hook_state(&self.lua) == self.host_hook.get()
    }

    pub(crate) fn run_uncounted<T>(&self, setup: impl FnOnce() -> T) -> T {
        let remaining = self.control.remaining_instructions.replace(None);
        let result = setup();
        self.control.set_max_instructions(remaining);
        result
    }

    /// Resets per-run instruction, deadline, cancel, and memory counters for pool reuse.
    pub(crate) fn reset_limits(&self, limits: RuntimeLimits) -> mlua::Result<()> {
        self.control.reset(limits.max_instructions);
        self.lua.set_app_data(limits);
        if let Some(bytes) = limits.max_memory {
            self.lua.set_memory_limit(bytes)?;
        }
        Ok(())
    }

    /// Runs a chunk of Lua text. `name` is the chunk name that Lua shows in
    /// its messages, for example `@filter.lua`.
    /// In restricted and sandboxed mode the chunk must be text: Lua does not check
    /// binary chunks, and a crafted one can read and write memory.
    pub fn run(&self, name: &str, source: &[u8]) -> Result<(), Error> {
        load_code(&self.lua, self.mode, source)
            .set_name(name)
            .exec()
            .map_err(|e| to_error(&e))
    }
}

/// Prepares a chunk of code from outside the crate. Restricted and
/// sandboxed mode accept only text, full mode also a binary chunk, as
/// Pandoc does.
pub(crate) fn load_code<'a>(lua: &'a Lua, mode: Mode, source: &'a [u8]) -> mlua::chunk::Chunk<'a> {
    let chunk = lua.load(source);
    match mode {
        Mode::Full => chunk,
        Mode::Restricted | Mode::Sandboxed => chunk.set_mode(mlua::chunk::ChunkMode::Text),
    }
}

/// Makes the state of full mode.
///
/// This function holds the first `unsafe` call of the crate (ADR 11); the
/// second is in `lpeg.rs` (ADR 19).
#[allow(
    unsafe_code,
    reason = "calls `Lua::unsafe_new_with` to load the libraries `debug` and `package`"
)]
fn full_state() -> Lua {
    // SAFETY: `Lua::unsafe_new_with` is `unsafe` because the libraries
    // `debug` and `package` let Lua code break the invariants of `mlua`:
    // `debug` can change the metatable of a userdata value, and
    // `package.loadlib` loads C code. Pandoc gives each filter these
    // libraries, and `Lua::new_with` refuses them, so no safe call gives
    // the state of Pandoc. The argument for this call has three parts.
    // 1. The Lua code of full mode is a script that the user of the
    //    program names on the command line. It has the access of the
    //    program, as a filter of Pandoc has. With `package.loadlib` it can
    //    already run any C code. A document is data, and no function of
    //    this crate runs text of a document as Lua code.
    // 2. A caller that runs scripts from another source must use
    //    `Mode::Restricted` or `Mode::Sandboxed`, which call the safe
    //    `Lua::new_with`.
    // 3. The call itself has no precondition on its arguments. The values
    //    `StdLib::ALL` and `LuaOptions::default()` are constants.
    unsafe { Lua::unsafe_new_with(StdLib::ALL, LuaOptions::default()) }
}

/// Stops the state when `control` reports an exhausted instruction budget,
/// passed deadline, cancellation, or fatal error.
///
/// Once `control` records a stop, `weavon_is_stopped(L)` causes `luaG_errormsg`,
/// `luaF_close`, `finishpcall`, and `lcorolib.c` to unwind directly to the host
/// without invoking `xpcall` message handlers, `__close` metamethods, or letting
/// `pcall`/`coroutine.resume` swallow the stop. Neither this hook nor
/// `weavon_poll_interrupt` ever calls `lua_sethook` on the running thread.
fn set_instruction_hook(lua: &Lua, control: Rc<VmControl>) -> mlua::Result<()> {
    lua.set_global_hook(
        HookTriggers::new().every_nth_instruction(HOOK_INTERVAL),
        move |_lua, _debug| {
            if let Some(message) = control.tick(u64::from(HOOK_INTERVAL)) {
                return Err(mlua::Error::runtime(message));
            }
            Ok(VmState::Continue)
        },
    )
}

/// Checks whether `lua` has already recorded a terminal stop or fatal error.
pub(crate) fn check_stopped(lua: &Lua) -> crate::peek::Peek<()> {
    if let Some(control) = lua.app_data_ref::<Rc<VmControl>>()
        && let Some(msg) = control.stopped_message()
    {
        return if control.has_fatal() {
            Err(crate::peek::PeekError::fatal(msg))
        } else {
            Err(crate::peek::PeekError::throw(msg))
        };
    }
    Ok(())
}

/// Charges `steps` of host-side work against `VmControl` and checks fatal
/// errors, cancellation, deadline, and instruction budget.
pub(crate) fn charge_host_work(lua: &Lua, steps: u64) -> crate::peek::Peek<()> {
    if let Some(control) = lua.app_data_ref::<Rc<VmControl>>()
        && let Some(msg) = control.tick(steps)
    {
        return if control.has_fatal() {
            Err(crate::peek::PeekError::fatal(msg))
        } else {
            Err(crate::peek::PeekError::throw(msg))
        };
    }
    Ok(())
}

/// Records a fatal error on `lua` so that Lua code cannot catch or continue
/// past a `pcall`, `xpcall`, `<close>`, or coroutine boundary.
pub(crate) fn trigger_fatal(lua: &Lua, message: String) -> crate::peek::PeekError {
    if let Some(control) = lua.app_data_ref::<Rc<VmControl>>() {
        control.record_fatal(message.clone());
    }
    crate::peek::PeekError::fatal(message)
}

/// Takes any fatal error recorded on `lua`.
pub(crate) fn take_fatal(lua: &Lua) -> Option<String> {
    lua.app_data_ref::<Rc<VmControl>>()
        .and_then(|control| control.take_fatal())
}

/// Returns the message of a Lua error as the Lua interpreter gives it,
/// without the prefix that `mlua` adds for the error kind.
pub(crate) fn message(error: &mlua::Error) -> String {
    match error {
        mlua::Error::RuntimeError(text) | mlua::Error::MemoryError(text) => text.clone(),
        mlua::Error::SyntaxError { message, .. } => message.clone(),
        mlua::Error::CallbackError { cause, .. } => message(cause),
        mlua::Error::WithContext { cause, .. } => message(cause),
        other => other.to_string(),
    }
}

/// Converts an `mlua` error to the error of a Lua script.
pub(crate) fn to_error(error: &mlua::Error) -> Error {
    Error::Lua(weavon_ast::Text::from(message(error)))
}

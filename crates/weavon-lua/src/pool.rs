//! Each `mlua::Lua` state is `!Send`, so the pool lives in thread-local
//! storage.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::marker::PhantomData;
use weavon_ast::slicing::CellExt as _;

use mlua::{Function, Table, Value};
use weavon_ast::Pandoc;
use weavon_core::Context;
use weavon_core::shared::sha256;

use crate::filter::{self, FilterEnvironment, Globals, LuaFilter};
use crate::module;
use crate::peek::{Cx, Peek, PeekError};
use crate::runtime::{LuaRuntime, Mode, RuntimeLimits};
use crate::walk::{apply_fully, check_document};

/// Maximum number of cached Lua states retained per worker thread.
const MAX_CACHED_STATES: usize = 16;

/// Registry key holding the compiled filter chunk for a pooled state.
const POOL_CHUNK: &str = "weavon.pool.chunk";

/// Registry key holding the snapshot/reset control function for a pooled state.
const POOL_RESET: &str = "weavon.pool.reset";

/// Pool hit, miss, eviction, and occupancy counts for the current thread.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PoolStats {
    /// Cached states reused across documents.
    pub hits: u64,
    /// Fresh states created because no matching cached state existed.
    pub misses: u64,
    /// States discarded because of an error, limit stop, bad state, or capacity.
    pub evictions: u64,
    /// States currently held in this thread's pool.
    pub cached: usize,
}

/// Cache key identifying a reusable Lua filter state.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PoolKey {
    content_hash: [u8; 32],
    source_len: usize,
    path: String,
    compat_mode: u8,
    limits: RuntimeLimits,
    max_depth: usize,
    sandbox: bool,
    loader_guard: Option<[u8; 32]>,
}

impl PoolKey {
    fn from_run(
        filter: &LuaFilter,
        environment: &FilterEnvironment,
        context: &Context,
        limits: RuntimeLimits,
    ) -> Self {
        let compat_mode = u8::from(context.compat_mode().is_native());
        Self {
            content_hash: sha256(filter.source),
            source_len: filter.source.len(),
            path: filter.path.to_owned(),
            compat_mode,
            limits,
            max_depth: context.limits.max_nesting_depth,
            sandbox: environment.sandbox,
            loader_guard: environment
                .loader_guard
                .as_ref()
                .map(crate::guard::LoaderGuard::identity),
        }
    }
}

struct PooledState {
    key: PoolKey,
    runtime: LuaRuntime,
}

#[derive(Default)]
struct ThreadPool {
    active_depth: usize,
    entries: VecDeque<PooledState>,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl ThreadPool {
    fn take(&mut self, key: &PoolKey) -> Option<PooledState> {
        let pos = self.entries.iter().position(|entry| &entry.key == key)?;
        self.hits += 1;
        self.entries.remove(pos)
    }

    fn put(&mut self, state: PooledState) {
        if self.active_depth == 0 {
            return;
        }
        if self.entries.len() >= MAX_CACHED_STATES {
            self.entries.pop_front();
            self.evictions += 1;
        }
        self.entries.push_back(state);
    }

    fn record_miss(&mut self) {
        self.misses += 1;
    }

    fn record_eviction(&mut self) {
        self.evictions += 1;
    }

    fn stats(&self) -> PoolStats {
        PoolStats {
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
            cached: self.entries.len(),
        }
    }
}

thread_local! {
    static POOL: RefCell<ThreadPool> = RefCell::new(ThreadPool::default());
}

/// Scope guard that enables Lua VM pooling on the current thread until dropped.
///
/// The guard is `!Send` so it stays tied to the thread that created it. Guards
/// may be nested; cached states are cleared when the outermost guard drops.
pub struct ThreadPoolGuard {
    _not_send: PhantomData<*const ()>,
}

impl Drop for ThreadPoolGuard {
    fn drop(&mut self) {
        POOL.with(|pool| {
            let mut pool = pool.write_ref();
            pool.active_depth = pool.active_depth.saturating_sub(1);
            if pool.active_depth == 0 {
                pool.entries.clear();
            }
        });
    }
}

/// Enables the thread-local Lua state pool on the current thread.
pub fn enable_thread_pool() -> ThreadPoolGuard {
    POOL.with(|pool| {
        pool.write_ref().active_depth += 1;
    });
    ThreadPoolGuard {
        _not_send: PhantomData,
    }
}

/// Returns `true` when the current thread has an active Lua state pool.
pub(crate) fn is_enabled() -> bool {
    POOL.with(|pool| pool.read_ref().active_depth > 0)
}

/// Returns pool statistics for the current thread.
pub fn pool_stats() -> PoolStats {
    POOL.with(|pool| pool.borrow().stats())
}

/// Resets the current thread's pool hit/miss/eviction counters.
pub fn reset_pool_stats() {
    POOL.with(|pool| {
        let mut pool = pool.borrow_mut();
        pool.hits = 0;
        pool.misses = 0;
        pool.evictions = 0;
    });
}

/// Applies `filter` to `doc` using the current thread's Lua state pool.
pub(crate) fn apply_pooled(
    doc: &mut Pandoc,
    filter: &LuaFilter,
    environment: &FilterEnvironment,
    globals: Globals,
    context: &mut Context,
) -> Peek<()> {
    let runtime_limits = filter::effective_limits(environment, &context.limits);
    let key = PoolKey::from_run(filter, environment, context, runtime_limits);

    let (state, reused) = match POOL.with(|pool| pool.write_ref().take(&key)) {
        Some(state) => (state, true),
        None => {
            POOL.with(|pool| pool.write_ref().record_miss());
            let state = create_pooled_state(key, filter, environment, globals, context)?;
            (state, false)
        }
    };

    if reused {
        filter::set_globals(
            state.runtime.lua(),
            globals,
            environment,
            state.key.max_depth,
        )?;
    }

    let run_result = filter::in_scope(&state.runtime, environment, context, |cx| {
        check_document(cx, doc)?;
        filter::run_init(cx, environment)?;
        let mut sdoc = crate::tree::SPandoc::from_ast(cx.lua, doc)?;
        let chunk: Function = cx.lua.named_registry_value(POOL_CHUNK)?;
        let filters = filter::run_chunk(cx, chunk, cx.lua.globals())?;
        for item in filters {
            apply_fully(cx, &item, &mut sdoc)?;
        }
        *doc = sdoc.to_ast();
        Ok(())
    });

    if run_result.is_ok() && reset_pooled_state(&state) {
        POOL.with(|pool| pool.write_ref().put(state));
    } else {
        POOL.with(|pool| pool.write_ref().record_eviction());
    }

    run_result
}

/// Builds a fresh [`PooledState`], installs the `pandoc` module, pre-compiles
/// the filter chunk, and snapshots all baseline state for clean resets.
fn create_pooled_state(
    key: PoolKey,
    filter: &LuaFilter,
    environment: &FilterEnvironment,
    globals: Globals,
    context: &mut Context,
) -> Peek<PooledState> {
    let runtime = LuaRuntime::with_limits(Mode::Full, key.limits)
        .map_err(|error| PeekError::throw(error.to_string()))?;
    let lua = runtime.lua();
    runtime.run_uncounted(|| {
        module::install(lua, key.max_depth)?;
        filter::install_guard(lua, environment)?;
        filter::set_globals(lua, globals, environment, key.max_depth)?;

        let mut samples = crate::object::sample_objects(lua)?;
        let g = lua.globals();
        if let Ok(ro) = g.raw_get::<Value>("PANDOC_READER_OPTIONS")
            && !matches!(ro, Value::Nil)
        {
            samples.push(ro);
        }
        if let Ok(wo) = g.raw_get::<Value>("PANDOC_WRITER_OPTIONS")
            && !matches!(wo, Value::Nil)
        {
            samples.push(wo);
        }
        let sample_table = lua.create_sequence_from(samples)?;

        let cx = Cx {
            lua,
            max_depth: key.max_depth,
        };
        let chunk = filter::load_chunk(&cx, filter.path, filter.source, Mode::Full)?;
        lua.set_named_registry_value(POOL_CHUNK, chunk)?;

        filter::in_scope(&runtime, environment, context, |cx| {
            let native: Table = cx.lua.named_registry_value(module::NATIVE)?;
            let tracked_files = crate::bridge::track_files(cx.lua)?;
            let reset_fn: Function = cx
                .lua
                .load(crate::chunks::pool_control())
                .set_name("=[weavon pool]")
                .call((native, sample_table, tracked_files))?;
            cx.lua.set_named_registry_value(POOL_RESET, reset_fn)?;
            Ok(())
        })
    })?;

    runtime.reset_limits(key.limits)?;
    runtime.clear_taint();
    Ok(PooledState { key, runtime })
}

/// Resets `state` after a successful document run. Returns `true` if the state
/// is completely clean and safe to return to the pool, or `false` if it must
/// be evicted.
fn reset_pooled_state(state: &PooledState) -> bool {
    if state.runtime.is_stopped() {
        return false;
    }
    let tainted = state.runtime.take_taint() || !state.runtime.keeps_host_hook();
    let lua = state.runtime.lua();
    // Run the internal reset without letting reset instructions trip the user budget.
    if state
        .runtime
        .reset_limits(RuntimeLimits {
            max_instructions: None,
            max_memory: state.key.limits.max_memory,
        })
        .is_err()
    {
        return false;
    }
    let healthy = match lua.named_registry_value::<Function>(POOL_RESET) {
        Ok(reset_fn) => matches!(reset_fn.call::<Value>(tainted), Ok(Value::Boolean(true))),
        Err(_) => false,
    };
    state.runtime.clear_taint();
    if tainted || !healthy {
        return false;
    }
    if module::reset_runtime_state(lua).is_err() {
        return false;
    }
    if lua.gc_collect().is_err() {
        return false;
    }
    if state.runtime.restore_locale_if_changed() {
        return false;
    }
    if state.runtime.reset_limits(state.key.limits).is_err() {
        return false;
    }
    !state.runtime.is_stopped()
}

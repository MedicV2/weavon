//! The instance and the interpreter.

use std::time::Instant;
use weavon_ast::slicing::CopyExt as _;

use weavon_core::{CancelToken, Context};

use crate::decode::{ConstExpr, FuncType, Mode, Module, Res, memory_op};
use crate::plugin::PluginIo;
use crate::validate::{Code, Op};
use crate::wasi::{HostFn, Wasi};
use crate::{Poller, WasmError, WasmFilterLimits};

mod numeric;

pub(crate) const PAGE: u64 = 65_536;
/// The number of fuel units between two checks of the cancel token and the
/// deadline.
const POLL: u64 = crate::POLL;
/// The largest number of bytes that a segment initialization or a
/// `memory.grow` copies or fills between two checks of the cancel token
/// and the deadline.
const CHUNK: usize = 1 << 20;

#[cold]
#[inline(never)]
pub(crate) fn trap(message: &str) -> WasmError {
    WasmError::Trap(message.into())
}

#[cold]
#[inline(never)]
fn out_of_bounds() -> WasmError {
    trap("out of bounds memory access")
}

/// The bytes `at..at + len` of a linear memory.
pub(crate) fn slice(memory: &[u8], at: u64, len: u64) -> Res<&[u8]> {
    let range = usize::try_from(at)
        .ok()
        .zip(usize::try_from(at.saturating_add(len)).ok());
    match range.and_then(|(start, end)| memory.get(start..end)) {
        Some(bytes) => Ok(bytes),
        None => Err(out_of_bounds()),
    }
}

pub(crate) fn slice_mut(memory: &mut [u8], at: u64, len: u64) -> Res<&mut [u8]> {
    let range = usize::try_from(at)
        .ok()
        .zip(usize::try_from(at.saturating_add(len)).ok());
    match range.and_then(|(start, end)| memory.get_mut(start..end)) {
        Some(bytes) => Ok(bytes),
        None => Err(out_of_bounds()),
    }
}

/// Checks that `at..at + len` is inside a sequence of `size` items.
fn check_range(at: u32, len: u32, size: usize) -> Option<(usize, usize)> {
    let end = u64::from(at) + u64::from(len);
    (end <= size as u64).then_some((at as usize, end as usize))
}

#[derive(Clone, Copy)]
struct Frame {
    code: u32,
    pc: u32,
    base: u32,
    sp0: u32,
}

pub(crate) struct Instance<'m> {
    module: &'m Module<'m>,
    codes: &'m [Code],
    hosts: Vec<HostFn>,
    pub(crate) memory: Vec<u8>,
    max_pages: u64,
    pub(crate) memory_limit_hit: bool,
    pub(crate) fuel_exhausted: bool,
    globals: Vec<u64>,
    tables: Vec<Vec<u64>>,
    /// The number of elements of all tables together.
    table_elements: u64,
    datas: Vec<&'m [u8]>,
    elems: Vec<Vec<u64>>,
    stack: Vec<u64>,
    pub(crate) fuel: u64,
    next_poll: u64,
    pub(crate) limits: WasmFilterLimits,
    cancel: Option<CancelToken>,
    deadline: Option<Instant>,
    pub(crate) wasi: Wasi<'m>,
    pub(crate) plugin: Option<PluginIo<'m>>,
}

impl<'m> Instance<'m> {
    /// Links the imports and allocates the memory, the globals and the
    /// tables. Each size is checked against the limits before allocation.
    pub(crate) fn new(
        module: &'m Module<'m>,
        codes: &'m [Code],
        limits: &WasmFilterLimits,
        wasi: Wasi<'m>,
        context: &Context,
    ) -> Res<Self> {
        let mut instance = Instance::instantiate(module, codes, limits, wasi, None)?;
        instance.cancel = context.cancel_token().cloned();
        instance.deadline = context.deadline();
        Ok(instance)
    }

    pub(crate) fn with_plugin(
        module: &'m Module<'m>,
        codes: &'m [Code],
        limits: &WasmFilterLimits,
        io: PluginIo<'m>,
        poller: Poller,
    ) -> Res<Self> {
        let wasi = Wasi::new(&[], &[], &[], 0);
        let mut instance = Instance::instantiate(module, codes, limits, wasi, Some(io))?;
        instance.cancel = poller.cancel;
        instance.deadline = poller.deadline;
        Ok(instance)
    }

    fn instantiate(
        module: &'m Module<'m>,
        codes: &'m [Code],
        limits: &WasmFilterLimits,
        wasi: Wasi<'m>,
        plugin: Option<PluginIo<'m>>,
    ) -> Res<Self> {
        let link: fn(&str, &str, &FuncType) -> Res<HostFn> = if plugin.is_some() {
            crate::plugin::link
        } else {
            crate::wasi::link
        };
        let mut hosts = Vec::with_capacity(module.imports.len());
        for (index, import) in module.imports.iter().enumerate() {
            let ty = module.func_type(index as u32);
            hosts.push(link(import.module, import.name, ty)?);
        }
        let (memory, max_pages) = match &module.memory {
            Some(memory) => {
                let Some(bytes) = u64::from(memory.min)
                    .checked_mul(PAGE)
                    .filter(|&bytes| bytes <= limits.max_memory_bytes)
                    .and_then(|bytes| usize::try_from(bytes).ok())
                else {
                    return Err(crate::limit_error(
                        "the initial memory size in bytes",
                        limits.max_memory_bytes,
                    ));
                };
                (vec![0u8; bytes], memory.max.map_or(PAGE, u64::from))
            }
            None => (Vec::new(), 0),
        };
        // One budget covers all tables; the check comes before allocation.
        let table_elements: u64 = module.tables.iter().map(|t| u64::from(t.min)).sum();
        if table_elements > u64::from(limits.max_table_elements) {
            return Err(crate::limit_error(
                "the initial number of elements of all tables",
                u64::from(limits.max_table_elements),
            ));
        }
        let tables = module
            .tables
            .iter()
            .map(|table| vec![0u64; table.min as usize])
            .collect();
        let mut instance = Instance {
            module,
            codes,
            hosts,
            memory,
            max_pages,
            memory_limit_hit: false,
            fuel_exhausted: false,
            globals: Vec::with_capacity(module.globals.len()),
            tables,
            table_elements,
            datas: module.datas.iter().map(|data| data.bytes).collect(),
            elems: Vec::with_capacity(module.elems.len()),
            stack: Vec::with_capacity(limits.max_value_stack.min(65_536) as usize),
            fuel: limits.max_fuel,
            next_poll: limits.max_fuel.saturating_sub(POLL),
            limits: *limits,
            cancel: None,
            deadline: None,
            wasi,
            plugin,
        };
        for global in &module.globals {
            let value = instance.eval(global.init);
            instance.globals.push(value);
        }
        for elem in &module.elems {
            let items = elem.items.iter().map(|&item| instance.eval(item)).collect();
            instance.elems.push(items);
        }
        Ok(instance)
    }

    fn eval(&self, expr: ConstExpr) -> u64 {
        match expr {
            ConstExpr::Value(value) => value,
            ConstExpr::Global(index) => self.globals.get(index as usize).copied().unwrap_or(0),
            ConstExpr::RefFunc(func) => u64::from(func) + 1,
        }
    }

    /// Copies the active segments into the tables and the memory, and runs
    /// the start function.
    pub(crate) fn initialize(&mut self) -> Res<()> {
        let module = self.module;
        for (index, elem) in module.elems.iter().enumerate() {
            if let Mode::Active {
                index: table,
                offset,
            } = elem.mode
            {
                let offset = self.eval(offset) as u32;
                let len = elem.items.len() as u32;
                self.table_init(index as u32, table, offset, 0, len)?;
            }
            if !matches!(elem.mode, Mode::Passive)
                && let Some(items) = self.elems.get_mut(index)
            {
                items.clear();
            }
        }
        for (index, data) in module.datas.iter().enumerate() {
            if let Mode::Active { offset, .. } = data.mode {
                let offset = self.eval(offset) as u32;
                self.memory_init(index as u32, offset, 0, data.bytes.len() as u32)?;
                if let Some(bytes) = self.datas.get_mut(index) {
                    *bytes = &[];
                }
            }
        }
        if let Some(start) = module.start {
            self.invoke(start, &[])?;
        }
        Ok(())
    }

    /// Calls a function with arguments and returns its results.
    pub(crate) fn invoke(&mut self, func: u32, args: &[u64]) -> Res<Vec<u64>> {
        self.stack.clear();
        self.stack.extend_from_slice(args);
        self.run(func)?;
        let results = self.module.func_type(func).results.len();
        let start = self.stack.len().saturating_sub(results);
        Ok(self.stack.split_off(start))
    }

    pub(crate) fn pop(&mut self) -> u64 {
        self.stack.pop().unwrap_or(0)
    }

    pub(crate) fn pop32(&mut self) -> u32 {
        self.pop() as u32
    }

    pub(crate) fn push(&mut self, value: u64) {
        self.stack.push(value);
    }

    fn push_bool(&mut self, value: bool) {
        self.stack.push(u64::from(value));
    }

    fn out_of_fuel<T>(&mut self) -> Res<T> {
        self.fuel_exhausted = true;
        Err(crate::limit_error(
            "the fuel use (instructions)",
            self.limits.max_fuel,
        ))
    }

    fn poll(&mut self) -> Res<()> {
        self.next_poll = self.fuel.saturating_sub(POLL);
        if self.cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
            return Err(WasmError::Interrupted(weavon_core::Error::Cancelled));
        }
        Context::check_deadline_at(self.deadline).map_err(WasmError::Interrupted)
    }

    /// Uses `units` of fuel.
    pub(crate) fn charge(&mut self, units: u64) -> Res<()> {
        if self.fuel < units {
            self.fuel = 0;
            return self.out_of_fuel();
        }
        self.fuel -= units;
        if self.fuel < self.next_poll {
            self.poll()?;
        }
        Ok(())
    }

    fn code(&self, index: u32) -> Res<&'m Code> {
        let codes: &'m [Code] = self.codes;
        match codes.get(index as usize) {
            Some(code) => Ok(code),
            None => Err(trap("unknown function")),
        }
    }

    /// Makes the frame of a defined function whose arguments are on the
    /// stack. The check of the value stack limit covers the deepest operand
    /// stack of the function, so later pushes need no check.
    fn frame(&mut self, index: u32) -> Res<Frame> {
        let code = self.code(index)?;
        let Some(base) = self.stack.len().checked_sub(code.params as usize) else {
            return Err(trap("operand stack underflow"));
        };
        let sp0 = base + code.locals as usize;
        if sp0 + code.max_height as usize > self.limits.max_value_stack as usize {
            return Err(crate::limit_error(
                "the value stack size",
                u64::from(self.limits.max_value_stack),
            ));
        }
        self.stack.resize(sp0, 0);
        Ok(Frame {
            code: index,
            pc: 0,
            base: base as u32,
            sp0: sp0 as u32,
        })
    }

    /// Keeps the top `keep` values and moves them down to `dst`.
    fn unwind(&mut self, dst: usize, keep: usize) -> Res<()> {
        let len = self.stack.len();
        let Some(src) = len.checked_sub(keep) else {
            return Err(trap("operand stack underflow"));
        };
        if dst > src {
            return Err(trap("operand stack underflow"));
        }
        if dst < src {
            self.stack.copy_within(src..len, dst);
            self.stack.truncate(dst + keep);
        }
        Ok(())
    }

    fn branch(&mut self, code: &Code, index: u32, frame: &mut Frame) -> Res<()> {
        let Some(branch) = code.branches.get(index as usize).copied() else {
            return Err(trap("unknown branch"));
        };
        self.unwind(
            frame.sp0 as usize + branch.height as usize,
            branch.keep as usize,
        )?;
        frame.pc = branch.pc;
        Ok(())
    }

    /// Starts a call of `func`. Returns the code of a defined function; a
    /// host function runs at once.
    fn enter(
        &mut self,
        func: u32,
        frames: &mut Vec<Frame>,
        frame: &mut Frame,
    ) -> Res<Option<&'m Code>> {
        let imports = self.hosts.len() as u32;
        if func < imports {
            self.host(func)?;
            return Ok(None);
        }
        if frames.len() + 1 >= self.limits.max_call_depth as usize {
            return Err(crate::limit_error(
                "the call depth",
                u64::from(self.limits.max_call_depth),
            ));
        }
        frames.push(*frame);
        *frame = self.frame(func - imports)?;
        self.code(frame.code).map(Some)
    }

    fn host(&mut self, index: u32) -> Res<()> {
        match self.hosts.get(index as usize).copied() {
            Some(host) => self.call_host(host),
            None => Err(trap("unknown function")),
        }
    }

    fn indirect(&mut self, ty: u32, table: u32) -> Res<u32> {
        let index = self.pop32();
        let Some(&value) = self
            .tables
            .get(table as usize)
            .and_then(|table| table.get(index as usize))
        else {
            return Err(trap("undefined element"));
        };
        if value == 0 {
            return Err(trap("uninitialized element"));
        }
        let func = (value - 1) as u32;
        let expected = self.module.types.get(ty as usize);
        if expected != Some(self.module.func_type(func)) {
            return Err(trap("indirect call type mismatch"));
        }
        Ok(func)
    }

    fn run(&mut self, entry: u32) -> Res<()> {
        let imports = self.hosts.len() as u32;
        if entry < imports {
            return self.host(entry);
        }
        let mut frames: Vec<Frame> = Vec::new();
        let mut frame = self.frame(entry - imports)?;
        let mut code = self.code(frame.code)?;
        loop {
            let Some(&op) = code.ops.get(frame.pc as usize) else {
                return Err(trap("invalid program counter"));
            };
            frame.pc += 1;
            if self.fuel == 0 {
                return self.out_of_fuel();
            }
            self.fuel -= 1;
            if self.fuel < self.next_poll {
                self.poll()?;
            }
            match op {
                Op::Unreachable => return Err(trap("unreachable")),
                Op::Jump(pc) => frame.pc = pc,
                Op::JumpIfZero(pc) => {
                    if self.pop32() == 0 {
                        frame.pc = pc;
                    }
                }
                Op::Br(index) => self.branch(code, index, &mut frame)?,
                Op::BrIf(index) => {
                    if self.pop32() != 0 {
                        self.branch(code, index, &mut frame)?;
                    }
                }
                Op::BrTable(start, count) => {
                    let selected = self.pop32().min(count.saturating_sub(1));
                    self.branch(code, start + selected, &mut frame)?;
                }
                Op::Return => {
                    self.unwind(frame.base as usize, code.results as usize)?;
                    match frames.pop() {
                        Some(caller) => {
                            frame = caller;
                            code = self.code(frame.code)?;
                        }
                        None => return Ok(()),
                    }
                }
                Op::Call(func) => {
                    if let Some(callee) = self.enter(func, &mut frames, &mut frame)? {
                        code = callee;
                    }
                }
                Op::CallIndirect(ty, table) => {
                    let func = self.indirect(ty, table)?;
                    if let Some(callee) = self.enter(func, &mut frames, &mut frame)? {
                        code = callee;
                    }
                }
                Op::Drop => {
                    self.pop();
                }
                Op::Select => {
                    let condition = self.pop32();
                    let b = self.pop();
                    let a = self.pop();
                    self.push(if condition != 0 { a } else { b });
                }
                Op::LocalGet(index) => {
                    let value = self.stack.get(frame.base as usize + index as usize);
                    let value = value.copied().unwrap_or(0);
                    self.push(value);
                }
                Op::LocalSet(index) | Op::LocalTee(index) => {
                    let value = self.pop();
                    if let Some(slot) = self.stack.get_mut(frame.base as usize + index as usize) {
                        *slot = value;
                    }
                    if matches!(op, Op::LocalTee(_)) {
                        self.push(value);
                    }
                }
                Op::GlobalGet(index) => {
                    let value = self.globals.get(index as usize).copied().unwrap_or(0);
                    self.push(value);
                }
                Op::GlobalSet(index) => {
                    let value = self.pop();
                    if let Some(slot) = self.globals.get_mut(index as usize) {
                        *slot = value;
                    }
                }
                Op::Load(op, offset) => self.load(op, offset)?,
                Op::Store(op, offset) => self.store(op, offset)?,
                Op::MemorySize => {
                    let pages = self.memory.len() as u64 / PAGE;
                    self.push(pages);
                }
                Op::MemoryGrow => {
                    let delta = self.pop32();
                    let result = self.memory_grow(delta)?;
                    self.push(u64::from(result));
                }
                Op::Const(value) => self.push(value),
                Op::Num(op) => self.numeric(op)?,
                Op::TruncSat(sub) => self.trunc_sat(sub),
                _ => self.bulk(op)?,
            }
        }
    }

    /// Grows the memory by `delta` pages. Gives the old size in pages, or
    /// -1 when the new size is above the module maximum or the limit. The
    /// check comes before the allocation. The zero fill uses one fuel unit
    /// for each 64 bytes, in chunks of [`CHUNK`] bytes.
    fn memory_grow(&mut self, delta: u32) -> Res<u32> {
        let old = self.memory.len() as u64 / PAGE;
        let new = old + u64::from(delta);
        if self.module.memory.is_none() || new > self.max_pages {
            return Ok(u32::MAX);
        }
        let Some(bytes) = new
            .checked_mul(PAGE)
            .filter(|&bytes| bytes <= self.limits.max_memory_bytes)
            .and_then(|bytes| usize::try_from(bytes).ok())
        else {
            self.memory_limit_hit = true;
            return Ok(u32::MAX);
        };
        let added = bytes - self.memory.len();
        self.charge(added as u64 >> 6)?;
        if self.memory.try_reserve_exact(added).is_err() {
            self.memory_limit_hit = true;
            return Ok(u32::MAX);
        }
        while self.memory.len() < bytes {
            let step = CHUNK.min(bytes - self.memory.len());
            self.memory.resize(self.memory.len() + step, 0);
            if self.memory.len() < bytes {
                self.poll()?;
            }
        }
        self.memory_limit_hit = false;
        Ok(old as u32)
    }

    fn load(&mut self, op: u8, offset: u32) -> Res<()> {
        let width = 1u64 << memory_op(op).1;
        let at = u64::from(self.pop32()) + u64::from(offset);
        let mut raw = [0u8; 8];
        for (to, from) in raw.iter_mut().zip(slice(&self.memory, at, width)?) {
            *to = *from;
        }
        let v = u64::from_le_bytes(raw);
        self.push(match op {
            0x2C => u64::from(v as i8 as i32 as u32),
            0x2E => u64::from(v as i16 as i32 as u32),
            0x30 => v as i8 as i64 as u64,
            0x32 => v as i16 as i64 as u64,
            0x34 => v as i32 as i64 as u64,
            _ => v,
        });
        Ok(())
    }

    fn store(&mut self, op: u8, offset: u32) -> Res<()> {
        let width = 1u64 << memory_op(op).1;
        let value = self.pop();
        let at = u64::from(self.pop32()) + u64::from(offset);
        let target = slice_mut(&mut self.memory, at, width)?;
        for (to, from) in target.iter_mut().zip(value.to_le_bytes()) {
            *to = from;
        }
        Ok(())
    }

    /// Copies `len` bytes of a data segment into the memory. The copy uses
    /// one fuel unit for each 64 bytes, in chunks of [`CHUNK`] bytes.
    fn memory_init(&mut self, data: u32, dst: u32, src: u32, len: u32) -> Res<()> {
        let bytes: &'m [u8] = self.datas.get(data as usize).copied().unwrap_or_default();
        let (Some((s, _)), Some((d, _))) = (
            check_range(src, len, bytes.len()),
            check_range(dst, len, self.memory.len()),
        ) else {
            return Err(out_of_bounds());
        };
        self.charge(u64::from(len) >> 6)?;
        let len = len as usize;
        let mut done = 0;
        while done < len {
            let step = CHUNK.min(len - done);
            let (from, to) = (s + done..s + done + step, d + done..d + done + step);
            if let (Some(to), Some(from)) = (self.memory.get_mut(to), bytes.get(from)) {
                to.copy_all(from);
            }
            done += step;
            if done < len {
                self.poll()?;
            }
        }
        Ok(())
    }

    /// Copies `len` elements of an element segment into a table. The copy
    /// uses one fuel unit for each 16 elements.
    fn table_init(&mut self, elem: u32, table: u32, dst: u32, src: u32, len: u32) -> Res<()> {
        self.charge(u64::from(len) >> 4)?;
        let items = self.elems.get(elem as usize).map_or(&[][..], Vec::as_slice);
        let Some(target) = self.tables.get_mut(table as usize) else {
            return Err(trap("unknown table"));
        };
        match (
            check_range(src, len, items.len()),
            check_range(dst, len, target.len()),
        ) {
            (Some((s, se)), Some((d, de))) => {
                if let (Some(to), Some(from)) = (target.get_mut(d..de), items.get(s..se)) {
                    to.copy_all(from);
                }
                Ok(())
            }
            _ => Err(trap("out of bounds table access")),
        }
    }

    fn bulk(&mut self, op: Op) -> Res<()> {
        match op {
            Op::MemoryInit(data) => {
                let [dst, src, len] = self.pop3();
                self.memory_init(data, dst, src, len)?;
            }
            Op::DataDrop(data) => {
                if let Some(bytes) = self.datas.get_mut(data as usize) {
                    *bytes = &[];
                }
            }
            Op::MemoryCopy => {
                let [dst, src, len] = self.pop3();
                self.charge(u64::from(len) >> 6)?;
                let size = self.memory.len();
                match (check_range(src, len, size), check_range(dst, len, size)) {
                    (Some((s, se)), Some((d, _))) => self.memory.copy_within(s..se, d),
                    _ => return Err(out_of_bounds()),
                }
            }
            Op::MemoryFill => {
                let [dst, value, len] = self.pop3();
                self.charge(u64::from(len) >> 6)?;
                match check_range(dst, len, self.memory.len()) {
                    Some((d, de)) => {
                        if let Some(bytes) = self.memory.get_mut(d..de) {
                            bytes.fill(value as u8);
                        }
                    }
                    None => return Err(out_of_bounds()),
                }
            }
            Op::TableGet(table) => {
                let index = self.pop32();
                let value = self.table_mut(table)?.get(index as usize).copied();
                match value {
                    Some(value) => self.push(value),
                    None => return Err(trap("out of bounds table access")),
                }
            }
            Op::TableSet(table) => {
                let value = self.pop();
                let index = self.pop32();
                match self.table_mut(table)?.get_mut(index as usize) {
                    Some(slot) => *slot = value,
                    None => return Err(trap("out of bounds table access")),
                }
            }
            Op::TableInit(elem, table) => {
                let [dst, src, len] = self.pop3();
                self.table_init(elem, table, dst, src, len)?;
            }
            Op::ElemDrop(elem) => {
                if let Some(items) = self.elems.get_mut(elem as usize) {
                    items.clear();
                }
            }
            Op::TableCopy(dst_table, src_table) => {
                let [dst, src, len] = self.pop3();
                self.charge(u64::from(len) >> 4)?;
                let items = self.table_mut(src_table)?;
                let Some((s, se)) = check_range(src, len, items.len()) else {
                    return Err(trap("out of bounds table access"));
                };
                let copied: Vec<u64> = items.get(s..se).unwrap_or_default().to_vec();
                let target = self.table_mut(dst_table)?;
                match check_range(dst, len, target.len()) {
                    Some((d, de)) => {
                        if let Some(to) = target.get_mut(d..de) {
                            to.copy_all(&copied);
                        }
                    }
                    None => return Err(trap("out of bounds table access")),
                }
            }
            Op::TableGrow(table) => {
                let delta = self.pop32();
                let value = self.pop();
                let declared = self
                    .module
                    .tables
                    .get(table as usize)
                    .and_then(|table| table.max)
                    .unwrap_or(u32::MAX);
                self.charge(u64::from(delta) >> 4)?;
                // The limit covers all tables together.
                let total = self.table_elements + u64::from(delta);
                let within = total <= u64::from(self.limits.max_table_elements);
                let items = self.table_mut(table)?;
                let old = items.len() as u64;
                let new = old + u64::from(delta);
                let result = if !within || new > u64::from(declared) {
                    u32::MAX
                } else {
                    items.resize(new as usize, value);
                    self.table_elements = total;
                    old as u32
                };
                self.push(u64::from(result));
            }
            Op::TableSize(table) => {
                let size = self.table_mut(table)?.len() as u64;
                self.push(size);
            }
            Op::TableFill(table) => {
                let len = self.pop32();
                let value = self.pop();
                let dst = self.pop32();
                self.charge(u64::from(len) >> 4)?;
                let items = self.table_mut(table)?;
                match check_range(dst, len, items.len()) {
                    Some((d, de)) => {
                        if let Some(slots) = items.get_mut(d..de) {
                            slots.fill(value);
                        }
                    }
                    None => return Err(trap("out of bounds table access")),
                }
            }
            _ => return Err(trap("unknown operation")),
        }
        Ok(())
    }

    fn table_mut(&mut self, table: u32) -> Res<&mut Vec<u64>> {
        match self.tables.get_mut(table as usize) {
            Some(items) => Ok(items),
            None => Err(trap("unknown table")),
        }
    }

    /// Pops three `i32` operands and gives them in push order.
    fn pop3(&mut self) -> [u32; 3] {
        let c = self.pop32();
        let b = self.pop32();
        let a = self.pop32();
        [a, b, c]
    }
}

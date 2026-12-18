//! Scoped access to the conversion context for Lua functions.

use std::cell::RefCell;

use mlua::Value;
use weavon_core::{Context, NativeHost};

use crate::construct::Call;
use crate::convert::without_system_access;
use crate::filter::{BUSY, FilterEnvironment};
use crate::peek::{Cx, Peek, PeekError};
use crate::runtime::Mode;

pub(crate) struct Host<'a, 'context> {
    pub(crate) cx: &'a Cx<'a>,
    pub(crate) environment: &'a FilterEnvironment,
    context: &'a RefCell<&'context mut Context>,
}

impl<'a, 'context> Host<'a, 'context> {
    pub(crate) fn new(
        cx: &'a Cx<'a>,
        environment: &'a FilterEnvironment,
        context: &'a RefCell<&'context mut Context>,
    ) -> Self {
        Self {
            cx,
            environment,
            context,
        }
    }

    #[inline(never)]
    fn context_dyn(&self, step: &mut dyn FnMut(&mut Context) -> Peek<()>) -> Peek<()> {
        let mut context = self
            .context
            .try_borrow_mut()
            .map_err(|_| PeekError::throw(BUSY.into()))?;
        step(&mut context)
    }

    #[cold]
    #[inline(never)]
    fn step_missing() -> PeekError {
        PeekError::throw("internal error: host step did not run".into())
    }

    /// Borrows the context for a step that does not call Lua code.
    pub(crate) fn context<T>(&self, step: impl FnOnce(&mut Context) -> Peek<T>) -> Peek<T> {
        let mut step = Some(step);
        let mut out = None;
        self.context_dyn(&mut |context| {
            if let Some(step) = step.take() {
                out = Some(step(context)?);
            }
            Ok(())
        })?;
        out.ok_or_else(Self::step_missing)
    }

    #[inline(never)]
    fn system_dyn(&self, step: &mut dyn FnMut(&mut Context) -> Peek<()>) -> Peek<()> {
        self.context_dyn(&mut |context| {
            let mode = self.environment.mode;
            let saved = (mode == Mode::Full && self.environment.sandbox)
                .then(|| context.replace_host(Box::new(NativeHost)));
            let result = without_system_access(mode, context, |context| step(context));
            if let Some(saved) = saved {
                context.replace_host(saved);
            }
            result
        })
    }

    /// Runs a step with the system access for the current Lua mode.
    pub(crate) fn system<T>(&self, step: impl FnOnce(&mut Context) -> Peek<T>) -> Peek<T> {
        let mut step = Some(step);
        let mut out = None;
        self.system_dyn(&mut |context| {
            if let Some(step) = step.take() {
                out = Some(step(context)?);
            }
            Ok(())
        })?;
        out.ok_or_else(Self::step_missing)
    }

    /// Returns an error if an operation requires full mode.
    #[inline(never)]
    pub(crate) fn require_full(&self, name: &str) -> Peek<()> {
        if self.environment.mode == Mode::Full {
            Ok(())
        } else {
            Err(PeekError::throw(weavon_ast::join_text!(
                name,
                " needs the system functions of full mode"
            )))
        }
    }
}

pub(crate) fn call(host: &Host, module: &str, call: &Call) -> Peek<Vec<Value>> {
    weavon_ast::match_name! { module,
        "mediabag" => crate::mediabag::call(host, call),
        "log" => crate::log::call(host, call),
        "zip" => crate::zip::call(host, call),
        "filters" => crate::run_filter::call(host, call),
        "state" => crate::state::call(host, call),
        "template" => host
            .system(|context| crate::template::file(call, context))
            .map(|value| vec![value]),
        "references" => crate::references::call(host, call),
        other => Err(PeekError::throw(weavon_ast::join_text!(
            "internal error: unknown host module ",
            other
        ))),
    }
}

#[cold]
#[inline(never)]
pub(crate) fn missing(module: &str, name: &str) -> PeekError {
    PeekError::throw(weavon_ast::join_text!(
        module,
        ".",
        name,
        " is not implemented in Weavon"
    ))
}

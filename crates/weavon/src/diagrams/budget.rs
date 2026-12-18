use std::cell::Cell;
use std::time::Instant;

use weavon_core::{CancelToken, Context, Error};

use crate::{StrErr, StrResult};

pub(crate) const CHECK_EVERY: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stop {
    Cancelled,
    Timeout,
}

impl From<Stop> for Error {
    fn from(stop: Stop) -> Error {
        match stop {
            Stop::Cancelled => Error::Cancelled,
            Stop::Timeout => Error::Timeout,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Budget {
    deadline: Option<Instant>,
    cancel: Option<CancelToken>,
    steps: Cell<usize>,
    spent: Cell<bool>,
}

impl Budget {
    pub(crate) fn none() -> Budget {
        Budget {
            deadline: None,
            cancel: None,
            steps: Cell::new(0),
            spent: Cell::new(false),
        }
    }

    pub(crate) fn from_context(context: &Context) -> Budget {
        Budget {
            deadline: context.deadline(),
            cancel: context.cancel_token().cloned(),
            ..Budget::none()
        }
    }

    pub(crate) fn status(&self) -> Result<(), Stop> {
        if self.cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
            return Err(Stop::Cancelled);
        }
        Context::check_deadline_at(self.deadline).map_err(|_| Stop::Timeout)
    }

    pub(crate) fn check(&self) -> StrResult<()> {
        self.status()
            .map_err(|stop| StrErr::from(Error::from(stop).to_string()))
    }

    pub(crate) fn spent(&self) -> bool {
        if self.spent.get() {
            return true;
        }
        if self.deadline.is_none() && self.cancel.is_none() {
            return false;
        }
        let steps = self.steps.get().wrapping_add(1);
        self.steps.set(steps);
        if steps.is_multiple_of(CHECK_EVERY) && self.status().is_err() {
            self.spent.set(true);
        }
        self.spent.get()
    }

    pub(crate) fn step(&self) -> StrResult<()> {
        if self.spent() {
            return self.check();
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn ending_at(deadline: Instant) -> Budget {
    let mut context = Context::pure();
    context.set_deadline(Some(deadline));
    Budget::from_context(&context)
}

/// An instant that has passed. On a clock that started too recently for
/// the subtraction, it is now, and now also counts as passed.
#[cfg(test)]
pub(crate) fn past() -> Instant {
    Instant::now()
        .checked_sub(std::time::Duration::from_secs(1))
        .unwrap_or_else(Instant::now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn future() -> Instant {
        Instant::now() + Duration::from_secs(3600)
    }

    #[test]
    fn a_budget_without_a_deadline_never_spends() {
        let budget = Budget::none();
        for _ in 0..(CHECK_EVERY * 2) {
            assert!(!budget.spent());
        }
        assert!(budget.check().is_ok());
    }

    #[test]
    fn a_cancel_without_a_deadline_spends_the_budget() {
        let token = CancelToken::new();
        let mut context = Context::pure();
        context.set_cancel_token(Some(token.clone()));
        let budget = Budget::from_context(&context);
        assert_eq!(budget.status(), Ok(()));
        token.cancel();
        assert_eq!(budget.status(), Err(Stop::Cancelled));
        assert!((0..CHECK_EVERY).any(|_| budget.spent()));
        assert_eq!(
            budget.step().map_err(|error| error.to_string()),
            Err(Error::Cancelled.to_string())
        );
    }

    #[test]
    fn a_passed_deadline_is_seen_at_the_check_and_after_a_thousand_steps() {
        let budget = ending_at(past());
        assert!(budget.check().is_err());
        for _ in 0..CHECK_EVERY - 1 {
            assert!(!budget.spent());
        }
        assert!(budget.spent());
        assert!(budget.spent(), "the result is remembered");
        assert!(budget.step().is_err());
    }

    #[test]
    fn a_deadline_in_the_future_does_not_spend() {
        let budget = ending_at(future());
        for _ in 0..(CHECK_EVERY * 2) {
            assert!(!budget.spent());
        }
        assert!(budget.check().is_ok());
        assert!(budget.step().is_ok());
    }
}

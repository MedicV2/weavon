use std::fmt;
use std::panic::{RefUnwindSafe, UnwindSafe};
use std::time::Instant;

/// A check that ends a layout early, for example on a cancel or at a
/// deadline. The layout calls the check on its first step and then after
/// each 256 steps, and stops when the check returns `true`.
pub struct Stop {
    check: Box<dyn FnMut() -> bool + Send + Sync + UnwindSafe + RefUnwindSafe>,
    steps: usize,
}

impl Stop {
    /// Makes a stop that ends the layout when `check` returns `true`.
    pub fn new(
        check: impl FnMut() -> bool + Send + Sync + UnwindSafe + RefUnwindSafe + 'static,
    ) -> Stop {
        Stop {
            check: Box::new(check),
            steps: 0,
        }
    }

    /// Makes a stop that ends the layout at `deadline`.
    pub fn at(deadline: Instant) -> Stop {
        Stop::new(move || Instant::now() >= deadline)
    }

    /// Counts one step of the layout, and returns `true` when the layout
    /// must stop.
    pub fn step(&mut self) -> bool {
        self.steps = self.steps.wrapping_add(1);
        self.steps % 256 == 1 && (self.check)()
    }
}

impl fmt::Debug for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stop").field("steps", &self.steps).finish()
    }
}

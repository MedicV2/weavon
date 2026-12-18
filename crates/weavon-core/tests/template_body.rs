//! Checks that callers can use a template body across a panic boundary.

use std::panic::{RefUnwindSafe, UnwindSafe};

#[test]
fn template_body_is_unwind_safe() {
    fn assert_unwind_safe<T: UnwindSafe + RefUnwindSafe>() {}
    assert_unwind_safe::<weavon_core::TemplateBody>();
}

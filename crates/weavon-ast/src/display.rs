//! Shared formatting for strings with one or two display values.

use std::fmt::Display;

#[inline(never)]
pub fn one<T: Display + ?Sized>(prefix: &str, value: &T, suffix: &str) -> String {
    format!("{prefix}{value}{suffix}")
}

#[inline(never)]
pub fn two<T: Display + ?Sized, U: Display + ?Sized>(
    prefix: &str,
    a: &T,
    middle: &str,
    b: &U,
    suffix: &str,
) -> String {
    format!("{prefix}{a}{middle}{b}{suffix}")
}

#[doc(hidden)]
#[macro_export]
macro_rules! join_text {
    ($prefix:literal, $value:expr $(,)?) => {
        $crate::display::one($prefix, &$value, "")
    };
    ($value:expr, $suffix:literal $(,)?) => {
        $crate::display::one("", &$value, $suffix)
    };
    ($a:expr, $b:expr $(,)?) => {
        $crate::display::two("", &$a, "", &$b, "")
    };
    ($prefix:literal, $value:expr, $suffix:literal $(,)?) => {
        $crate::display::one($prefix, &$value, $suffix)
    };
    ($a:expr, $mid:literal, $b:expr $(,)?) => {
        $crate::display::two("", &$a, $mid, &$b, "")
    };
    ($prefix:literal, $a:expr, $mid:literal, $b:expr $(,)?) => {
        $crate::display::two($prefix, &$a, $mid, &$b, "")
    };
    ($a:expr, $mid:literal, $b:expr, $suffix:literal $(,)?) => {
        $crate::display::two("", &$a, $mid, &$b, $suffix)
    };
    ($prefix:literal, $a:expr, $mid:literal, $b:expr, $suffix:literal $(,)?) => {
        $crate::display::two($prefix, &$a, $mid, &$b, $suffix)
    };
}

#[cfg(test)]
mod tests {
    #[test]
    fn evaluates_each_value_once_in_order() {
        let mut n = 0;
        let mut next = || {
            n += 1;
            n
        };
        assert_eq!(crate::join_text!("[", next(), ", ", next(), "]"), "[1, 2]");
        assert_eq!(crate::join_text!("λ", next(), ""), "λ3");
        assert_eq!(n, 3);
    }
}

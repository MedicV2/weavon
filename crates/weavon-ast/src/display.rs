//! Shared formatting for strings with one or two display values.

use std::fmt::Display;

#[inline]
pub fn one<T: Display + ?Sized>(prefix: &str, value: &T, suffix: &str) -> String {
    format!("{prefix}{value}{suffix}")
}

#[inline]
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
pub const fn has_nul(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0 {
            return true;
        }
        i += 1;
    }
    false
}

#[inline(never)]
fn parts(text: &str) -> (&str, &str) {
    text.split_once('\0').unwrap_or((text, ""))
}

#[doc(hidden)]
#[inline(never)]
pub fn join_one<T: Display + ?Sized>(text: &str, value: &T) -> String {
    let (prefix, suffix) = parts(text);
    one(prefix, value, suffix)
}

#[doc(hidden)]
#[inline(never)]
pub fn join_two<T: Display + ?Sized, U: Display + ?Sized>(text: &str, a: &T, b: &U) -> String {
    let (prefix, rest) = parts(text);
    let (middle, suffix) = parts(rest);
    two(prefix, a, middle, b, suffix)
}

#[doc(hidden)]
#[macro_export]
macro_rules! join_text {
    ($prefix:literal, $value:expr $(,)?) => {
        $crate::join_text!($prefix, $value, "")
    };
    ($value:expr, $suffix:literal $(,)?) => {
        $crate::join_text!("", $value, $suffix)
    };
    ($a:expr, $b:expr $(,)?) => {
        $crate::join_text!("", $a, "", $b, "")
    };
    ($prefix:literal, $value:expr, $suffix:literal $(,)?) => {
        if const { $crate::display::has_nul($prefix) } {
            $crate::display::one($prefix, &$value, $suffix)
        } else {
            $crate::display::join_one(concat!($prefix, "\0", $suffix), &$value)
        }
    };
    ($a:expr, $mid:literal, $b:expr $(,)?) => {
        $crate::join_text!("", $a, $mid, $b, "")
    };
    ($prefix:literal, $a:expr, $mid:literal, $b:expr $(,)?) => {
        $crate::join_text!($prefix, $a, $mid, $b, "")
    };
    ($a:expr, $mid:literal, $b:expr, $suffix:literal $(,)?) => {
        $crate::join_text!("", $a, $mid, $b, $suffix)
    };
    ($prefix:literal, $a:expr, $mid:literal, $b:expr, $suffix:literal $(,)?) => {
        if const { $crate::display::has_nul(concat!($prefix, $mid)) } {
            $crate::display::two($prefix, &$a, $mid, &$b, $suffix)
        } else {
            $crate::display::join_two(concat!($prefix, "\0", $mid, "\0", $suffix), &$a, &$b)
        }
    };
}

#[cfg(test)]
mod tests {
    #[test]
    fn preserves_nuls_in_each_literal() {
        let value = 'x';
        assert_eq!(crate::join_text!("\0", value, "\0"), "\0x\0");
        assert_eq!(crate::join_text!("λ", value, "\0", value, "\0"), "λx\0x\0");
        assert_eq!(crate::join_text!(value, "·", value, "\0"), "x·x\0");
    }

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

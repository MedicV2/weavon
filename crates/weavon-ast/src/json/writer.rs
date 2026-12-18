//! Compact and indented JSON writer, plus typed helpers for [`JsonValue`].

use super::encode::write_string;
use super::haskell::show_double;
use super::parse::{
    Entries as JsonEntries, Items as JsonItems, Kind as JsonKind, Value as JsonValue,
};
use crate::slicing::SliceExt as _;

/// Appends `text` as a quoted, escaped JSON string literal using the `aeson`
/// escape rules of [`super::to_json`].
pub fn write_escaped_str(out: &mut String, text: &str) {
    write_string(out, text);
}

/// Appends an unsigned 64-bit integer in decimal without formatting machinery.
fn write_u64(out: &mut String, mut rest: u64) {
    let mut buffer = [0u8; 20];
    let mut at = buffer.len();
    loop {
        at -= 1;
        *buffer.at_mut(at) = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    out.extend(buffer.at(at..).iter().map(|&b| char::from(b)));
}

/// Formats a decimal lexeme as an exact integer string when it represents an
/// integer with magnitude at most `10^19`, preserving decimal digits without
/// `f64` rounding (as `aeson-pretty` formats `Scientific`).
fn exact_decimal_integer(lexeme: &str) -> Option<String> {
    let (negative, rest) = match lexeme.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, lexeme),
    };
    let (mantissa, exp) = match rest.find(['e', 'E']) {
        Some(pos) => (rest.at(..pos), rest.at(pos + 1..).parse::<i32>().ok()?),
        None => (rest, 0),
    };
    let (int_part, frac_part) = match mantissa.split_once('.') {
        Some((i, f)) => (i, f),
        None => (mantissa, ""),
    };
    let mut digits = String::with_capacity(int_part.len() + frac_part.len());
    digits.push_str(int_part);
    digits.push_str(frac_part);
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() {
        return Some("0".to_owned());
    }
    let frac_len = i32::try_from(frac_part.len()).ok()?;
    let shift = exp.checked_sub(frac_len)?;
    let trailing_zeros = trimmed.len() - trimmed.trim_end_matches('0').len();
    let trimmed_len = i32::try_from(trimmed.len()).ok()?;
    let int_digits_len = trimmed_len.checked_add(shift)?;
    // Needs to be an integer (all fractional digits must be zero).
    if shift < 0 && usize::try_from(-shift).ok()? > trailing_zeros {
        return None;
    }
    // Check magnitude <= 10^19 ("1" followed by 19 zeros -> 20 digits max).
    if int_digits_len > 20 {
        return None;
    }
    let out_digits = if shift >= 0 {
        let mut s = String::with_capacity(usize::try_from(int_digits_len).ok()?);
        s.push_str(trimmed);
        for _ in 0..shift {
            s.push('0');
        }
        s
    } else {
        let keep = usize::try_from(int_digits_len).ok()?;
        trimmed.at(..keep).to_owned()
    };
    if out_digits.len() == 20 && out_digits != "10000000000000000000" {
        return None;
    }
    if negative {
        let mut s = String::with_capacity(out_digits.len() + 1);
        s.push('-');
        s.push_str(&out_digits);
        Some(s)
    } else {
        Some(out_digits)
    }
}

/// The text of a JSON number as `aeson-pretty` writes it from a
/// `Scientific`: digits without a point for an integer up to 10^19 in
/// magnitude, else the `show` text of the `Double`. An integer lexeme stays
/// as it is.
fn aeson_number(lexeme: &str) -> std::borrow::Cow<'_, str> {
    if !lexeme.contains(['.', 'e', 'E']) {
        return lexeme.into();
    }
    if let Some(exact) = exact_decimal_integer(lexeme) {
        return exact.into();
    }
    let Ok(value) = lexeme.parse::<f64>() else {
        return lexeme.into();
    };
    if !value.is_finite() {
        return lexeme.into();
    }
    if value == 0.0 {
        return "0".into();
    }
    show_double(value).into()
}

/// A lightweight JSON writer with automatic separator tracking and optional
/// indentation.
///
/// The closure-based container methods ([`Self::object`], [`Self::array`],
/// [`Self::field`], [`Self::item`]) manage commas and indentation per nesting
/// level so callers cannot emit trailing commas or mismatched delimiters.
///
/// ```
/// use weavon_ast::json::JsonWriter;
///
/// let mut w = JsonWriter::new();
/// w.object(|w| {
///     w.field_str("name", "weavon")
///         .field_bool("ok", true)
///         .field("items", |w| {
///             w.array(|w| {
///                 w.item_i64(1).item_i64(2);
///             });
///         });
/// });
/// assert_eq!(w.into_string(), r#"{"name":"weavon","ok":true,"items":[1,2]}"#);
/// ```
#[derive(Debug, Clone)]
pub struct JsonWriter {
    out: String,
    indent: usize,
    depth: usize,
    needs_comma: bool,
}

impl Default for JsonWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl JsonWriter {
    /// Creates an empty compact JSON writer.
    pub fn new() -> Self {
        Self {
            out: String::new(),
            indent: 0,
            depth: 0,
            needs_comma: false,
        }
    }

    /// Creates a compact JSON writer with preallocated string capacity.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            out: String::with_capacity(capacity),
            indent: 0,
            depth: 0,
            needs_comma: false,
        }
    }

    /// Creates a pretty-printing JSON writer that indents each nesting level
    /// by `indent` ASCII spaces. Passing `0` produces compact JSON.
    pub fn pretty(indent: usize) -> Self {
        Self {
            out: String::new(),
            indent,
            depth: 0,
            needs_comma: false,
        }
    }

    /// Creates a pretty-printing JSON writer with preallocated capacity.
    pub fn pretty_with_capacity(indent: usize, capacity: usize) -> Self {
        Self {
            out: String::with_capacity(capacity),
            indent,
            depth: 0,
            needs_comma: false,
        }
    }

    /// Consumes the writer and returns the written JSON text.
    pub fn into_string(self) -> String {
        self.out
    }

    /// Borrows the JSON text written so far.
    pub fn as_str(&self) -> &str {
        &self.out
    }

    /// Returns the number of bytes written so far.
    pub fn len(&self) -> usize {
        self.out.len()
    }

    /// Returns `true` when no bytes have been written.
    pub fn is_empty(&self) -> bool {
        self.out.is_empty()
    }

    /// Returns the current container nesting depth.
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// Writes `null`.
    pub fn null(&mut self) -> &mut Self {
        self.out.push_str("null");
        self
    }

    /// Writes `true` or `false`.
    pub fn bool(&mut self, value: bool) -> &mut Self {
        self.out.push_str(if value { "true" } else { "false" });
        self
    }

    /// Writes a signed 64-bit integer.
    pub fn i64(&mut self, value: i64) -> &mut Self {
        if value < 0 {
            self.out.push('-');
        }
        write_u64(&mut self.out, value.unsigned_abs());
        self
    }

    /// Writes an unsigned 64-bit integer.
    pub fn u64(&mut self, value: u64) -> &mut Self {
        write_u64(&mut self.out, value);
        self
    }

    /// Writes an unsigned pointer-sized integer.
    pub fn usize(&mut self, value: usize) -> &mut Self {
        write_u64(&mut self.out, value as u64);
        self
    }

    /// Writes a floating-point number, or `null` when `value` is NaN or infinite.
    pub fn f64(&mut self, value: f64) -> &mut Self {
        if value.is_finite() {
            self.out.push_str(&show_double(value));
        } else {
            self.out.push_str("null");
        }
        self
    }

    /// Writes a quoted, escaped JSON string literal.
    pub fn str(&mut self, value: &str) -> &mut Self {
        write_string(&mut self.out, value);
        self
    }

    /// Writes a pre-validated raw JSON slice verbatim.
    pub fn raw(&mut self, json: &str) -> &mut Self {
        self.out.push_str(json);
        self
    }

    /// Writes a parsed [`JsonValue`] without recursion, preserving exact
    /// number lexemes and respecting this writer's indentation setting.
    pub fn value(&mut self, root: JsonValue<'_>) -> &mut Self {
        self.write_value(root, false)
    }

    /// Writes a parsed [`JsonValue`] as `aeson-pretty` writes an `aeson`
    /// `Value`, as in the `--log` file of Pandoc: the keys of each object in
    /// code point order (`"c"` before `"t"`), and each number as a
    /// `Scientific` (`1.0` as `1`).
    ///
    /// ```
    /// use weavon_ast::json::{JsonWriter, parse_value};
    ///
    /// let tape = parse_value(r#"{"t":"Span","c":[{"z":1.0,"a":0.25}]}"#, 8).unwrap();
    /// let mut w = JsonWriter::new();
    /// w.aeson_value(tape.root());
    /// assert_eq!(w.into_string(), r#"{"c":[{"a":0.25,"z":1}],"t":"Span"}"#);
    /// ```
    pub fn aeson_value(&mut self, root: JsonValue<'_>) -> &mut Self {
        self.write_value(root, true)
    }

    fn write_value(&mut self, root: JsonValue<'_>, aeson: bool) -> &mut Self {
        enum Entries<'t> {
            Ordered(JsonEntries<'t>),
            Sorted(std::vec::IntoIter<(&'t str, JsonValue<'t>)>),
        }
        impl<'t> Iterator for Entries<'t> {
            type Item = (&'t str, JsonValue<'t>);
            fn next(&mut self) -> Option<Self::Item> {
                match self {
                    Entries::Ordered(entries) => entries.next(),
                    Entries::Sorted(entries) => entries.next(),
                }
            }
        }
        enum Frame<'t> {
            Array {
                items: JsonItems<'t>,
                had_items: bool,
            },
            Object {
                entries: Entries<'t>,
                had_items: bool,
            },
        }

        let mut frames: Vec<Frame<'_>> = Vec::new();
        let mut next: Option<(Option<&str>, JsonValue<'_>)> = Some((None, root));
        while let Some((key, value)) = next {
            if let Some(key) = key {
                write_string(&mut self.out, key);
                self.out.push(':');
                if self.indent > 0 {
                    self.out.push(' ');
                }
            }
            match value.kind() {
                JsonKind::Null => self.out.push_str("null"),
                JsonKind::Bool(flag) => self.out.push_str(if flag { "true" } else { "false" }),
                JsonKind::Number(text) if aeson => self.out.push_str(&aeson_number(text)),
                JsonKind::Number(text) => self.out.push_str(text),
                JsonKind::String(text) => write_string(&mut self.out, text),
                JsonKind::Array => {
                    self.out.push('[');
                    self.depth += 1;
                    frames.push(Frame::Array {
                        items: value.items(),
                        had_items: false,
                    });
                }
                JsonKind::Object => {
                    self.out.push('{');
                    self.depth += 1;
                    let entries = if aeson {
                        let mut sorted: Vec<_> = value.entries().collect();
                        crate::SortCold::sort_cold_by_key(sorted.as_mut_slice(), |&(key, _)| key);
                        Entries::Sorted(sorted.into_iter())
                    } else {
                        Entries::Ordered(value.entries())
                    };
                    frames.push(Frame::Object {
                        entries,
                        had_items: false,
                    });
                }
            }
            next = None;
            while let Some(frame) = frames.last_mut() {
                let pulled = match frame {
                    Frame::Array { items, had_items } => items.next().map(|v| {
                        let first = !*had_items;
                        *had_items = true;
                        (first, (None, v))
                    }),
                    Frame::Object { entries, had_items } => entries.next().map(|(k, v)| {
                        let first = !*had_items;
                        *had_items = true;
                        (first, (Some(k), v))
                    }),
                };
                if let Some((first, item)) = pulled {
                    if !first {
                        self.out.push(',');
                    }
                    if self.indent > 0 {
                        self.newline_indent();
                    }
                    next = Some(item);
                    break;
                }
                let (close, had_items) = match frames.pop() {
                    Some(Frame::Array { had_items, .. }) => (']', had_items),
                    Some(Frame::Object { had_items, .. }) => ('}', had_items),
                    None => break,
                };
                self.depth -= 1;
                if self.indent > 0 && had_items {
                    self.newline_indent();
                }
                self.out.push(close);
            }
        }
        self
    }

    #[inline(never)]
    fn open_container(&mut self, open: char) -> bool {
        self.out.push(open);
        self.depth += 1;
        std::mem::take(&mut self.needs_comma)
    }

    #[inline(never)]
    fn close_container(&mut self, close: char, prev_comma: bool, success: bool) {
        self.depth -= 1;
        let had_items = std::mem::replace(&mut self.needs_comma, prev_comma);
        if success {
            if self.indent > 0 && had_items {
                self.newline_indent();
            }
            self.out.push(close);
        }
    }

    /// Writes a JSON object `{ ... }`.
    pub fn object(&mut self, body: impl FnOnce(&mut Self)) -> &mut Self {
        let prev_comma = self.open_container('{');
        body(self);
        self.close_container('}', prev_comma, true);
        self
    }

    /// Writes a JSON object `{ ... }` whose body can fail.
    pub fn try_object<E>(
        &mut self,
        body: impl FnOnce(&mut Self) -> Result<(), E>,
    ) -> Result<&mut Self, E> {
        let prev_comma = self.open_container('{');
        let result = body(self);
        self.close_container('}', prev_comma, result.is_ok());
        result?;
        Ok(self)
    }

    /// Writes a JSON array `[ ... ]`.
    pub fn array(&mut self, body: impl FnOnce(&mut Self)) -> &mut Self {
        let prev_comma = self.open_container('[');
        body(self);
        self.close_container(']', prev_comma, true);
        self
    }

    /// Writes a JSON array `[ ... ]` whose body can fail.
    pub fn try_array<E>(
        &mut self,
        body: impl FnOnce(&mut Self) -> Result<(), E>,
    ) -> Result<&mut Self, E> {
        let prev_comma = self.open_container('[');
        let result = body(self);
        self.close_container(']', prev_comma, result.is_ok());
        result?;
        Ok(self)
    }

    /// Writes an object field `"key": value`.
    pub fn field(&mut self, key: &str, value: impl FnOnce(&mut Self)) -> &mut Self {
        self.begin_field(key);
        value(self);
        self
    }

    /// Writes an object field `"key": value` whose value emitter can fail.
    pub fn try_field<E>(
        &mut self,
        key: &str,
        value: impl FnOnce(&mut Self) -> Result<(), E>,
    ) -> Result<&mut Self, E> {
        self.begin_field(key);
        value(self)?;
        Ok(self)
    }

    /// Writes an object field with value `null`.
    pub fn field_null(&mut self, key: &str) -> &mut Self {
        self.begin_field(key);
        self.null()
    }

    /// Writes an object field with a string value.
    pub fn field_str(&mut self, key: &str, value: &str) -> &mut Self {
        self.begin_field(key);
        self.str(value)
    }

    /// Writes an object field with an optional string value (`null` for `None`).
    pub fn field_opt_str(&mut self, key: &str, value: Option<&str>) -> &mut Self {
        self.begin_field(key);
        match value {
            Some(text) => self.str(text),
            None => self.null(),
        }
    }

    /// Writes an object field with a Boolean value.
    pub fn field_bool(&mut self, key: &str, value: bool) -> &mut Self {
        self.begin_field(key);
        self.bool(value)
    }

    /// Writes an object field with a signed 64-bit integer value.
    pub fn field_i64(&mut self, key: &str, value: i64) -> &mut Self {
        self.begin_field(key);
        self.i64(value)
    }

    /// Writes an object field with an unsigned 64-bit integer value.
    pub fn field_u64(&mut self, key: &str, value: u64) -> &mut Self {
        self.begin_field(key);
        self.u64(value)
    }

    /// Writes an object field with an unsigned pointer-sized integer value.
    pub fn field_usize(&mut self, key: &str, value: usize) -> &mut Self {
        self.begin_field(key);
        self.usize(value)
    }

    /// Writes an object field with a floating-point value (`null` if non-finite).
    pub fn field_f64(&mut self, key: &str, value: f64) -> &mut Self {
        self.begin_field(key);
        self.f64(value)
    }

    /// Writes an object field with a pre-validated raw JSON value.
    pub fn field_raw(&mut self, key: &str, json: &str) -> &mut Self {
        self.begin_field(key);
        self.raw(json)
    }

    /// Writes an array item.
    pub fn item(&mut self, value: impl FnOnce(&mut Self)) -> &mut Self {
        self.begin_item();
        value(self);
        self
    }

    /// Writes an array item whose value emitter can fail.
    pub fn try_item<E>(
        &mut self,
        value: impl FnOnce(&mut Self) -> Result<(), E>,
    ) -> Result<&mut Self, E> {
        self.begin_item();
        value(self)?;
        Ok(self)
    }

    /// Writes an array item `null`.
    pub fn item_null(&mut self) -> &mut Self {
        self.begin_item();
        self.null()
    }

    /// Writes an array item string.
    pub fn item_str(&mut self, value: &str) -> &mut Self {
        self.begin_item();
        self.str(value)
    }

    /// Writes an array item Boolean.
    pub fn item_bool(&mut self, value: bool) -> &mut Self {
        self.begin_item();
        self.bool(value)
    }

    /// Writes an array item signed 64-bit integer.
    pub fn item_i64(&mut self, value: i64) -> &mut Self {
        self.begin_item();
        self.i64(value)
    }

    /// Writes an array item unsigned 64-bit integer.
    pub fn item_u64(&mut self, value: u64) -> &mut Self {
        self.begin_item();
        self.u64(value)
    }

    /// Writes an array item unsigned pointer-sized integer.
    pub fn item_usize(&mut self, value: usize) -> &mut Self {
        self.begin_item();
        self.usize(value)
    }

    /// Writes an array item floating-point number (`null` if non-finite).
    pub fn item_f64(&mut self, value: f64) -> &mut Self {
        self.begin_item();
        self.f64(value)
    }

    /// Writes an array item from a pre-validated raw JSON slice.
    pub fn item_raw(&mut self, json: &str) -> &mut Self {
        self.begin_item();
        self.raw(json)
    }

    fn begin_field(&mut self, key: &str) {
        self.begin_item();
        write_string(&mut self.out, key);
        self.out.push(':');
        if self.indent > 0 {
            self.out.push(' ');
        }
    }

    fn begin_item(&mut self) {
        if self.needs_comma {
            self.out.push(',');
        }
        if self.indent > 0 {
            self.newline_indent();
        }
        self.needs_comma = true;
    }

    fn newline_indent(&mut self) {
        self.out.push('\n');
        let spaces = self.indent.saturating_mul(self.depth);
        const PAD: &str = "                                                                ";
        for _ in 0..spaces / PAD.len() {
            self.out.push_str(PAD);
        }
        self.out.push_str(PAD.at(..spaces % PAD.len()));
    }
}

impl<'t> JsonValue<'t> {
    /// Returns `true` when the value is `null`.
    pub fn is_null(&self) -> bool {
        matches!(self.kind(), JsonKind::Null)
    }

    /// Returns `true` when the value is a Boolean.
    pub fn is_bool(&self) -> bool {
        matches!(self.kind(), JsonKind::Bool(_))
    }

    /// Returns `true` when the value is a string.
    pub fn is_string(&self) -> bool {
        matches!(self.kind(), JsonKind::String(_))
    }

    /// Returns `true` when the value is an array.
    pub fn is_array(&self) -> bool {
        matches!(self.kind(), JsonKind::Array)
    }

    /// Returns `true` when the value is an object.
    pub fn is_object(&self) -> bool {
        matches!(self.kind(), JsonKind::Object)
    }

    /// Returns the Boolean value, or `None` for any other kind.
    pub fn as_bool(&self) -> Option<bool> {
        match self.kind() {
            JsonKind::Bool(flag) => Some(flag),
            _ => None,
        }
    }

    /// Returns the exact source text of a number, or `None` for any other kind.
    pub fn as_number_str(&self) -> Option<&'t str> {
        match self.kind() {
            JsonKind::Number(text) => Some(text),
            _ => None,
        }
    }

    /// Parses a JSON integer literal as `i64`, or returns `None` for non-integers
    /// and out-of-range numbers.
    pub fn as_i64(&self) -> Option<i64> {
        match self.kind() {
            JsonKind::Number(text) => text.parse().ok(),
            _ => None,
        }
    }

    /// Parses a non-negative JSON integer literal as `u64`, or returns `None`.
    pub fn as_u64(&self) -> Option<u64> {
        match self.kind() {
            JsonKind::Number(text) => text.parse().ok(),
            _ => None,
        }
    }

    /// Parses a JSON number literal as a finite `f64`, or returns `None`.
    pub fn as_f64(&self) -> Option<f64> {
        match self.kind() {
            JsonKind::Number(text) => text.parse::<f64>().ok().filter(|n| n.is_finite()),
            _ => None,
        }
    }

    /// Returns the items iterator if this value is an array, or `None`.
    pub fn as_array(&self) -> Option<JsonItems<'t>> {
        self.is_array().then(|| self.items())
    }

    /// Returns the entries iterator if this value is an object, or `None`.
    pub fn as_object(&self) -> Option<JsonEntries<'t>> {
        self.is_object().then(|| self.entries())
    }

    /// Serializes this tape value into compact JSON without recursion, preserving
    /// exact number lexemes.
    pub fn to_compact_json(&self) -> String {
        let mut writer = JsonWriter::new();
        writer.value(*self);
        writer.into_string()
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::json::parse_value;

    #[test]
    fn aeson_value_sorts_keys_and_writes_scientific_numbers() {
        let tape = parse_value(
            r#"{"t":"X","c":[{"b":1.0,"a":[0.5,-0.0,2.5e-2,1.0e7,1.0e20,7,-3.0]}],"A":{}}"#,
            8,
        )
        .unwrap();
        let mut w = JsonWriter::pretty(2);
        w.aeson_value(tape.root());
        assert_eq!(
            w.as_str(),
            "{\n  \"A\": {},\n  \"c\": [\n    {\n      \"a\": [\n        0.5,\n        0,\n        \
             2.5e-2,\n        10000000,\n        1.0e20,\n        7,\n        -3\n      ],\n      \
             \"b\": 1\n    }\n  ],\n  \"t\": \"X\"\n}"
        );
        let mut plain = JsonWriter::new();
        plain.value(tape.root());
        assert_eq!(plain.as_str(), tape.root().to_compact_json());
    }

    #[test]
    fn failed_nested_containers_restore_depth_without_closing() {
        let mut w = JsonWriter::pretty(2);
        let result = w.try_array(|w| {
            w.item_str("first");
            w.try_item(|w| {
                w.try_object(|w| {
                    w.field_bool("ok", false);
                    Err("stop")
                })?;
                Ok::<(), &str>(())
            })?;
            Ok::<(), &str>(())
        });
        assert_eq!(result.unwrap_err(), "stop");
        assert_eq!(w.depth(), 0);
        assert_eq!(w.as_str(), "[\n  \"first\",\n  {\n    \"ok\": false");
    }

    #[test]
    fn compact_and_pretty_writer_round_trip() {
        let mut w = JsonWriter::new();
        w.object(|w| {
            w.field_null("n")
                .field_bool("b", false)
                .field_i64("i", -42)
                .field_u64("u", 99)
                .field_usize("z", 7)
                .field_f64("f", 1.5)
                .field_f64("nan", f64::NAN)
                .field_f64("inf", f64::INFINITY)
                .field_str("s", "a\"b\nc")
                .field_opt_str("o1", Some("x"))
                .field_opt_str("o2", None)
                .field_raw("r", "[1,2]")
                .field("empty_obj", |w| {
                    w.object(|_| {});
                })
                .field("empty_arr", |w| {
                    w.array(|_| {});
                });
        });
        let compact = w.into_string();
        assert_eq!(
            compact,
            r#"{"n":null,"b":false,"i":-42,"u":99,"z":7,"f":1.5,"nan":null,"inf":null,"s":"a\"b\nc","o1":"x","o2":null,"r":[1,2],"empty_obj":{},"empty_arr":[]}"#
        );

        let tape = parse_value(&compact, 16).unwrap();
        let root = tape.root();
        assert!(root.is_object());
        assert!(root.lookup("n").unwrap().is_null());
        assert_eq!(root.lookup("b").unwrap().as_bool(), Some(false));
        assert_eq!(root.lookup("i").unwrap().as_i64(), Some(-42));
        assert_eq!(root.lookup("u").unwrap().as_u64(), Some(99));
        assert_eq!(root.lookup("f").unwrap().as_f64(), Some(1.5));
        assert_eq!(root.lookup("s").unwrap().as_str(), Some("a\"b\nc"));
        assert_eq!(root.to_compact_json(), compact);

        let mut pretty = JsonWriter::pretty(2);
        pretty.object(|w| {
            w.field("a", |w| {
                w.array(|w| {
                    w.item_i64(1).item_str("two");
                });
            })
            .field("e", |w| {
                w.array(|_| {});
            });
        });
        assert_eq!(
            pretty.into_string(),
            "{\n  \"a\": [\n    1,\n    \"two\"\n  ],\n  \"e\": []\n}"
        );
    }

    #[test]
    fn value_writer_handles_deep_nesting_without_recursion() {
        let depth = 500;
        let input = format!("{}1.50{}", "[".repeat(depth), "]".repeat(depth));
        let tape = parse_value(&input, depth).unwrap();
        assert_eq!(tape.root().to_compact_json(), input);
    }

    #[test]
    fn aeson_number_preserves_exact_large_decimal_integers() {
        assert_eq!(aeson_number("9.999999999999998e18"), "9999999999999998000");
        assert_eq!(aeson_number("-1e19"), "-10000000000000000000");
        assert_eq!(aeson_number("1.0"), "1");
        assert_eq!(aeson_number("-0.0"), "0");
        assert_eq!(aeson_number("1.5"), "1.5");
        assert_eq!(aeson_number("1e20"), "1.0e20");
    }
}

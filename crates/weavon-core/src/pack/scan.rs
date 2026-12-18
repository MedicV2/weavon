const MAX_DEPTH: u32 = 128;

pub(super) fn top_level_str(bytes: &[u8], key: &str) -> Result<String, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "The manifest is not UTF-8.".to_owned())?;
    let mut scan = Scan { text, at: 0 };
    if !scan.eat(b'{') {
        return Err("The manifest is not a JSON object.".to_owned());
    }
    let mut found = None;
    if !scan.eat(b'}') {
        loop {
            if scan.key_is(key)? {
                if found.is_some() {
                    return Err(format!("The manifest has the key {key:?} two times."));
                }
                if scan.peek() != Some(b'"') {
                    return Err(format!("The value of the key {key:?} is not a string."));
                }
                let mut value = String::new();
                scan.string(Some(&mut value))?;
                found = Some(value);
            } else {
                scan.skip_value()?;
            }
            if scan.eat(b'}') {
                break;
            }
            scan.expect(b',')?;
        }
    }
    if scan.peek().is_some() {
        return Err(scan.error());
    }
    found.ok_or_else(|| format!("The manifest has no key {key:?}."))
}

struct Scan<'t> {
    text: &'t str,
    at: usize,
}

impl Scan<'_> {
    fn error(&self) -> String {
        weavon_ast::join_text!("The manifest is not valid JSON at byte ", self.at, ".")
    }

    fn raw_peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn eat_raw(&mut self, byte: u8) -> bool {
        let found = self.raw_peek() == Some(byte);
        self.at += usize::from(found);
        found
    }

    fn byte(&mut self) -> Result<u8, String> {
        let byte = self.raw_peek().ok_or_else(|| self.error())?;
        self.at += 1;
        Ok(byte)
    }

    fn peek(&mut self) -> Option<u8> {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.raw_peek() {
            self.at += 1;
        }
        self.raw_peek()
    }

    fn eat(&mut self, byte: u8) -> bool {
        self.peek() == Some(byte) && self.eat_raw(byte)
    }

    fn expect(&mut self, byte: u8) -> Result<(), String> {
        if self.eat(byte) {
            Ok(())
        } else {
            Err(self.error())
        }
    }

    fn key_is(&mut self, key: &str) -> Result<bool, String> {
        let mut name = String::new();
        self.string(Some(&mut name))?;
        self.expect(b':')?;
        Ok(name == key)
    }

    fn string(&mut self, mut out: Option<&mut String>) -> Result<(), String> {
        self.expect(b'"')?;
        loop {
            let c = self
                .text
                .get(self.at..)
                .and_then(|rest| rest.chars().next())
                .ok_or_else(|| self.error())?;
            self.at += c.len_utf8();
            let c = match c {
                '"' => return Ok(()),
                '\\' => self.escape()?,
                '\0'..='\u{1f}' => return Err(self.error()),
                _ => c,
            };
            if let Some(out) = out.as_deref_mut() {
                out.push(c);
            }
        }
    }

    fn escape(&mut self) -> Result<char, String> {
        let decoded = match self.byte()? {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => {
                let unit = self.hex4()?;
                let code = match unit {
                    0xd800..=0xdbff if self.eat_raw(b'\\') && self.eat_raw(b'u') => {
                        let low = self.hex4()?;
                        if !(0xdc00..=0xdfff).contains(&low) {
                            return Err(self.error());
                        }
                        0x10000 + ((unit - 0xd800) << 10) + (low - 0xdc00)
                    }
                    _ => unit,
                };
                char::from_u32(code).ok_or_else(|| self.error())?
            }
            _ => return Err(self.error()),
        };
        Ok(decoded)
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let mut value = 0;
        for _ in 0..4 {
            let digit = char::from(self.byte()?)
                .to_digit(16)
                .ok_or_else(|| self.error())?;
            value = value * 16 + digit;
        }
        Ok(value)
    }

    fn digits(&mut self) -> usize {
        let start = self.at;
        while self.raw_peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.at += 1;
        }
        self.at - start
    }

    fn literal(&mut self) -> Result<(), String> {
        let rest = self.text.as_bytes().get(self.at..).unwrap_or_default();
        if let Some(word) = ["true", "false", "null"]
            .into_iter()
            .find(|word| rest.starts_with(word.as_bytes()))
        {
            self.at += word.len();
            return Ok(());
        }
        self.eat_raw(b'-');
        if !self.eat_raw(b'0') && self.digits() == 0 {
            return Err(self.error());
        }
        if self.eat_raw(b'.') && self.digits() == 0 {
            return Err(self.error());
        }
        if self.eat_raw(b'e') || self.eat_raw(b'E') {
            if !self.eat_raw(b'+') {
                self.eat_raw(b'-');
            }
            if self.digits() == 0 {
                return Err(self.error());
            }
        }
        Ok(())
    }

    fn skip_value(&mut self) -> Result<(), String> {
        let mut objects = 0u128;
        let mut depth = 0u32;
        loop {
            match self.peek() {
                Some(open @ (b'{' | b'[')) => {
                    if depth + 1 >= MAX_DEPTH {
                        return Err(weavon_ast::join_text!(
                            "The manifest nests more than ",
                            MAX_DEPTH,
                            " arrays and objects."
                        ));
                    }
                    self.at += 1;
                    let object = open == b'{';
                    objects = (objects & !(1 << depth)) | (u128::from(object) << depth);
                    depth += 1;
                    if !self.eat(if object { b'}' } else { b']' }) {
                        if object {
                            self.string(None)?;
                            self.expect(b':')?;
                        }
                        continue;
                    }
                    depth -= 1;
                }
                Some(b'"') => self.string(None)?,
                _ => self.literal()?,
            }
            loop {
                let Some(inner) = depth.checked_sub(1) else {
                    return Ok(());
                };
                let object = (objects >> inner) & 1 == 1;
                if self.eat(b',') {
                    if object {
                        self.string(None)?;
                        self.expect(b':')?;
                    }
                    break;
                }
                self.expect(if object { b'}' } else { b']' })?;
                depth = inner;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::fields::parse;
    use super::{MAX_DEPTH, top_level_str};

    fn key_id(text: &str) -> Result<String, String> {
        top_level_str(text.as_bytes(), "key_id")
    }

    #[test]
    fn the_scan_decodes_each_escape_of_rfc_8259() {
        assert_eq!(
            key_id(r#" { "a" : [ 1 , { "key_id" : 2 } ] , "key_id" : "\"\\\/\b\f\n\r\té😀" } "#),
            Ok("\"\\/\u{8}\u{c}\n\r\t\u{e9}\u{1f600}".to_owned())
        );
        assert_eq!(key_id(r#"{"key_id":"é"}"#), Ok("é".to_owned()));
    }

    #[test]
    fn the_scan_checks_the_syntax_of_each_value() {
        for good in [
            r#"{"key_id":"k","v":[true,false,null,0,-0,1.5,-2e10,3E+2,4e-1,"",{},[],[{}]]}"#,
            r#"{"key_id":"k","v":{"a":{"b":[1,{"c":null}]}}}"#,
        ] {
            assert_eq!(key_id(good), Ok("k".to_owned()), "{good}");
        }
        for bad in [
            "",
            "[]",
            r#"{"key_id":"k"} x"#,
            r#"{"key_id":"k",}"#,
            r#"{"key_id":"k","v":[1,]}"#,
            r#"{"key_id":"k","v":[}"#,
            r#"{"key_id":"k","v":{"a"}}"#,
            r#"{"key_id":"k","v":{"a":1]}"#,
            r#"{"key_id":"k","v":01}"#,
            r#"{"key_id":"k","v":1.}"#,
            r#"{"key_id":"k","v":1e}"#,
            r#"{"key_id":"k","v":+1}"#,
            r#"{"key_id":"k","v":tru}"#,
            r#"{"key_id":"k","v":truex}"#,
            r#"{"key_id":"k","v":"\x"}"#,
            r#"{"key_id":"k","v":"\u12"}"#,
            r#"{"key_id":"k","v":"\udc00"}"#,
            r#"{"key_id":"k","v":"\ud800A"}"#,
            "{\"key_id\":\"k\",\"v\":\"a\u{1}b\"}",
            r#"{"key_id":"k","v":"open}"#,
            r#"{"key_id":"k","v":[1"#,
        ] {
            assert!(key_id(bad).is_err(), "{bad}");
        }
        assert!(top_level_str(b"{\"key_id\":\"\xff\"}", "key_id").is_err());
    }

    #[test]
    fn the_scan_nests_as_deep_as_the_manifest_parser() {
        let nested = |depth: u32| {
            let depth = depth as usize - 1;
            format!(
                r#"{{"key_id":"k","v":{}{}}}"#,
                "[".repeat(depth),
                "]".repeat(depth)
            )
        };
        assert_eq!(key_id(&nested(MAX_DEPTH)), Ok("k".to_owned()));
        for depth in 1..=MAX_DEPTH + 2 {
            let text = nested(depth);
            assert_eq!(
                key_id(&text).is_ok(),
                parse(text.as_bytes(), usize::MAX).is_ok(),
                "{depth}"
            );
        }
    }
}

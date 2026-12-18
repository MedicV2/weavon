use super::*;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};

pub fn listings_language(value: &str) -> Text {
    let mapped = weavon_ast::match_name! { value,
        "ABAP" => "abap",
        "ACSL" => "acsl",
        "Ada" => "ada",
        "Algol" => "algol",
        "Ant" => "ant",
        "Assembler" => "gnuassembler",
        "Awk" => "awk",
        "Basic" => "purebasic",
        "C" => "objectivec",
        "C++" => "c++",
        "Caml" => "ocaml",
        "Clean" => "clean",
        "Cobol" => "cobol",
        "Delphi" => "delphi",
        "Eiffel" => "eiffel",
        "Elan" => "elan",
        "Euphoria" => "euphoria",
        "Fortran" => "fortran",
        "GAP" => "gap",
        "GCL" => "gcl",
        "Gnuplot" => "gnuplot",
        "Go" => "go",
        "Haskell" => "haskell",
        "HTML" => "html",
        "IDL" => "idl",
        "Java" => "java",
        "JVMIS" => "jvmis",
        "Lingo" => "lingo",
        "Lisp" => "commonlisp",
        "LLVM" => "llvm",
        "Logo" => "logo",
        "Lua" => "lua",
        "make" => "makefile",
        "Mathematica" => "mathematica",
        "Matlab" => "matlab",
        "Mercury" => "mercury",
        "MetaPost" => "metapost",
        "Miranda" => "miranda",
        "Mizar" => "mizar",
        "ML" => "ml",
        "Modula-2" => "modula2",
        "MuPAD" => "mupad",
        "NASTRAN" => "nastran",
        "Oberon-2" => "oberon2",
        "OCL" => "ocl",
        "Octave" => "octave",
        "OORexx" => "oorexx",
        "Oz" => "oz",
        "Pascal" => "pascal",
        "Perl" => "perl",
        "PHP" => "php",
        "PL/I" => "pli",
        "Plasm" => "plasm",
        "PostScript" => "postscript",
        "POV" => "pov",
        "Prolog" => "prolog",
        "Promela" => "promela",
        "PSTricks" => "pstricks",
        "Python" => "python",
        "R" => "r",
        "Reduce" => "reduce",
        "Rexx" => "rexx",
        "RSL" => "rsl",
        "Ruby" => "ruby",
        "S" => "s",
        "SAS" => "sas",
        "Scala" => "scala",
        "Scilab" => "scilab",
        "SHELXL" => "shelxl",
        "Simula" => "simula",
        "SPARQL" => "sparql",
        "SQL" => "sql",
        "Swift" => "swift",
        "TeX" => "latex",
        "VBScript" => "vbscript",
        "Verilog" => "verilog",
        "VHDL" => "vhdl",
        "VRML" => "vrml",
        "XML" => "xml",
        "XSLT" => "xslt",
        _ => value,
    };
    mapped.into_text()
}

impl<'a> Tokenizer<'a, '_> {
    /// `\verb` takes the text up to the next delimiter on the same line.
    pub(super) fn verb(&mut self) {
        let bytes = self.bytes;
        let star = usize::from(bytes.get(self.pos) == Some(&b'*'));
        let delim_pos = self.pos + star;
        let Some(delimiter) = self.input.at(delim_pos..).chars().next() else {
            return;
        };
        if delimiter.is_alphabetic() || delimiter == ' ' || delimiter == '\n' {
            return;
        }
        let delim_len = delimiter.len_utf8();
        let body_start = delim_pos + delim_len;
        if body_start >= self.line_end {
            let mut line_end = body_start;
            while line_end < bytes.len() && bytes[line_end] != b'\n' {
                line_end += 1;
            }
            self.line_end = line_end;
            self.line_last.clear();
            for (offset, ch) in self.input.at(body_start..line_end).char_indices() {
                self.line_last.insert(ch, body_start + offset);
            }
        }
        if !crate::parse::plain_scans()
            && self
                .line_last
                .get(&delimiter)
                .is_none_or(|&last| last < body_start)
        {
            return;
        }
        let mut close_pos = None;
        for (offset, ch) in self.input.at(body_start..).char_indices() {
            if ch == delimiter {
                close_pos = Some(body_start + offset);
                break;
            }
            if ch == '\n' {
                break;
            }
        }
        let Some(close_pos) = close_pos else {
            return;
        };
        let end = close_pos + delim_len;
        self.take_to(
            Kind::Verb {
                trim_start: (star + delim_len) as u8,
                trim_end: delim_len as u8,
            },
            end,
        );
    }

    pub(super) fn inline_listing(&mut self, name: &str) {
        let bytes = self.bytes;
        let mut cur = self.pos + usize::from(bytes.get(self.pos) == Some(&b'*'));
        cur = self.skip_spaces_from(cur);
        let opt_cur = if name == "mintinline" {
            self.skip_spaces_and_single_newline_from(cur)
        } else {
            cur
        };
        let mut language = None;
        if bytes.get(opt_cur) == Some(&b'[') {
            let opt_start = opt_cur + 1;
            let mut opt_end = None;
            let mut brace_depth = 0usize;
            for (chars_seen, (offset, ch)) in self.input.at(opt_start..).char_indices().enumerate()
            {
                if ch == '{' {
                    brace_depth += 1;
                } else if ch == '}' {
                    brace_depth = brace_depth.saturating_sub(1);
                } else if ch == ']' && brace_depth == 0 {
                    opt_end = Some(opt_start + offset);
                    break;
                }
                if ch == '\n' || chars_seen >= MAX_URL_LENGTH {
                    break;
                }
            }
            let Some(opt_end) = opt_end else {
                return;
            };
            if name == "lstinline" {
                let text = self.input.at(opt_start..opt_end);
                language = text
                    .split(',')
                    .filter_map(|pair| pair.split_once('='))
                    .find(|(key, _)| key.trim() == "language")
                    .map(|(_, value)| {
                        let trimmed = value.trim();
                        let unbraced = trimmed
                            .strip_prefix('{')
                            .and_then(|rest| rest.strip_suffix('}'))
                            .unwrap_or(trimmed);
                        listings_language(unbraced)
                    });
            }
            cur = self.skip_spaces_and_single_newline_from(opt_end + 1);
        } else if name == "mintinline" && opt_cur != cur {
            // A newline before `{lang}` without `[...]` is a parse error in Pandoc.
            return;
        }
        if name == "mintinline" {
            let Some((body_start, body_end)) = self.group_bounds(cur) else {
                return;
            };
            language = Some(text_from(self.input.at(body_start..body_end)));
            cur = body_end + 1;
        }
        let Some(delimiter) = self.input.at(cur..).chars().next() else {
            return;
        };
        let (body_start, body_end, total_end) = if delimiter == '{' {
            let Some((bs, be)) = self.group_bounds(cur) else {
                return;
            };
            (bs, be, be + 1)
        } else {
            if delimiter.is_alphanumeric() || delimiter.is_whitespace() {
                return;
            }
            let delim_len = delimiter.len_utf8();
            let bs = cur + delim_len;
            let mut be = None;
            for (chars_seen, (offset, ch)) in self.input.at(bs..).char_indices().enumerate() {
                if ch == delimiter {
                    be = Some(bs + offset);
                    break;
                }
                if ch == '\n' || chars_seen >= MAX_URL_LENGTH {
                    break;
                }
            }
            let Some(be) = be else {
                return;
            };
            (bs, be, be + delim_len)
        };
        let body_span = self.make_span(body_start, body_end);
        let Ok(idx) = self.pool.push_inline_code(language, body_span) else {
            self.error = Some(SpanLimit);
            self.pos = self.bytes.len();
            return;
        };
        self.take_to(Kind::InlineCode(idx), total_end);
    }

    fn group_bounds(&self, open_pos: usize) -> Option<(usize, usize)> {
        let bytes = self.bytes;
        if bytes.get(open_pos) != Some(&b'{') {
            return None;
        }
        let start = open_pos + 1;
        let mut depth = 0usize;
        let mut i = start;
        let max_end = (start + MAX_URL_LENGTH).min(bytes.len());
        while i < max_end {
            let b = bytes[i];
            if b < 0x80 {
                match b {
                    b'{' => depth += 1,
                    b'}' if depth > 0 => depth -= 1,
                    b'}' => return Some((start, i)),
                    b'\n' => return None,
                    _ => {}
                }
                i += 1;
            } else {
                for (chars_seen, (offset, ch)) in
                    (i - start..).zip(self.input.at(i..).char_indices())
                {
                    match ch {
                        '{' => depth += 1,
                        '}' if depth > 0 => depth -= 1,
                        '}' => return Some((start, i + offset)),
                        '\n' => return None,
                        _ => {}
                    }
                    if chars_seen >= MAX_URL_LENGTH {
                        return None;
                    }
                }
                return None;
            }
        }
        if i < bytes.len() && bytes[i] == b'}' && depth == 0 {
            return Some((start, i));
        }
        None
    }

    /// The argument of `\url` and the first argument of `\href` are
    /// verbatim: `%` and `#` are characters there.
    pub(super) fn verbatim_argument(&mut self) {
        let bytes = self.bytes;
        let star = usize::from(bytes.get(self.pos) == Some(&b'*'));
        let mut space_end = self.pos + star;
        while bytes.get(space_end) == Some(&b' ') {
            space_end += 1;
        }
        let spaces = space_end - (self.pos + star);
        let open_pos = space_end;
        let Some((body_start, body_end)) = self.group_bounds(open_pos) else {
            return;
        };
        if star != 0 {
            self.push_ascii(Kind::Other('*'), star);
        }
        if spaces > 0 {
            self.push_ascii(Kind::Space, spaces);
        }
        self.push_ascii(Kind::Open, 1);
        debug_assert_eq!(self.pos, body_start);
        if self.input.at(body_start..body_end).is_ascii() {
            self.push_ascii(
                Kind::Verb {
                    trim_start: 0,
                    trim_end: 0,
                },
                body_end - body_start,
            );
        } else {
            self.take_to(
                Kind::Verb {
                    trim_start: 0,
                    trim_end: 0,
                },
                body_end,
            );
        }
        self.push_ascii(Kind::Close, 1);
    }

    /// After `\begin{NAME}` of a verbatim environment, the text up to
    /// `\end{NAME}` is one token.
    pub(super) fn verbatim_environment(&mut self) {
        let bytes = self.bytes;
        let space_end = self.skip_spaces_from(self.pos);
        if bytes.get(space_end) != Some(&b'{') {
            return;
        }
        let name_start = space_end + 1;
        let mut name_end = None;
        for (chars_seen, (offset, ch)) in self.input.at(name_start..).char_indices().enumerate() {
            if ch == '}' {
                name_end = Some(name_start + offset);
                break;
            }
            if ch == '\n' || chars_seen >= MAX_NAME_LENGTH {
                break;
            }
        }
        let Some(name_end) = name_end else {
            return;
        };
        let name = self.input.at(name_start..name_end);
        let is_verbatim_env = weavon_ast::is_name!(
            name,
            "Verbatim"
                | "comment"
                | "lstlisting"
                | "minted"
                | "verbatim"
                | "filecontents"
                | "filecontents*"
        ) || (self.literate_haskell && name == "code");
        if !is_verbatim_env {
            return;
        }
        if space_end > self.pos {
            self.push_ascii(Kind::Space, space_end - self.pos);
        }
        self.push_ascii(Kind::Open, 1);
        self.take_to(Kind::Letters, name_end);
        self.push_ascii(Kind::Close, 1);
        let end_marker = format!("\\end{{{name}}}");
        let rest = self.input.at(self.pos..);
        let body_len = rest.find(&end_marker).unwrap_or(rest.len());
        let body_end = self.pos + body_len;
        self.take_to(Kind::Verbatim, body_end);
    }
}

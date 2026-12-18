//! Clean-room syntax definitions (`MIT OR Apache-2.0`), encoded by `build.rs`
//! in grouped zlib streams. The crate decodes each definition on first use.

use std::collections::BTreeMap;

use crate::syntax::{
    CharSet, Context, ContextName, ContextSwitch, KeywordAttr, KeywordList, ListItem, Matcher,
    NameMap, Re, Rule, RuleIndex, Syntax, standard_delims,
};
use crate::token::TokenType;

/// The licence of each clean-room syntax.
const LICENSE: &str = "MIT OR Apache-2.0";

/// The author of each clean-room syntax.
const AUTHOR: &str = "Weavon contributors (clean-room)";

/// Decodes one built-in definition (clean-room or pre-compiled KDE XML).
pub(crate) fn decode<'a>(
    name: &str,
    short_name: &str,
    path: &str,
    extensions: impl Iterator<Item = &'a str>,
    bytes: &[u8],
) -> Option<Syntax> {
    let mut r = Reader(bytes);
    let header_flags = r.u8()?;
    let (author, version, license, filename) = if header_flags & 1 != 0 {
        let author = r.str()?.to_string();
        let version = r.str()?.to_string();
        let license = r.str()?.to_string();
        let filename = path.rsplit(['/', '\\']).next().unwrap_or(path).to_string();
        (author, version, license, filename)
    } else {
        (
            AUTHOR.to_string(),
            "1".to_string(),
            LICENSE.to_string(),
            weavon_ast::join_text!(short_name.to_lowercase(), ".rs"),
        )
    };

    let mut delims = standard_delims();
    delims.extend(r.str()?.chars());
    for c in r.str()?.chars() {
        delims.remove(c);
    }

    let list_count = r.usize()?;
    // Each encoded keyword list needs at least two bytes.
    if list_count > r.0.len() / 2 {
        return None;
    }
    let mut lists = BTreeMap::new();
    for _ in 0..list_count {
        let list_name = r.str()?.to_string();
        let items = match r.u8()? {
            0 => {
                let joined = r.str()?;
                if joined.is_empty() {
                    Vec::new()
                } else {
                    joined
                        .split('\0')
                        .map(|word| ListItem::Item(word.to_string()))
                        .collect()
                }
            }
            1 => {
                let item_count = r.usize()?;
                if item_count > r.0.len() / 2 {
                    return None;
                }
                let mut items = Vec::with_capacity(item_count);
                for _ in 0..item_count {
                    match r.u8()? {
                        0 => items.push(ListItem::Item(r.str()?.to_string())),
                        1 => {
                            let syn = r.str()?.to_string();
                            let list = r.str()?.to_string();
                            items.push(ListItem::IncludeList(syn, list));
                        }
                        _ => return None,
                    }
                }
                items
            }
            _ => return None,
        };
        lists.insert(list_name, items);
    }

    let ctx_count = r.usize()?;
    // Each encoded context needs at least name, attribute, flags, line_end switch, and rule_count.
    if ctx_count > r.0.len() / 5 {
        return None;
    }
    let mut contexts = NameMap::default();
    let mut starting_context = String::new();
    for _ in 0..ctx_count {
        let context = decode_context(&mut r, name, &delims)?;
        if starting_context.is_empty() {
            starting_context.clone_from(&context.name);
        }
        contexts.insert(context.name.clone(), context);
    }

    if !r.0.is_empty() {
        return None;
    }

    Some(Syntax {
        name: name.to_string(),
        filename,
        short_name: short_name.to_string(),
        lists,
        contexts,
        author,
        version,
        license,
        extensions: extensions.map(str::to_owned).collect(),
        starting_context,
    })
}

fn decode_context(r: &mut Reader<'_>, syntax: &str, delims: &CharSet) -> Option<Context> {
    let name = r.str()?.to_string();
    let attribute = r.token()?;
    let ctx_flags = r.u8()?;
    let fallthrough = ctx_flags & 1 != 0;
    let dynamic = ctx_flags & 2 != 0;
    let has_line_empty = ctx_flags & 4 != 0;
    let has_fallthrough_ctx = ctx_flags & 8 != 0;
    let line_end_context = r.switch(syntax)?;
    let line_empty_context = if has_line_empty {
        r.switch(syntax)?
    } else {
        line_end_context.clone()
    };
    let fallthrough_context = if has_fallthrough_ctx {
        r.switch(syntax)?
    } else {
        Vec::new()
    };
    let rule_count = r.usize()?;
    // Every encoded rule consumes at least two bytes (tag plus payload/attribute).
    if rule_count > r.0.len() / 2 {
        return None;
    }
    let mut rules = Vec::new();
    rules.try_reserve_exact(rule_count).ok()?;
    for _ in 0..rule_count {
        rules.push(decode_rule(r, syntax, attribute, delims)?);
    }
    Some(Context {
        name,
        syntax: syntax.to_string(),
        rules,
        attribute,
        line_empty_context,
        line_end_context,
        fallthrough,
        fallthrough_context,
        dynamic,
        index: RuleIndex::default(),
    })
}

fn decode_rule(
    r: &mut Reader<'_>,
    syntax: &str,
    ctx_attr: TokenType,
    delims: &CharSet,
) -> Option<Rule> {
    let tag = r.u8()?;
    if tag == 13 {
        let target = r.str()?;
        return Some(Rule {
            matcher: Matcher::IncludeRules(context_name(syntax, target)),
            attribute: ctx_attr,
            include_attribute: false,
            word_delimiters: delims.clone(),
            dynamic: false,
            case_sensitive: true,
            children: Vec::new(),
            lookahead: false,
            first_non_space: false,
            column: None,
            context_switch: Vec::new(),
        });
    }

    let raw_re = if tag == 5 || tag == 19 {
        Some((r.str()?, tag == 19))
    } else {
        None
    };
    let raw_kw = if tag == 6 || tag == 7 {
        Some((tag == 6, r.str()?.to_string()))
    } else {
        None
    };
    let matcher_without_re_or_kw = match tag {
        0 => Some(Matcher::DetectChar(r.char()?)),
        1 => Some(Matcher::Detect2Chars(r.char()?, r.char()?)),
        2 => Some(Matcher::AnyChar(r.str()?.chars().collect())),
        3 => Some(Matcher::StringDetect(r.str()?.to_string())),
        4 => Some(Matcher::WordDetect(r.str()?.to_string())),
        5 | 6 | 7 | 19 => None,
        8 => Some(Matcher::LineContinue(r.char()?)),
        9 => Some(Matcher::DetectSpaces),
        10 => Some(Matcher::DetectIdentifier),
        11 => Some(Matcher::Int),
        12 => Some(Matcher::Float),
        14 => Some(Matcher::RangeDetect(r.char()?, r.char()?)),
        15 => Some(Matcher::HlCOct),
        16 => Some(Matcher::HlCHex),
        17 => Some(Matcher::HlCStringChar),
        18 => Some(Matcher::HlCChar),
        20 => {
            let syn = r.str()?;
            let ctx = r.str()?;
            let target_syn = if syn.is_empty() {
                syntax.to_string()
            } else {
                syn.to_string()
            };
            Some(Matcher::IncludeRules((target_syn, ctx.to_string())))
        }
        _ => return None,
    };

    let attribute = r.token()?;
    let flags = r.u8()?;
    let first_non_space = flags & 1 != 0;
    let dynamic = flags & 2 != 0;
    let insensitive = flags & 4 != 0;
    let lookahead = flags & 8 != 0;
    let column = if flags & 16 != 0 {
        Some(r.usize()?)
    } else {
        None
    };
    let include_attribute = flags & 32 != 0;
    let has_children = flags & 64 != 0;
    let custom_delims = flags & 128 != 0;
    let rule_delims = if custom_delims {
        let mut d = delims.clone();
        d.extend(r.str()?.chars());
        for c in r.str()?.chars() {
            d.remove(c);
        }
        d
    } else {
        delims.clone()
    };
    let context_switch = r.switch(syntax)?;
    let children = if has_children {
        let count = r.usize()?;
        if count > r.0.len() / 2 {
            return None;
        }
        let mut out = Vec::new();
        out.try_reserve_exact(count).ok()?;
        for _ in 0..count {
            out.push(decode_rule(r, syntax, attribute, delims)?);
        }
        out
    } else {
        Vec::new()
    };

    let matcher = match (matcher_without_re_or_kw, raw_re, raw_kw) {
        (Some(m), None, None) => m,
        (None, Some((pattern, minimal)), None) => Matcher::RegExpr(Box::new(Re::new(
            pattern.to_string(),
            !insensitive,
            minimal,
        ))),
        (None, None, Some((kw_case_sensitive, list))) => Matcher::Keyword(
            KeywordAttr {
                case_sensitive: kw_case_sensitive,
                delims: rule_delims.clone(),
            },
            KeywordList::Unresolved(list),
        ),
        _ => return None,
    };

    Some(Rule {
        matcher,
        attribute,
        include_attribute,
        word_delimiters: rule_delims,
        dynamic,
        case_sensitive: !insensitive,
        children,
        lookahead,
        first_non_space,
        column,
        context_switch,
    })
}

fn context_name(syntax: &str, target: &str) -> ContextName {
    match target.split_once("##") {
        Some((context, other)) => (other.to_string(), context.to_string()),
        None => (syntax.to_string(), target.to_string()),
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn u8(&mut self) -> Option<u8> {
        let (&first, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(first)
    }

    fn varint(&mut self) -> Option<u64> {
        let mut value = 0u64;
        let mut shift = 0u32;
        loop {
            let byte = self.u8()?;
            if shift >= 64 {
                return None;
            }
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
            shift += 7;
        }
    }

    fn usize(&mut self) -> Option<usize> {
        usize::try_from(self.varint()?).ok()
    }

    fn char(&mut self) -> Option<char> {
        let code = u32::try_from(self.varint()?).ok()?;
        char::from_u32(code)
    }

    fn str(&mut self) -> Option<&'a str> {
        let len = self.usize()?;
        let (head, tail) = self.0.split_at_checked(len)?;
        self.0 = tail;
        std::str::from_utf8(head).ok()
    }

    fn token(&mut self) -> Option<TokenType> {
        let index = usize::from(self.u8()?);
        TokenType::ALL.get(index).copied()
    }

    fn switch(&mut self, syntax: &str) -> Option<Vec<ContextSwitch>> {
        match self.u8()? {
            0 => Some(Vec::new()),
            1 => {
                let n = self.u8()?;
                Some(vec![ContextSwitch::Pop; usize::from(n)])
            }
            2 => {
                let target = self.str()?;
                Some(vec![ContextSwitch::Push(context_name(syntax, target))])
            }
            3 => {
                let n = self.u8()?;
                let target = self.str()?;
                let mut out = vec![ContextSwitch::Pop; usize::from(n)];
                out.push(ContextSwitch::Push(context_name(syntax, target)));
                Some(out)
            }
            4 => {
                let count = self.usize()?;
                if count > self.0.len() {
                    return None;
                }
                let mut out = Vec::with_capacity(count);
                for _ in 0..count {
                    match self.u8()? {
                        0 => out.push(ContextSwitch::Pop),
                        1 => {
                            let ctx = self.str()?.to_string();
                            out.push(ContextSwitch::Push((syntax.to_string(), ctx)));
                        }
                        2 => {
                            let syn = self.str()?.to_string();
                            let ctx = self.str()?.to_string();
                            out.push(ContextSwitch::Push((syn, ctx)));
                        }
                        _ => return None,
                    }
                }
                Some(out)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::regex::Regex;
    use crate::registry::Registry;
    use crate::token::TokenType::{DecVal, Normal, Operator};
    use crate::tokenizer::{
        REGEX_STEPS_PER_BYTE, lookup_context, tokenize, worst_regex_steps_per_byte,
    };

    /// Each rule of a syntax, with the child rules.
    fn rules(syntax: &Syntax) -> Vec<(&Context, &Rule)> {
        let mut out = Vec::new();
        for context in syntax.contexts.values() {
            let mut stack: Vec<&Rule> = context.rules.iter().collect();
            while let Some(rule) = stack.pop() {
                out.push((context, rule));
                stack.extend(rule.children.iter());
            }
        }
        out
    }

    /// The context targets of a syntax that the registry does not have:
    /// `IncludeRules`, pushes of rules, line ends and fallthroughs.
    fn dangling(registry: &Registry, syntax: &Syntax) -> Vec<String> {
        let resolves = |(syn, name): &ContextName| {
            registry
                .get(syn)
                .and_then(|s| lookup_context(s, name))
                .is_some()
        };
        let mut targets: Vec<(&str, &ContextName)> = Vec::new();
        for context in syntax.contexts.values() {
            for switch in context
                .line_end_context
                .iter()
                .chain(&context.line_empty_context)
                .chain(&context.fallthrough_context)
            {
                if let ContextSwitch::Push(target) = switch {
                    targets.push((&context.name, target));
                }
            }
        }
        for (context, rule) in rules(syntax) {
            if let Matcher::IncludeRules(target) = &rule.matcher {
                targets.push((&context.name, target));
            }
            for switch in &rule.context_switch {
                if let ContextSwitch::Push(target) = switch {
                    targets.push((&context.name, target));
                }
            }
        }
        let mut out: Vec<String> = targets
            .into_iter()
            .filter(|(_, target)| !resolves(target))
            .map(|(from, (syn, name))| format!("{} {from} -> {name}##{syn}", syntax.name))
            .collect();
        let list_exists = |syn: &str, list: &str| {
            registry
                .get(syn)
                .is_some_and(|s| s.lists.contains_key(list))
        };
        for (name, items) in &syntax.lists {
            for item in items {
                if let ListItem::IncludeList(syn, list) = item
                    && !list_exists(syn, list)
                {
                    out.push(format!("{} list {name} -> {list}##{syn}", syntax.name));
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }

    fn all_clean_syntaxes() -> Vec<Syntax> {
        crate::registry::clean_definitions().collect()
    }

    fn words_of<'a>(syntax: &'a Syntax, list: &str) -> Vec<&'a str> {
        let Some(items) = syntax.lists.get(list) else {
            unreachable!("missing list {list}");
        };
        items
            .iter()
            .filter_map(|item| match item {
                ListItem::Item(word) => Some(word.as_str()),
                ListItem::IncludeList(_, _) => None,
            })
            .collect()
    }

    #[test]
    fn stylesheet_keyword_order_matches_the_original_lists() {
        let registry = Registry::embedded();
        let Some(css) = registry.get("CSS") else {
            unreachable!("missing CSS syntax");
        };
        let Some(scss) = registry.get("SCSS") else {
            unreachable!("missing SCSS syntax");
        };
        for (words, expected) in [
            (words_of(scss, "colors"), 0xbcb897b2d891019e),
            (words_of(css, "values"), 0xd5984f20b96c16d4),
            (words_of(scss, "values"), 0xab972bfbc127f9d0),
            (words_of(css, "properties"), 0x7d9f4d71cb48910d),
            (words_of(scss, "properties"), 0xd9a975cc6ac341eb),
        ] {
            let bytes = words.iter().flat_map(|word| word.bytes().chain([0]));
            let hash = bytes.fold(0xcbf29ce484222325u64, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
            });
            assert_eq!(hash, expected);
        }
    }

    #[test]
    fn clean_syntaxes_have_the_clean_room_licence() {
        for syntax in all_clean_syntaxes() {
            assert_eq!(syntax.license(), "MIT OR Apache-2.0", "{}", syntax.name);
            assert_eq!(syntax.author, "Weavon contributors (clean-room)");
            assert!(syntax.context(&syntax.starting_context).is_some());
        }
    }

    /// The tokenizer reports a missing context only when it reaches the
    /// rule. This check finds each one before that.
    #[test]
    fn clean_targets_and_keyword_lists_resolve() {
        let registry = Registry::embedded();
        let mut missing = Vec::new();
        for syntax in all_clean_syntaxes() {
            missing.extend(dangling(registry, &syntax));
            for (context, rule) in rules(&syntax) {
                if let Matcher::Keyword(_, KeywordList::Unresolved(list)) = &rule.matcher
                    && !syntax.lists.contains_key(list)
                {
                    missing.push(format!("{} {}: list {list}", syntax.name, context.name));
                }
            }
        }
        assert_eq!(missing, Vec::<String>::new());
    }

    /// The contexts that the embedded definitions need from definitions
    /// that the crate does not have yet. Remove a row when a clean-room
    /// language adds the context.
    #[test]
    fn embedded_targets_that_do_not_resolve() {
        let registry = Registry::embedded();
        let missing: Vec<String> = registry
            .syntaxes()
            .flat_map(|s| dangling(registry, s))
            .collect();
        let syntaxes: std::collections::BTreeSet<&str> = missing
            .iter()
            .filter_map(|m| m.rsplit("##").next())
            .collect();
        assert_eq!(
            syntaxes.into_iter().collect::<Vec<_>>(),
            [""],
            "{missing:#?}"
        );
    }

    /// True when a repetition holds a repetition without a bound: such a
    /// pattern can take exponential time on a line that does not match.
    fn nested_repetition(re: &Regex, inside: bool) -> bool {
        match re {
            Regex::MatchSome(inner) => inside || nested_repetition(inner, true),
            Regex::MatchAlt(a, b) => nested_repetition(a, inside) || nested_repetition(b, inside),
            Regex::MatchConcat(parts) => parts.iter().any(|p| nested_repetition(p, inside)),
            Regex::AssertPositive(_, inner) | Regex::AssertNegative(_, inner) => {
                nested_repetition(inner, false)
            }
            Regex::MatchCapture(_, inner) | Regex::Possessive(inner) | Regex::Lazy(inner) => {
                nested_repetition(inner, inside)
            }
            _ => false,
        }
    }

    #[test]
    fn clean_regexes_compile_without_nested_repetition() {
        let mut bad = Vec::new();
        for syntax in all_clean_syntaxes() {
            for (context, rule) in rules(&syntax) {
                let Matcher::RegExpr(re) = &rule.matcher else {
                    continue;
                };
                match re.compiled_with(crate::regex::compile) {
                    Err(e) => bad.push(format!(
                        "{} {}: {}: {e}",
                        syntax.name, context.name, re.source
                    )),
                    Ok(compiled) if nested_repetition(&compiled.expression, false) => {
                        bad.push(format!(
                            "{} {}: {}: nested",
                            syntax.name, context.name, re.source
                        ));
                    }
                    Ok(_) => {}
                }
            }
        }
        assert_eq!(bad, Vec::<String>::new());
        assert!(nested("(a+)*b"));
    }

    fn nested(pattern: &str) -> bool {
        crate::regex::compile_expression(pattern, true, false)
            .is_ok_and(|re| nested_repetition(&re, false))
    }

    #[test]
    fn a_look_around_starts_a_new_repetition_scope() {
        assert!(!nested("(?:a|b(?!c*d))*"));
        assert!(nested("(?=(a+)*b)"));
    }

    /// A named fence opens its language only at the start of a line.
    #[test]
    fn named_fences_start_at_column_zero() {
        let registry = Registry::embedded();
        let second_line = |text: &str| -> Vec<TokenType> {
            let lines = registry
                .get("Markdown")
                .and_then(|syntax| tokenize(registry, syntax, text, 128).ok())
                .unwrap_or_default();
            lines
                .get(1)
                .map(|line| line.iter().map(|t| t.0).collect())
                .unwrap_or_default()
        };
        assert_eq!(
            second_line("```python\nx = 1\n```\n"),
            [Normal, Operator, Normal, DecVal]
        );
        assert_eq!(second_line("a ```python\nx = 1\n"), [Normal]);
    }

    /// Representative sample snippets for all 58 newly added clean-room languages.
    const NEW_LANGUAGE_SAMPLES: &[(&str, &str)] = &[
        ("abc", "X:1\nT:Scale\nK:C\n% comment\n|C D E F|G A B c|\n"),
        (
            "actionscript",
            "package { public class A { var x:int = 42; } }\n",
        ),
        (
            "ada",
            "-- comment\nprocedure Main is\n  X : Integer := 16#FF#;\nbegin\n  null;\nend Main;\n",
        ),
        (
            "agda",
            "module Main where\ndata Nat : Set where\n  zero : Nat\n",
        ),
        (
            "asn1",
            "Example DEFINITIONS ::= BEGIN\n  Item ::= SEQUENCE { id INTEGER }\nEND\n",
        ),
        (
            "asp",
            "<html><% Dim x : x = 1 : If x > 0 Then Response.Write(\"ok\") End If %></html>\n",
        ),
        (
            "ats",
            "fun fact (n: int): int = if n <= 1 then 1 else n * fact(n - 1)\n",
        ),
        (
            "boo",
            "# comment\ndef greet(name as string):\n    print \"hello\"\n",
        ),
        (
            "coldfusion",
            "<!--- comment ---><cfset x = 1><cfoutput>#x#</cfoutput>\n",
        ),
        (
            "context",
            "% comment\n\\starttext\nHello $x^2$.\n\\stoptext\n",
        ),
        (
            "crystal",
            "class Point\n  def initialize(@x : Int32)\n  end\nend\n",
        ),
        (
            "curry",
            "module Main where\nmain :: IO ()\nmain = putStrLn \"hi\"\n",
        ),
        (
            "debiancontrol",
            "Source: demo\nDepends: libc6 (>= 2.31), ${shlibs:Depends}\n",
        ),
        (
            "desktop",
            "[Desktop Entry]\nType=Application\nName=Demo\nExec=demo %F\n",
        ),
        (
            "djangotemplate",
            "{# note #}{% if user %}<p>{{ user.name|upper }}</p>{% endif %}\n",
        ),
        (
            "eiffel",
            "class HELLO\nfeature\n  make do print (\"hi\") end\nend\n",
        ),
        ("gap", "# comment\nf := function(x) return x + 1; end;\n"),
        (
            "gdscript",
            "@export var speed: float = 10.0\nfunc _ready() -> void:\n    pass\n",
        ),
        (
            "idl",
            "module Demo { interface Echo { string ping(in long n); }; };\n",
        ),
        (
            "idris",
            "module Main\nmain : IO ()\nmain = putStrLn \"hi\"\n",
        ),
        (
            "j",
            "NB. factorial\nf =: 3 : 'if. y <: 1 do. 1 else. y * f y - 1 end.'\n",
        ),
        (
            "jira",
            "h1. Title\n* item with {{code}} and [link|https://example.com]\n",
        ),
        ("jsp", "<%-- note --%><% String s = \"hi\"; %><p>${s}</p>\n"),
        ("k", "/ comment\nf:{if[x>0; x+1; 0]}\ns:`sym\n"),
        (
            "lex",
            "%{\n#include <stdio.h>\n%}\n%%\n[0-9]+ { return 1; }\n",
        ),
        (
            "lilypond",
            "\\version \"2.24.0\"\n\\relative c' { c4 d e f }\n",
        ),
        (
            "literatecurry",
            "Prose line\n> module Demo where\n> x :: Int\n> x = 1\n",
        ),
        (
            "mandoc",
            ".Dd December 1, 2026\n.Sh NAME\n.Nm demo\n.Nd example tool\n",
        ),
        (
            "mathematica",
            "(* comment *)\nf[x_] := Module[{y = 1}, Simplify[x + y]]\n",
        ),
        (
            "maxima",
            "/* comment */\nf(x) := if x > 0 then integrate(x^2, x) else %pi;\n",
        ),
        (
            "mediawiki",
            "== Heading ==\n[[Link|text]] {{Template|arg}} <!-- note -->\n",
        ),
        (
            "meson",
            "project('demo', 'c')\nexecutable('demo', 'main.c')\n",
        ),
        (
            "metafont",
            "% comment\nbeginchar(65, 10pt#, 10pt#, 0);\nnumeric x; x := 1;\nend;\n",
        ),
        (
            "modula3",
            "MODULE Main;\nVAR x: INTEGER := 42;\nBEGIN\nEND Main.\n",
        ),
        (
            "monobasic",
            "' comment\nModule Main\n  Sub Main()\n    Dim x As Integer = 1\n  End Sub\nEnd Module\n",
        ),
        ("noweb", "Prose [[x]]\n<<main>>=\nint x = 1;\n@\n"),
        (
            "ocamllex",
            "(* lex *)\nrule token = parse\n  | ['0'-'9']+ { 1 }\n  | eof { 0 }\n",
        ),
        (
            "ocamlyacc",
            "%token INT\n%start main\n%%\nmain: INT { $1 }\n",
        ),
        (
            "pascal",
            "program Demo;\nvar x: Integer;\nbegin\n  x := $10;\nend.\n",
        ),
        ("pike", "int main() { string s = \"hi\"; return 0; }\n"),
        (
            "postscript",
            "%%Title: Demo\n/inch { 72 mul } def\n1 inch 2 inch moveto showpage\n",
        ),
        (
            "povray",
            "#declare R = 1.5;\nsphere { <0, 1, 2>, R pigment { color rgb <1, 0, 0> } }\n",
        ),
        (
            "pure",
            "// comment\nlet x = 42;\nfact n = if n <= 1 then 1 else n * fact (n - 1);\n",
        ),
        (
            "purebasic",
            "; comment\nProcedure.i Add(a, b)\n  ProcedureReturn a + b\nEndProcedure\n",
        ),
        (
            "q",
            "/ comment\nt:([]a:1 2; b:`x`y)\nselect sum a by b from t\n",
        ),
        (
            "relaxng",
            "<!-- schema --><grammar><start><element name=\"doc\"><text/></element></start></grammar>\n",
        ),
        ("relaxngcompact", "# schema\nstart = element doc { text }\n"),
        (
            "roff",
            ".\\\" comment\n.TH DEMO 1\n.SH NAME\n\\fBdemo\\fR \\- tool\n",
        ),
        ("rtf", "{\\rtf1\\ansi{\\b Hello} \\'e9}\n"),
        (
            "sci",
            "// comment\nfunction y = f(x)\n  y = x' + %pi;\nendfunction\n",
        ),
        (
            "sgml",
            "<!DOCTYPE doc><!-- note --><doc id=\"1\">hi &amp; bye</doc>\n",
        ),
        (
            "stata",
            "* comment\nlocal n = 10\ngenerate double y = `n' + 1\n",
        ),
        (
            "texinfo",
            "@c comment\n@node Top\n@chapter Intro\nUse @code{weavon}.\n",
        ),
        ("textile", "h1. Heading\n* item with @code@ and [1]\n"),
        (
            "tlaplus",
            "---- MODULE Demo ----\nVARIABLE x\nInit == x = 0 /\\ TRUE\n====\n",
        ),
        (
            "xorg",
            "# config\nSection \"Device\"\n  Identifier \"GPU0\"\n  Option \"DRI\" \"true\"\nEndSection\n",
        ),
        (
            "xul",
            "<!-- ui --><window title=\"Demo\"><button label=\"OK\"/></window>\n",
        ),
        (
            "yacc",
            "%{\nint yylex(void);\n%}\n%token NUM\n%%\nexpr: NUM { $$ = $1; };\n",
        ),
    ];

    #[test]
    fn all_new_languages_resolve_and_tokenize_cleanly() {
        let registry = Registry::embedded();
        assert_eq!(NEW_LANGUAGE_SAMPLES.len(), 58);
        assert_eq!(registry.language_names().len(), 194);
        for &(lang, sample) in NEW_LANGUAGE_SAMPLES {
            let syntax = registry
                .lookup(lang)
                .unwrap_or_else(|| unreachable!("missing language: {lang}"));
            assert_eq!(syntax.short_name().to_lowercase(), lang);
            let lines = tokenize(registry, syntax, sample, 128)
                .unwrap_or_else(|e| unreachable!("tokenize failed for {lang}: {e}"));
            assert!(!lines.is_empty(), "{lang}: produced no lines");
            let has_styled = lines
                .iter()
                .flatten()
                .any(|(kind, text)| *kind != Normal && !text.is_empty());
            assert!(
                has_styled,
                "{lang}: tokenized only Normal tokens: {lines:?}"
            );
        }
    }

    /// The units of the adversarial lines. They open the constructs of the
    /// languages: strings, comments, templates, nesting.
    const ADVERSARIAL: &[&str] = &[
        "a",
        "1",
        " ",
        "\t",
        "\"",
        "'",
        "`",
        "/",
        "*",
        "\\",
        "(",
        "{",
        "[",
        "<",
        "$",
        "#",
        "-",
        ".",
        "=",
        "_",
        "@",
        "%",
        "!",
        "|",
        "a1",
        "0x",
        "1e",
        "\"a",
        "'a",
        "/*",
        "//",
        "{-",
        "--",
        "${",
        "f\"",
        "r'",
        "<a",
        "\\\"",
        "a.",
        "1.",
        "#{",
        "/a",
        "a(",
        "``",
        ")",
        "01",
        "0_",
        "[[",
        "[=[",
        "--[[",
        "$$",
        "$a$",
        "<<<",
        "<<'",
        "<<\"",
        "q{",
        "qq{",
        "m/",
        "s/",
        "@\"",
        "$\"",
        "\"\"\"",
        "#[",
        "@@",
        "::",
        "<?php",
        "?>",
        "__attribute__((",
        "AS $$",
        "DO $a$",
        "(*",
        "/+",
        "%{",
        "16#",
        "8'h",
        "#|",
    ];

    /// Each clean syntax runs over a line of 16 KiB of each unit and over a
    /// line of 128 KiB of all units. The regular expression work of each
    /// line stays far below the line budget, so the budget never changes a
    /// token. Work that grows faster than the line shows as many steps per
    /// byte already at 16 KiB. Deep nesting ends with the context stack
    /// error, and the writer then gives plain code.
    #[test]
    fn adversarial_lines_stay_within_the_budget() {
        let registry = Registry::embedded();
        let mixed = ADVERSARIAL
            .concat()
            .repeat((1 << 17) / ADVERSARIAL.concat().len());
        let mut lines: Vec<(String, String)> = ADVERSARIAL
            .iter()
            .map(|unit| (format!("{unit:?}"), unit.repeat((1 << 14) / unit.len())))
            .collect();
        lines.push(("all units".to_string(), mixed));
        let names: Vec<String> = crate::registry::clean_definitions()
            .map(|syntax| syntax.name)
            .collect();
        // Each syntax runs in its own thread.
        let bad: Vec<String> = std::thread::scope(|scope| {
            let handles: Vec<_> = names
                .iter()
                .map(|name| {
                    let lines = &lines;
                    scope.spawn(move || {
                        let Some(syntax) = registry.get(name) else {
                            return vec![format!("{name} is not in the registry")];
                        };
                        let mut bad = Vec::new();
                        for (unit, line) in lines {
                            match worst_regex_steps_per_byte(registry, syntax, line) {
                                Ok(steps) if steps <= REGEX_STEPS_PER_BYTE / 4 => {}
                                Err(e) if e.starts_with("Context stack deeper than 128") => {}
                                other => bad.push(format!("{name} {unit}: {other:?}")),
                            }
                        }
                        bad
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| {
                    h.join()
                        .unwrap_or_else(|_| vec!["a thread failed".to_string()])
                })
                .collect()
        });
        assert_eq!(bad, Vec::<String>::new());
    }

    #[test]
    fn corrupt_header_with_huge_rule_count_returns_none_without_panicking() {
        let decode =
            |bytes: &[u8]| super::decode("Corrupt", "corrupt", "", std::iter::empty(), bytes);
        // header_flags=0, delims_add="", delims_rem="", list_count=0, ctx_count=1,
        // ctx_name="a", attr=0 (Normal), ctx_flags=0, line_end_switch=0 (Stay),
        // rule_count = 0x00ff_ffff_ffff (encoded as 7-byte varint, far larger than remaining bytes).
        let corrupt = [
            0,    // header_flags = clean
            0,    // delims_add len = 0
            0,    // delims_rem len = 0
            0,    // list_count = 0
            1,    // ctx_count = 1
            1,    // ctx_name len = 1
            b'a', // ctx_name = "a"
            0,    // attribute = Normal
            0,    // ctx_flags = 0
            0,    // line_end_context = Stay
            0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x3f, // huge rule_count
        ];
        assert!(decode(&corrupt).is_none());

        // Also reject out-of-range list_count and ctx_count cleanly.
        let huge_lists = [0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0x0f];
        assert!(decode(&huge_lists).is_none());
        let huge_ctxs = [0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0x0f];
        assert!(decode(&huge_ctxs).is_none());
    }

    #[test]
    fn haskell_functions_and_js_ts_builtins_match_pandoc() {
        use crate::token::TokenType::{BuiltIn, Constant, Function, Preprocessor};

        let registry = Registry::embedded();

        // Haskell standard library functions highlight as Function (`fu`).
        let hs = registry.lookup("haskell").expect("haskell syntax");
        for name in [
            "approxRational",
            "inRange",
            "isAlphaNum",
            "isAscii",
            "isControl",
            "isHexDigit",
            "isOctDigit",
            "isPrint",
            "lexDigits",
            "lexLitChar",
            "rangeSize",
            "readDec",
            "readFloat",
            "readHex",
            "readInt",
            "readLitChar",
            "readOct",
            "readSigned",
            "showInt",
            "showLitChar",
            "showSigned",
        ] {
            let lines = tokenize(registry, hs, name, 128).expect("tokenize haskell");
            assert_eq!(lines, vec![vec![(Function, name.to_owned())]], "{name}");
        }

        // JavaScript builtins, constant-vs-call disambiguation, and uneval().
        let js = registry.lookup("javascript").expect("javascript syntax");
        for builtin in ["InternalError", "SIMD", "EventEmitter", "Stream", "Socket"] {
            let lines = tokenize(registry, js, builtin, 128).expect("tokenize js");
            assert_eq!(
                lines,
                vec![vec![(BuiltIn, builtin.to_owned())]],
                "{builtin}"
            );
        }
        let pi_const = tokenize(registry, js, "PI", 128).expect("tokenize js PI");
        assert_eq!(pi_const, vec![vec![(Constant, "PI".to_owned())]]);
        let pi_call = tokenize(registry, js, "PI()", 128).expect("tokenize js PI()");
        assert_eq!(
            pi_call,
            vec![vec![(Function, "PI".to_owned()), (Normal, "()".to_owned()),]]
        );
        let uneval_call = tokenize(registry, js, "uneval(x)", 128).expect("tokenize js uneval");
        assert_eq!(uneval_call[0][0], (Preprocessor, "uneval".to_owned()));

        // TypeScript inherits `functions##JavaScript` and Node/ES builtins.
        let ts = registry.lookup("typescript").expect("typescript syntax");
        for func in ["parseInt", "setTimeout", "eval", "require", "uneval"] {
            let code = format!("{func}(x)");
            let lines = tokenize(registry, ts, &code, 128).expect("tokenize ts");
            assert_eq!(
                lines[0][0],
                (Preprocessor, func.to_owned()),
                "typescript {func}"
            );
        }
        for builtin in ["EventEmitter", "InternalError", "Stream"] {
            let lines = tokenize(registry, ts, builtin, 128).expect("tokenize ts");
            assert_eq!(
                lines,
                vec![vec![(BuiltIn, builtin.to_owned())]],
                "typescript {builtin}"
            );
        }
    }
}

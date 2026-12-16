//! Clean-room SystemVerilog, from IEEE 1800 and black-box runs of the
//! oracle.
//!
//! A directive at column 0 that IEEE 1800 does not define is
//! `Preprocessor` to the end of its line, and a final `\` continues it.
//! After `import`, the rest of the line is `Normal` up to `function` or
//! `task`, except `context` and `pure`. A `.name` after a character other
//! than a word character, `$`, `{` or `}` is `Attribute` together with that
//! character. A string continues on the next line after a final `\`.

use super::{Lang, M, Switch::*, common, opts, verilog};
use crate::syntax::Syntax;
use crate::token::TokenType::*;

#[cold]
pub(crate) fn syntax() -> Syntax {
    let lang = Lang::new(super::SYSTEMVERILOG)
        .weak_delims("$")
        .list("control", CONTROL)
        .list("keywords", KEYWORDS)
        .list("types", TYPES)
        .list("errors", &["deassign", "defparam"])
        .list("other", &["data", "randomize"])
        .list("import", &["import"])
        .list("import qualifiers", &["context", "pure"])
        .list("subroutines", &["function", "task"])
        .context("Normal", Normal, |c| {
            let c = common::slash_comments(c)
                .rule(M::Re(r"[^\w${}]\.[A-Za-z_][\w$]*"), Attribute, Stay)
                .rule(M::Re(DIRECTIVES), Preprocessor, Stay)
                .rule_with(
                    M::Re(r"`[A-Za-z_]\w*"),
                    Preprocessor,
                    Push("Directive"),
                    opts().column(0),
                )
                .rule(M::Re(r"`[A-Za-z_]\w*"), Preprocessor, Stay)
                .rule(M::Re(r"begin\s*:"), ControlFlow, Push("Block Name"))
                .rule(M::Kw("import"), Keyword, Push("Import"))
                .rule(M::Kw("control"), ControlFlow, Stay)
                .rule(M::Kw("keywords"), Keyword, Stay)
                .rule(M::Kw("types"), DataType, Stay)
                .rule(M::Kw("errors"), Error, Stay)
                .rule(M::Kw("other"), Other, Stay)
                .rule(M::Re(verilog::SYSTEM_NAME), BuiltIn, Stay)
                .rule(M::Re(verilog::FUNCTION), Function, Stay)
                .rule(M::Char('"'), String, Push("String"));
            verilog::numbers(c).rule(M::Ident, Normal, Stay).rule(
                M::AnyOf(verilog::OPERATORS),
                Operator,
                Stay,
            )
        })
        .context("Directive", Preprocessor, |c| verilog::directive(c, Stay))
        .context("Import", Normal, |c| {
            c.rule(M::Kw("import qualifiers"), Keyword, Stay)
                .rule(M::Kw("subroutines"), ControlFlow, Pop(1))
                .line_end(Pop(1))
        })
        .context("Block Name", DataType, |c| {
            c.rule(M::Re(r"\s*\S+"), DataType, Pop(1)).line_end(Pop(1))
        })
        .context("String", String, |c| {
            c.rule(M::Re(verilog::ESCAPE), Char, Stay)
                .rule(M::LineContinue('\\'), String, Stay)
                .rule(M::Char('"'), String, Pop(1))
                .line_end(Pop(1))
        });
    common::slash_comment_contexts(lang).build()
}

const DIRECTIVES: &str = concat!(
    r"`(?:__FILE__|__LINE__|begin_keywords|celldefine|default_nettype|define|else|elsif|",
    r"end_keywords|endcelldefine|endif|ifdef|ifndef|include|line|nounconnected_drive|",
    r"pragma|resetall|timescale|unconnected_drive|undef|undefineall)\b",
);

const CONTROL: &[&str] = &[
    "always",
    "always_comb",
    "always_ff",
    "always_latch",
    "begin",
    "break",
    "case",
    "casex",
    "casez",
    "checker",
    "class",
    "clocking",
    "config",
    "continue",
    "covergroup",
    "default",
    "do",
    "else",
    "end",
    "endcase",
    "endchecker",
    "endclass",
    "endclocking",
    "endconfig",
    "endfunction",
    "endgenerate",
    "endgroup",
    "endinterface",
    "endmodule",
    "endpackage",
    "endprimitive",
    "endprogram",
    "endproperty",
    "endsequence",
    "endspecify",
    "endtable",
    "endtask",
    "final",
    "for",
    "foreach",
    "forever",
    "fork",
    "function",
    "generate",
    "if",
    "initial",
    "interface",
    "join",
    "join_any",
    "join_none",
    "macromodule",
    "matches",
    "module",
    "package",
    "primitive",
    "priority",
    "program",
    "property",
    "randcase",
    "randsequence",
    "repeat",
    "return",
    "sequence",
    "specify",
    "table",
    "task",
    "unique",
    "while",
];

const TYPES: &[&str] = &[
    "automatic",
    "bit",
    "byte",
    "chandle",
    "const",
    "enum",
    "event",
    "inout",
    "input",
    "int",
    "integer",
    "localparam",
    "logic",
    "longint",
    "null",
    "output",
    "packed",
    "parameter",
    "real",
    "realtime",
    "ref",
    "reg",
    "scalared",
    "shortint",
    "shortreal",
    "signed",
    "specparam",
    "static",
    "string",
    "struct",
    "supply0",
    "supply1",
    "tagged",
    "time",
    "tri",
    "tri0",
    "tri1",
    "triand",
    "trior",
    "trireg",
    "type",
    "typedef",
    "union",
    "unsigned",
    "uwire",
    "var",
    "vectored",
    "void",
    "wand",
    "wire",
    "wor",
];

const KEYWORDS: &[&str] = &[
    "accept_on",
    "alias",
    "and",
    "assert",
    "assign",
    "assume",
    "before",
    "bind",
    "bins",
    "binsof",
    "buf",
    "bufif0",
    "bufif1",
    "cell",
    "cmos",
    "constraint",
    "context",
    "cover",
    "coverpoint",
    "cross",
    "design",
    "disable",
    "dist",
    "edge",
    "eventually",
    "expect",
    "export",
    "extends",
    "extern",
    "first_match",
    "force",
    "forkjoin",
    "fs",
    "genvar",
    "global",
    "highz0",
    "highz1",
    "iff",
    "ifnone",
    "ignore_bins",
    "illegal_bins",
    "implies",
    "incdir",
    "include",
    "inside",
    "instance",
    "intersect",
    "large",
    "let",
    "liblist",
    "library",
    "local",
    "medium",
    "modport",
    "ms",
    "nand",
    "negedge",
    "new",
    "nexttime",
    "nmos",
    "nor",
    "noshowcancelled",
    "not",
    "notif0",
    "notif1",
    "ns",
    "or",
    "pmos",
    "posedge",
    "protected",
    "ps",
    "pull0",
    "pull1",
    "pulldown",
    "pullup",
    "pulsestyle_ondetect",
    "pulsestyle_onevent",
    "pure",
    "rand",
    "randc",
    "rcmos",
    "reject_on",
    "release",
    "restrict",
    "rnmos",
    "rpmos",
    "rtran",
    "rtranif0",
    "rtranif1",
    "s",
    "s_always",
    "s_eventually",
    "s_nexttime",
    "s_until",
    "s_until_with",
    "showcancelled",
    "small",
    "solve",
    "step",
    "strong",
    "strong0",
    "strong1",
    "super",
    "sync_accept_on",
    "sync_reject_on",
    "this",
    "throughout",
    "timeprecision",
    "timeunit",
    "tran",
    "tranif0",
    "tranif1",
    "unique0",
    "until",
    "until_with",
    "untyped",
    "us",
    "use",
    "virtual",
    "wait",
    "wait_order",
    "weak",
    "weak0",
    "weak1",
    "wildcard",
    "with",
    "within",
    "xnor",
    "xor",
];

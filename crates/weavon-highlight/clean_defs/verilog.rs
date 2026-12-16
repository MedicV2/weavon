//! Clean-room Verilog, from IEEE 1364 and black-box runs of the oracle.
//!
//! The oracle puts the IEEE 1364 keywords in four classes. Block and
//! control words are `ControlFlow`, and net, variable, gate and port words
//! are `DataType`. Drive strengths are `BaseN`, and the other words are
//! `Keyword`. A directive at column 0 is `Preprocessor` to the end of its
//! line. Comments inside it are `Comment`, and quoted or angle paths are
//! `Float`. A directive word elsewhere is `Preprocessor` alone. A `$name`
//! is `BuiltIn`, a name before `(` is `Function`, a `.name` chain is
//! `Attribute`, and the label after `begin :` or `fork :` is `DataType`.
//! As the first text of a line, names up to a `:` (such as `IDLE:` or
//! `A, B:`) are `DecVal`. Based numbers take a lowercase base letter only,
//! and `*` is not an operator.

use super::{Ctx, Lang, M, Switch, Switch::*, common, opts};
use crate::syntax::Syntax;
use crate::token::TokenType::*;

#[cold]
pub(crate) fn syntax() -> Syntax {
    let lang = Lang::new(super::VERILOG)
        .weak_delims("$")
        .list("control", CONTROL)
        .list("keywords", KEYWORDS)
        .list("types", TYPES)
        .list("strengths", STRENGTHS)
        .context("Normal", Normal, |c| {
            common::slash_comments(c)
                .rule_with(
                    M::Re(r"`[A-Za-z_]\w*"),
                    Preprocessor,
                    Push("Directive"),
                    opts().column(0),
                )
                .rule(M::Re(r"`[A-Za-z_]\w*"), Preprocessor, Stay)
                .rule(
                    M::Re(r"(?:begin|fork)\s*:"),
                    ControlFlow,
                    Push("Block Name"),
                )
                .rule(M::Kw("control"), ControlFlow, Stay)
                .rule(M::Kw("keywords"), Keyword, Stay)
                .rule(M::Kw("types"), DataType, Stay)
                .rule(M::Kw("strengths"), BaseN, Stay)
                .rule_with(
                    M::Re(r"[A-Za-z_][\w \t,]*:"),
                    DecVal,
                    Stay,
                    opts().first_non_space(),
                )
                .rule(M::Re(SYSTEM_NAME), BuiltIn, Stay)
                .rule(M::Re(FUNCTION), Function, Stay)
                .rule(M::Char('"'), String, Push("String"))
                .include("Numbers")
                .rule(M::Re(r"\.[A-Za-z_][\w$]*"), Attribute, Stay)
                .rule(M::Ident, Normal, Stay)
                .rule(M::AnyOf(OPERATORS), Operator, Stay)
        })
        .context("Directive", Preprocessor, |c| {
            directive(c, PopPush(1, "Continued Line"))
        })
        .context("String", String, |c| {
            c.rule(M::Re(ESCAPE), Char, Stay)
                .rule(M::LineContinue('\\'), String, PopPush(1, "Continued Line"))
                .rule(M::Char('"'), String, Pop(1))
                .line_end(Pop(1))
        })
        .context("Continued Line", Normal, |c| c.line_end(Pop(1)))
        .context("Block Name", DataType, |c| {
            c.rule(M::Re(r"[\w$]+"), DataType, Pop(1)).line_end(Pop(1))
        })
        .context("Numbers", Normal, numbers);
    common::slash_comment_contexts(lang).build()
}

pub(super) const ESCAPE: &str = r#"\\(?:[abefnrtv?"'\\]|0[0-7]*|[xX][0-9a-fA-F]+)"#;

pub(super) const SYSTEM_NAME: &str = r"\$[A-Za-z_][\w$]*";

pub(super) const FUNCTION: &str = r"[A-Za-z_]\w*(?=\s*\()";

pub(super) const OPERATORS: &str = "!%&()+,-:;<=>?@[]^{}|~/";

/// The rules of the rest of a line after a directive at column 0. A final
/// `\` takes the switch `continued`.
#[cold]
pub(super) fn directive(c: Ctx, continued: Switch) -> Ctx {
    c.rule(M::Str("//"), Comment, PopPush(1, "Line Comment"))
        .rule(M::Str("/*"), Comment, Push("Block Comment"))
        .rule(M::Re(r#""[^"]*""#), Float, Stay)
        .rule(M::Re(r"<[^>]*>"), Float, Stay)
        .rule(M::LineContinue('\\'), Preprocessor, continued)
        .line_end(Pop(1))
}

#[cold]
pub(super) fn numbers(c: Ctx) -> Ctx {
    c.rule(M::Re(r"[0-9_]*'b[01xXzZ_]+"), BaseN, Stay)
        .rule(M::Re(r"[0-9_]*'o[0-7xXzZ_]+"), BaseN, Stay)
        .rule(M::Re(r"[0-9_]*'d[0-9xXzZ_]+"), BaseN, Stay)
        .rule(M::Re(r"[0-9_]*'h[0-9a-fA-FxXzZ_]+"), BaseN, Stay)
        .rule(M::Re(r"#[0-9_]+"), BaseN, Stay)
        .rule(M::Float, Float, Stay)
        .rule(M::Int, DecVal, Stay)
}

const CONTROL: &[&str] = &[
    "always",
    "begin",
    "case",
    "casex",
    "casez",
    "config",
    "default",
    "else",
    "end",
    "endcase",
    "endconfig",
    "endfunction",
    "endgenerate",
    "endmodule",
    "endspecify",
    "endtable",
    "endtask",
    "for",
    "forever",
    "fork",
    "function",
    "generate",
    "if",
    "initial",
    "join",
    "macromodule",
    "module",
    "repeat",
    "specify",
    "table",
    "task",
    "while",
];

const KEYWORDS: &[&str] = &[
    "assign",
    "cell",
    "deassign",
    "defparam",
    "design",
    "disable",
    "edge",
    "force",
    "ifnone",
    "instance",
    "liblist",
    "library",
    "negedge",
    "posedge",
    "release",
    "specparam",
    "use",
    "wait",
];

const TYPES: &[&str] = &[
    "and",
    "automatic",
    "buf",
    "bufif0",
    "bufif1",
    "cmos",
    "event",
    "genvar",
    "inout",
    "input",
    "integer",
    "localparam",
    "nand",
    "nmos",
    "nor",
    "not",
    "notif0",
    "notif1",
    "or",
    "output",
    "parameter",
    "pmos",
    "pulldown",
    "pullup",
    "rcmos",
    "real",
    "realtime",
    "reg",
    "rnmos",
    "rpmos",
    "rtran",
    "rtranif0",
    "rtranif1",
    "scalared",
    "signed",
    "supply0",
    "supply1",
    "time",
    "tran",
    "tranif0",
    "tranif1",
    "tri",
    "tri0",
    "tri1",
    "triand",
    "trior",
    "trireg",
    "vectored",
    "wand",
    "wire",
    "wor",
    "xnor",
    "xor",
];

const STRENGTHS: &[&str] = &[
    "highz0", "highz1", "large", "medium", "pull0", "pull1", "small", "strong0", "strong1",
    "weak0", "weak1",
];

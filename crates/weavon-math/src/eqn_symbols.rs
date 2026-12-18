//! Symbol spellings observed in <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> output.

pub(crate) fn name(text: &str) -> Option<&'static str> {
    crate::symbols::eqn_name(text)
}

pub(crate) fn builtin_function(text: &str) -> bool {
    weavon_ast::is_name!(
        text,
        "cos"
            | "cosh"
            | "exp"
            | "lim"
            | "ln"
            | "log"
            | "max"
            | "min"
            | "sin"
            | "sinh"
            | "tan"
            | "tanh"
    )
}

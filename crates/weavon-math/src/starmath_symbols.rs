//! Names for symbols that StarMath writes as commands.

pub(crate) fn named(text: &str) -> Option<&'static str> {
    crate::symbols::starmath_name(text)
}

pub(crate) fn greek(text: &str) -> Option<String> {
    const NAMES: &str = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau upsilon phi chi psi omega";
    let mut letters = text.chars();
    let letter = letters.next()?;
    if letters.next().is_some() {
        return None;
    }
    match letter {
        'ε' => Some("%ivarepsilon".into()),
        'φ' => Some("%ivarphi".into()),
        'α'..='ω' if letter != 'ς' => {
            let index = (letter as usize - 'α' as usize) - usize::from(letter > 'ς');
            Some(weavon_ast::join_text!("%i", NAMES.split(' ').nth(index)?))
        }
        'Α'..='Ω' if letter != '\u{03a2}' => {
            let index = (letter as usize - 'Α' as usize) - usize::from(letter > '\u{03a2}');
            Some(weavon_ast::join_text!(
                "%",
                NAMES.split(' ').nth(index)?.to_ascii_uppercase()
            ))
        }
        _ => Some(
            match letter {
                'ϵ' => "%iepsilon",
                'ϑ' => "%ivartheta",
                'ϕ' => "%iphi",
                'ϖ' => "%ivarpi",
                'ϱ' | '𝜚' => "%ivarrho",
                'ς' | '𝜍' => "%ivarsigma",
                _ => return None,
            }
            .into(),
        ),
    }
}

pub(crate) fn delimiter(text: &str, left: bool) -> &str {
    match text {
        "" => "none",
        "{" => "lbrace",
        "}" => "rbrace",
        "⟨" => "langle",
        "⟩" => "rangle",
        "|" | "∣" if left => "lline",
        "|" | "∣" => "rline",
        "∥" | "‖" if left => "ldline",
        "∥" | "‖" => "rdline",
        _ => text,
    }
}

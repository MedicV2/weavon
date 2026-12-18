//! The conversion mode: strict <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> compatibility or native Weavon
//! behaviour (ADR 28 and ADR 34 item 1).

use weavon_ast::slicing::SliceExt as _;

/// The behaviour that a conversion follows.
///
/// The command line resolves the mode one time, before it reads a defaults
/// file. Readers and writers get plain options and do not read the mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CompatMode {
    /// Byte-identical output and messages with <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. A library caller
    /// gets this mode by default, so that no behaviour changes without a
    /// request.
    #[default]
    Pandoc3_14,
    /// The improved Weavon behaviour, with the `x_` extensions, spans and
    /// structured diagnostics.
    Native,
}

impl CompatMode {
    /// Returns the mode for a `--compat` value: `pandoc-<!-- fact:pandoc_version_num -->3.14<!-- /fact -->`, `pandoc-3.13`
    /// (compatibility alias), or `pandoc` for compat mode, `native` or
    /// `weavon` for native mode.
    pub fn parse(value: &str) -> Option<Self> {
        weavon_ast::match_name! { value,
            "pandoc-3.14" | "pandoc-3.13" | "pandoc" => Some(Self::Pandoc3_14),
            "native" | "weavon" => Some(Self::Native),
            _ => None,
        }
    }

    /// Returns the default mode for the name that started the program
    /// (`argv[0]`).
    ///
    /// The directory part and a `.exe` suffix do not count. The Pandoc
    /// program names `pandoc`, `pandoc-lua`, `pandoc-server` and
    /// `pandoc-server.cgi` select compat mode. Each other name selects
    /// native mode.
    pub fn for_program_name(name: &str) -> Self {
        let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
        let base = match base.len().checked_sub(4) {
            Some(cut)
                if base.is_char_boundary(cut) && base.at(cut..).eq_ignore_ascii_case(".exe") =>
            {
                base.at(..cut)
            }
            _ => base,
        };
        weavon_ast::match_name! { base,
            "pandoc" | "pandoc-lua" | "pandoc-server" | "pandoc-server.cgi" => Self::Pandoc3_14,
            _ => Self::Native,
        }
    }

    /// Returns the canonical `--compat` value: `pandoc-<!-- fact:pandoc_version_num -->3.14<!-- /fact -->` or `native`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pandoc3_14 => "pandoc-3.14",
            Self::Native => "native",
        }
    }

    /// Returns `true` for [`CompatMode::Native`].
    pub fn is_native(self) -> bool {
        self == Self::Native
    }

    /// Returns `true` for [`CompatMode::Pandoc3_14`].
    pub fn is_compat(self) -> bool {
        self == Self::Pandoc3_14
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_compat_mode() {
        assert_eq!(CompatMode::default(), CompatMode::Pandoc3_14);
        assert!(CompatMode::default().is_compat());
        assert!(!CompatMode::default().is_native());
        assert!(CompatMode::Native.is_native());
    }

    #[test]
    fn parses_each_compat_value() {
        assert_eq!(
            CompatMode::parse("pandoc-3.14"),
            Some(CompatMode::Pandoc3_14)
        );
        assert_eq!(
            CompatMode::parse("pandoc-3.13"),
            Some(CompatMode::Pandoc3_14)
        );
        assert_eq!(CompatMode::parse("pandoc"), Some(CompatMode::Pandoc3_14));
        assert_eq!(CompatMode::parse("native"), Some(CompatMode::Native));
        assert_eq!(CompatMode::parse("weavon"), Some(CompatMode::Native));
        assert_eq!(CompatMode::parse("pandoc-3.12"), None);
        assert_eq!(CompatMode::parse(""), None);
        for mode in [CompatMode::Pandoc3_14, CompatMode::Native] {
            assert_eq!(CompatMode::parse(mode.as_str()), Some(mode));
        }
    }

    #[test]
    fn the_program_name_selects_the_default_mode() {
        for name in [
            "pandoc",
            "pandoc-lua",
            "pandoc-server",
            "pandoc-server.cgi",
            "/usr/local/bin/pandoc",
            "C:\\bin\\pandoc.EXE",
            "pandoc.exe",
        ] {
            assert_eq!(
                CompatMode::for_program_name(name),
                CompatMode::Pandoc3_14,
                "{name}"
            );
        }
        for name in [
            "weavon",
            "weavon-server",
            "weavon-server.cgi",
            "/opt/weavon",
            "weavon.exe",
            "pandocx",
            "",
        ] {
            assert_eq!(
                CompatMode::for_program_name(name),
                CompatMode::Native,
                "{name}"
            );
        }
    }
}

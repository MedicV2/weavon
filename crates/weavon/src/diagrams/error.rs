//! Structured errors of the Mermaid parsers.

use std::fmt;

/// A Mermaid parse error with its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParseError {
    /// The 1-based source line, when known.
    pub(crate) line: Option<usize>,
    /// The problem without the line prefix.
    pub(crate) message: String,
}

impl ParseError {
    /// An error at `line`.
    pub(crate) fn syntax(line: usize, message: impl Into<String>) -> ParseError {
        ParseError {
            line: Some(line),
            message: message.into(),
        }
    }

    /// An error without a line.
    pub(crate) fn plain(message: impl Into<String>) -> ParseError {
        ParseError {
            line: None,
            message: message.into(),
        }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "line {line}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl From<String> for ParseError {
    fn from(message: String) -> ParseError {
        ParseError::plain(message)
    }
}

impl From<&str> for ParseError {
    fn from(message: &str) -> ParseError {
        ParseError::plain(message)
    }
}

impl From<crate::StrErr> for ParseError {
    fn from(error: crate::StrErr) -> ParseError {
        ParseError::plain(*error.0)
    }
}

impl From<ParseError> for crate::StrErr {
    fn from(error: ParseError) -> crate::StrErr {
        crate::StrErr(Box::new(error.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_keeps_the_line_prefix() {
        assert_eq!(ParseError::syntax(3, "bad").to_string(), "line 3: bad");
        assert_eq!(ParseError::plain("bad").to_string(), "bad");
    }
}

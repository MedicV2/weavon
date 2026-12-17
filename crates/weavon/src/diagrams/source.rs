//! The shared preprocessing of a Mermaid source.

use super::config::{self, MermaidConfig};

const MAX_DIRECTIVES: usize = 64;

/// The header and the body of a Mermaid source, with the front matter and the
/// comment lines removed.
pub(crate) struct MermaidSource<'a> {
    /// The 1-based line number of the header.
    pub(crate) header_line: usize,
    /// The first line with content, trimmed.
    pub(crate) header: &'a str,
    /// The trimmed lines after the header.
    pub(crate) body: Vec<(usize, &'a str)>,
    /// The `config:` of the front matter, then each `init` directive.
    pub(crate) config: MermaidConfig,
}

impl<'a> MermaidSource<'a> {
    /// Splits `source`. A leading `---` block is front matter, and a line that
    /// starts with `%%` is a comment or a directive.
    pub(crate) fn parse(source: &'a str) -> crate::StrResult<MermaidSource<'a>> {
        let mut lines: Vec<(usize, &str)> = Vec::new();
        let mut front_matter: Vec<(usize, &str)> = Vec::new();
        let mut in_front_matter = false;
        let mut directives: Vec<&str> = Vec::new();
        for (index, line) in source.lines().enumerate() {
            let trimmed = line.trim();
            if index == 0 && trimmed == "---" {
                in_front_matter = true;
                continue;
            }
            if in_front_matter {
                if trimmed == "---" {
                    in_front_matter = false;
                } else {
                    front_matter.push((index + 1, line));
                }
                continue;
            }
            if trimmed.is_empty() {
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("%%") {
                if let Some(payload) = init_directive(rest) {
                    directives.push(payload);
                }
                continue;
            }
            lines.push((index + 1, trimmed));
        }
        let Some((&(header_line, header), body)) = lines.split_first() else {
            return Err("the Mermaid diagram is empty".into());
        };
        let mut config = config::parse_front_matter(&front_matter)?;
        for directive in directives.into_iter().take(MAX_DIRECTIVES) {
            config.add_init(directive);
        }
        Ok(MermaidSource {
            header_line,
            header,
            body: body.to_vec(),
            config,
        })
    }
}

/// The payload of an `%%{init: ...}%%` directive.
fn init_directive(rest: &str) -> Option<&str> {
    let inner = rest.strip_prefix('{')?.strip_suffix("}%%")?;
    let colon = inner.trim().strip_prefix("init")?.trim_start();
    Some(colon.strip_prefix(':')?.trim())
}

/// The part of `line` before its first `%%`.
pub(crate) fn strip_comment(line: &str) -> &str {
    line.split_once("%%").map_or(line, |(before, _)| before)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_skips_front_matter_and_comments() {
        let source = "---\nlayout: elk\n---\n%% a comment\nflowchart LR\n  a --> b\n";
        let parsed = MermaidSource::parse(source).unwrap();
        assert_eq!(parsed.header_line, 5);
        assert_eq!(parsed.header, "flowchart LR");
        assert_eq!(parsed.body, vec![(6, "a --> b")]);
    }

    #[test]
    fn parse_rejects_an_empty_source() {
        assert!(MermaidSource::parse("%% only a comment\n").is_err());
    }

    #[test]
    fn parse_reads_the_config_and_the_init_directives() {
        let source = "---\nconfig:\n  sequence:\n    mirrorActors: false\n---\n\
                      %%{init: {\"sequence\": {\"mirrorActors\": true}}}%%\n\
                      sequenceDiagram\n  A->>B: hi\n";
        let parsed = MermaidSource::parse(source).unwrap();
        assert_eq!(parsed.config.boolean("sequence.mirrorActors"), Some(true));
        assert_eq!(parsed.body, vec![(8, "A->>B: hi")]);
    }

    #[test]
    fn parse_ignores_a_broken_init_and_rejects_a_broken_front_matter() {
        let source = "%%{init: {\"theme\": }}%%\nflowchart TD\n  a --> b\n";
        assert!(MermaidSource::parse(source).is_ok());
        let source = "---\nno colon\n---\nflowchart TD\n  a --> b\n";
        assert!(MermaidSource::parse(source).is_err());
    }

    #[test]
    fn strip_comment_keeps_the_part_before_the_first_marker() {
        assert_eq!(strip_comment("a --> b %% note"), "a --> b ");
        assert_eq!(strip_comment("a --> b"), "a --> b");
    }
}

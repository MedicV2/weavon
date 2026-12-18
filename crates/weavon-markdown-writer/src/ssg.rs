//! The Markdown dialects of static site generators (ADR 34 item 8).
//!
//! Each dialect writes GitHub-Flavored Markdown with dollar math, YAML
//! front matter, fenced code blocks, and the callout syntax of its site
//! generator.

use crate::Result;
use weavon_ast::callout::{Callout, CalloutCollapse, CalloutKind};
use weavon_ast::{Block, Pandoc, Text};
use weavon_core::{Context, Extension, Extensions, FormatId, WriterOptions};
use weavon_layout::{Doc, blankline, chomp, cr, literal, nest};

use crate::inlines::longest_run;
use crate::{Dialect, Variant, W};

/// A static site generator dialect of Markdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SsgDialect {
    /// Docusaurus MDX: `:::tip[Title]` admonitions and MDX-safe text.
    DocusaurusMdx,
    /// MkDocs Material: `!!! tip "Title"` admonitions, `???` when they fold.
    MkDocsMaterial,
    /// Hugo: `{{% notice tip "Title" %}}` shortcodes.
    Hugo,
    /// Astro Starlight: `:::tip[Title]` asides.
    AstroStarlight,
    /// MyST: `{admonition}` and `{note}` directives.
    Myst,
}

impl SsgDialect {
    /// Reads a dialect name, for example `docusaurus-mdx` or `mkdocs`.
    pub fn parse(name: &str) -> Option<Self> {
        Some(match (FormatId::from_name(name), name) {
            (Some(FormatId::DocusaurusMdx), _) | (_, "docusaurus") => SsgDialect::DocusaurusMdx,
            (Some(FormatId::MkdocsMd), _) | (_, "mkdocs") => SsgDialect::MkDocsMaterial,
            (Some(FormatId::HugoMd), _) | (_, "hugo") => SsgDialect::Hugo,
            (Some(FormatId::StarlightMd), _) | (_, "starlight") => SsgDialect::AstroStarlight,
            (Some(FormatId::MystMd), _) | (_, "myst") => SsgDialect::Myst,
            _ => return None,
        })
    }

    /// Returns the canonical name, which [`SsgDialect::parse`] reads.
    pub fn name(self) -> &'static str {
        match self {
            SsgDialect::DocusaurusMdx => "docusaurus-mdx",
            SsgDialect::MkDocsMaterial => "mkdocs-md",
            SsgDialect::Hugo => "hugo-md",
            SsgDialect::AstroStarlight => "starlight-md",
            SsgDialect::Myst => "myst-md",
        }
    }

    /// Returns the extensions of the dialect: the `gfm` defaults with
    /// dollar math in place of `tex_math_gfm`, and `x_mdx_safe` for
    /// Docusaurus MDX.
    pub fn extensions(self) -> Extensions {
        let mut extensions = weavon_core::default_extensions("gfm");
        extensions.disable(Extension::TexMathGfm);
        extensions.enable(Extension::TexMathDollars);
        extensions.enable(Extension::YamlMetadataBlock);
        if self == SsgDialect::DocusaurusMdx {
            extensions.enable(Extension::XMdxSafe);
        }
        extensions
    }

    /// Returns the callout kind name of the dialect.
    fn kind_name(self, kind: &CalloutKind) -> &str {
        use CalloutKind as K;
        match self {
            SsgDialect::DocusaurusMdx => match kind {
                K::Tip | K::Success => "tip",
                K::Info | K::Important | K::Abstract | K::Todo | K::Question => "info",
                K::Warning | K::Caution => "warning",
                K::Danger | K::Failure | K::Bug => "danger",
                _ => "note",
            },
            // Material knows each standard kind, and other kinds take the
            // style of `note`.
            SsgDialect::MkDocsMaterial => kind.as_str(),
            SsgDialect::Hugo => match kind {
                K::Tip | K::Success => "tip",
                K::Info | K::Important | K::Abstract | K::Todo | K::Question => "info",
                K::Warning | K::Caution | K::Danger | K::Failure | K::Bug => "warning",
                _ => "note",
            },
            SsgDialect::AstroStarlight => match kind {
                K::Tip | K::Success => "tip",
                K::Warning | K::Caution => "caution",
                K::Danger | K::Failure | K::Bug => "danger",
                _ => "note",
            },
            SsgDialect::Myst => match kind {
                K::Note | K::Tip | K::Important | K::Warning | K::Caution | K::Danger => {
                    kind.as_str()
                }
                K::Failure | K::Bug => "error",
                K::Success => "hint",
                K::Quote => "seealso",
                _ => "",
            },
        }
    }
}

/// Writes a document in the Markdown dialect of a static site generator.
///
/// The writer replaces the extensions of `options` with
/// [`SsgDialect::extensions`]. With a template, the template gives the YAML
/// front matter. Without a template, the writer puts the metadata, when the
/// document has some, in a YAML front matter block before the body. Each
/// canonical callout ([`Callout`]) gets the callout syntax of the dialect.
pub fn write_ssg_markdown(
    doc: &Pandoc,
    dialect: SsgDialect,
    options: &WriterOptions,
    context: &mut Context,
) -> weavon_core::Result<Text> {
    let mut options = options.clone();
    options.extensions = dialect.extensions();
    crate::write_dialect(
        doc,
        &options,
        context,
        Variant::Commonmark,
        Dialect::Ssg(dialect),
    )
}

/// Returns the title of a callout on one line, or `None` for no title.
fn title_line(callout: &Callout) -> Option<String> {
    callout
        .title
        .as_deref()
        .filter(|title| !title.trim().is_empty())
        .map(|title| title.replace('\n', " "))
}

impl W<'_> {
    /// Renders a callout in the syntax of the dialect of the writer. A
    /// separate frame keeps these locals off the recursive frame of `div`.
    #[inline(never)]
    pub(crate) fn callout(&mut self, callout: &Callout, blocks: &[Block]) -> Result<Doc> {
        let outer = std::mem::take(&mut self.callout_fence);
        let body = self.block_list(blocks);
        let inner = std::mem::replace(&mut self.callout_fence, outer);
        let body = body?;
        let dialect = match self.dialect {
            Dialect::Ssg(dialect) => dialect,
            Dialect::Llm | Dialect::Standard => return Ok(self.alert(callout, body)),
        };
        let kind = dialect.kind_name(&callout.kind);
        let title = title_line(callout);
        Ok(match dialect {
            SsgDialect::DocusaurusMdx | SsgDialect::AstroStarlight => {
                // An outer directive needs a longer fence than the inner ones.
                let fence = ":".repeat((inner + 1).max(3));
                self.callout_fence = self.callout_fence.max(fence.len());
                let label = title.map_or_else(String::new, |title| {
                    weavon_ast::join_text!("[", self.escape_text(&title), "]")
                });
                literal(format!("{fence}{kind}{label}"))
                    + blankline()
                    + chomp(body)
                    + blankline()
                    + literal(fence)
                    + blankline()
            }
            SsgDialect::MkDocsMaterial => {
                let marker = match callout.collapse {
                    CalloutCollapse::None => "!!!",
                    CalloutCollapse::Open => "???+",
                    CalloutCollapse::Closed => "???",
                };
                let title = title.map_or_else(String::new, |title| {
                    weavon_ast::join_text!(" \"", title.replace('"', "&quot;"), "\"")
                });
                let header = literal(format!("{marker} {kind}{title}"));
                if body.is_empty() {
                    header + blankline()
                } else {
                    header + blankline() + nest(4, chomp(body)) + blankline()
                }
            }
            SsgDialect::Hugo => {
                let title = title.map_or_else(String::new, |title| {
                    weavon_ast::join_text!(
                        " \"",
                        title.replace('\\', "\\\\").replace('"', "\\\""),
                        "\""
                    )
                });
                literal(format!("{{{{% notice {kind}{title} %}}}}"))
                    + cr()
                    + chomp(body)
                    + cr()
                    + literal("{{% /notice %}}")
                    + blankline()
            }
            SsgDialect::Myst => self.myst_callout(callout, kind, title, body),
        })
    }

    /// Renders a MyST directive. A standard kind without a title is its own
    /// directive, such as `{note}`. Other callouts are an `{admonition}`
    /// with the kind as a class. A callout that folds has the class
    /// `dropdown`. The fence is longer than each run of backticks in the body.
    fn myst_callout(&self, callout: &Callout, kind: &str, title: Option<String>, body: Doc) -> Doc {
        let mut classes = Vec::new();
        let header = match title {
            None if !kind.is_empty() => format!("{{{kind}}}"),
            title => {
                classes.push(if kind.is_empty() {
                    callout.kind.as_str()
                } else {
                    kind
                });
                let title = title.unwrap_or_else(|| callout.kind.title());
                format!("{{admonition}} {title}")
            }
        };
        if callout.collapse != CalloutCollapse::None {
            classes.push("dropdown");
        }
        let text = body.render(None);
        let fence = "`".repeat((longest_run(&text, '`') + 1).max(3));
        let mut doc = literal(weavon_ast::join_text!(fence, header));
        if !classes.is_empty() {
            doc +=
                cr() + literal(weavon_ast::join_text!(":class: ", classes.join(" "))) + blankline();
        } else {
            doc += cr();
        }
        if !body.is_empty() {
            doc += chomp(body) + cr();
        }
        doc + literal(fence) + blankline()
    }
}

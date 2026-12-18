use super::tables::{is_label_span, remove_label_spans};
use super::{Cold, End, R, TheoremDefinition as Definition, TheoremStyle as Style};
use weavon_ast::slicing::EditExt as _;
use weavon_ast::walk::walk_blocks_mut;
use weavon_ast::{Attr, Block, Inline, Text};
use weavon_core::shared::IntoText;

impl<'a, 'c> Cold<'_, 'a, 'c> {
    pub(super) fn theorem_definition(&mut self, command: &str) -> R<()> {
        self.bump();
        self.star();
        let name = self.argument_text()?;
        if command == "theoremstyle" {
            self.theorems.style = match name.as_str() {
                "definition" => Style::Definition,
                "remark" => Style::Remark,
                _ => Style::Plain,
            };
            return Ok(());
        }
        let shared = self
            .bracket_tokens()
            .map(|tokens| self.tokens_text(&tokens));
        let title = self.argument_tokens().unwrap_or_default().into();
        self.bracket_tokens();
        let counter = shared.unwrap_or_else(|| name.clone());
        let style = self.theorems.style;
        self.theorems.definitions.insert(
            name,
            Definition {
                title,
                counter,
                style,
            },
        );
        Ok(())
    }

    pub(super) fn theorem(&mut self, name: &str, blocks: &mut Vec<Block>) -> R<()> {
        let Some(definition) = self.theorems.definitions.get(name).cloned() else {
            return self.div_body(name, blocks);
        };
        let subtitle = self.before_group(|parser| parser.bracket_inlines())?;
        self.skip_blank();
        let mut body = self.blocks(End::Environment(name))?;
        let label = first_label(&body).unwrap_or_default();
        if !label.is_empty() {
            remove_label_spans(&mut body, &label);
        }
        let chapter = self.sections.chapter();
        let count = if self.theorems.definitions.contains_key(&definition.counter) {
            let count = self
                .theorems
                .counters
                .entry((chapter, definition.counter))
                .or_default();
            *count += 1;
            *count
        } else {
            1
        };
        let number = numbered(chapter, count);
        if !label.is_empty() {
            self.section_numbers.push((label.clone(), number.clone()));
        }
        let mut title = self.inlines_of(definition.title.to_vec())?;
        title.extend([Inline::Space, Inline::Str(number)]);
        let mut heading = vec![match definition.style {
            Style::Remark => Inline::Emph(title),
            Style::Plain | Style::Definition => Inline::Strong(title),
        }];
        if let Some(subtitle) = subtitle {
            heading.push(Inline::Space);
            let mut subtitle = super::Inlines(subtitle);
            if let Some(Inline::Str(first)) = subtitle.0.first_mut() {
                first.insert(0, '(');
            } else {
                subtitle.0.insert(0, Inline::Str("(".into_text()));
            }
            subtitle.push_str(").");
            heading.extend(subtitle.0);
        } else {
            heading.push(Inline::Str(".".into_text()));
        }
        if matches!(definition.style, Style::Plain) {
            walk_blocks_mut(&mut body, |block| {
                if let Block::Para(text) = block {
                    *text = vec![Inline::Emph(std::mem::take(text))];
                }
            });
        }
        heading.push(Inline::Space);
        if let Some(Block::Para(first)) = body.first_mut() {
            heading.push(Inline::Space);
            heading.append(first);
            *first = heading;
        } else {
            body.insert_at(0, Block::Para(heading));
        }
        blocks.push(Block::div(
            Attr::new(label, vec![name.into_text()], vec![]),
            body,
        ));
        self.close_environment(name)
    }
}

/// The first `\label` span in the top-level paragraphs of `body`. As in
/// Pandoc, a label inside another inline or a nested block does not count.
fn first_label(body: &[Block]) -> Option<Text> {
    body.iter()
        .filter_map(|block| match block {
            Block::Para(inlines) => Some(inlines),
            _ => None,
        })
        .flatten()
        .find_map(|inline| match inline {
            Inline::Span(span) if is_label_span(inline, &span.0.id) => Some(span.0.id.clone()),
            _ => None,
        })
}

pub(super) fn numbered(chapter: u64, count: u64) -> Text {
    let mut out = Text::default();
    if chapter == 0 {
        let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{count}"));
    } else {
        let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{chapter}.{count}"));
    }
    out
}

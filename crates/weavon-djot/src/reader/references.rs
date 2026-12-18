use super::*;
use weavon_ast::slicing::EditExt as _;

struct Expansion {
    pub(super) key: Option<String>,
    pub(super) blocks: Vec<Block>,
    pub(super) references: std::vec::IntoIter<(String, usize)>,
    pub(super) notes: Vec<Option<Vec<Block>>>,
}

impl Expansion {
    pub(super) fn new(
        blocks: Vec<Block>,
        depth: usize,
        limit: usize,
        key: Option<String>,
    ) -> Result<Self> {
        let mut references = NoteReferences {
            limit,
            items: Vec::new(),
        };
        references.blocks(&blocks, depth)?;
        Ok(Self {
            key,
            blocks,
            references: references.items.into_iter(),
            notes: Vec::new(),
        })
    }
}

struct NoteReferences {
    limit: usize,
    pub(super) items: Vec<(String, usize)>,
}

impl NoteReferences {
    pub(super) fn blocks(&mut self, blocks: &[Block], depth: usize) -> Result<()> {
        let next = depth + 1;
        for block in blocks {
            if depth > self.limit {
                return Err(crate::BoxError::from(depth_error()));
            }
            match block {
                Block::Plain(nodes) | Block::Para(nodes) => {
                    self.inlines(nodes, depth)?;
                }
                Block::Header(b) => {
                    let (_, _, nodes) = &**b;
                    self.inlines(nodes, depth)?;
                }
                Block::BlockQuote(blocks) => self.blocks(blocks, next)?,
                Block::Div(b) => {
                    let (_, blocks) = &**b;
                    self.blocks(blocks, next)?
                }
                Block::BulletList(items) => {
                    for item in items {
                        self.blocks(item, next)?;
                    }
                }
                Block::OrderedList(b) => {
                    let (_, items) = &**b;
                    for item in items {
                        self.blocks(item, next)?;
                    }
                }
                Block::DefinitionList(items) => {
                    for (term, definitions) in items {
                        self.inlines(term, next)?;
                        for blocks in definitions {
                            self.blocks(blocks, next)?;
                        }
                    }
                }
                Block::Table(table) => {
                    self.blocks(&table.caption.long, next)?;
                    let body = table
                        .bodies
                        .iter()
                        .flat_map(|body| body.head.iter().chain(&body.body));
                    for row in table.head.rows.iter().chain(body).chain(&table.foot.rows) {
                        for cell in &row.cells {
                            self.blocks(&cell.content, next)?;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(super) fn inlines(&mut self, nodes: &[Inline], depth: usize) -> Result<()> {
        for node in nodes {
            if depth > self.limit {
                return Err(crate::BoxError::from(depth_error()));
            }
            match node {
                Inline::RawInline(b) if b.0.0 == inlines::NOTE => {
                    self.items.push((b.1.to_string(), depth + 1));
                }
                Inline::Emph(nodes)
                | Inline::Strong(nodes)
                | Inline::Subscript(nodes)
                | Inline::Superscript(nodes)
                | Inline::Quoted(_, nodes) => self.inlines(nodes, depth + 1)?,
                Inline::Span(b) => {
                    let (_, nodes) = &**b;
                    self.inlines(nodes, depth + 1)?
                }
                Inline::Link(b) | Inline::Image(b) => {
                    let (_, nodes, _) = &**b;
                    self.inlines(nodes, depth + 1)?
                }
                _ => {}
            }
        }
        Ok(())
    }
}

impl<'s> State<'_, 's> {
    pub(super) fn resolve(&mut self, blocks: &mut Vec<Block>, depth: usize) -> Result<()> {
        let limit = self.context.limits.max_nesting_depth;
        let mut frames = vec![Expansion::new(
            std::mem::take(blocks),
            depth,
            usize::MAX,
            None,
        )?];
        let mut active = HashSet::new();
        while !frames.is_empty() {
            let Some(frame) = frames.last_mut() else {
                break;
            };
            if let Some((key, next_depth)) = frame.references.next() {
                if let Some((_, lines)) = self.notes.iter().find(|(k, _)| k == &key)
                    && !active.contains(&key)
                {
                    let bytes = lines.iter().fold(EXPANSION_OVERHEAD, |size, line| {
                        size.saturating_add(line.text.len() + 1)
                    });
                    self.check_depth(next_depth)?;
                    charge(&mut self.budget, bytes)?;
                    let lines = lines.clone();
                    let body = self.blocks(&lines, next_depth)?;
                    active.insert(key.clone());
                    frames.push(Expansion::new(body, next_depth, limit, Some(key))?);
                    continue;
                }
                frame.notes.push(None);
            } else if let Some(frame) = frames.pop() {
                let (key, body) = self.finish_expansion(frame)?;
                if let Some(key) = key {
                    active.remove(&key);
                }
                if let Some(parent) = frames.last_mut() {
                    parent.notes.push(Some(body));
                } else {
                    *blocks = body;
                }
            }
        }
        Ok(())
    }

    fn finish_expansion(&mut self, frame: Expansion) -> Result<(Option<String>, Vec<Block>)> {
        struct Resolve<'a, 'b, 's> {
            state: &'a mut State<'b, 's>,
            status: Result<()>,
            notes: std::vec::IntoIter<Option<Vec<Block>>>,
        }
        impl VisitorMut for Resolve<'_, '_, '_> {
            fn inline(&mut self, node: &mut Inline) {
                if matches!(node, Inline::RawInline(b) if b.0.0 == inlines::NOTE) {
                    if let Some(Some(blocks)) = self.notes.next() {
                        *node = Inline::Note(blocks);
                    }
                } else if self.status.is_ok() {
                    self.status = self.state.resolve_link(node);
                }
            }

            fn inlines(&mut self, nodes: &mut Vec<Inline>) {
                nodes
                    .retain(|node| !matches!(node, Inline::RawInline(b) if b.0.0 == inlines::NOTE));
            }
        }
        let mut visitor = Resolve {
            state: self,
            status: Ok(()),
            notes: frame.notes.into_iter(),
        };
        let mut blocks = frame.blocks;
        walk_mut(&mut blocks, &mut visitor);
        visitor.status?;
        Ok((frame.key, blocks))
    }

    fn resolve_link(&mut self, node: &mut Inline) -> Result<()> {
        match node {
            Inline::Link(b) | Inline::Image(b) => {
                let (attr, _, target) = &mut **b;
                if let Some(index) = attr
                    .attributes
                    .iter()
                    .position(|(key, _)| key == inlines::REFERENCE)
                {
                    let (_, label) = attr.attributes.remove_at(index);
                    if let Some((_, (ref_attr, url))) =
                        self.references.iter().find(|(k, _)| k == label.as_str())
                    {
                        let size = url
                            .len()
                            .saturating_add(ref_attr.id.len())
                            .saturating_add(ref_attr.classes.iter().map(|c| c.len()).sum::<usize>())
                            .saturating_add(
                                ref_attr
                                    .attributes
                                    .iter()
                                    .map(|(k, v)| k.len().saturating_add(v.len()))
                                    .sum::<usize>(),
                            );
                        charge(&mut self.budget, size.saturating_add(EXPANSION_OVERHEAD))?;
                        attrs::merge(attr, ref_attr.clone());
                        *target = Target::new(url.as_str(), "");
                    } else if let Some(id) = self.headings.get(label.as_str()) {
                        charge(
                            &mut self.budget,
                            id.len().saturating_add(1 + EXPANSION_OVERHEAD),
                        )?;
                        target.url = weavon_core::shared::text_owned(weavon_data::concat2("#", id));
                    } else {
                        self.context.report(LogMessage::ReferenceNotFound(
                            label,
                            SourcePos::new("", 0, 0),
                        ));
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}

use super::*;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};

impl<'a, 'c> Cold<'_, 'a, 'c> {
    pub(super) fn tabular_environment(&mut self, name: &str, blocks: &mut Vec<Block>) -> R<()> {
        if name != "tabular" && name != "longtable" {
            self.argument_tokens();
        }
        if name == "tabular*" {
            self.skip_spaces();
            if !self
                .peek_raw()
                .is_some_and(|tok| tok.tag() == KindTag::Open)
            {
                return Err(Stop::Unexpected(
                    "Expected table column specification".into_text(),
                ));
            }
        }
        match self.tabular(name) {
            Ok(table) => blocks.push(table),
            Err(Stop::NestedDocument) => {
                let (_, closed) = self.environment_body_tokens(name);
                if !closed {
                    self.unclosed(name)?;
                }
                return Ok(());
            }
            Err(other) => return Err(other),
        }
        self.close_environment(name)
    }

    pub(super) fn figure(&mut self, name: &str) -> R<Block> {
        let mut placement = self
            .bracket_tokens()
            .map(|tokens| self.tokens_text(&tokens));
        if name == "subfigure" {
            self.argument_tokens();
            placement = None;
        }
        self.floats.push(Float::figure());
        let content = self.blocks(End::Environment(name));
        let float = self.floats.pop().unwrap_or_default();
        let content = content?;
        if name == "subfigure"
            && let Some(parent) = self.floats.last_mut()
        {
            if float.caption.is_some() {
                parent.caption = float.caption.clone();
            }
            if float.label.is_some() {
                parent.label = float.label.clone();
            }
        }
        let label = float.label.unwrap_or_default();
        self.number_float(FloatKind::Figure, &label, 1);
        let mut attr = Attr {
            id: label,
            ..Attr::default()
        };
        if let Some(placement) = placement {
            attr.attributes
                .push(("latex-placement".into_text(), placement));
        }
        let caption = match float.caption {
            Some((short, long)) => Caption {
                short,
                long: vec![Block::Plain(long)],
            },
            None => Caption::default(),
        };
        let mut content = content;
        walk_blocks_mut(&mut content, |block| {
            if let Block::Para(inlines) = block
                && let [Inline::Image(b)] = inlines.as_slice()
                && matches!(b.1.as_slice(), [Inline::Str(text)] if text == "image")
            {
                *block = Block::Plain(vec![Inline::image(b.0.clone(), Vec::new(), b.2.clone())]);
            }
        });
        Ok(Block::figure(attr, caption, content))
    }

    pub(super) fn table_float(&mut self, name: &str) -> R<Vec<Block>> {
        self.skip_options()?;
        self.floats.push(Float::default());
        let content = self.blocks(End::Environment(name));
        let float = self.floats.pop().unwrap_or_default();
        let mut content = content?;
        let mut tables = 0;
        walk_blocks_mut(&mut content, |block| {
            if let Block::Table(table) = block {
                tables += 1;
                if let Some((short, long)) = float.caption.clone() {
                    table.caption = Caption {
                        short,
                        long: vec![Block::Plain(long)],
                    };
                }
                if let Some(label) = &float.label {
                    table.attr.id = label.clone();
                    remove_label_spans(&mut **table, label);
                }
            }
        });
        if let Some(label) = &float.label {
            self.number_float(FloatKind::Table, label, tables);
        }
        Ok(content)
    }

    fn number_float(&mut self, kind: FloatKind, label: &str, floats: u64) {
        if !label.is_empty() && floats > 0 {
            let chapter = self.sections.chapter();
            let count = self
                .float_counts
                .entry(FloatKey { chapter, kind })
                .or_default();
            *count += floats;
            let count = *count;
            self.section_numbers
                .push((label.into_text(), theorem::numbered(chapter, count)));
        }
    }

    /// A tabular environment, read in place up to its `\end`. As in Pandoc,
    /// the rows end at `\\` and the cells at `&` also inside a group, but
    /// not inside a nested environment, and each cell is read alone.
    fn tabular(&mut self, name: &str) -> R<Block> {
        let is_longtable = name == "longtable";
        if is_longtable {
            self.floats.push(Float::default());
        }
        let result = self.tabular_inner(name, is_longtable);
        let float = if is_longtable {
            self.floats.pop().unwrap_or_default()
        } else {
            Float::default()
        };
        let mut block = result?;
        if is_longtable && let Block::Table(table) = &mut block {
            if let Some((short, long)) = float.caption {
                table.caption = Caption {
                    short,
                    long: vec![Block::Plain(long)],
                };
            }
            if let Some(label) = float.label {
                self.number_float(FloatKind::Table, &label, 1);
                remove_label_spans(&mut **table, &label);
                table.attr.id = label;
            }
        }
        Ok(block)
    }

    fn tabular_inner(&mut self, name: &str, is_longtable: bool) -> R<Block> {
        self.skip_options()?;
        let spec = self.argument_tokens().unwrap_or_default();
        let cell_limit = self.context.limits.max_table_cells;
        let specifications = column_specifications(
            &spec,
            cell_limit,
            self.max_depth.min(64),
            self.input,
            &self.pool,
        )?;
        let columns = specifications.len();
        let mut rows = Vec::new();
        let mut head_rows = None;
        let mut rounds = Rounds::default();
        loop {
            self.round(&mut rounds)?;
            self.skip_blank();
            let plain_empty = self
                .peek_raw()
                .is_some_and(|tok| tok.kind() == Kind::Symbol('\\'));
            let rule = self.skip_rules(is_longtable)?;
            if rule && !rows.is_empty() && head_rows.is_none() {
                head_rows = Some(rows.len());
            }
            if self.peek_raw().is_none() || self.at_end_of(name) {
                break;
            }
            let available = cell_limit.saturating_sub(rows.len().saturating_mul(columns));
            if available < columns.max(1) {
                return Err(Stop::TableLimit);
            }
            let row = self.row_tokens(name, available)?;
            let is_caption_row = row.len() == 1
                && row[0]
                    .iter()
                    .find(|tok| {
                        !matches!(
                            tok.tag(),
                            KindTag::Space | KindTag::Newline | KindTag::Par | KindTag::Comment
                        )
                    })
                    .is_some_and(|tok| self.is_word(tok, "caption"));
            let empty_candidate =
                row.len() == 1 && (plain_empty && row[0].is_empty() || is_caption_row);
            let mut cells = Vec::new();
            for (index, tokens) in row.into_iter().enumerate() {
                if specifications.get(index).is_some_and(|(_, math)| *math) {
                    let expanded = self.expand_tokens(tokens)?;
                    let text = self.tokens_text(&expanded);
                    cells.push(Cell {
                        content: vec![Block::Para(vec![Inline::Math(
                            MathType::InlineMath,
                            text.trim().into_text(),
                        )])],
                        ..Cell::default()
                    });
                } else {
                    cells.push(self.cell(tokens)?);
                }
            }
            if is_longtable && is_caption_row && cells.at(0).content.is_empty() {
                continue;
            }
            if !rule && rows.is_empty() && empty_candidate && cells.at(0).content.is_empty() {
                continue;
            }
            rows.push(cells);
        }
        if rows.iter().any(|cells| cells.len() > columns) {
            return Err(Stop::Unexpected(text_from(
                "a row has more cells than the table has columns",
            )));
        }
        let simple = rows
            .iter()
            .flatten()
            .all(|cell| matches!(cell.content.as_slice(), [] | [Block::Para(_)]));
        // Pandoc makes a head only of one row before the first rule (or
        // `\endfirsthead` / `\endhead`), preserving any subsequent rows in body.
        let head_cells = match head_rows {
            Some(1) => rows.drain(..1).collect(),
            _ => Vec::new(),
        };
        let head = fit_section(head_cells, columns, simple);
        let rows = fit_section(rows, columns, simple);
        Ok(Block::Table(Box::new(Table {
            col_specs: specifications.into_iter().map(|(spec, _)| spec).collect(),
            head: TableHead {
                attr: Attr::default(),
                rows: head,
            },
            bodies: vec![TableBody {
                body: rows,
                ..TableBody::default()
            }],
            ..Table::default()
        })))
    }

    /// True when the next tokens are `\end{NAME}`.
    fn at_end_of(&self, name: &str) -> bool {
        self.peek_raw().is_some_and(|tok| self.is_word(tok, "end"))
            && self.environment_name_ahead().as_deref() == Some(name)
    }

    /// The tokens of the cells of one row, up to its `\\` (which it
    /// consumes with a star and an option) or the `\end` of the table.
    /// An environment that has its `\end` is one unit of a cell.
    fn row_tokens(&mut self, name: &str, cell_limit: usize) -> R<Vec<Vec<Tok>>> {
        let mut cells = vec![Vec::new()];
        let mut open: Vec<Text> = Vec::new();
        while let Some(&tok) = self.peek_raw() {
            match tok.kind() {
                Kind::Word => match self.tok_word(&tok) {
                    Some("begin") if self.begin_is_closed() => {
                        open.push(self.environment_name_ahead().unwrap_or_default());
                    }
                    Some("end") => {
                        let ahead = self.environment_name_ahead();
                        if open.is_empty() && ahead.as_deref() == Some(name) {
                            break;
                        }
                        if open.last() == ahead.as_ref() {
                            open.pop();
                        }
                    }
                    Some("parbox") if open.is_empty() => {
                        if let Some(cell) = cells.last_mut() {
                            self.unknown_command_tokens(cell);
                        }
                        continue;
                    }
                    Some("tabularnewline") if open.is_empty() => {
                        self.bump();
                        let starred = self.star();
                        self.bracket_tokens();
                        if !starred
                            && cells.len() == 1
                            && cells.at(0).is_empty()
                            && self
                                .peek_raw()
                                .is_some_and(|tok| tok.tag() == KindTag::Open)
                        {
                            continue;
                        }
                        break;
                    }
                    _ => {}
                },
                Kind::Tab if open.is_empty() => {
                    if cells.len() == cell_limit {
                        return Err(Stop::TableLimit);
                    }
                    self.bump();
                    cells.push(Vec::new());
                    continue;
                }
                Kind::Symbol('\\') if open.is_empty() => {
                    self.bump();
                    let starred = self.star();
                    self.bracket_tokens();
                    if !starred
                        && cells.len() == 1
                        && cells.at(0).is_empty()
                        && self
                            .peek_raw()
                            .is_some_and(|tok| tok.tag() == KindTag::Open)
                    {
                        continue;
                    }
                    break;
                }
                _ => {}
            }
            if let (Some(tok), Some(cell)) = (self.bump(), cells.last_mut()) {
                cell.push(tok);
            }
        }
        Ok(cells)
    }

    /// True when the next `\begin` has its `\end` in the input. A token of a
    /// macro expansion counts as closed.
    fn begin_is_closed(&self) -> bool {
        if !self.pending.is_empty() {
            return true;
        }
        let closed = self
            .closed_begins
            .get_or_init(|| match_environments(&self.tokens, self.input, &self.pool));
        closed.contains(&self.raw_position())
    }

    /// One cell. A parse error inside ends the cell: the cell keeps the
    /// blocks before the error, as in Pandoc.
    pub(super) fn cell(&mut self, tokens: Vec<Tok>) -> R<Cell> {
        self.scope(|parser| {
            parser.with_tokens(tokens, |parser| {
                let saved = (parser.cell_copies, parser.top_depth);
                (parser.cell_copies, parser.top_depth) = (parser.copies, parser.depth);
                let cell = parser.cell_content();
                (parser.cell_copies, parser.top_depth) = saved;
                cell
            })
        })
    }

    fn cell_content(&mut self) -> R<Cell> {
        let mut cell = Cell::default();
        self.skip_spaces();
        let first = self.peek_kind()?;
        if first == Some(Kind::Word) {
            let word = self
                .peek_raw()
                .and_then(|tok| self.tok_word_cow(tok))
                .unwrap_or_default();
            if word == "label" && !self.raw_tex() && !self.starred_label_at(1) {
                self.check_argument("label", 1)?;
                self.bump();
                self.star();
                let label = self.argument_text()?;
                if let Some(float) = self.floats.last_mut() {
                    float.label = Some(label);
                }
            } else if word == "multirow" {
                self.parse_multirow(&mut cell)?;
            } else if word == "tabularnewline" {
                self.bump();
            } else if word == "multicolumn" {
                self.bump();
                let span = self.argument_text()?;
                let spec = self.argument_tokens().unwrap_or_default();
                cell.col_span = span.trim().parse().unwrap_or(1);
                cell.align = column_specifications(
                    &spec,
                    self.context.limits.max_table_cells,
                    self.max_depth.min(64),
                    self.input,
                    &self.pool,
                )?
                .first()
                .map_or(Alignment::AlignDefault, |(spec, _)| spec.align);
                let content = self.argument_tokens().unwrap_or_default();
                self.unread(content);
                self.skip_spaces();
                if self.peek_kind()? == Some(Kind::Word)
                    && self.peek_raw().and_then(|tok| self.tok_word(tok)) == Some("multirow")
                {
                    self.parse_multirow(&mut cell)?;
                }
            }
        }
        match self.blocks_into(&mut cell.content, End::Input) {
            Ok(()) | Err(Stop::Unexpected(_)) => Ok(cell),
            Err(other) => Err(other),
        }
    }

    fn parse_multirow(&mut self, cell: &mut Cell) -> R<()> {
        self.bump();
        self.skip_options()?;
        let span = self.argument_text()?;
        cell.row_span = span.trim().parse::<i64>().unwrap_or(1).max(1);
        self.skip_options()?;
        self.argument_tokens();
        self.skip_options()?;
        let content = self.argument_tokens().unwrap_or_default();
        self.unread(content);
        Ok(())
    }

    /// Skips the spaces, rules, and `longtable` section markers between rows.
    /// Returns true when a rule or header boundary (`\endfirsthead` / `\endhead`) was seen.
    fn skip_rules(&mut self, is_longtable: bool) -> R<bool> {
        let mut rule = false;
        let mut rounds = Rounds::default();
        loop {
            self.round(&mut rounds)?;
            self.skip_blank();
            if self.peek_kind()? != Some(Kind::Word) {
                return Ok(rule);
            }
            let Some(word) = self.peek_raw().and_then(|tok| self.tok_word(tok)) else {
                return Ok(rule);
            };
            match word {
                "hline" | "toprule" | "midrule" | "bottomrule" => {
                    self.bump();
                    rule = true;
                }
                "noalign" => {
                    self.bump();
                    self.argument_tokens();
                }
                "endfirsthead" | "endhead" if is_longtable => {
                    self.bump();
                    rule = true;
                }
                "cline" => {
                    self.bump();
                    return Ok(true);
                }
                "cmidrule" => {
                    self.bump();
                    self.skip_options()?;
                    self.skip_spaces();
                    if self
                        .peek_raw()
                        .is_some_and(|tok| tok.kind() == Kind::Other('('))
                    {
                        self.bump();
                        let mut depth = 1usize;
                        while let Some(tok) = self.bump() {
                            match tok.kind() {
                                Kind::Other('(') => depth += 1,
                                Kind::Other(')') => {
                                    depth -= 1;
                                    if depth == 0 {
                                        break;
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    return Ok(true);
                }
                _ => return Ok(rule),
            }
        }
    }
}

/// Fits all rows of a table section (`head` or `body`) to the column count:
/// clamps `row_span` to the remaining rows in the section, elides placeholder
/// cells covered by an earlier row's `\multirow`, drops cells past the last
/// column, and pads short rows with empty cells. In a table where each cell
/// holds one paragraph at most, the paragraphs are plain.
fn fit_section(rows: Vec<Vec<Cell>>, columns: usize, simple: bool) -> Vec<Row> {
    let total_rows = rows.len();
    let mut occupied = vec![0usize; columns];
    let mut out = Vec::with_capacity(total_rows);
    for (row_idx, cells) in rows.into_iter().enumerate() {
        let remaining_rows = total_rows - row_idx;
        let mut next_occupied = vec![0usize; columns];
        for (slot, &rem) in next_occupied.iter_mut().zip(&occupied) {
            *slot = rem.saturating_sub(1);
        }
        let mut col = 0usize;
        let mut fitted = Vec::with_capacity(columns);
        let mut emitted_cols = 0usize;
        let free_cols = occupied.iter().filter(|&&rem| rem == 0).count();
        for mut cell in cells {
            if col >= columns {
                break;
            }
            let raw_span = usize::try_from(cell.col_span.max(1))
                .unwrap_or(1)
                .min(columns - col);
            if occupied.copy_at(col) > 0 {
                col += raw_span;
                continue;
            }
            let mut span = 1usize;
            while span < raw_span && occupied.copy_at(col + span) == 0 {
                span += 1;
            }
            let row_span = usize::try_from(cell.row_span.max(1))
                .unwrap_or(1)
                .min(remaining_rows);
            cell.col_span = i64::try_from(span).unwrap_or(1);
            cell.row_span = i64::try_from(row_span).unwrap_or(1);
            if row_span > 1 {
                for slot in next_occupied.at_mut(col..col + span) {
                    *slot = (*slot).max(row_span - 1);
                }
            }
            if simple && let [Block::Para(inlines)] = cell.content.as_mut_slice() {
                cell.content = vec![Block::Plain(std::mem::take(inlines))];
            }
            fitted.push(cell);
            emitted_cols += span;
            col += raw_span;
        }
        while emitted_cols < free_cols {
            fitted.push(Cell::default());
            emitted_cols += 1;
        }
        occupied = next_occupied;
        out.push(Row {
            attr: Attr::default(),
            cells: fitted,
        });
    }
    out
}

fn column_specifications(
    spec: &[Tok],
    limit: usize,
    depth: usize,
    input: &str,
    pool: &TextPool,
) -> R<Vec<(ColSpec, bool)>> {
    if depth == 0 {
        return Err(Stop::TooDeep);
    }
    let mut columns = Vec::new();
    let mut iter = spec.iter();
    let mut math_prefix = false;
    let mut math_suffix = false;
    while let Some(tok) = iter.next() {
        match tok.kind() {
            Kind::Letters => {
                for letter in tok.text(input, pool).chars() {
                    let align = match letter {
                        'l' | 'X' | 'p' | 'm' | 'b' => Alignment::AlignLeft,
                        'c' => Alignment::AlignCenter,
                        'r' => Alignment::AlignRight,
                        _ => continue,
                    };
                    let width = if matches!(letter, 'p' | 'm' | 'b') {
                        let mut text = Text::default();
                        read_token_group(&mut iter, |tok| text.push_str(tok.text(input, pool)));
                        relative_column_width(&text)
                    } else {
                        ColWidth::ColWidthDefault
                    };
                    if columns.len() == limit {
                        return Err(Stop::TableLimit);
                    }
                    columns.push((ColSpec { align, width }, std::mem::take(&mut math_prefix)));
                    math_suffix = false;
                }
            }
            Kind::Other('*') => {
                let mut count = Text::default();
                read_token_group(&mut iter, |tok| count.push_str(tok.text(input, pool)));
                let mut repeating = Vec::new();
                read_token_group(&mut iter, |tok| repeating.push(*tok));
                let Some(count) = count
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .filter(|count| *count > 0)
                else {
                    continue;
                };
                let available = limit - columns.len();
                let repeating =
                    column_specifications(&repeating, available / count, depth - 1, input, pool)?;
                if !repeating.is_empty() {
                    columns.reserve(repeating.len() * count);
                    for _ in 0..count {
                        columns.extend_from_slice(&repeating);
                    }
                }
            }
            Kind::Other('>' | '<') => {
                let mut text = Text::default();
                read_token_group(&mut iter, |tok| text.push_str(tok.text(input, pool)));
                let math = text.trim() == "$";
                if tok.kind() == Kind::Other('>') {
                    math_prefix = math;
                } else if let Some((_, previous)) = columns.last_mut() {
                    math_suffix |= math;
                    *previous &= math_suffix;
                }
            }
            Kind::Other('@' | '!') => read_token_group(&mut iter, |_| {}),
            _ => {}
        }
    }
    Ok(columns)
}

pub(super) fn read_token_group<'a>(
    iter: &mut impl Iterator<Item = &'a Tok>,
    mut read: impl FnMut(&Tok),
) {
    let mut nesting = 0usize;
    for tok in iter {
        match tok.kind() {
            Kind::Open => nesting += 1,
            Kind::Close => {
                nesting = nesting.saturating_sub(1);
                if nesting == 0 {
                    return;
                }
            }
            _ if nesting == 0 => return,
            _ => {}
        }
        if nesting != 1 || tok.tag() != KindTag::Open {
            read(tok);
        }
    }
}

fn relative_column_width(text: &str) -> ColWidth {
    text.strip_suffix(r"\linewidth")
        .map(str::trim)
        .filter(|width| width.starts_with(|ch: char| ch.is_ascii_digit()))
        .and_then(|width| width.parse::<f64>().ok())
        .filter(|width| width.is_finite() && *width >= 0.0)
        .map_or(ColWidth::ColWidthDefault, ColWidth::ColWidth)
}

/// Removes from `node` each empty span of `\label{label}` and the space or
/// line end directly after it, as Pandoc does when the label names the table
/// or the theorem that holds the span.
pub(super) fn remove_label_spans<T: Walkable + ?Sized>(node: &mut T, label: &str) {
    struct LabelSpans<'l>(&'l str);
    impl VisitorMut for LabelSpans<'_> {
        fn inlines(&mut self, inlines: &mut Vec<Inline>) {
            let mut after_label = false;
            inlines.retain(|inline| {
                let keep = if is_label_span(inline, self.0) {
                    false
                } else {
                    !(after_label && matches!(inline, Inline::Space | Inline::SoftBreak))
                };
                after_label = !keep;
                keep
            });
        }
    }
    walk_mut(node, &mut LabelSpans(label));
}

pub(super) fn is_label_span(inline: &Inline, label: &str) -> bool {
    matches!(
        inline,
        Inline::Span(b)
            if b.0.id.as_str() == label
                && b.0.classes.is_empty()
                && b.1.is_empty()
                && matches!(
                    b.0.attributes.as_slice(),
                    [(k, v)] if k.as_str() == "label" && v.as_str() == label
                )
    )
}

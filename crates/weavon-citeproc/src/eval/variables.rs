use super::{names::begins_with_space, *};

impl<'a> Eval<'a, '_> {
    pub(super) fn variable(
        &mut self,
        form: VariableForm,
        variable: &Variable,
        depth: usize,
    ) -> Result<Output, EvalError> {
        let name = variable.as_str();
        let special = variable.folded_name();
        Ok(weavon_ast::match_name! { special,
            "id" => {
                self.update_var_count(1, 1);
                Output::Literal(output::from_text(&self.reference.id))
            },
            "type" => {
                self.update_var_count(1, 1);
                Output::Literal(output::from_text(&self.reference.kind))
            },
            "locator" => match self.locator {
                None => {
                    self.update_var_count(1, 0);
                    Output::Null
                }
                Some(locator) => {
                    let mut locator = locator.to_owned();
                    if locator.contains('&')
                        && let Some(and) = self.lookup_term(&Term {
                            form: TermForm::Symbol,
                            ..term_named("and")
                        })
                    {
                        locator = locator.replace('&', and);
                    }
                    self.update_var_count(1, 1);
                    let inner = if self.label.is_none_or(|label| label == "page") {
                        self.page_range(&locator, depth)?
                    } else {
                        Output::Literal(output::parse_csl_json(
                            self.locale,
                            &format_page_range(None, "\u{2013}", &locator),
                            depth,
                        )?)
                    };
                    Output::Tagged(Tag::Locator, Box::new(inner))
                }
            },
            // The year suffix does not count as a variable.
            "year-suffix" => match self.disamb.and_then(|d| d.year_suffix) {
                Some(n) => Output::Tagged(
                    Tag::YearSuffix(n),
                    Box::new(Output::Literal(output::from_text(&show_year_suffix(n)))),
                ),
                None => Output::Null,
            },
            "citation-number" | "citation-label" => {
                let value = self.ask_variable(name);
                let suffix = if special == "citation-label" {
                    self.year_suffix()
                } else {
                    None
                };
                let label = |x: Vec<Inline>, suffix: Option<Output>| {
                    let mut parts = vec![Output::Literal(x)];
                    parts.extend(suffix);
                    Output::Tagged(
                        Tag::CitationLabel,
                        Box::new(output::formatted(Formatting::default(), parts)),
                    )
                };
                match (special, value) {
                    ("citation-number", Some(Val::Num(n))) => Output::Tagged(
                        Tag::CitationNumber(n),
                        Box::new(Output::Literal(output::from_text(&n.to_string()))),
                    ),
                    ("citation-label", Some(Val::Text(t))) => label(output::from_text(&t), suffix),
                    ("citation-label", Some(Val::Fancy(x))) => label(x, suffix),
                    _ => {
                        let what = if special == "citation-number" {
                            "citation-number not defined for "
                        } else {
                            "citation-label of unknown type for "
                        };
                        self.warnings
                            .push(weavon_data::concat2(what, &self.reference.id));
                        Output::Null
                    }
                }
            },
            "doi" | "pmcid" | "pmid" | "url" => {
                let value = self.ask_variable(name);
                self.delete_substituted(name);
                match value.as_ref().and_then(val_to_text) {
                    None => Output::Null,
                    Some(text) => {
                        self.used.identifier = true;
                        Output::Linked(
                            identifier_url(special, &text),
                            vec![Output::Literal(output::from_text(&text))],
                        )
                    }
                }
            },
            _ => {
                let value = if form == VariableForm::Short {
                    let short = self.ask_variable(&weavon_data::concat2(name, "-short"));
                    let long = self.ask_variable(name);
                    short.or(long).map(|value| {
                        self.abbreviations
                            .and_then(|a| a.lookup(name, &value))
                            .unwrap_or(value)
                    })
                } else {
                    self.ask_variable(name)
                };
                if value.is_some() {
                    self.delete_substituted(name);
                    if form == VariableForm::Short {
                        self.delete_substituted(&weavon_data::concat2(name, "-short"));
                    }
                }
                let result = match value {
                    Some(Val::Text(x)) if special == "page" => self.page_range(&x, depth)?,
                    Some(Val::Text(x)) => Output::Literal(output::from_text(&x)),
                    Some(Val::Fancy(x)) if special == "page" => {
                        self.page_range(&output::stringify(&x), depth)?
                    }
                    Some(Val::Fancy(x)) => Output::Literal(x),
                    Some(Val::Num(n)) => {
                        Output::Literal(output::from_text(&weavon_data::i64_str(n)))
                    }
                    _ => Output::Null,
                };
                if special == "title" && !result.is_null() {
                    self.used.title = true;
                    Output::Tagged(Tag::Title, Box::new(result))
                } else {
                    result
                }
            }
        })
    }

    /// `eNumber`: each number part of the value in the form.
    pub(super) fn number(
        &mut self,
        name: &str,
        form: NumberForm,
        depth: usize,
    ) -> Result<Output, EvalError> {
        let value = self.ask_variable(name);
        let value_given = value.is_some();
        let gender = lookup_term_entries(self.locale, &term_named(name))
            .next()
            .and_then(|(term, _)| term.gender);
        let parts = match value {
            Some(Val::Num(n)) => vec![Val::Num(n)],
            Some(Val::Fancy(x)) => split_nums(&output::stringify(&x)),
            Some(Val::Text(t)) => split_nums(&t),
            _ => Vec::new(),
        };
        if value_given {
            self.delete_substituted(name);
        }
        let mut outputs = Vec::with_capacity(parts.len());
        for part in parts {
            outputs.push(self.eval_number(form, gender, &part, depth)?);
        }
        Ok(output::formatted(Formatting::default(), outputs))
    }

    pub(super) fn eval_number(
        &mut self,
        form: NumberForm,
        gender: Option<TermGender>,
        value: &Val<Vec<Inline>>,
        depth: usize,
    ) -> Result<Output, EvalError> {
        let i = match value {
            Val::Num(i) => *i,
            Val::Text(t) => return Ok(Output::Literal(output::from_text(t))),
            Val::Fancy(x) => return Ok(Output::Literal(x.clone())),
            Val::Names(_) | Val::Date(_) => return Ok(Output::Null),
        };
        let numbered = |name: String| Term {
            gender_form: gender,
            ..term_named(&name)
        };
        let decimal = i.to_string();
        let with_suffix = |this: &Self, suffix: &str| -> Result<Output, EvalError> {
            let suffix = output::parse_csl_json(this.locale, suffix, depth)?;
            Ok(Output::Literal(output::concat(vec![
                output::from_text(&decimal),
                suffix,
            ])))
        };
        match form {
            NumberForm::Numeric => Ok(Output::Literal(output::from_text(&decimal))),
            NumberForm::Roman => Ok(Output::Literal(output::from_text(&roman(i)))),
            NumberForm::LongOrdinal if (1..=10).contains(&i) => {
                match self
                    .lookup_term(&numbered(weavon_data::prefix_i64_padded(
                        "long-ordinal-",
                        i,
                        2,
                    )))
                    .into_iter()
                    .next()
                {
                    Some(text) => Ok(Output::Literal(output::from_text(text))),
                    None => self.eval_number(NumberForm::Ordinal, gender, value, depth),
                }
            }
            NumberForm::LongOrdinal | NumberForm::Ordinal => {
                let two = numbered(weavon_data::prefix_i64_padded(
                    "ordinal-",
                    i.rem_euclid(100),
                    2,
                ));
                let found = lookup_term_entries(self.locale, &two)
                    .into_iter()
                    .find(|(term, _)| i <= 99 || term.matching != Some(TermMatch::WholeNumber));
                if let Some((_, suffix)) = found {
                    return with_suffix(self, suffix);
                }
                let one = numbered(weavon_data::prefix_i64_padded(
                    "ordinal-",
                    i.rem_euclid(10),
                    2,
                ));
                let found = lookup_term_entries(self.locale, &one)
                    .into_iter()
                    .find(|(term, _)| {
                        i <= 10
                            || term.matching.is_none()
                            || term.matching == Some(TermMatch::LastDigit)
                    });
                if let Some((_, suffix)) = found {
                    return with_suffix(self, suffix);
                }
                if let Some(suffix) = self.lookup_term(&term_named("ordinal")).into_iter().next() {
                    return with_suffix(self, suffix);
                }
                self.warnings.push(weavon_data::concat2(
                    "no ordinal suffix found for ",
                    &decimal,
                ));
                Ok(Output::Literal(output::from_text(&decimal)))
            }
        }
    }

    /// `eLabel`: the term of the variable, or of the locator label, in the
    /// number that its value asks for.
    pub(super) fn label(
        &mut self,
        name: &str,
        form: TermForm,
        pluralize: Pluralize,
        formatting: &Formatting,
        depth: usize,
    ) -> Result<Output, EvalError> {
        let lookup_name = if same(name, "editortranslator") {
            "editor"
        } else {
            name
        };
        let (term_name, found) = match (name, self.locator, self.label) {
            ("locator", Some(locator), Some(label)) => {
                (label, Some(Found::Value(Val::Text(locator.to_owned()))))
            }
            ("locator", Some(locator), None)
                if begins_with_space(locator)
                    || locator.trim_start_matches(is_letter).starts_with(". ") =>
            {
                (name, None)
            }
            ("locator", Some(locator), None) => {
                ("page", Some(Found::Value(Val::Text(locator.to_owned()))))
            }
            _ => (name, self.find(lookup_name)),
        };
        let term = match found {
            None => Output::Null,
            Some(found) => {
                let number = match (pluralize, found) {
                    (Pluralize::Always, _) => TermNumber::Plural,
                    (Pluralize::Never, _) => TermNumber::Singular,
                    (Pluralize::Contextual, Found::Value(value)) => match &value {
                        Val::Text(t) => determine_plural(name, t),
                        Val::Num(n) => determine_plural(name, &n.to_string()),
                        Val::Fancy(x) => determine_plural(name, &output::stringify(x)),
                        Val::Names(names) if names.len() > 1 => TermNumber::Plural,
                        _ => TermNumber::Singular,
                    },
                    (Pluralize::Contextual, Found::Substituted) => TermNumber::Singular,
                };
                let term = Term {
                    form,
                    number: Some(number),
                    ..term_named(term_name)
                };
                self.term(&term, depth)?
            }
        };
        if let Some(suffix) = &formatting.suffix
            && suffix.starts_with('.')
            && let Output::Literal(x) = &term
            && output::stringify(x).ends_with('.')
            && !formatting.strip_periods
        {
            let mut formatting = formatting.clone();
            formatting.suffix = (suffix.chars().count() > 1)
                .then(|| weavon_core::shared::str_from(suffix, 1).to_owned());
            return Ok(output::formatted(formatting, vec![term]));
        }
        Ok(output::formatted(formatting.clone(), vec![term]))
    }

    fn page_range(&self, text: &str, depth: usize) -> Result<Output, EvalError> {
        let delimiter = self
            .lookup_term(&term_named("page-range-delimiter"))
            .into_iter()
            .next()
            .unwrap_or_default();
        let format = self.style.options.page_range_format;
        let mut parts = Vec::new();
        for range in group_ranges(text) {
            let formatted = format_page_range(format, delimiter, crate::haskell::strip(range));
            parts.push(Output::Literal(output::parse_csl_json(
                self.locale,
                &formatted,
                depth,
            )?));
        }
        Ok(output::formatted(
            Formatting {
                delimiter: Some(" ".into()),
                ..Formatting::default()
            },
            parts,
        ))
    }
}

/// `lookupVariable`: `id` and `type` come from the reference fields, and
/// `page-first` from the digits at the start of `page`.
pub(crate) fn lookup_variable(
    reference: &Reference<Vec<Inline>>,
    name: &str,
) -> Option<Val<Vec<Inline>>> {
    lookup_reference_variable(reference, &reference::Variable::new(name))
}

pub(super) fn lookup_reference_variable(
    reference: &Reference<Vec<Inline>>,
    variable: &reference::Variable,
) -> Option<Val<Vec<Inline>>> {
    match variable.folded_name() {
        "id" => (!reference.id.is_empty()).then(|| Val::Text(reference.id.clone())),
        "type" => (!reference.kind.is_empty()).then(|| Val::Text(reference.kind.clone())),
        _ => {
            let found = reference.variables.get(variable).cloned();
            if variable.folded_name() != "page-first" || found.is_some() {
                return found;
            }
            let digits = |text: &str| -> Option<Val<Vec<Inline>>> {
                let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
                weavon_data::parse_i64(&digits).map(Val::Num)
            };
            match reference
                .variables
                .get(&reference::Variable::new("pages"))?
            {
                Val::Num(n) => Some(Val::Num(*n)),
                Val::Text(t) => digits(t),
                Val::Fancy(x) => digits(&output::stringify(x)),
                _ => None,
            }
        }
    }
}

/// The number of a label term for a value (`determinePlural`).
fn determine_plural(variable: &str, text: &str) -> TermNumber {
    if same(variable, "number-of-volumes") && text != "1" && text != "0" {
        return TermNumber::Plural;
    }
    if text.contains("\\-") {
        return TermNumber::Singular;
    }
    let ungrouped = if same(variable, "page") || same(variable, "locator") {
        text.to_owned()
    } else {
        drop_digit_grouping(text)
    };
    if is_one_identifier(&ungrouped) {
        TermNumber::Singular
    } else if split_nums(text).len() > 1 {
        TermNumber::Plural
    } else {
        TermNumber::Singular
    }
}

/// `isOneIdentifier`: one word with digits, no range or list punctuation.
fn is_one_identifier(text: &str) -> bool {
    let words: Vec<&str> = text
        .split(crate::haskell::is_space)
        .filter(|w| !w.is_empty())
        .collect();
    !text.chars().any(is_sep_punct)
        && !text.contains('&')
        && !words.contains(&"and")
        && words
            .iter()
            .filter(|w| w.chars().any(|c| c.is_ascii_digit()))
            .count()
            == 1
}

/// `dropDigitGrouping`: a comma between a digit and exactly three digits goes.
fn drop_digit_grouping(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let digit = |i: usize| chars.get(i).is_some_and(char::is_ascii_digit);
    let mut out = String::with_capacity(text.len());
    for (i, c) in chars.iter().enumerate() {
        let grouping = *c == ','
            && i > 0
            && digit(i - 1)
            && digit(i + 1)
            && digit(i + 2)
            && digit(i + 3)
            && !digit(i + 4);
        if !grouping {
            out.push(*c);
        }
    }
    out
}

/// `splitNums`: runs of separators and runs of other characters; a run
/// that reads as an integer is a number, and `-` alone is an en dash.
fn split_nums(text: &str) -> Vec<Val<Vec<Inline>>> {
    let class = |c: char| is_sep_punct(c) || crate::haskell::is_space(c);
    let mut runs: Vec<&str> = Vec::new();
    let mut start = 0;
    let mut first: Option<char> = None;
    for (at, c) in text.char_indices() {
        match first {
            Some(f) if class(f) == class(c) => {}
            Some(_) => {
                runs.push(weavon_core::shared::str_range(text, start, at));
                start = at;
                first = Some(c);
            }
            None => first = Some(c),
        }
    }
    if start < text.len() {
        runs.push(weavon_core::shared::str_from(text, start));
    }
    runs.into_iter()
        .map(|run| match crate::types::read_as_int(run) {
            Some(n) => Val::Num(n),
            None if run == "-" => Val::Text("\u{2013}".into()),
            None => Val::Text(run.to_owned()),
        })
        .collect()
}

/// `toRomanNumeral`: lower-case roman numerals below 4000.
fn roman(x: i64) -> String {
    if !(0..4000).contains(&x) {
        return x.to_string();
    }
    const TABLE: [(i64, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut rest = x;
    let mut out = String::new();
    for (value, letters) in TABLE {
        while rest >= value {
            out.push_str(letters);
            rest -= value;
        }
    }
    out
}

/// `isSepPunct`: the punctuation between the pages of a range.
pub(super) fn is_sep_punct(c: char) -> bool {
    matches!(c, ',' | ';' | '-' | '\u{2013}')
}

pub(super) fn is_nonempty(value: &Val<Vec<Inline>>) -> bool {
    match value {
        Val::Text(t) => !t.is_empty(),
        Val::Fancy(x) => !x.is_empty(),
        Val::Names(names) => !names.is_empty(),
        // In `isNonEmpty`, `circa` alone does not count as non-empty.
        Val::Date(date) => {
            !(date.parts.is_empty() && date.season.is_none() && date.literal.is_none())
        }
        Val::Num(_) => true,
    }
}

pub(crate) fn val_to_text(value: &Val<Vec<Inline>>) -> Option<String> {
    match value {
        Val::Text(t) => Some(t.clone()),
        Val::Fancy(x) => Some(output::stringify(x).into_string()),
        Val::Num(n) => Some(n.to_string()),
        Val::Names(_) | Val::Date(_) => None,
    }
}

/// A variable name equals a folded name, with the full case folding of
/// `CI Text`.
pub(super) fn same(name: &str, key: &str) -> bool {
    if name.is_ascii() {
        name.eq_ignore_ascii_case(key)
    } else {
        crate::case_fold::fold(name) == key
    }
}

pub(crate) fn identifier_url(variable: &str, text: &str) -> String {
    let prefix = weavon_ast::match_name! { variable,
        "doi" => "https://doi.org/",
        "pmcid" => "https://www.ncbi.nlm.nih.gov/pmc/articles/",
        "pmid" => "https://www.ncbi.nlm.nih.gov/pubmed/",
        _ => "https://",
    };
    if text.is_empty() || text.contains("://") {
        text.to_owned()
    } else {
        weavon_data::concat2(prefix, text)
    }
}

/// The numeric test of `is-numeric`: each part between `,`, `-`, `&` and
/// `–`, without letters at its ends, is digits.
pub(super) fn is_numeric(text: &str) -> bool {
    text.split([',', '-', '&', '\u{2013}']).all(|chunk| {
        let core = crate::haskell::strip(chunk)
            .trim_end_matches(is_letter)
            .trim_start_matches(is_letter);
        !core.is_empty() && core.chars().all(|c| c.is_ascii_digit())
    })
}

/// `T.groupBy`: runs of characters split before and after `,` and `&`.
fn group_ranges(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut first: Option<char> = None;
    for (at, c) in text.char_indices() {
        if let Some(f) = first {
            let together = !(f == ',' || f == '&' || c == ',' || c == '&');
            if !together {
                if let Some(slice) = text.get(start..at) {
                    out.push(slice);
                }
                start = at;
                first = Some(c);
            }
        } else {
            first = Some(c);
        }
    }
    if start < text.len()
        && let Some(slice) = text.get(start..)
    {
        out.push(slice);
    }
    out
}

/// Formats a page range with the delimiter and range format of the style.
pub fn format_page_range(format: Option<PageRangeFormat>, delimiter: &str, text: &str) -> String {
    if text == "&" || text == "," {
        return text.to_owned();
    }
    let parts: Vec<String> = if text.contains("\\-") {
        vec![text.replace("\\-", "-")]
    } else {
        text.split(['-', '\u{2013}'])
            .map(|p| crate::haskell::strip(p).to_owned())
            .collect()
    };
    let in_range = |prefix: &str, xs: &[&str]| -> String {
        let joined = xs.join(delimiter);
        weavon_data::concat2(prefix, &joined)
    };
    match parts.as_slice() {
        [] => String::new(),
        [w] => w.clone(),
        [w, v] => {
            let Some(format) = format else {
                return in_range("", &[w, v]);
            };
            let w_prefix = w.trim_end_matches(|c: char| c.is_ascii_digit());
            let v_prefix = v.trim_end_matches(|c: char| c.is_ascii_digit());
            if w_prefix != v_prefix {
                return in_range("", &[w, v]);
            }
            let prefix = w_prefix;
            let x: Vec<char> = w.get(w_prefix.len()..).unwrap_or("").chars().collect();
            let y: Vec<char> = v.get(v_prefix.len()..).unwrap_or("").chars().collect();
            let y2: Vec<char> = if y.len() < x.len() {
                x.get(..x.len() - y.len())
                    .unwrap_or_default()
                    .iter()
                    .chain(y.iter())
                    .copied()
                    .collect()
            } else {
                y.clone()
            };
            let xs: String = x.iter().collect();
            let ys: String = y2.iter().collect();
            let second_last_zero =
                |s: &[char]| s.len().checked_sub(2).and_then(|i| s.get(i)) == Some(&'0');
            let minimal = |threshold: usize| -> String {
                let common = xs
                    .chars()
                    .zip(ys.chars())
                    .take_while(|(a, b)| a == b)
                    .count();
                if common == 0 {
                    return in_range(prefix, &[&xs, &ys]);
                }
                let rest_x = x.len() - common;
                let rest_y: String = y2.get(common..).unwrap_or_default().iter().collect();
                if rest_x == y2.len() - common {
                    if rest_y.chars().count() < threshold && y2.len() >= threshold {
                        let tail: String = y2
                            .get(y2.len() - threshold..)
                            .unwrap_or_default()
                            .iter()
                            .collect();
                        in_range(prefix, &[&xs, &tail])
                    } else {
                        in_range(prefix, &[&xs, &rest_y])
                    }
                } else {
                    in_range(prefix, &[&xs, &ys])
                }
            };
            let changed = || {
                x.iter()
                    .copied()
                    .chain(std::iter::repeat(' '))
                    .zip(y2.iter())
                    .filter(|(a, b)| a != *b)
                    .count()
            };
            match format {
                PageRangeFormat::Chicago15 | PageRangeFormat::Chicago16 => {
                    if x.len() < 3 || xs.ends_with("00") {
                        in_range(prefix, &[&xs, &ys])
                    } else if second_last_zero(&x) && second_last_zero(&y2) {
                        minimal(1)
                    } else if format == PageRangeFormat::Chicago15 && x.len() == 4 && changed() >= 3
                    {
                        in_range(prefix, &[&xs, &ys])
                    } else {
                        minimal(2)
                    }
                }
                PageRangeFormat::Expanded => in_range(
                    "",
                    &[
                        &weavon_data::concat2(prefix, &xs),
                        &weavon_data::concat2(prefix, &ys),
                    ],
                ),
                PageRangeFormat::Minimal => minimal(1),
                PageRangeFormat::MinimalTwo => minimal(2),
            }
        }
        _ => text.to_owned(),
    }
}

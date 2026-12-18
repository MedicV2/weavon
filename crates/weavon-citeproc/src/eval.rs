//! The evaluation of the elements of a style for one item: a port of the
//! parts of `Citeproc.Eval` (`citeproc` 0.14.1.1) for `text` (variables,
//! values, terms and macros), `group` with its suppression rule, `choose`,
//! `number`, `label`, `date`, `names` (with `substitute`), page ranges and
//! term lookup, with the sort key mode, the bibliography mode and the hooks
//! of disambiguation. [`crate::citeproc`] evaluates a whole document;
//! [`eval_citation`] evaluates one citation alone.

use std::collections::HashSet;
use weavon_ast::slicing::EditExt as _;

use weavon_ast::Inline;

mod citation_output;
mod dates;
mod names;
mod variables;

pub use citation_output::eval_citation;
pub(crate) use citation_output::{
    add_citation_affixes, children_mut, citation_label, handle_author_only,
    move_suffix_inside_display, remove_names_if_suppress_author, wrap_item,
};
pub(crate) use names::initialize_name;
pub use variables::format_page_range;
pub(crate) use variables::{identifier_url, lookup_variable, val_to_text};
use variables::{is_nonempty, is_numeric, is_sep_punct, lookup_reference_variable, same};

use crate::case_transform::{to_lower, to_upper};
use crate::lang::{Lang, parse_lang};
use crate::markup::TooDeep;
use crate::output::{self, Output, Tag};
use crate::reference::{self, DateParts, Name, Reference, Val};
use crate::types::{
    Condition, DatePart, DatePartForm, DatePartName, DateType, DelimiterPrecedes,
    DemoteNonDroppingParticle, Element, ElementType, Formatting, ItemType, Locale, Match,
    NameAsSortOrder, NameForm, NameFormat, NamesFormat, NumberForm, PageRangeFormat, Pluralize,
    Position, ShowDateParts, Style, Term, TermForm, TermGender, TermMatch, TermNumber, TextCase,
    TextType, Variable, VariableForm,
};
use crate::unicode_class::{is_letter, is_lower, is_upper};

/// An evaluation that cannot go on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalError {
    /// The style or the output is nested deeper than the depth limit.
    TooDeep,
    /// The evaluation used all available work units.
    WorkLimit,
    /// The conversion deadline passed.
    Deadline,
}

const MAX_EVALUATION_STEPS: usize = 1_000_000;

pub(crate) struct EvalBudget {
    pub(crate) remaining: usize,
    deadline: Option<std::time::Instant>,
}

impl EvalBudget {
    pub(crate) fn new(deadline: Option<std::time::Instant>) -> Self {
        Self {
            remaining: MAX_EVALUATION_STEPS,
            deadline,
        }
    }

    pub(crate) fn check_deadline(&self) -> Result<(), EvalError> {
        if self
            .deadline
            .is_some_and(|deadline| std::time::Instant::now() >= deadline)
        {
            return Err(EvalError::Deadline);
        }
        Ok(())
    }

    fn step(&mut self) -> Result<(), EvalError> {
        step();
        if (MAX_EVALUATION_STEPS - self.remaining).is_multiple_of(256) {
            self.check_deadline()?;
        }
        self.remaining = self.remaining.checked_sub(1).ok_or(EvalError::WorkLimit)?;
        Ok(())
    }
}

#[cfg(test)]
thread_local! {
    /// The work units of an evaluation: elements, names, name parts and the
    /// characters of a given name.
    static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts work units of an evaluation (test builds only).
pub(crate) fn step() {
    #[cfg(test)]
    STEPS.with(|steps| steps.set(steps.get() + 1));
}

impl From<TooDeep> for EvalError {
    fn from(_: TooDeep) -> EvalError {
        EvalError::TooDeep
    }
}

/// The result of one citation: its output tree and the warnings.
#[derive(Debug, Clone, PartialEq)]
pub struct Evaluated {
    /// The output of the citation.
    pub output: Output,
    /// The warnings, in code point order (upstream keeps a set).
    pub warnings: Vec<String>,
}

/// `CitationItem`: one cited item and its reference.
#[derive(Debug, Clone, PartialEq)]
pub struct CitationItem<'a> {
    /// The identifier of the item.
    pub id: String,
    /// The reference with this identifier, if the bibliography has one.
    pub reference: Option<&'a Reference<Vec<Inline>>>,
    /// The form of the item.
    pub kind: ItemType,
    /// The locator label, for example `page`.
    pub label: Option<String>,
    /// The locator, for example `33`.
    pub locator: Option<String>,
    /// The text before the item.
    pub prefix: Option<Vec<Inline>>,
    /// The text after the item.
    pub suffix: Option<Vec<Inline>>,
}

impl<'a> CitationItem<'a> {
    /// A normal item with no locator and no affixes.
    pub fn new(id: &str, reference: Option<&'a Reference<Vec<Inline>>>) -> CitationItem<'a> {
        CitationItem {
            id: id.to_owned(),
            reference,
            kind: ItemType::NormalCite,
            label: None,
            locator: None,
            prefix: None,
            suffix: None,
        }
    }
}

/// `Citation`: the items of one citation and the affixes of all of them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Citation<'a> {
    /// The number of the note that holds the citation.
    pub note_number: Option<i64>,
    /// The text before the first item.
    pub prefix: Option<Vec<Inline>>,
    /// The text after the last item.
    pub suffix: Option<Vec<Inline>>,
    /// The cited items.
    pub items: Vec<CitationItem<'a>>,
}

pub(crate) fn reference_lang(reference: &Reference<Vec<Inline>>) -> Option<Lang> {
    let text = val_to_text(
        reference
            .variables
            .get(&reference::Variable::new("language"))?,
    )?;
    parse_lang(&text).ok()
}

/// `addLangToFormatting` on each formatted part (`transform`).
fn add_lang(output: &mut Output, lang: &Lang) {
    let mut pending = vec![output];
    while let Some(output) = pending.pop() {
        match output {
            Output::Formatted(formatting, parts) => {
                formatting.lang = Some(lang.clone());
                pending.extend(parts.iter_mut());
            }
            Output::Linked(_, parts) => pending.extend(parts.iter_mut()),
            Output::InNote(inner) | Output::Tagged(_, inner) => pending.push(inner),
            Output::Literal(_) | Output::Null => {}
        }
    }
}

/// `VarCount`: the variables that a group calls, and how many are not empty.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct VarCount {
    accessed: i64,
    nonempty: i64,
}

/// A variable of the reference as the evaluation sees it. A variable that a
/// `substitute` element has used is `SubstitutedVal` upstream.
enum Found {
    Substituted,
    Value(Val<Vec<Inline>>),
}

/// The year, the month and the day of one date (`bindDateParts`).
type Ymd = [Option<i64>; 3];

/// The disambiguation data of a reference (`DisambiguationData`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DisambiguationData {
    /// The year suffix, 1 for `a`.
    pub year_suffix: Option<i64>,
    /// The hints for names (sorted by name). The references share one table of a global
    /// given-name rule; a reference gets its own copy at its first change.
    pub name_map: std::sync::Arc<Vec<(Name, NameHint)>>,
    /// The number of names to show before `et-al`.
    pub et_al_names: Option<i64>,
    /// The value of the `disambiguate` condition.
    pub condition: bool,
}

impl DisambiguationData {
    /// Looks up the disambiguation hint for `name`.
    #[must_use]
    pub fn name_hint(&self, name: &Name) -> Option<NameHint> {
        let idx = self.name_map.binary_search_by(|(k, _)| k.cmp(name)).ok()?;
        Some(self.name_map[idx].1)
    }

    /// Inserts or replaces the disambiguation hint for `name`.
    pub fn insert_name_hint(&mut self, name: Name, hint: NameHint) {
        let map = std::sync::Arc::make_mut(&mut self.name_map);
        match map.binary_search_by(|(k, _)| k.cmp(&name)) {
            Ok(idx) => map[idx].1 = hint,
            Err(idx) => map.insert_at(idx, (name, hint)),
        }
    }
}

/// `NameHints`: how a name shows more of its given name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[allow(
    missing_docs,
    reason = "the names copy the types of the citeproc library that this module ports"
)]
pub enum NameHint {
    AddInitials,
    AddGivenName,
    AddInitialsIfPrimary,
    AddGivenNameIfPrimary,
}

/// The context of the evaluation of one item.
pub(crate) struct ItemContext<'a> {
    pub style: &'a Style,
    pub locale: &'a Locale,
    pub reference: &'a Reference<Vec<Inline>>,
    pub disamb: Option<&'a DisambiguationData>,
    pub abbreviations: Option<&'a crate::abbreviations::Abbreviations>,
    pub name_format: NameFormat,
    pub locator: Option<&'a str>,
    pub label: Option<&'a str>,
    pub positions: Vec<Position>,
    pub in_sort_key: bool,
    pub in_bibliography: bool,
}

/// What the evaluation of an item used (`stateUsedIdentifier`, `stateUsedTitle`).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Used {
    pub identifier: bool,
    pub title: bool,
}

/// `eElements` for one item: the outputs, with the language of the item on
/// each formatted part.
pub(crate) fn eval_elements(
    context: ItemContext,
    elements: &[Element],
    warnings: &mut Vec<String>,
    depth: usize,
    budget: &mut EvalBudget,
) -> Result<(Vec<Output>, Used), EvalError> {
    let mut eval = Eval {
        budget,
        style: context.style,
        locale: context.locale,
        reference: context.reference,
        reference_lang: reference_lang(context.reference),
        locator: context.locator,
        label: context.label,
        positions: context.positions,
        var_count: VarCount::default(),
        substitute_names_form: None,
        name_format: context.name_format,
        substituted: Vec::new(),
        warnings,
        in_sort_key: context.in_sort_key,
        in_bibliography: context.in_bibliography,
        disamb: context.disamb,
        abbreviations: context.abbreviations,
        used_year_suffix: false,
        used: Used::default(),
    };
    let xs = eval.elements(elements, depth)?;
    Ok((xs, eval.used))
}

pub(crate) fn add_language(outputs: &mut [Output], lang: &Lang) {
    for x in outputs {
        add_lang(x, lang);
    }
}

struct Eval<'a, 'w> {
    budget: &'w mut EvalBudget,
    style: &'a Style,
    locale: &'a Locale,
    reference: &'a Reference<Vec<Inline>>,
    reference_lang: Option<Lang>,
    locator: Option<&'a str>,
    label: Option<&'a str>,
    positions: Vec<Position>,
    var_count: VarCount,
    /// The name options of the active substitution.
    substitute_names_form: Option<NamesFormat>,
    name_format: NameFormat,
    /// The variables that a `substitute` element has used.
    substituted: Vec<reference::Variable>,
    warnings: &'w mut Vec<String>,
    in_sort_key: bool,
    in_bibliography: bool,
    disamb: Option<&'a DisambiguationData>,
    abbreviations: Option<&'a crate::abbreviations::Abbreviations>,
    used_year_suffix: bool,
    used: Used,
}

impl<'a> Eval<'a, '_> {
    fn update_var_count(&mut self, accessed: i64, nonempty: i64) {
        self.var_count.accessed += accessed;
        self.var_count.nonempty += nonempty;
    }

    fn elements(&mut self, elements: &[Element], depth: usize) -> Result<Vec<Output>, EvalError> {
        let mut out = Vec::new();
        for element in elements {
            out.extend(self.element(element, depth)?);
        }
        Ok(out)
    }

    fn element(&mut self, element: &Element, depth: usize) -> Result<Vec<Output>, EvalError> {
        self.budget.step()?;
        let depth = depth.checked_sub(1).ok_or(EvalError::TooDeep)?;
        let formatting = &element.formatting;
        Ok(match &element.kind {
            ElementType::Text(TextType::Macro(name)) => match self.style.macro_elements(name) {
                None => {
                    self.warnings
                        .push(weavon_ast::join_text!("undefined macro ", name));
                    Vec::new()
                }
                Some(elements) => vec![self.group(true, formatting, elements, depth)?],
            },
            ElementType::Text(text) => {
                let output = self.text(text, depth)?;
                vec![self.with_formatting(formatting, output)]
            }
            ElementType::Group(is_macro, elements) => {
                vec![self.group(*is_macro, formatting, elements, depth)?]
            }
            ElementType::Choose(branches) => {
                for branch in branches {
                    if self.matches(branch.matching, &branch.conditions) {
                        return self.elements(&branch.elements, depth);
                    }
                }
                Vec::new()
            }
            ElementType::Number(variable, form) => {
                let output = self.number(variable.as_str(), *form, depth)?;
                vec![self.with_formatting(formatting, output)]
            }
            ElementType::Label(variable, form, pluralize) => {
                vec![self.label(variable.as_str(), *form, *pluralize, formatting, depth)?]
            }
            ElementType::Date {
                variable,
                date_type,
                show_date_parts,
                parts,
            } => vec![self.date(
                variable.as_str(),
                *date_type,
                *show_date_parts,
                parts,
                formatting,
                depth,
            )?],
            ElementType::Names(variables, names_format, substitute) => {
                vec![self.names(variables, names_format, substitute, formatting, depth)?]
            }
        })
    }

    /// `eGroup`: a group that calls variables, all of them empty, gives nothing.
    fn group(
        &mut self,
        is_macro: bool,
        formatting: &Formatting,
        elements: &[Element],
        depth: usize,
    ) -> Result<Output, EvalError> {
        let before = self.var_count;
        let xs = self.elements(elements, depth)?;
        let after = self.var_count;
        let empty = after.accessed != before.accessed && after.nonempty == before.nonempty;
        if is_macro && !empty {
            self.update_var_count(1, 1);
        }
        Ok(if empty {
            Output::Null
        } else {
            output::formatted(formatting.clone(), xs)
        })
    }

    /// `withFormatting`: title case applies only to English items.
    fn with_formatting(&self, formatting: &Formatting, output: Output) -> Output {
        if *formatting == Formatting::default() {
            return output;
        }
        let is_english = match &self.reference_lang {
            Some(lang) => lang.language == "en",
            None => self
                .locale
                .language
                .as_ref()
                .is_some_and(|lang| lang.language == "en"),
        };
        let mut formatting = formatting.clone();
        if formatting.text_case == Some(TextCase::TitleCase) && !is_english {
            formatting.text_case = None;
        }
        output::formatted(formatting, vec![output])
    }

    /// `askVariable`: the value of a variable, counted for the group rule.
    fn ask_variable(&mut self, name: &str) -> Option<Val<Vec<Inline>>> {
        if same(name, "page-first") {
            let first = |text: &str| text.chars().take_while(|c| !is_sep_punct(*c)).collect();
            return match self.ask_variable("page")? {
                Val::Text(t) => Some(Val::Text(first(&t))),
                Val::Fancy(x) => Some(Val::Text(first(&output::stringify(&x)))),
                Val::Num(n) => Some(Val::Num(n)),
                Val::Names(_) | Val::Date(_) => None,
            };
        }
        match self.find(name) {
            Some(Found::Value(value)) if is_nonempty(&value) => {
                self.update_var_count(1, 1);
                Some(value)
            }
            _ => {
                self.update_var_count(1, 0);
                None
            }
        }
    }

    /// `lookupVariable` on the reference of the state.
    fn find(&self, name: &str) -> Option<Found> {
        let variable = reference::Variable::new(name);
        if !matches!(variable.folded_name(), "id" | "type") && self.substituted.contains(&variable)
        {
            return Some(Found::Substituted);
        }
        lookup_reference_variable(self.reference, &variable).map(Found::Value)
    }

    /// `deleteSubstitutedVariables`: inside `substitute`, a variable that
    /// gave output is not used again.
    fn delete_substituted(&mut self, name: &str) {
        if self.substitute_names_form.is_some() {
            let var = reference::Variable::new(name);
            if !self.substituted.contains(&var) {
                self.substituted.push(var);
            }
        }
    }

    /// `getYearSuffix`: the automatic year suffix, once per item, when the
    /// style does not use the variable `year-suffix`.
    fn year_suffix(&mut self) -> Option<Output> {
        let n = self.disamb?.year_suffix?;
        if self.style.options.uses_year_suffix_variable || self.used_year_suffix {
            return None;
        }
        self.used_year_suffix = true;
        Some(Output::Tagged(
            Tag::YearSuffix(n),
            Box::new(Output::Literal(output::from_text(&show_year_suffix(n)))),
        ))
    }

    fn text(&mut self, text: &TextType, depth: usize) -> Result<Output, EvalError> {
        Ok(match text {
            TextType::Value(value) => {
                Output::Literal(output::parse_csl_json(self.locale, value, depth)?)
            }
            TextType::Term(term) => {
                let mut output = self.term(term, depth)?;
                if term.name == "no date"
                    && let Some(suffix) = self.year_suffix()
                {
                    output = if term.form == TermForm::Long {
                        output::formatted(
                            Formatting::default(),
                            vec![output, Output::Literal(output::from_text(" ")), suffix],
                        )
                    } else {
                        output::formatted(Formatting::default(), vec![output, suffix])
                    };
                }
                Output::Tagged(Tag::Term(Box::new(term.clone())), Box::new(output))
            }
            TextType::Macro(name) => {
                self.warnings
                    .push(weavon_ast::join_text!("unexpanded macro ", name));
                Output::Null
            }
            TextType::Variable(form, variable) => self.variable(*form, variable, depth)?,
        })
    }

    /// `lookupTerm`: the text of the first matching term of the locale.
    fn lookup_term(&self, term: &Term) -> Option<&'a str> {
        lookup_term_entries(self.locale, term)
            .next()
            .map(|(_, text)| text.as_str())
    }

    /// `lookupTerm'`: a missing form falls back to another form.
    fn term(&self, term: &Term, depth: usize) -> Result<Output, EvalError> {
        let mut term = term.clone();
        loop {
            match self.lookup_term(&term).into_iter().next() {
                Some("") => return Ok(Output::Null),
                Some(text) => {
                    return Ok(Output::Literal(output::parse_csl_json(
                        self.locale,
                        text,
                        depth,
                    )?));
                }
                None => {
                    term.form = match term.form {
                        TermForm::VerbShort => TermForm::Verb,
                        TermForm::Symbol => TermForm::Short,
                        TermForm::Verb | TermForm::Short => TermForm::Long,
                        TermForm::Long => return Ok(Output::Null),
                    };
                }
            }
        }
    }

    /// The test of a `choose` branch.
    fn matches(&self, matching: Match, conditions: &[Condition]) -> bool {
        let test = |condition: &Condition| match condition {
            Condition::HasVariable(v) if same(v.as_str(), "locator") => self.locator.is_some(),
            Condition::HasVariable(v) => match self.find(v.as_str()) {
                Some(Found::Value(x)) => is_nonempty(&x),
                Some(Found::Substituted) => true,
                None => false,
            },
            Condition::HasType(types) => {
                !self.reference.kind.is_empty() && types.contains(&self.reference.kind)
            }
            Condition::IsUncertainDate(v) => matches!(
                self.find(v.as_str()),
                Some(Found::Value(Val::Date(date))) if date.circa
            ),
            Condition::IsNumeric(v) if same(v.as_str(), "locator") => {
                self.locator.is_some_and(is_numeric)
            }
            Condition::IsNumeric(v) => match self.find(v.as_str()) {
                Some(Found::Value(Val::Num(_))) => true,
                Some(Found::Value(Val::Text(x))) => is_numeric(&x),
                Some(Found::Value(Val::Fancy(x))) => is_numeric(&output::stringify(&x)),
                _ => false,
            },
            Condition::HasLocatorType(t) => match self.label {
                Some("sub verbo") => same(t.as_str(), "sub-verbo"),
                Some(label) => crate::types::Variable::new(label) == *t,
                None => same(t.as_str(), "page") && self.locator.is_some(),
            },
            Condition::HasPosition(position) => self.positions.contains(position),
            Condition::WouldDisambiguate => self.disamb.is_some_and(|d| d.condition),
        };
        match matching {
            Match::All => conditions.iter().all(test),
            Match::Any => conditions.iter().any(test),
            Match::None => !conditions.iter().any(test),
        }
    }
}

/// `showYearSuffix`: 1 is `a`, 26 is `z`, 27 is `aa` (bijective base 26).
pub(crate) fn show_year_suffix(n: i64) -> String {
    let mut letters = Vec::new();
    let mut x = n;
    while x >= 1 {
        let r = (x - 1).rem_euclid(26);
        x = (x - 1).div_euclid(26);
        letters.push(char::from(b'a' + u8::try_from(r).unwrap_or(0)));
    }
    letters.iter().rev().collect()
}

/// Returns matching locale terms in order. Callers take the first match without
/// copying the rest.
fn lookup_term_entries<'l>(
    locale: &'l Locale,
    term: &Term,
) -> impl Iterator<Item = &'l (Term, String)> + use<'l> {
    let name = if term.name == "sub verbo" {
        "sub-verbo"
    } else {
        term.name.as_str()
    };
    let wanted = Term {
        name: name.to_owned(),
        ..term.clone()
    };
    locale
        .term_list(name)
        .into_iter()
        .flatten()
        .filter(move |(found, _)| {
            step();
            term_matches(&wanted, found)
        })
}

fn term_named(name: &str) -> Term {
    Term {
        name: name.to_owned(),
        form: TermForm::Long,
        number: None,
        gender: None,
        gender_form: None,
        matching: None,
    }
}

/// `termMatches`: equal names and forms; each other field matches when one
/// side has no value.
fn term_matches(a: &Term, b: &Term) -> bool {
    fn optional<T: PartialEq>(x: &Option<T>, y: &Option<T>) -> bool {
        x.is_none() || y.is_none() || x == y
    }
    a.name == b.name
        && a.form == b.form
        && optional(&a.number, &b.number)
        && optional(&a.gender, &b.gender)
        && optional(&a.gender_form, &b.gender_form)
        && optional(&a.matching, &b.matching)
}

#[cfg(test)]
mod tests {

    use super::{Citation, CitationItem, EvalBudget, EvalError, STEPS, eval_citation};
    use crate::output::{fix_punct, from_text};
    use crate::reference::{Name, Reference, Val, Variable};

    fn person(given: &str) -> Name {
        Name {
            family: Some("F".into()),
            given: Some(given.into()),
            ..Name::default()
        }
    }

    /// The steps of the citation of one reference with `variables` in a style
    /// whose citation layout is `layout`.
    fn steps_of(layout: &str, variables: Vec<(&str, Val<Vec<weavon_ast::Inline>>)>) -> usize {
        let style = crate::parse_style(
            &mut weavon_core::Context::pure(),
            &format!(
                "<style xmlns=\"http://purl.org/net/xbiblio/csl\"><locale><terms><term name=\"and\">and</term><term name=\"et-al\">et al.</term></terms></locale><citation><layout>{layout}</layout></citation></style>"
            ),
        )
        .unwrap();
        let reference = Reference {
            id: "a".into(),
            kind: "book".into(),
            variables: variables
                .into_iter()
                .map(|(k, v)| (Variable::new(k), v))
                .collect(),
        };
        STEPS.with(|steps| steps.set(0));
        let citation = Citation {
            items: vec![CitationItem::new("a", Some(&reference))],
            ..Citation::default()
        };
        eval_citation(&style, &style.locales[0], &citation, 128).unwrap();
        STEPS.with(std::cell::Cell::get)
    }

    #[test]
    fn evaluation_stops_when_the_work_budget_is_used() {
        let mut budget = EvalBudget {
            remaining: 2,
            deadline: None,
        };
        assert_eq!(budget.step(), Ok(()));
        assert_eq!(budget.step(), Ok(()));
        assert_eq!(budget.step(), Err(EvalError::WorkLimit));
    }

    #[test]
    fn evaluation_stops_at_an_expired_deadline() {
        let mut budget = EvalBudget::new(Some(std::time::Instant::now()));
        assert_eq!(budget.step(), Err(EvalError::Deadline));
    }

    #[test]
    fn names_evaluate_in_linear_steps() {
        type Class = (&'static str, fn(usize) -> usize);
        let classes: [Class; 4] = [
            ("authors", |n| {
                steps_of(
                    "<names variable=\"author\"><name and=\"text\" initialize-with=\". \" name-as-sort-order=\"all\"/></names>",
                    vec![("author", Val::Names(vec![person("G H"); n]))],
                )
            }),
            ("authors with et al. and the last name", |n| {
                steps_of(
                    "<names variable=\"author\"><name et-al-min=\"3\" et-al-use-first=\"2\" et-al-use-last=\"true\"/></names>",
                    vec![("author", Val::Names(vec![person("G"); n]))],
                )
            }),
            ("words of a given name", |n| {
                steps_of(
                    "<names variable=\"author\"><name initialize-with=\".\"/></names>",
                    vec![("author", Val::Names(vec![person(&"Ab-cd E. f ".repeat(n))]))],
                )
            }),
            ("substitute elements", |n| {
                steps_of(
                    &format!(
                        "<names variable=\"author\"><substitute>{}<text variable=\"title\"/></substitute></names>",
                        "<names variable=\"editor\"/><text variable=\"note\"/>".repeat(n)
                    ),
                    vec![("title", Val::Text("T".into()))],
                )
            }),
        ];
        for (name, steps) in classes {
            assert_linear(name, steps);
        }
    }

    fn assert_linear(name: &str, steps: fn(usize) -> usize) {
        {
            let (small, large) = (steps(1_000), steps(4_000));
            assert!(small >= 1_000, "{name}: {small} steps");
            assert!(large <= 5 * small, "{name}: {small} then {large} steps");
        }
    }

    /// The steps of `fixPunct` on `x` then `y`.
    fn punct_steps(x: &str, y: &str) -> usize {
        STEPS.with(|steps| steps.set(0));
        let fixed = fix_punct(vec![from_text(x), from_text(y)]);
        assert!(!fixed.is_empty());
        STEPS.with(std::cell::Cell::get)
    }

    #[test]
    fn punctuation_and_terms_take_linear_steps() {
        let fixed = fix_punct(vec![from_text(&";:".repeat(3)), from_text("!")]);
        assert_eq!(fixed, vec![Vec::new(), from_text("!")]);
        let fixed = fix_punct(vec![from_text("a!"), from_text(&".:".repeat(3))]);
        assert_eq!(fixed, vec![from_text("a!"), Vec::new()]);
        type Class = (&'static str, fn(usize) -> usize);
        let classes: [Class; 3] = [
            ("end punctuation before a mark", |n| {
                punct_steps(&";:".repeat(n), "!")
            }),
            ("start punctuation after a mark", |n| {
                punct_steps("a!", &".:".repeat(n))
            }),
            ("terms with one name, used n times", |n| {
                // n equal terms and n uses.
                let terms = "<term name=\"x\">x</term>".repeat(n);
                let style = crate::parse_style(
                    &mut weavon_core::Context::pure(),
                    &format!(
                        "<style xmlns=\"http://purl.org/net/xbiblio/csl\"><locale><terms>{terms}</terms></locale><citation><layout>{}</layout></citation></style>",
                        "<text term=\"x\"/>".repeat(n)
                    ),
                )
                .unwrap();
                let reference = Reference {
                    id: "a".into(),
                    kind: "book".into(),
                    variables: std::collections::BTreeMap::new(),
                };
                STEPS.with(|steps| steps.set(0));
                let citation = Citation {
                    items: vec![CitationItem::new("a", Some(&reference))],
                    ..Citation::default()
                };
                eval_citation(&style, &style.locales[0], &citation, 128).unwrap();
                STEPS.with(std::cell::Cell::get)
            }),
        ];
        for (name, steps) in classes {
            assert_linear(name, steps);
        }
    }
}

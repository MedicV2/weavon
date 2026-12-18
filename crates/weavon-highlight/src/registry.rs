//! The set of known syntax definitions and the language lookup.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use weavon_ast::slicing::CopyExt as _;
use weavon_ast::slicing::SliceExt as _;

use crate::syntax::{self, Syntax};
use crate::token::{SourceLine, TokenType};
use crate::tokenizer::HighlightError;
use crate::xml;

mod builtin;
mod lzma;

use builtin::{BuiltinMeta, builtin_index, builtins, parse_builtin};

include!(concat!(env!("OUT_DIR"), "/syntax-index.rs"));

/// Global lazy cache for unmodified built-in syntaxes in [`Registry::embedded`].
/// Each slot is a single `OnceLock<Option<Box<Syntax>>>` (16 bytes in `.bss`),
/// so startup and cold lookups incur zero upfront heap allocation.
static EMBEDDED_SLOTS: [OnceLock<Option<Box<Syntax>>>; BUILTIN_COUNT] =
    [const { OnceLock::new() }; BUILTIN_COUNT];

static EMBEDDED_REGISTRY: Registry = Registry {
    builtin: Some(BuiltinSlots::Static(&EMBEDDED_SLOTS)),
    overlays: BTreeMap::new(),
};

/// The result of [`Registry::highlight_classes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightedCode {
    /// The lower-case short name of the syntax, or empty for code without
    /// a syntax. Pass it to [`FormatOptions::from_attr`](crate::FormatOptions::from_attr).
    pub language: String,
    /// The highlighted lines.
    pub lines: Vec<SourceLine>,
}

/// A set of syntax definitions, keyed by the full syntax name.
#[derive(Debug, Clone, Default)]
pub struct Registry {
    /// Lazy cache for built-in definitions when this registry includes them.
    builtin: Option<BuiltinSlots>,
    /// User-added syntax definitions keyed by full syntax name. Empty for
    /// [`Registry::embedded`] and [`Registry::new`].
    overlays: BTreeMap<String, OverlayEntry>,
}

/// Storage for lazily resolved built-in syntaxes, indexed by [`BUILTIN_INDEX`].
#[derive(Debug, Clone)]
enum BuiltinSlots {
    Static(&'static [OnceLock<Option<Box<Syntax>>>]),
    Owned(Arc<[OnceLock<Option<Box<Syntax>>>]>),
}

impl BuiltinSlots {
    fn new_owned() -> Self {
        let slots: Vec<OnceLock<Option<Box<Syntax>>>> =
            (0..BUILTIN_COUNT).map(|_| OnceLock::new()).collect();
        Self::Owned(Arc::from(slots))
    }

    fn as_slice(&self) -> &[OnceLock<Option<Box<Syntax>>>] {
        match self {
            Self::Static(slots) => slots,
            Self::Owned(slots) => slots,
        }
    }
}

/// A user-added definition and its keyword lists as this registry resolves them.
#[derive(Debug, Clone)]
struct OverlayEntry {
    definition: Arc<Syntax>,
    /// The definition with its keyword lists resolved against the lists of
    /// the whole registry. Clones of a registry share the lock while they
    /// hold the same definitions. [`Registry::insert_all`] gives each entry
    /// a new lock, because a new definition can change the lists that an
    /// `include` reaches.
    resolved: Arc<OnceLock<Option<Syntax>>>,
}

impl OverlayEntry {
    fn new(syntax: Syntax) -> Self {
        Self {
            definition: Arc::new(syntax),
            resolved: Arc::default(),
        }
    }

    fn resolved(&self, registry: &Registry) -> Option<&Syntax> {
        self.resolved
            .get_or_init(|| {
                let mut budget = syntax::MAX_RESOLVED_BYTES;
                self.resolve(registry, &mut budget)
            })
            .as_ref()
    }

    fn resolve(&self, registry: &Registry, budget: &mut usize) -> Option<Syntax> {
        let mut syntax = (*self.definition).clone();
        syntax::resolve_syntax_keywords(
            &mut syntax,
            |name, list| registry.keyword_list(name, list, &Inflight::Empty),
            budget,
        );
        Some(syntax)
    }
}

/// Stack-allocated chain of built-in syntaxes currently being resolved, so a
/// cyclic cross-syntax keyword list `<include>` reads lists without recursion
/// or locks.
enum Inflight<'a> {
    Empty,
    Cons {
        name: &'a str,
        lists: &'a BTreeMap<String, Vec<syntax::ListItem>>,
        prev: &'a Inflight<'a>,
    },
}

impl<'a> Inflight<'a> {
    fn get(&self, target: &str) -> Option<&'a BTreeMap<String, Vec<syntax::ListItem>>> {
        let mut cur = self;
        loop {
            match cur {
                Self::Empty => return None,
                Self::Cons { name, lists, prev } => {
                    if *name == target {
                        return Some(lists);
                    }
                    cur = prev;
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn clean_definitions() -> impl Iterator<Item = Syntax> {
    builtins()
        .iter()
        .filter(|meta| meta.path().is_empty())
        .map(|meta| {
            parse_builtin(meta).unwrap_or_else(|| unreachable!("cannot decode {}", meta.name()))
        })
}

enum MergedRef<'a> {
    Builtin(usize, &'static BuiltinMeta),
    Overlay(&'a str, &'a OverlayEntry),
}

impl<'a> MergedRef<'a> {
    fn name(&self) -> &'a str {
        match self {
            Self::Builtin(_, meta) => meta.name(),
            Self::Overlay(name, _) => name,
        }
    }

    fn short_name(&self) -> &'a str {
        match self {
            Self::Builtin(_, meta) => meta.short_name(),
            Self::Overlay(_, entry) => &entry.definition.short_name,
        }
    }

    fn matches_extension(&self, file: &str) -> bool {
        match self {
            Self::Builtin(_, meta) => meta.extensions().any(|glob| match_glob(glob, file)),
            Self::Overlay(_, entry) => entry
                .definition
                .extensions
                .iter()
                .any(|glob| match_glob(glob, file)),
        }
    }

    fn resolved(&self, registry: &'a Registry) -> Option<&'a Syntax> {
        match self {
            Self::Builtin(idx, _) => registry.resolve_builtin(*idx),
            Self::Overlay(_, entry) => entry.resolved(registry),
        }
    }
}

struct MergedEntries<'a> {
    builtin_idx: usize,
    builtin_len: usize,
    overlays: std::iter::Peekable<std::collections::btree_map::Iter<'a, String, OverlayEntry>>,
}

impl<'a> Iterator for MergedEntries<'a> {
    type Item = MergedRef<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let builtin = (self.builtin_idx < self.builtin_len)
            .then(|| builtins().get(self.builtin_idx))
            .flatten();
        match (builtin, self.overlays.peek()) {
            (Some(b), Some(&(o_name, _))) => match b.name().cmp(o_name.as_str()) {
                std::cmp::Ordering::Less => {
                    let idx = self.builtin_idx;
                    self.builtin_idx += 1;
                    Some(MergedRef::Builtin(idx, b))
                }
                std::cmp::Ordering::Equal => {
                    self.builtin_idx += 1;
                    let (name, entry) = self.overlays.next()?;
                    Some(MergedRef::Overlay(name.as_str(), entry))
                }
                std::cmp::Ordering::Greater => {
                    let (name, entry) = self.overlays.next()?;
                    Some(MergedRef::Overlay(name.as_str(), entry))
                }
            },
            (Some(b), None) => {
                let idx = self.builtin_idx;
                self.builtin_idx += 1;
                Some(MergedRef::Builtin(idx, b))
            }
            (None, Some(_)) => {
                let (name, entry) = self.overlays.next()?;
                Some(MergedRef::Overlay(name.as_str(), entry))
            }
            (None, None) => None,
        }
    }
}

/// Compares the lower case of `text` with `lower`.
fn cmp_lower(text: &str, lower: &str) -> std::cmp::Ordering {
    if text.is_ascii() {
        text.bytes()
            .map(|b| b.to_ascii_lowercase())
            .cmp(lower.bytes())
    } else {
        text.to_lowercase().as_str().cmp(lower)
    }
}

fn eq_ignore_case(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b || a.to_lowercase() == b.to_lowercase()
    }
}

/// The most definition files that [`Registry::load_dir`] reads from one
/// directory. Skylighting has 200.
pub const MAX_DEFINITION_FILES: usize = 4096;

/// The largest definition file that [`Registry::load_dir`] reads. The
/// largest file of skylighting has about 300 KB.
pub const MAX_DEFINITION_BYTES: usize = 16 * 1024 * 1024;

/// The largest cumulative raw byte size across all syntax definition files
/// loaded into one registry (64 MiB).
pub const MAX_TOTAL_DEFINITION_BYTES: usize = 64 * 1024 * 1024;

/// The sorted paths in `dir` of the `.xml` names of `names`, without `._`
/// names.
fn definition_files(dir: &str, names: Vec<String>) -> Result<Vec<String>, String> {
    let mut files = Vec::new();
    for name in names {
        let wanted =
            Path::new(&name).extension().is_some_and(|x| x == "xml") && !name.starts_with("._");
        if wanted {
            if files.len() == MAX_DEFINITION_FILES {
                return Err(weavon_ast::join_text!(
                    dir,
                    ": more than ",
                    MAX_DEFINITION_FILES,
                    " syntax definitions"
                ));
            }
            let sep = if dir.contains('\\') && !dir.contains('/') {
                "\\"
            } else {
                "/"
            };
            files.push(format!("{}{sep}{name}", dir.trim_end_matches(['/', '\\'])));
        }
    }
    weavon_ast::SortCold::sort_cold(files.as_mut_slice());
    Ok(files)
}

impl weavon_highlight_core::SyntaxLookup for Registry {
    fn get(&self, name: &str) -> Option<&Syntax> {
        Registry::get(self, name)
    }
}

impl Registry {
    /// An empty registry.
    ///
    /// ```
    /// let registry = weavon_highlight::Registry::new();
    /// assert!(registry.lookup("rust").is_none());
    /// ```
    pub fn new() -> Registry {
        Registry::default()
    }

    /// The registry of the embedded definitions and the clean-room
    /// languages of the crate. Definitions load on demand.
    ///
    /// ```
    /// let registry = weavon_highlight::Registry::embedded();
    /// assert_eq!(registry.lookup("rs").map(|s| s.name()), Some("Rust"));
    /// assert_eq!(registry.lookup("js").map(|s| s.name()), Some("JavaScript"));
    /// ```
    pub fn embedded() -> &'static Registry {
        &EMBEDDED_REGISTRY
    }

    #[cfg(test)]
    fn index_embedded() -> Self {
        Registry {
            builtin: Some(BuiltinSlots::new_owned()),
            overlays: BTreeMap::new(),
        }
    }

    fn merged_entries(&self) -> MergedEntries<'_> {
        MergedEntries {
            builtin_idx: 0,
            builtin_len: if self.builtin.is_some() {
                BUILTIN_COUNT
            } else {
                0
            },
            overlays: self.overlays.iter().peekable(),
        }
    }

    fn resolve_builtin(&self, idx: usize) -> Option<&Syntax> {
        self.resolve_builtin_with_inflight(idx, &Inflight::Empty)
    }

    fn resolve_builtin_with_inflight(
        &self,
        idx: usize,
        inflight: &Inflight<'_>,
    ) -> Option<&Syntax> {
        let slots = self.builtin.as_ref()?.as_slice();
        let slot = slots.get(idx)?;
        if let Some(cached) = slot.get() {
            return cached.as_deref();
        }
        let meta = builtins().get(idx)?;
        let resolved = parse_builtin(meta).map(|mut syntax| {
            let mut budget = syntax::MAX_RESOLVED_BYTES;
            let next_inflight = Inflight::Cons {
                name: &syntax.name,
                lists: &syntax.lists,
                prev: inflight,
            };
            syntax::resolve_syntax_keywords_parts(
                &syntax.name,
                &syntax.lists,
                &mut syntax.contexts,
                |name, list| self.keyword_list(name, list, &next_inflight),
                &mut budget,
            );
            Box::new(syntax)
        });
        let _ = slot.set(resolved);
        slot.get()?.as_deref()
    }

    fn keyword_list<'a>(
        &'a self,
        name: &str,
        list: &str,
        inflight: &Inflight<'a>,
    ) -> Option<&'a [syntax::ListItem]> {
        if let Some(entry) = self.overlays.get(name) {
            return entry.definition.lists.get(list).map(Vec::as_slice);
        }
        if let Some(lists) = inflight.get(name) {
            return lists.get(list).map(Vec::as_slice);
        }
        if self.builtin.is_some()
            && let Ok(idx) = builtins().binary_search_by_key(&name, |m| m.name())
        {
            return self
                .resolve_builtin_with_inflight(idx, inflight)?
                .lists
                .get(list)
                .map(Vec::as_slice);
        }
        None
    }

    /// Adds one definition from the text of its XML file. A definition with
    /// the same full name replaces the earlier one.
    ///
    /// ```
    /// let mut registry = weavon_highlight::Registry::new();
    /// let xml = r#"<language name="Tiny" extensions="*.tiny"><highlighting>
    ///   <contexts><context name="Normal" attribute="Normal Text"/></contexts>
    ///   <itemDatas><itemData name="Normal Text" defStyleNum="dsNormal"/></itemDatas>
    ///   </highlighting></language>"#;
    /// registry.add_definition("tiny.xml", xml).unwrap();
    /// assert_eq!(registry.lookup("x.tiny").map(|s| s.name()), Some("Tiny"));
    /// assert_eq!(registry.lookup("tiny").map(|s| s.name()), Some("Tiny"));
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the parse error of the file, with the path, as skylighting
    /// gives it.
    pub fn add_definition(&mut self, path: &str, text: &str) -> Result<(), String> {
        let s = parse_definition(path, text)
            .map_err(|e| format!("Error parsing file {}: {e}", haskell_show(path)))?;
        self.insert_all(vec![s]);
        Ok(())
    }

    /// Adds each `.xml` file of the directory `dir`. `names` are the names
    /// of the entries of `dir`, and `read` reads one file. A writer passes
    /// the result of `Host::list_directory` (via `Context`) and the file read of its
    /// `Context`, so that the sandbox rules apply. Names that start with
    /// `._` are skipped. The files are added in name order.
    ///
    /// ```
    /// use weavon_highlight::Registry;
    /// let mut registry = Registry::new();
    /// let loaded = registry.load_dir("defs", vec!["notes.txt".to_string()], |_| Ok(Vec::new()));
    /// assert_eq!(loaded, Ok(()));
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the first read or parse error. A directory with more than
    /// [`MAX_DEFINITION_FILES`] definition files, or a file larger than
    /// [`MAX_DEFINITION_BYTES`], is an error.
    pub fn load_dir(
        &mut self,
        dir: &str,
        names: Vec<String>,
        mut read: impl FnMut(&str) -> Result<Vec<u8>, String>,
    ) -> Result<(), String> {
        let files = definition_files(dir, names)?;
        let mut parsed = Vec::with_capacity(files.len());
        let mut total_bytes: usize = 0;
        for path in &files {
            let bytes = read(path)?;
            total_bytes = total_bytes.saturating_add(bytes.len());
            if total_bytes > MAX_TOTAL_DEFINITION_BYTES {
                return Err(weavon_ast::join_text!(
                    dir,
                    ": syntax definitions exceed ",
                    MAX_TOTAL_DEFINITION_BYTES,
                    " bytes"
                ));
            }
            let syntax = parse_bytes(path, &bytes)
                .map_err(|e| format!("Error parsing file {}: {e}", haskell_show(path)))?;
            parsed.push(syntax);
        }
        self.insert_all(parsed);
        Ok(())
    }

    /// Adds definition files that the caller has read: each one is a path
    /// and the bytes of the file, in the order of the command line. A
    /// definition with the same full name as an earlier one replaces it.
    ///
    /// ```
    /// use weavon_highlight::Registry;
    /// let mut registry = Registry::new();
    /// let xml = r#"<language name="Tiny" extensions="*.tiny"><highlighting>
    ///   <contexts><context name="Normal" attribute="Normal Text"/></contexts>
    ///   <itemDatas><itemData name="Normal Text" defStyleNum="dsNormal"/></itemDatas>
    ///   </highlighting></language>"#;
    /// assert_eq!(registry.add_definitions([("tiny.xml", xml.as_bytes())]), Ok(()));
    /// assert_eq!(registry.lookup("tiny").map(|s| s.name()), Some("Tiny"));
    /// ```
    ///
    /// # Errors
    ///
    /// Returns the first parse error without the path, as Pandoc reports it
    /// for `--syntax-definition`, or an error for more than
    /// [`MAX_DEFINITION_FILES`] files, a file larger than
    /// [`MAX_DEFINITION_BYTES`] or a file that is not UTF-8. On an error,
    /// the registry does not change.
    pub fn add_definitions<'a>(
        &mut self,
        files: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    ) -> Result<(), String> {
        let mut parsed = Vec::new();
        let mut total_bytes: usize = 0;
        for (path, bytes) in files {
            if parsed.len() == MAX_DEFINITION_FILES {
                return Err(weavon_ast::join_text!(
                    "more than ",
                    MAX_DEFINITION_FILES,
                    " syntax definitions"
                ));
            }
            total_bytes = total_bytes.saturating_add(bytes.len());
            if total_bytes > MAX_TOTAL_DEFINITION_BYTES {
                return Err(weavon_ast::join_text!(
                    "syntax definitions exceed ",
                    MAX_TOTAL_DEFINITION_BYTES,
                    " bytes"
                ));
            }
            parsed.push(parse_bytes(path, bytes)?);
        }
        self.insert_all(parsed);
        Ok(())
    }

    /// Adds `parsed` and resolves the keyword lists of each added
    /// definition, with one byte budget for all of them. The other
    /// definitions resolve again on demand, because an added definition can
    /// change the lists that their `include` items reach.
    fn insert_all(&mut self, parsed: Vec<Syntax>) {
        for syntax in parsed {
            let name = syntax.name.clone();
            self.overlays.insert(name, OverlayEntry::new(syntax));
        }
        for entry in self.overlays.values_mut() {
            entry.resolved = Arc::default();
        }
        if self.builtin.is_some() {
            self.builtin = Some(BuiltinSlots::new_owned());
        }
        let mut budget = syntax::MAX_RESOLVED_BYTES;
        for entry in self.overlays.values() {
            let syntax = entry.resolve(self, &mut budget);
            let _ = entry.resolved.set(syntax);
        }
    }

    /// Finds a syntax by its full name, by its short name (both without
    /// case) or by a file extension, in this order, as skylighting's
    /// `lookupSyntax` does.
    ///
    /// ```
    /// let registry = weavon_highlight::Registry::embedded();
    /// assert_eq!(registry.lookup("RUST").map(|s| s.name()), Some("Rust"));
    /// assert_eq!(registry.lookup("javascriptreact").map(|s| s.name()), Some("JavaScript React (JSX)"));
    /// assert_eq!(registry.lookup("RS"), None);
    /// ```
    pub fn lookup(&self, lang: &str) -> Option<&Syntax> {
        match lang {
            "csharp" => return self.lookup("cs"),
            "fortran" => return self.lookup("for"),
            _ => {}
        }
        if self.builtin.is_none() && self.overlays.is_empty() {
            return None;
        }
        // Two names are the same when their lower case is the same; for
        // ASCII names that is a comparison without case.
        if let Some(syntax) = self.get(lang) {
            return Some(syntax);
        }
        if self.overlays.is_empty() {
            // The sorted tables of the build give the same entries, in the
            // same order, as the scans below.
            let mut buf = [0u8; 64];
            let owned;
            let lower = match buf.get_mut(..lang.len()) {
                Some(bytes) if lang.is_ascii() => {
                    bytes.copy_all(lang.as_bytes());
                    bytes.make_ascii_lowercase();
                    std::str::from_utf8(bytes).unwrap_or_default()
                }
                _ => {
                    owned = lang.to_lowercase();
                    owned.as_str()
                }
            };
            let index = builtin_index();
            if let Some(syntax) = self
                .builtin_by_lower(&index.by_name, BuiltinMeta::name, lower)
                .or_else(|| {
                    self.builtin_by_lower(&index.by_short_name, BuiltinMeta::short_name, lower)
                })
            {
                return Some(syntax);
            }
        } else {
            if let Some(syntax) = self
                .merged_entries()
                .filter(|entry| eq_ignore_case(entry.name(), lang))
                .find_map(|entry| entry.resolved(self))
            {
                return Some(syntax);
            }
            if let Some(syntax) = self
                .merged_entries()
                .filter(|entry| eq_ignore_case(entry.short_name(), lang))
                .find_map(|entry| entry.resolved(self))
            {
                return Some(syntax);
            }
        }
        let mut stack_buf = [0u8; 64];
        let owned;
        let file = if lang.len() + 2 <= stack_buf.len() {
            stack_buf[0] = b'*';
            stack_buf[1] = b'.';
            stack_buf
                .at_mut(2..2 + lang.len())
                .copy_all(lang.as_bytes());
            std::str::from_utf8(&stack_buf[..2 + lang.len()]).unwrap_or_default()
        } else {
            owned = weavon_ast::join_text!("*.", lang);
            owned.as_str()
        };
        self.merged_entries()
            .filter(|entry| entry.matches_extension(file))
            .find_map(|entry| entry.resolved(self))
    }

    /// The first built-in definition in index order whose `key` has the
    /// lower case `lower`. `table` holds the indexes in the order of the
    /// lower-case keys.
    fn builtin_by_lower(
        &self,
        table: &[u8],
        key: fn(&BuiltinMeta) -> &'static str,
        lower: &str,
    ) -> Option<&Syntax> {
        let metas = builtins();
        let order = |i: &u8| {
            metas
                .get(usize::from(*i))
                .map_or(std::cmp::Ordering::Less, |meta| cmp_lower(key(meta), lower))
        };
        let start = table.partition_point(|i| order(i).is_lt());
        table
            .get(start..)?
            .iter()
            .take_while(|i| order(i).is_eq())
            .find_map(|i| self.resolve_builtin(usize::from(*i)))
    }

    /// Finds the syntax of the first class that names a language, as
    /// Pandoc chooses the language of a code element.
    ///
    /// ```
    /// let registry = weavon_highlight::Registry::embedded();
    /// let classes = ["numberLines".to_string(), "zig".to_string()];
    /// assert_eq!(registry.lookup_classes(&classes).map(|s| s.name()), Some("Zig"));
    /// ```
    pub fn lookup_classes<S: AsRef<str>>(&self, classes: &[S]) -> Option<&Syntax> {
        classes.iter().find_map(|c| self.lookup(c.as_ref()))
    }

    /// Highlights the code of a `CodeBlock` or `Code` element with the
    /// classes `classes`, as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> does. `max_depth` is the largest
    /// size of the context stack.
    ///
    /// - The first class that names a language selects the syntax. The
    ///   language of the result is its lower-case short name.
    /// - Without a syntax, the class `numberLines` or `number-lines` gives
    ///   each line as one `Normal` token, with an empty language.
    /// - Otherwise the result is `None`: the writer gives plain code.
    ///
    /// ```
    /// use weavon_highlight::{Registry, TokenType};
    /// let registry = Registry::embedded();
    /// let classes = ["rs".to_string()];
    /// let code = registry.highlight_classes(&classes, "let x;", 64);
    /// assert_eq!(code.and_then(Result::ok).map(|c| c.language), Some("rust".to_string()));
    /// let classes = ["nosuch".to_string(), "numberLines".to_string()];
    /// let code = registry.highlight_classes(&classes, "a\nb", 64).and_then(Result::ok);
    /// let lines = code.map(|c| c.lines);
    /// assert_eq!(lines, Some(vec![
    ///     vec![(TokenType::Normal, "a".to_string())],
    ///     vec![(TokenType::Normal, "b".to_string())],
    /// ]));
    /// assert!(registry.highlight_classes(&["nosuch".to_string()], "a", 64).is_none());
    /// ```
    ///
    /// # Errors
    ///
    /// The inner result is the error of [`highlight`](crate::highlight).
    /// Pandoc then reports `Could not highlight code block` and gives plain
    /// code.
    pub fn highlight_classes<S: AsRef<str>>(
        &self,
        classes: &[S],
        code: &str,
        max_depth: usize,
    ) -> Option<Result<HighlightedCode, String>> {
        self.highlight_classes_with_deadline(classes, code, max_depth, None)
            .map(|result| result.map_err(|error| error.to_string()))
    }

    /// Highlights code as [`highlight_classes`](Self::highlight_classes)
    /// does, and stops when `deadline` passes, as
    /// [`highlight_with_deadline`](crate::highlight_with_deadline) does.
    ///
    /// ```
    /// use std::time::Instant;
    /// use weavon_highlight::{HighlightError, Registry};
    /// let registry = Registry::embedded();
    /// let classes = ["rs".to_string()];
    /// let code = registry.highlight_classes_with_deadline(&classes, "let x;", 64, Some(Instant::now()));
    /// assert_eq!(code, Some(Err(HighlightError::DeadlinePassed)));
    /// ```
    ///
    /// # Errors
    ///
    /// The inner result is the error of
    /// [`highlight_with_deadline`](crate::highlight_with_deadline).
    pub fn highlight_classes_with_deadline<S: AsRef<str>>(
        &self,
        classes: &[S],
        code: &str,
        max_depth: usize,
        deadline: Option<Instant>,
    ) -> Option<Result<HighlightedCode, HighlightError>> {
        match self.lookup_classes(classes) {
            Some(syntax) => Some(
                crate::highlight_with_deadline(self, syntax, code, max_depth, deadline).map(
                    |lines| HighlightedCode {
                        language: syntax.short_name.to_lowercase(),
                        lines,
                    },
                ),
            ),
            None if classes
                .iter()
                .any(|class| matches!(class.as_ref(), "numberLines" | "number-lines")) =>
            {
                Some(Ok(HighlightedCode {
                    language: String::new(),
                    lines: code
                        .split_terminator('\n')
                        .map(|line| vec![(TokenType::Normal, line.to_string())])
                        .collect(),
                }))
            }
            None => None,
        }
    }

    /// The names that `--list-highlight-languages` prints: the lower-case
    /// short names, sorted. <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> leaves out `alert` (the `Alerts`
    /// syntax), although a code block with the class `alert` highlights;
    /// the list does the same.
    ///
    /// ```
    /// let names = weavon_highlight::Registry::embedded().language_names();
    /// assert!(names.contains(&"rust".to_string()));
    /// assert!(!names.contains(&"alert".to_string()));
    /// ```
    pub fn language_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .merged_entries()
            .map(|entry| entry.short_name().to_lowercase())
            .filter(|name| name != "alert")
            .collect();
        weavon_ast::SortCold::sort_cold(names.as_mut_slice());
        names.dedup();
        names
    }

    /// Each syntax, in the order of the full names.
    pub fn syntaxes(&self) -> impl Iterator<Item = &Syntax> {
        self.merged_entries()
            .filter_map(|entry| entry.resolved(self))
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Syntax> {
        if let Some(entry) = self.overlays.get(name) {
            return entry.resolved(self);
        }
        if self.builtin.is_some()
            && let Ok(idx) = builtins().binary_search_by_key(&name, |m| m.name())
        {
            return self.resolve_builtin(idx);
        }
        None
    }
}

/// Parses one definition file. The size limit applies first, then the
/// UTF-8 check: Pandoc stops for a byte that is not UTF-8 also in a comment.
fn parse_bytes(path: &str, bytes: &[u8]) -> Result<Syntax, String> {
    if bytes.len() > MAX_DEFINITION_BYTES {
        return Err(weavon_ast::join_text!(
            path,
            ": a syntax definition is larger than ",
            MAX_DEFINITION_BYTES,
            " bytes"
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|error| utf8_message(bytes, &error))?;
    parse_definition(path, text)
}

/// Returns the embedded definitions with the syntax definition files of
/// `options` added. The result is `None` when `options` has no highlight
/// style or no syntax definition file.
///
/// # Errors
///
/// Gives `Error::SyntaxMap` when a definition file is not valid.
pub fn load_registry(
    options: &weavon_core::WriterOptions,
) -> weavon_core::Result<Option<Registry>> {
    if options.highlight_style.is_none() || options.syntax_definitions.is_empty() {
        return Ok(None);
    }
    let mut registry = Registry::embedded().clone();
    registry
        .add_definitions(
            options
                .syntax_definitions
                .iter()
                .map(|file| (file.path.as_str(), &*file.bytes)),
        )
        .map_err(|e| weavon_core::Error::SyntaxMap(e.into()))?;
    Ok(Some(registry))
}

/// The message of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> for a definition file that is not UTF-8.
///
/// ```text
/// Cannot decode byte '\xff': Data.Text.Internal.Encoding: Invalid UTF-8 stream
/// ```
pub fn utf8_message(bytes: &[u8], error: &std::str::Utf8Error) -> String {
    let byte = bytes.get(error.valid_up_to()).copied().unwrap_or(0);
    format!("Cannot decode byte '\\x{byte:x}': Data.Text.Internal.Encoding: Invalid UTF-8 stream")
}

fn parse_definition(path: &str, text: &str) -> Result<Syntax, String> {
    let root = xml::parse_definition(text)?;
    syntax::document_to_syntax(path, &root)
}

/// Matches a file name with a glob that has `*` wildcards.
fn match_glob(glob: &str, name: &str) -> bool {
    let mut parts = glob.split('*');
    let Some(first) = parts.next() else {
        return name.is_empty();
    };
    let Some(mut remaining) = name.strip_prefix(first) else {
        return false;
    };
    let Some(last) = parts.next_back() else {
        return remaining.is_empty();
    };
    for part in parts {
        match remaining.find(part) {
            Some(i) => remaining = remaining.at(i + part.len()..),
            None => return false,
        }
    }
    remaining.len() >= last.len() && remaining.ends_with(last)
}

/// The text of a string as Haskell's `show` gives it, for error messages.
fn haskell_show(s: &str) -> String {
    weavon_ast::json::show_string(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TINY: &str = r#"<language name="Tiny" extensions="*.tiny"><highlighting>
        <contexts><context name="Normal" attribute="Normal Text"/></contexts>
        <itemDatas><itemData name="Normal Text" defStyleNum="dsNormal"/></itemDatas>
        </highlighting></language>"#;

    fn names(list: &str) -> Vec<String> {
        list.split(' ').map(String::from).collect()
    }

    #[test]
    fn haskell_show_delegates_to_weavon_ast_show_string() {
        assert_eq!(haskell_show("\x7f"), "\"\\DEL\"");
        assert_eq!(haskell_show("\u{000e}H"), "\"\\SO\\&H\"");
        assert_eq!(haskell_show("\u{001f}0"), "\"\\US0\"");
        assert_eq!(haskell_show("a\"b\\c\n\t"), "\"a\\\"b\\\\c\\n\\t\"");
    }

    /// `load_dir` reads only the `.xml` names that the caller lists, with
    /// the function of the caller, and rejects a file above the size limit.
    #[test]
    fn load_dir_reads_through_the_caller() {
        let mut read_paths = Vec::new();
        let mut registry = Registry::new();
        let listed = names("tiny.xml ._tiny.xml notes.txt xml");
        let loaded = registry.load_dir("defs", listed, |p| {
            read_paths.push(p.to_string());
            Ok(TINY.as_bytes().to_vec())
        });
        assert_eq!(loaded, Ok(()));
        assert_eq!(read_paths, ["defs/tiny.xml"]);
        assert!(registry.lookup("tiny").is_some());
        let too_large = Registry::new().load_dir("defs", names("tiny.xml"), |_| {
            Ok(vec![b' '; MAX_DEFINITION_BYTES + 1])
        });
        assert!(too_large.is_err_and(|e| e.contains("larger than")));
    }

    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> stops for a byte that is not UTF-8, also in a comment.
    #[test]
    fn a_definition_must_be_utf8() {
        let mut bad = b"<!-- \xff -->\n".to_vec();
        bad.extend_from_slice(TINY.as_bytes());
        let mut registry = Registry::new();
        assert_eq!(
            registry.add_definitions([("bad.xml", bad.as_slice())]),
            Err(
                "Cannot decode byte '\\xff': Data.Text.Internal.Encoding: Invalid UTF-8 stream"
                    .into()
            )
        );
        assert!(registry.lookup("tiny").is_none());
        let good = format!("\u{feff}<?xml version=\"1.0\"?>\n<!-- é -->\n{TINY}");
        assert_eq!(
            registry.add_definitions([("ok.xml", good.as_bytes())]),
            Ok(())
        );
        assert!(registry.lookup("tiny").is_some());
    }

    #[test]
    fn load_dir_rejects_too_many_definition_files() {
        let listed = (0..=MAX_DEFINITION_FILES)
            .map(|i| format!("{i}.xml"))
            .collect();
        let loaded = Registry::new().load_dir("defs", listed, |_| Ok(Vec::new()));
        assert!(loaded.is_err_and(|e| e.contains("more than")));
    }

    /// The full names of the XML definitions that `registry` has parsed.
    fn parsed_xml(registry: &Registry) -> Vec<&str> {
        let Some(slots) = registry.builtin.as_ref().map(BuiltinSlots::as_slice) else {
            return Vec::new();
        };
        builtins()
            .iter()
            .zip(slots)
            .filter_map(|(meta, slot)| {
                (!meta.path().is_empty() && slot.get().is_some()).then_some(meta.name())
            })
            .collect()
    }

    /// The token type of the first token `word` when `classes` highlights
    /// `code`.
    fn kind_of(registry: &Registry, classes: &str, code: &str, word: &str) -> Option<TokenType> {
        let code = registry
            .highlight_classes(&names(classes), code, 64)?
            .ok()?;
        code.lines
            .into_iter()
            .flatten()
            .find_map(|(kind, text)| (text == word).then_some(kind))
    }

    #[test]
    fn cold_highlight_loads_only_one_xml_definition() {
        let registry = Registry::index_embedded();
        assert!(registry.language_names().contains(&"cabal".to_string()));
        assert!(parsed_xml(&registry).is_empty());
        let result = registry.highlight_classes(&names("cabal"), "name: test", 64);
        assert!(
            matches!(result, Some(Ok(code)) if code.language == "cabal" && !code.lines.is_empty())
        );
        assert_eq!(parsed_xml(&registry), ["Cabal"]);
    }

    #[test]
    fn adding_a_definition_parses_no_embedded_xml_definition() {
        let mut registry = Registry::index_embedded();
        registry.add_definition("tiny.xml", TINY).unwrap();
        assert!(registry.lookup("tiny").is_some());
        assert!(parsed_xml(&registry).is_empty());
    }

    /// `SASS` includes keyword lists of `SCSS`. An added `SCSS` changes
    /// them in that registry only.
    #[test]
    fn an_added_scss_changes_the_lists_of_sass_in_one_registry() {
        const SCSS: &str = r#"<language name="SCSS" extensions="*.scss"><highlighting>
            <list name="properties"><item>probe</item></list>
            <contexts><context name="Normal" attribute="Normal Text"/></contexts>
            <itemDatas><itemData name="Normal Text" defStyleNum="dsNormal"/></itemDatas>
            </highlighting></language>"#;
        let code = "a\n  margin: 1px\n  probe: 1px";
        let embedded = Registry::embedded();
        assert_eq!(
            kind_of(embedded, "sass", code, "margin"),
            Some(TokenType::Keyword)
        );
        let mut custom = embedded.clone();
        custom.add_definition("scss.xml", SCSS).unwrap();
        assert_eq!(
            kind_of(&custom, "sass", code, "probe"),
            Some(TokenType::Keyword)
        );
        assert_ne!(
            kind_of(&custom, "sass", code, "margin"),
            Some(TokenType::Keyword)
        );
        assert_eq!(
            kind_of(embedded, "sass", code, "margin"),
            Some(TokenType::Keyword)
        );
        assert_ne!(
            kind_of(embedded, "sass", code, "probe"),
            Some(TokenType::Keyword)
        );
    }

    /// A definition that the caller adds later changes the lists that an
    /// earlier added definition includes.
    #[test]
    fn a_later_definition_changes_the_lists_of_an_earlier_one() {
        const A: &str = r#"<language name="A" extensions="*.a"><highlighting>
            <list name="kw"><include>words##B</include></list>
            <contexts><context name="N" attribute="Normal"><keyword String="kw" attribute="K"/></context></contexts>
            <itemDatas><itemData name="Normal" defStyleNum="dsNormal"/>
            <itemData name="K" defStyleNum="dsKeyword"/></itemDatas>
            </highlighting></language>"#;
        const B: &str = r#"<language name="B" extensions="*.b"><highlighting>
            <list name="words"><item>late</item></list>
            <contexts><context name="N" attribute="Normal"/></contexts>
            <itemDatas><itemData name="Normal" defStyleNum="dsNormal"/></itemDatas>
            </highlighting></language>"#;
        let mut registry = Registry::new();
        registry.add_definition("a.xml", A).unwrap();
        assert_eq!(
            kind_of(&registry, "a", "late", "late"),
            Some(TokenType::Normal)
        );
        registry.add_definition("b.xml", B).unwrap();
        assert_eq!(
            kind_of(&registry, "a", "late", "late"),
            Some(TokenType::Keyword)
        );
    }

    #[test]
    fn packed_xml_preserves_every_embedded_definition() {
        let source = include_str!("../data/syntax-definitions.txt");
        let mut count = 0;
        for (path, text) in source
            .split('\u{c}')
            .filter_map(|part| part.split_once('\n'))
        {
            let original = parse_definition(path, text).unwrap();
            let meta = builtins().iter().find(|meta| meta.path() == path).unwrap();
            let compact = parse_builtin(meta).unwrap();
            assert!(original == compact, "{path}");
            count += 1;
        }
        assert_eq!(
            count,
            builtins()
                .iter()
                .filter(|meta| !meta.path().is_empty())
                .count()
        );
    }

    #[test]
    fn embedded_definitions_match_eager_resolution() {
        let registry = Registry::embedded();
        let all = builtins();
        assert!(all.windows(2).all(|w| w[0].name() < w[1].name()));
        let mut parsed: Vec<_> = all.iter().filter_map(parse_builtin).collect();
        assert_eq!(parsed.len(), all.len());
        syntax::resolve_keywords(&mut parsed);
        for (lazy, eager) in registry.syntaxes().zip(&parsed) {
            assert!(
                lazy == eager,
                "keyword resolution differs for {}",
                lazy.name()
            );
        }
        for (meta, syntax) in all.iter().zip(&parsed) {
            assert_eq!(meta.name(), syntax.name());
            assert_eq!(meta.short_name(), syntax.short_name());
            let expected_exts: Vec<&str> = syntax.extensions().iter().map(String::as_str).collect();
            assert!(meta.extensions().eq(expected_exts));
        }
    }

    #[test]
    fn embeds_context_dependencies_only_when_used() {
        let registry = Registry::index_embedded();
        let registry = &registry;
        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    let code = registry
                        .highlight_classes(&names("literatehaskell"), "> import Data.List", 64)
                        .unwrap()
                        .unwrap();
                    assert!(
                        code.lines.iter().flatten().any(|(kind, text)| {
                            *kind == TokenType::Keyword && text == "import"
                        }),
                        "{:?}",
                        code.lines
                    );
                });
            }
        });
        let haskell_idx = builtins()
            .binary_search_by_key(&"Haskell", |m| m.name())
            .unwrap();
        assert!(
            registry.builtin.as_ref().unwrap().as_slice()[haskell_idx]
                .get()
                .is_some()
        );
        assert!(!parsed_xml(registry).contains(&"Cabal"));
    }

    #[test]
    fn embedded_regexes_all_compile() {
        let mut failures = Vec::new();
        for s in Registry::embedded().syntaxes() {
            for c in s.contexts.values() {
                let mut stack: Vec<&syntax::Rule> = c.rules.iter().collect();
                while let Some(r) = stack.pop() {
                    if let syntax::Matcher::RegExpr(re) = &r.matcher
                        && let Err(e) = re.compiled_with(crate::regex::compile)
                    {
                        failures.push(format!("{} {}: {}: {e}", s.name, c.name, re.source));
                    }
                    stack.extend(r.children.iter());
                }
            }
        }
        assert_eq!(failures, Vec::<String>::new());
    }

    /// The sorted tables give the first entry of the scans in index order.
    #[test]
    fn name_tables_match_the_scans() {
        let registry = Registry::index_embedded();
        let index = builtin_index();
        let scan = |lang: &str, key: fn(&BuiltinMeta) -> &'static str| {
            index
                .metas
                .iter()
                .position(|meta| eq_ignore_case(key(meta), lang))
        };
        let mut langs: Vec<String> = Vec::new();
        for meta in index.metas.iter() {
            for name in [meta.name(), meta.short_name()] {
                langs.push(name.to_owned());
                langs.push(name.to_uppercase());
                langs.push(name.to_lowercase());
                langs.push(format!("{name}x"));
            }
        }
        langs.extend(["", "Ǆ", "ǅ", "\u{212a}", "c++", "nosuch"].map(str::to_owned));
        for lang in &langs {
            let lower = lang.to_lowercase();
            for (table, key) in [
                (
                    index.by_name.as_ref(),
                    BuiltinMeta::name as fn(&BuiltinMeta) -> &'static str,
                ),
                (index.by_short_name.as_ref(), BuiltinMeta::short_name),
            ] {
                let found = registry
                    .builtin_by_lower(table, key, &lower)
                    .map(|syntax| syntax.name.clone());
                let expected = scan(lang, key).map(|i| index.metas[i].name().to_owned());
                assert_eq!(found, expected, "{lang:?}");
            }
        }
    }

    #[test]
    fn globs() {
        assert!(match_glob("*.rs", "*.rs"));
        assert!(match_glob("*", "*.x"));
        assert!(!match_glob("Dockerfile*", "*.Dockerfile"));
        assert!(match_glob("*.a*b", "*.axxb"));
        assert!(!match_glob("*.ab", "*.a"));
        assert!(match_glob("x", "x"));
        assert!(!match_glob("x", "xy"));
    }

    #[test]
    fn lookups() {
        let r = Registry::embedded();
        let name = |l: &str| r.lookup(l).map(|s| s.name().to_string());
        assert_eq!(name("Rust").as_deref(), Some("Rust"));
        assert_eq!(name("zig").as_deref(), Some("Zig"));
        assert_eq!(name("jsx").as_deref(), Some("JavaScript React (JSX)"));
        assert_eq!(name("JavaScript-React"), None);
        assert_eq!(name("RS"), None);
        assert_eq!(name("nope"), None);
        assert_eq!(name("csharp").as_deref(), Some("C#"));
        assert_eq!(
            r.lookup("fortran")
                .map(|syntax| syntax.short_name().to_lowercase())
                .as_deref(),
            Some("fortranfixed")
        );
        assert_eq!(name("c#").as_deref(), Some("C#"));
        assert_eq!(name("ddl").as_deref(), Some("SQL"));
        assert_eq!(name("pm").as_deref(), Some("Perl"));
        assert_eq!(name("golang"), None);
    }

    #[test]
    fn show_escapes() {
        assert_eq!(haskell_show("a\"b\\c\né"), "\"a\\\"b\\\\c\\n\\233\"");
    }

    #[test]
    fn add_definitions_enforces_cumulative_byte_limit() {
        let mut registry = Registry::new();
        let pad = "a".repeat(10 * 1024 * 1024);
        let doc = format!(
            r#"<language name="Tiny" extensions="*.tiny"><!--{pad}--><highlighting><contexts><context name="N" attribute="N"/></contexts><itemDatas><itemData name="N" defStyleNum="dsNormal"/></itemDatas></highlighting></language>"#
        );
        let files: Vec<(&str, &[u8])> = (0..8).map(|_| ("big.xml", doc.as_bytes())).collect();
        let err = registry.add_definitions(files).unwrap_err();
        assert!(err.contains("exceed"), "unexpected error: {err}");
    }
}

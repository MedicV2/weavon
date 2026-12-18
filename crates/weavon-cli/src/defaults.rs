//! Defaults files: YAML or JSON files with the settings of a run.

use weavon::ast::slicing::SliceExt as _;
use weavon::shared::IntoText;
mod keys;
mod value_type;

use weavon::ast::MetaValue;
use weavon::{
    CaptionPosition, CiteMethod, Error, HtmlMathMethod, ObfuscationMethod, ReferenceLocation,
    Result, TopLevelDivision, TrackChanges, Verbosity, WrapOption,
};

use crate::cli::{filter_for, math_method};
use crate::settings::{Eol, Filter, IpynbOutput, Settings, VarValue};
use weavon_yaml::{Entrance, Kind, Limits, Mark, Node, Value, YamlError};

use crate::node::{NodeExt, parse_json};

use keys::{apply_key, paths};
pub use value_type::{ConstructorKind, EnumKind, ValueType, value_type};
use value_type::{Decoded, decode, key_text, meta_value};

/// The system access that loading a defaults file needs.
pub trait Loader {
    /// Reads a file.
    fn read(&mut self, path: &str) -> std::io::Result<Vec<u8>>;
    /// Returns the user data directory: `--data-dir` or the default directory.
    fn user_data_dir(&mut self, data_dir: Option<&str>) -> String;
    /// Returns additional absolute data directories from `PANDOC_DATA_DIRS`.
    fn extra_data_dirs(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// Returns the absolute form of a folder, as `${.}` gives it.
    fn absolute(&mut self, path: &str) -> String {
        path.to_owned()
    }
    /// Returns the canonical folder of a defaults file, as `${.}` gives it.
    /// The real loader canonicalizes `path` (resolving symbolic links and
    /// `..`) before taking its parent folder, matching Pandoc.
    fn file_dir(&mut self, path: &str) -> String {
        let dir = match path.rfind('/') {
            Some(0) => "/",
            Some(index) => &path[..index],
            None => ".",
        };
        self.absolute(dir)
    }
    /// Returns an environment variable.
    fn env_var(&mut self, name: &str) -> Option<String>;
    /// Prints a warning to standard error.
    fn warn(&mut self, text: &str);
    /// The nesting limit for YAML.
    fn max_depth(&self) -> usize;
}

/// A key error: the message and the position of the value.
type KeyError = (String, Mark);

/// Finds and applies the defaults file `name`.
///
/// `stack` holds the files that are open, to find a circular reference.
pub fn apply(
    settings: &mut Settings,
    name: &str,
    loader: &mut dyn Loader,
    stack: &mut Vec<String>,
) -> Result<()> {
    let data_dir = settings.data_dir.clone();
    apply_file(settings, name, data_dir.as_deref(), loader, stack)
}

/// Applies the defaults file `name`, searched in the `defaults` folder of
/// the user data directory `data_dir` (`None`: the default directory).
fn apply_file(
    settings: &mut Settings,
    name: &str,
    data_dir: Option<&str>,
    loader: &mut dyn Loader,
    stack: &mut Vec<String>,
) -> Result<()> {
    // Pandoc reads NAME, then NAME.yaml, also when NAME has an extension,
    // first in the working directory, then in the `defaults` folder of the
    // user data directory, then in each directory of `PANDOC_DATA_DIRS`.
    let names = [name.to_owned(), weavon_data::concat2(name, ".yaml")];
    let data_dir = loader.user_data_dir(data_dir);
    let mut data_dirs = vec![data_dir];
    data_dirs.extend(loader.extra_data_dirs());
    let mut candidates: Vec<String> = names.to_vec();
    for dir in &data_dirs {
        for n in &names {
            candidates.push(crate::convert::data_file(dir, "defaults", n));
        }
    }
    // Pandoc takes the first candidate that is a regular file. When no
    // candidate is one, it reads NAME itself, so the error is the error of NAME.
    let mut found = None;
    let mut error_of_name = None;
    for candidate in candidates {
        match loader.read(&candidate) {
            Ok(bytes) => {
                found = Some((candidate, bytes));
                break;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::IsADirectory
                        | std::io::ErrorKind::NotADirectory
                ) =>
            {
                error_of_name.get_or_insert(error);
            }
            // Pandoc stops at a candidate that exists but cannot be read.
            Err(error) => return Err(weavon::error::io_error(name, "withBinaryFile", &error)),
        }
    }
    let Some((path, bytes)) = found else {
        let error = error_of_name.unwrap_or_else(|| std::io::ErrorKind::NotFound.into());
        return Err(weavon::error::io_error(name, "withBinaryFile", &error));
    };
    let file = data_dirs
        .iter()
        .find_map(|dir| path.strip_prefix(&crate::convert::data_path(dir, "defaults/")))
        .map_or(path.clone(), |rest| {
            names
                .iter()
                .find(|n| n.as_str() == rest)
                .cloned()
                .unwrap_or(rest.to_owned())
        });
    if stack.contains(&path) {
        let referrer = stack.last().unwrap_or(&path);
        return Err(Error::Some(
            weavon_data::concat3(
                "Error: Circular defaults file reference in '",
                referrer,
                "'",
            )
            .into_text(),
        ));
    }
    // Pandoc picks JSON vs YAML on the raw bytes before stripping any UTF-8
    // BOM, so a BOM followed by `{` parses as YAML (I-CLI-39).
    let json = bytes
        .iter()
        .copied()
        .find(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
        == Some(b'{');
    let text = crate::node::utf8_text(&bytes)
        .map_err(|error| {
            Error::Parse(
                error
                    .report(Entrance::DefaultsFile { name: &path })
                    .into_text(),
            )
        })?
        .to_owned();
    let root = if json {
        match parse_json(&text) {
            Ok(node) => node,
            Err(message) => {
                return Err(crate::parse_err_fmt(format_args!(
                    "Error parsing {file}:\n{message}"
                )));
            }
        }
    } else {
        let limits = Limits {
            max_depth: loader.max_depth(),
            ..Limits::default()
        };
        weavon_yaml::parse_single(&text, limits).map_err(|error| {
            Error::Parse(
                error
                    .report(Entrance::DefaultsFile { name: &file })
                    .into_text(),
            )
        })?
    };
    let source = Source {
        file: &file,
        text: &text,
        json,
    };
    let Kind::Mapping(mut entries) = root.kind else {
        return Err(source.error("", "Expected a mapping", root.mark));
    };
    let mut cursor = Cursor::new(&text);
    for (key, value) in &mut entries {
        if let Some(mark) = empty_value_mark(&mut cursor, key, value) {
            value.mark = mark;
        }
    }
    let dir = loader.file_dir(&path);
    let mut context = FileContext { dir, loader };
    // Nested defaults files apply first, so that the keys of this file win.
    stack.push(path);
    // Pandoc reports the first key in sorted order that it does not know.
    if let Some((key, value)) = entries
        .iter()
        .filter(|(key, _)| value_type(key.as_str().unwrap_or_default()).is_none())
        .min_by_key(|(key, _)| key.as_str().unwrap_or_default().to_owned())
    {
        let key = key.as_str().unwrap_or_default();
        return Err(source.error(
            key,
            &weavon_data::concat3("Unknown option \"", key, "\""),
            value.mark(),
        ));
    }
    // The files of the `defaults` key, and `${USERDATA}` in their names, use
    // the data folder of the `data-dir` key of this file, not the folder of
    // the options and files before it.
    let own_data_dir = match entries
        .iter()
        .find(|(key, _)| key.as_str() == Some("data-dir"))
    {
        Some((_, value)) => match decode(value, ValueType::Text)
            .map_err(|(message, mark)| source.error("data-dir", &message, mark))?
        {
            Decoded::Text(text) | Decoded::OptText(Some(text)) => {
                Some(context.expand_path(&text, None))
            }
            _ => None,
        },
        None => None,
    };
    for (key, value) in &entries {
        if key.as_str() == Some("defaults") {
            let decoded = decode(value, ValueType::TextOrList)
                .map_err(|(message, mark)| source.error("defaults", &message, mark))?;
            let names = paths(decoded, &mut |text| {
                context.expand_path(&text, own_data_dir.as_deref())
            });
            // Each file of a chain adds a call, so the nesting limit keeps the
            // chain inside the stack. Pandoc has no limit.
            if !names.is_empty() && stack.len() >= context.loader.max_depth() {
                let mut msg = weavon_data::prefix_u64(
                    "Error: Defaults files are nested deeper than ",
                    context.loader.max_depth() as u64,
                );
                weavon_data::push3(&mut msg, " levels in '", &file, "'");
                return Err(Error::Some(msg.into_text()));
            }
            for nested in names {
                apply_file(
                    settings,
                    &nested,
                    own_data_dir.as_deref(),
                    context.loader,
                    stack,
                )?;
            }
        }
    }
    stack.pop();
    for (key, value) in &entries {
        let key = key.as_str().unwrap_or_default();
        if key == "defaults" {
            continue;
        }
        apply_key(settings, key, value, &mut context)
            .map_err(|(message, mark)| source.error(key, &message, mark))?;
    }
    Ok(())
}

/// Returns the position that Pandoc gives an empty value of a key: the
/// character after the `:` on the line of the key. `weavon-yaml` puts an
/// empty value without a tag or an anchor at the next token instead.
fn empty_value_mark(cursor: &mut Cursor, key: &Node, value: &Node) -> Option<Mark> {
    let empty = matches!(&value.kind, Kind::Scalar { text, style: weavon_yaml::Style::Plain } if text.is_empty());
    if !empty || value.tag.is_some() {
        return None;
    }
    cursor.seek(key.mark.line, key.mark.column.checked_sub(1)?)?;
    cursor.skip_key(key.as_str()?.chars().count())?;
    let mark = Mark {
        line: key.mark.line,
        column: cursor.find_colon()? + 2,
    };
    // A value with an anchor has its mark on the line of the key.
    (mark.line < value.mark.line).then_some(mark)
}

/// A position in a text that moves forward. The keys of a mapping come in
/// source order, so the searches of all keys read the text one time.
struct Cursor<'a> {
    text: &'a str,
    /// The line, from 1.
    line: usize,
    /// The character of the line, from 0.
    column: usize,
    /// The byte offset of the position.
    byte: usize,
}

impl<'a> Cursor<'a> {
    fn new(text: &'a str) -> Self {
        Cursor {
            text,
            line: 1,
            column: 0,
            byte: 0,
        }
    }

    /// Moves to character `column` (from 0) of line `line` (from 1).
    fn seek(&mut self, line: usize, column: usize) -> Option<()> {
        if (line, column) < (self.line, self.column) {
            *self = Cursor::new(self.text);
        }
        while self.line < line {
            let rest = self.text.get(self.byte..)?;
            self.byte += rest.find('\n')? + 1;
            self.line += 1;
            self.column = 0;
            crate::steps::count(1);
        }
        while self.column < column {
            self.next_on_line()?;
        }
        Some(())
    }

    /// Moves to the next `:` of the line and returns its column, from 0.
    fn find_colon(&mut self) -> Option<usize> {
        loop {
            let c = self.text.get(self.byte..)?.chars().next()?;
            if c == ':' {
                return Some(self.column);
            }
            self.next_on_line()?;
        }
    }

    /// Moves over the source text of a key that starts here: a quoted key
    /// to its closing quote, so that a `:` inside the quotes or an escape
    /// does not move the mark; a plain key over its `length`
    /// characters.
    fn skip_key(&mut self, length: usize) -> Option<()> {
        let quote = self.peek()?;
        if !matches!(quote, '"' | '\'') {
            for _ in 0..length {
                self.next_on_line()?;
            }
            return Some(());
        }
        self.next_on_line()?;
        loop {
            let c = self.peek()?;
            self.next_on_line()?;
            if quote == '"' && c == '\\' {
                self.next_on_line()?;
            } else if c == quote {
                // Two single quotes are one quote inside a single-quoted key.
                if quote == '\'' && self.peek() == Some('\'') {
                    self.next_on_line()?;
                } else {
                    return Some(());
                }
            }
        }
    }

    fn peek(&self) -> Option<char> {
        self.text.get(self.byte..)?.chars().next()
    }

    /// Moves one character forward on the line.
    fn next_on_line(&mut self) -> Option<()> {
        let c = self.text.get(self.byte..)?.chars().next()?;
        if c == '\n' {
            return None;
        }
        self.byte += c.len_utf8();
        self.column += 1;
        crate::steps::count(1);
        Some(())
    }
}

/// The text of a defaults file, for the error messages.
struct Source<'a> {
    file: &'a str,
    text: &'a str,
    json: bool,
}

impl Source<'_> {
    /// Returns the error of Pandoc for a key. A message that starts with an
    /// index, for example `[1]: ...`, belongs to an item of the value.
    fn error(&self, key: &str, message: &str, mark: Mark) -> Error {
        let (item, message) = match message.split_once("]: ") {
            Some((index, rest)) if index.starts_with('[') => {
                (weavon_data::concat2(index, "]"), rest)
            }
            _ => (String::new(), message),
        };
        let file = self.file;
        if self.json {
            let key = if key.is_empty() {
                String::new()
            } else if key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                weavon_data::concat2(".", key)
            } else {
                weavon_data::concat3("['", key, "']")
            };
            return crate::parse_err_fmt(format_args!(
                "Error parsing {file}:\nError in ${key}{item}: {message}"
            ));
        }
        let message = if key.is_empty() {
            message.to_owned()
        } else {
            weavon_data::concat4(key, &item, ": ", message)
        };
        Error::Parse(
            YamlError::at(self.text, mark, message)
                .report(Entrance::DefaultsFile { name: file })
                .into_text(),
        )
    }
}

struct FileContext<'a> {
    dir: String,
    loader: &'a mut dyn Loader,
}

impl FileContext<'_> {
    /// Expands `${VAR}`, `${.}` and `${USERDATA}` in a path.
    fn expand(&mut self, text: &str, data_dir: Option<&str>) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find("${") {
            out.push_str(rest.at(..start));
            let after = rest.at(start + 2..);
            let Some(end) = after.find('}') else {
                out.push_str(rest.at(start..));
                return out;
            };
            let name = after.at(..end);
            match name {
                "." => out.push_str(&self.dir),
                "USERDATA" => out.push_str(&self.loader.user_data_dir(data_dir)),
                _ => match self.loader.env_var(name) {
                    Some(value) => out.push_str(&value),
                    None => self.loader.warn(&weavon_data::concat3(
                        "[WARNING] Undefined environment variable ",
                        name,
                        " in defaults file.\n",
                    )),
                },
            }
            rest = after.at(end + 1..);
        }
        out.push_str(rest);
        out
    }

    /// Expands a path of a defaults file. Pandoc keeps `..`, `./` and `//`.
    fn expand_path(&mut self, text: &str, data_dir: Option<&str>) -> String {
        if !text.contains("${") {
            return text.to_owned();
        }
        self.expand(text, data_dir)
    }
}

/// Removes `.` parts and empty parts of a path and keeps `..`, as the
/// `normalise` function of Haskell does.
pub fn collapse_separators(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut out = String::with_capacity(path.len().max(1));
    if absolute {
        out.push('/');
    }
    let mut first = true;
    for part in path.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if !first {
            out.push('/');
        }
        out.push_str(part);
        first = false;
    }
    if !absolute && first {
        out.push('.');
    }
    out
}

/// Removes `.` parts and empty parts of a path, as Pandoc does for an expanded path.
pub fn normalize(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
    {
        match (part, parts.last()) {
            ("..", Some(last)) if *last != ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let joined = parts.join("/");
    match (absolute, joined.is_empty()) {
        (true, _) => weavon_data::concat2("/", &joined),
        (false, true) => ".".to_owned(),
        (false, false) => joined,
    }
}

/// Returns the JSON text of a value, as Pandoc prints a value that is not a
/// name in an error, for example `3`, `null` or `["a","b"]`.
fn json_text(node: &Node) -> String {
    node.to_json()
}

fn text(node: &Node) -> std::result::Result<String, KeyError> {
    match node.resolve() {
        Value::String(text) => Ok(text.to_owned()),
        _ => Err((
            weavon_data::concat2(
                "parsing Text failed, expected String, but encountered ",
                node.type_name(),
            ),
            node.mark(),
        )),
    }
}

fn boolean(node: &Node) -> std::result::Result<bool, KeyError> {
    node.as_bool().ok_or_else(|| {
        (
            weavon_data::concat2("expected Bool, but encountered ", node.type_name()),
            node.mark(),
        )
    })
}

fn int(node: &Node) -> std::result::Result<i64, KeyError> {
    match node.resolve() {
        Value::Integer(n) => Ok(n),
        // `weavon-yaml` gives an integral float in the range of `i64` as
        // integer text, and Pandoc accepts it as an integer.
        Value::Float(text) => text.parse().map_err(|_| {
            (
                weavon_data::concat2(
                    "parsing Int failed, value is either floating or will cause over or underflow ",
                    &text,
                ),
                node.mark(),
            )
        }),
        _ => Err((
            weavon_data::concat2(
                "parsing Int failed, expected Number, but encountered ",
                node.type_name(),
            ),
            node.mark(),
        )),
    }
}

/// Adds the index of a list item to an error.
fn at(index: usize, (message, mark): KeyError) -> KeyError {
    let sep = if message.starts_with('[') { "]" } else { "]: " };
    let mut out = weavon_data::wrap_u64("[", index as u64, sep);
    out.push_str(&message);
    (out, mark)
}

/// Returns the items of a value that must be a list.
fn list(node: &Node) -> std::result::Result<&[Node], KeyError> {
    match &node.kind {
        Kind::Sequence(items) => Ok(items),
        _ => Err((
            weavon_data::concat2(
                "parsing [] failed, expected Array, but encountered ",
                node.type_name(),
            ),
            node.mark(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[derive(Default)]
    struct TestLoader {
        files: BTreeMap<String, String>,
        warnings: Vec<String>,
        depth: Option<usize>,
    }

    impl Loader for TestLoader {
        fn read(&mut self, path: &str) -> std::io::Result<Vec<u8>> {
            self.files
                .get(path)
                .map(|t| t.clone().into_bytes())
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
        }
        fn user_data_dir(&mut self, data_dir: Option<&str>) -> String {
            data_dir.unwrap_or("/u").to_owned()
        }
        fn absolute(&mut self, path: &str) -> String {
            format!("/abs/{path}")
        }
        fn env_var(&mut self, name: &str) -> Option<String> {
            (name == "HOME").then(|| "/home".to_owned())
        }
        fn warn(&mut self, text: &str) {
            self.warnings.push(text.to_owned());
        }
        fn max_depth(&self) -> usize {
            self.depth.unwrap_or(64)
        }
    }

    fn load(files: &[(&str, &str)], name: &str) -> (Result<Settings>, Vec<String>) {
        let mut loader = TestLoader {
            files: files
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            ..TestLoader::default()
        };
        let mut settings = Settings::default();
        let result = apply(&mut settings, name, &mut loader, &mut Vec::new()).map(|()| settings);
        (result, loader.warnings)
    }

    #[test]
    fn applies_keys_and_expands_paths() {
        let (settings, warnings) = load(
            &[(
                "d/x.yaml",
                "to: json\ntoc-depth: 9\nmetadata-file: ${.}/m.yaml\ncss: [\"${HOME}/a\", \"${NO}b\"]\nverbosity: INFO\n",
            )],
            "d/x",
        );
        let settings = settings.unwrap();
        assert_eq!(settings.to.as_deref(), Some("json"));
        assert_eq!(settings.toc_depth, 9);
        assert_eq!(settings.metadata_files, ["/abs/d/m.yaml"]);
        assert_eq!(settings.css, ["/home/a", "b"]);
        assert_eq!(settings.verbosity, Verbosity::Info);
        assert_eq!(
            warnings,
            ["[WARNING] Undefined environment variable NO in defaults file.\n"]
        );
    }

    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> puts the mark of an empty value after the `:` that ends
    // the key, also when the quoted key holds a `:` or an escape.
    #[test]
    fn the_mark_of_an_empty_value_follows_a_quoted_key() {
        for (text, column) in [
            ("\"\\u0061:x\":\n", 12),
            ("'a''b:c':\n", 10),
            ("\"a\\\":b\":\n", 9),
            ("abc:\n", 5),
        ] {
            let (result, _) = load(&[("d", text)], "d");
            let message = result.unwrap_err().to_string();
            assert!(
                message.contains(&format!("d:1:{column}: ")),
                "{text:?}: {message}"
            );
        }
    }

    #[test]
    fn errors_name_the_file_the_key_and_the_position() {
        let (result, _) = load(&[("u.yaml", "from: json\nnosuchkey: 1\n")], "u.yaml");
        assert_eq!(
            result.unwrap_err().to_string(),
            "Error parsing u.yaml:\nu.yaml:2:12: nosuchkey: Unknown option \"nosuchkey\"\n  |\n2 | nosuchkey: 1\n  |            ^"
        );
        let (result, _) = load(&[("w.yaml", "standalone: maybe\n")], "w.yaml");
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("standalone: expected Bool, but encountered String")
        );
        let (result, _) = load(&[], "nosuch");
        assert_eq!(
            result.unwrap_err().to_string(),
            "nosuch: withBinaryFile: does not exist (No such file or directory)"
        );
        let (result, _) = load(&[("e.yaml", "")], "e.yaml");
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("e.yaml:1:1: Expected a mapping")
        );
    }

    #[test]
    fn every_documented_key_applies() {
        let text = "from: json\nwriter: json\noutput-file: o\ninput-files: [a, b]\ndata-dir: d\n\
metadata: {a: [1, {b: true}]}\nmetadata-files: [m]\nfile-scope: true\nsandbox: false\n\
standalone: true\ntemplate: t\nvariables: {v: 1, w: [1]}\nwrap: preserve\nascii: true\n\
table-of-contents: true\ntoc-depth: 2\nlof: true\nlist-of-tables: true\nnumber-sections: true\n\
number-offset: [1, 2]\ntop-level-division: part\nextract-media: m\nresource-path: [., x]\n\
include-in-header: h\ninclude-before-body: [b]\ninclude-after-body: [a]\nhighlight-style: kate\n\
syntax-definitions: [s.xml]\ndpi: 300\neol: crlf\ncolumns: 60\npreserve-tabs: true\ntab-stop: 8\n\
pdf-engine: typst\npdf-engine-opts: [-x]\nreference-doc: r\nself-contained: true\n\
link-images: true\nrequest-headers: [[A, b]]\nno-check-certificate: true\nabbreviations: ab\n\
indented-code-classes: [py]\ndefault-image-extension: .png\n\
filters: [citeproc, f.lua, g, {type: citeproc}, {type: lua, path: x}, {type: json, path: y.lua}, {type: lua, path: z.lua}]\n\
shift-heading-level-by: -1\ntrack-changes: reject\nstrip-comments: true\nreference-links: true\n\
reference-location: section\nfigure-caption-position: above\ntable-caption-position: below\n\
markdown-headings: setext\nlist-tables: true\nlistings: true\nincremental: true\nslide-level: 2\n\
section-divs: true\nhtml-q-tags: true\nemail-obfuscation: references\nidentifier-prefix: p\n\
title-prefix: T\ncss: c\nepub-subdirectory: E\nepub-cover-image: c\nepub-title-page: false\n\
epub-metadata: m\nepub-fonts: [f]\nsplit-level: 2\nchunk-template: x\nipynb-output: IpynbOutputAll\n\
cite-method: natbib\nbibliography: [b]\ncsl: c\ncitation-abbreviations: a\n\
html-math-method: {method: mathjax, url: u}\ntrace: true\ndump-args: false\nignore-args: false\n\
verbosity: ERROR\nfail-if-warnings: true\nlog-file: l\n";
        let (settings, _) = load(&[("x.yaml", text)], "x.yaml");
        let s = settings.unwrap();
        assert_eq!(s.input_files, Some(vec!["a".to_owned(), "b".to_owned()]));
        assert_eq!(s.filters.len(), 7);
        // Pandoc 3.14: `parsing Filter failed, expected String, but encountered Object`.
        let (settings, _) = load(&[("p.yaml", "filters: [{path: z.lua}]\n")], "p.yaml");
        assert!(settings.is_err());
        let (settings, _) = load(&[("c.yaml", "citeproc: true\n")], "c.yaml");
        assert_eq!(settings.unwrap().filters, [Filter::Citeproc]);
        let (settings, _) = load(&[("c.yaml", "citeproc: false\n")], "c.yaml");
        assert!(settings.unwrap().filters.is_empty());
        assert_eq!(s.filters[5], Filter::Json("y.lua".to_owned()));
        assert_eq!(s.filters[6], Filter::Lua("z.lua".to_owned()));
        assert_eq!(
            s.html_math_method,
            weavon::HtmlMathMethod::MathJax("u".into())
        );
        assert_eq!(s.request_headers, [("A".to_owned(), "b".to_owned())]);
        assert_eq!(s.verbosity, Verbosity::Error);
        assert_eq!(s.ipynb_output, IpynbOutput::All);
        assert!(s.is_standalone() && s.embed_resources && s.toc);
        assert_eq!(s.metadata.len(), 1);
    }

    #[test]
    fn wrong_values_name_the_key() {
        let cases = [
            (
                "toc-depth: abc",
                "toc-depth: parsing Int failed, expected Number, but encountered String",
            ),
            ("variables: [a]", "variables: Expecting MapVal"),
            ("wrap: bogus", "wrap: Unknown wrap method \"bogus\""),
            ("verbosity: LOUD", "verbosity: mzero"),
            (
                "from: [a]",
                "from: parsing Text failed, expected String, but encountered Array",
            ),
            ("toc: {a: 1}", "toc: expected Bool, but encountered Object"),
            (
                "ipynb-output: best",
                "ipynb-output: When parsing Text.Pandoc.App.Opt.IpynbOutput expected a String with the tag of a constructor but got best.",
            ),
            (
                "filters: [{type: lua}]",
                "filters[0]: parsing Filter failed, expected String, but encountered Object",
            ),
            (
                "request-headers: x",
                "request-headers: parsing [] failed, expected Array, but encountered String",
            ),
            (
                "filters: [3]",
                "filters[0]: parsing Filter failed, expected String, but encountered Number",
            ),
            (
                "filters: [true]",
                "filters[0]: parsing Filter failed, expected String, but encountered Boolean",
            ),
            (
                "number-offset: [1, a]",
                "number-offset[1]: parsing Int failed, expected Number, but encountered String",
            ),
            (
                "columns: 1.5",
                "columns: parsing Int failed, value is either floating or will cause over or underflow 1.5",
            ),
            (
                "eol: CRLF",
                "eol: When parsing Text.Pandoc.App.Opt.LineEnding expected a String with the tag of a constructor but got CRLF.",
            ),
            (
                "track-changes: foo",
                "track-changes: Unknown track changes method \"foo\"",
            ),
            (
                "cite-method: foo",
                "cite-method: Unknown citation method: \"foo\"",
            ),
            (
                "html-math-method: foo",
                "html-math-method: Unknown HTML math method \"foo\"",
            ),
            (
                "top-level-division: foo",
                "top-level-division: Unknown top level division \"foo\"",
            ),
            (
                "reference-location: foo",
                "reference-location: Unknown reference location \"foo\"",
            ),
            (
                "email-obfuscation: foo",
                "email-obfuscation: Unknown obfuscation method \"foo\"",
            ),
            (
                "figure-caption-position: foo",
                "figure-caption-position: Unknown caption position \"foo\"",
            ),
            (
                "input-files: a.json",
                "input-files: parsing [] failed, expected Array, but encountered String",
            ),
            (
                "typst-inputs: {k: v}",
                "typst-inputs: Unknown option \"typst-inputs\"",
            ),
        ];
        for (text, message) in cases {
            let (result, _) = load(&[("w.yaml", text)], "w.yaml");
            let error = result.unwrap_err();
            assert_eq!(error.exit_code(), 64);
            assert!(error.to_string().contains(message), "{error}");
        }
        let (result, _) = load(&[("w.yaml", "- a\n")], "w.yaml");
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("w.yaml:1:1: Expected a mapping")
        );
    }

    #[test]
    fn defaults_follow_the_round_3_rules_of_pandoc() {
        // JSON: the first of two equal keys wins, also in `metadata`.
        let (s, _) = load(
            &[(
                "d.json",
                r#"{"from":"bad","from":"json","metadata":{"a":"1","a":"2"}}"#,
            )],
            "d.json",
        );
        let s = s.unwrap();
        assert_eq!(s.from.as_deref(), Some("bad"));
        assert_eq!(
            s.metadata,
            [("a".to_owned(), MetaValue::MetaString("1".into()))]
        );
        // The first unknown key in sorted order is named.
        let (result, _) = load(&[("d.yaml", "foo: 1\nbar: 2\n")], "d.yaml");
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("bar: Unknown option \"bar\"")
        );
        // A null format removes the earlier value.
        let (s, _) = load(
            &[
                ("p.yaml", "from: native\n"),
                ("d.yaml", "defaults: p.yaml\nfrom: ~\nto: ~\n"),
            ],
            "d.yaml",
        );
        let s = s.unwrap();
        assert_eq!((s.from, s.to), (None, None));
        // A template or an include file turns on standalone output.
        for line in [
            "template: t.tpl",
            "include-in-header: i",
            "include-before-body: [i]",
            "include-after-body: i",
        ] {
            let (s, _) = load(&[("d.yaml", &format!("{line}\n"))], "d.yaml");
            assert!(s.unwrap().is_standalone(), "{line}");
        }
        // Errors inside lists and pairs.
        let error = |text: &str| {
            load(&[("d.yaml", text)], "d.yaml")
                .0
                .unwrap_err()
                .to_string()
        };
        assert!(
            error("css: [{a: b}]\n")
                .contains("css: parsing Text failed, expected String, but encountered Array")
        );
        assert!(
            error("request-headers: [[a, [b]]]\n")
                .contains("request-headers[0][1]: parsing Text failed")
        );
        assert!(
            error("html-math-method: {method: mathjax, url: {a: b}}\n")
                .contains("Unknown HTML math method")
        );
        assert!(
            error("filters: [{type: [lua], path: x.lua}]\n")
                .contains("filters[0]: parsing Filter failed")
        );
        let (s, _) = load(&[("d.yaml", "metadata: {~: z}\n")], "d.yaml");
        assert_eq!(s.unwrap().metadata[0].0, "~");
        // `${.}` is the folder of the file as the loader makes it absolute, and the
        // expanded text keeps `..`, `./` and `//`.
        let (s, _) = load(
            &[(
                "sub/d.yaml",
                "abbreviations: ${.}/../sub/./x\ncss: ${HOME}//c\n",
            )],
            "sub/d.yaml",
        );
        let s = s.unwrap();
        assert_eq!(s.abbreviations.as_deref(), Some("/abs/sub/../sub/./x"));
        assert_eq!(s.css, ["/home//c"]);
    }

    // Regression guard: each empty value must advance from the current cursor
    // rather than rescanning the source text from the start.
    #[test]
    fn the_marks_of_empty_values_take_linear_steps() {
        let steps = |text: &str| {
            crate::steps::take();
            let (result, _) = load(&[("d", text)], "d");
            assert!(result.is_err());
            crate::steps::take()
        };
        for size in [1_000, 10_000] {
            let block: String = (0..size).map(|i| format!("x{i}:\n")).collect();
            assert!(steps(&block) <= 2 * block.len(), "block {size}");
            let flow = format!(
                "{{{}}}\n",
                (0..size)
                    .map(|i| format!("x{i}: "))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            assert!(steps(&flow) <= 2 * flow.len(), "flow {size}");
        }
    }

    #[test]
    fn a_long_filters_list_takes_linear_steps() {
        for size in [500, 2_000] {
            let text = format!("{{\"filters\":[{}]}}", vec!["\"x.lua\""; size].join(","));
            crate::steps::take();
            let (result, _) = load(&[("w.json", &text)], "w.json");
            assert_eq!(result.map(|s| s.filters.len()).ok(), Some(size));
            assert!(crate::steps::take() <= size, "{size}");
        }
    }

    /// The wall-time form of `a_long_filters_list_takes_linear_steps`.
    #[test]
    fn a_long_filters_list_takes_linear_time() {
        let fastest = |size: usize| {
            // JSON form: the YAML parser has its own time row (I-CLI-24).
            let text = format!("{{\"filters\":[{}]}}", vec!["\"x.lua\""; size].join(","));
            (0..5)
                .map(|_| {
                    let start = std::time::Instant::now();
                    let (result, _) = load(&[("w.json", &text)], "w.json");
                    let time = start.elapsed();
                    assert_eq!(result.map(|s| s.filters.len()).ok(), Some(size));
                    time
                })
                .min()
                .unwrap_or_default()
        };
        let (small, large) = (
            fastest(500).max(std::time::Duration::from_micros(50)),
            fastest(2_000),
        );
        if std::env::var_os("WEAVON_TIMING").is_some() {
            assert!(large < small * 10, "{small:?} {large:?}");
        }
    }

    #[test]
    fn nested_defaults_apply_first_and_cycles_fail() {
        let (settings, _) = load(
            &[
                ("a.yaml", "defaults: b.yaml\nto: json\n"),
                ("b.yaml", "to: native\nfrom: json\n"),
            ],
            "a.yaml",
        );
        let settings = settings.unwrap();
        assert_eq!(settings.to.as_deref(), Some("json"));
        assert_eq!(settings.from.as_deref(), Some("json"));
        let (result, _) = load(
            &[
                ("a.yaml", "defaults: b.yaml\n"),
                ("b.yaml", "defaults: a.yaml\n"),
            ],
            "a.yaml",
        );
        assert_eq!(
            result.unwrap_err().to_string(),
            "Error: Circular defaults file reference in 'b.yaml'"
        );
    }

    #[test]
    fn pdf_engine_options_replace_earlier_defaults() {
        for (value, expected) in [
            ("pdf-engine-opt: -new", vec!["-new"]),
            ("pdf-engine-opts: [-one, -two]", vec!["-one", "-two"]),
            ("pdf-engine-opts: []", vec![]),
        ] {
            let current = format!("defaults: base.yaml\n{value}\n");
            let (settings, _) = load(
                &[
                    ("base.yaml", "pdf-engine-opts: [-old]\n"),
                    ("current.yaml", &current),
                ],
                "current.yaml",
            );
            assert_eq!(settings.unwrap().pdf_engine_opts, expected);
        }
    }

    /// A chain of defaults files that each name the next file must stop at
    /// the nesting limit without overflowing a 2 MB stack.
    #[test]
    fn a_chain_of_defaults_files_stops_at_the_nesting_limit_on_a_small_stack() {
        let run = |length: usize, depth: usize| {
            std::thread::Builder::new()
                .stack_size(2 << 20)
                .spawn(move || {
                    let mut files: BTreeMap<String, String> = (0..length)
                        .map(|i| (format!("c{i}.yaml"), format!("defaults: c{}.yaml\n", i + 1)))
                        .collect();
                    files.insert(format!("c{length}.yaml"), "from: json\n".to_owned());
                    let mut loader = TestLoader {
                        files,
                        depth: Some(depth),
                        ..TestLoader::default()
                    };
                    let mut settings = Settings::default();
                    apply(&mut settings, "c0.yaml", &mut loader, &mut Vec::new())
                        .map(|()| settings.from)
                })
                .unwrap()
                .join()
                .unwrap()
        };
        let limit = weavon::Limits::default().max_nesting_depth;
        assert_eq!(run(10, limit).unwrap().as_deref(), Some("json"));
        // A chain of `limit` files is the longest chain.
        assert_eq!(run(limit - 1, limit).unwrap().as_deref(), Some("json"));
        for length in [limit, 1_000, 100_000] {
            assert_eq!(
                run(length, limit).unwrap_err().to_string(),
                format!(
                    "Error: Defaults files are nested deeper than {limit} levels in 'c{}.yaml'",
                    limit - 1
                )
            );
        }
    }

    #[test]
    fn the_user_data_directory_is_searched_and_json_is_read() {
        let (settings, _) = load(&[("/u/defaults/x.yaml", "from: json\n")], "x");
        assert_eq!(settings.unwrap().from.as_deref(), Some("json"));
        let (settings, _) = load(&[("x.json", "{\"to\": \"json\", \"toc\": true}")], "x.json");
        assert!(settings.unwrap().toc);
        let (result, _) = load(&[("x.json", "{")], "x.json");
        assert_eq!(
            result.unwrap_err().to_string(),
            "Error parsing x.json:\nUnexpected end-of-input, expecting record key literal or }"
        );
    }

    #[test]
    fn utf8_bom_before_brace_parses_defaults_as_yaml() {
        let bom_json = "\u{feff}{\"columns\":2,\"columns\":3}\n";
        let (result, _) = load(&[("d.yaml", bom_json)], "d.yaml");
        let error = result.unwrap_err();
        assert_eq!(error.exit_code(), 64);
        assert!(error.to_string().contains("duplicate key"), "{error}");

        // Without a BOM, `{...}` parses as JSON where the first key wins.
        let plain_json = "{\"columns\":2,\"columns\":3}\n";
        let (settings, _) = load(&[("d.yaml", plain_json)], "d.yaml");
        assert_eq!(settings.unwrap().columns, 2);
    }

    #[test]
    fn variables_preserve_exact_numeric_precision_in_yaml_and_json() {
        let yaml_defaults = "variables:\n  big: 9007199254740993.0\n  huge: 123456789012345678901234567890\n  half: 1.50\n  inf: .inf\n  ninf: -.inf\n";
        let (settings, _) = load(&[("d.yaml", yaml_defaults)], "d.yaml");
        let settings = settings.unwrap();
        let vars = crate::template::variables(
            &settings,
            &[],
            &crate::template::Includes::default(),
            "/",
            128,
        )
        .unwrap();
        let render = |name: &str| match vars.get(name) {
            Some(weavon_templates::Val::Simple(doc)) => doc.render(None),
            other => panic!("unexpected {name}: {other:?}"),
        };
        assert_eq!(render("big"), "9007199254740993");
        assert_eq!(render("huge"), "123456789012345678901234567890");
        assert_eq!(render("half"), "1.5");
        assert_eq!(render("inf"), "+inf");
        assert_eq!(render("ninf"), "-inf");

        let json_defaults =
            r#"{"variables":{"big":9007199254740993.0,"huge":123456789012345678901234567890}}"#;
        let (settings, _) = load(&[("d.json", json_defaults)], "d.json");
        let settings = settings.unwrap();
        let vars = crate::template::variables(
            &settings,
            &[],
            &crate::template::Includes::default(),
            "/",
            128,
        )
        .unwrap();
        assert_eq!(
            vars.get("big"),
            Some(&weavon_templates::Val::text("9007199254740993"))
        );
        assert_eq!(
            vars.get("huge"),
            Some(&weavon_templates::Val::text(
                "123456789012345678901234567890"
            ))
        );
    }
}

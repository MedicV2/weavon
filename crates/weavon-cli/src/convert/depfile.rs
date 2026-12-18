use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use weavon::shared::IntoText;

use weavon::ast::{Meta, Text};
use weavon::{
    Accounts, CancelToken, EntryAccess, FetchRequest, FetchResponse, Host, LentHost, PathKind,
    PathTimes, ProcessOutput, ProcessRequest, StandardStream, Timestamp,
};

use super::*;

/// The dependency file of `--depfile` and the files that the run read.
/// Each clone of the settings shares one record of the reads.
#[derive(Debug, Clone)]
pub struct Depfile {
    /// The path of the dependency file.
    pub path: String,
    record: Arc<Mutex<Record>>,
}

#[derive(Debug, Default)]
struct Record {
    reads: BTreeSet<String>,
    named_fonts: HashSet<String>,
}

impl PartialEq for Depfile {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
    }
}

impl Eq for Depfile {}

impl Depfile {
    pub(crate) fn new(path: String) -> Self {
        Depfile {
            path,
            record: Arc::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Record> {
        self.record.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn record(&self, path: &str) {
        let mut record = self.lock();
        if !record.reads.contains(path) {
            record.reads.insert(path.to_owned());
        }
    }

    fn record_unless_temporary(&self, temporary: &[Text], path: &str) {
        if !temporary
            .iter()
            .any(|dir| Path::new(path).starts_with(&**dir))
        {
            self.record(path);
        }
    }

    pub(crate) fn name_fonts(&self, meta: &Meta) {
        let mut record = self.lock();
        for field in weavon_pdf::EMBEDDED_FONT_FIELDS {
            let values = match meta.0.get(field) {
                Some(MetaValue::MetaList(items)) => &items[..],
                value => value.map_or(&[][..], std::slice::from_ref),
            };
            let texts = values.iter().map(weavon_pdf::embedded_font_meta_text);
            record
                .named_fonts
                .extend(texts.filter_map(|text| weavon_pdf::embedded_font_path(&text)));
        }
    }

    pub(crate) fn host<H: Host>(&self, inner: H) -> RecordingHost<H> {
        RecordingHost {
            inner,
            depfile: self.clone(),
            temporary: Vec::new(),
        }
    }

    pub(crate) fn layer(&self, lent: LentHost) -> Box<dyn Host> {
        Box::new(self.host(lent))
    }
}

thread_local! {
    static ACTIVE: RefCell<Option<Depfile>> = const { RefCell::new(None) };
}

#[cfg(feature = "lua")]
pub(crate) fn active() -> Option<Depfile> {
    ACTIVE.with_borrow(Clone::clone)
}

struct RestoreActive(Option<Depfile>);

impl Drop for RestoreActive {
    fn drop(&mut self) {
        ACTIVE.set(self.0.take());
    }
}

/// The Make rule of a run with `--depfile`. It holds the targets until
/// [`Rule::run`] adds the prerequisites.
pub(crate) struct Rule<'a> {
    depfile: &'a Depfile,
    text: String,
}

impl<'a> Rule<'a> {
    pub(crate) fn start(
        settings: &'a Settings,
        inputs: &[String],
        captured: bool,
    ) -> Result<Option<Self>> {
        let Some(depfile) = &settings.native.depfile else {
            return Ok(None);
        };
        if captured {
            return Err(crate::opt_err(
                "weavon: this command does not take --depfile.",
            ));
        }
        let targets = targets(settings);
        let Some(first) = targets.first() else {
            return Err(crate::opt_err(
                "weavon: --depfile needs an output file. Give the output with -o FILE.",
            ));
        };
        check_written_file("--depfile", &depfile.path, settings, inputs)?;
        // Make reads a line that starts with a word such as `-include` or
        // `export` as a directive, and it removes `./` from a name.
        let directive = first.split(' ').next().is_some_and(|word| {
            word.trim_start_matches('-')
                .bytes()
                .all(|b| b.is_ascii_lowercase())
        });
        let mut text = if directive { "./" } else { "" }.to_owned();
        for (index, target) in targets.iter().enumerate() {
            if index > 0 {
                text.push(' ');
            }
            escape(target, true, cfg!(windows), &mut text)?;
        }
        text.push(':');
        Ok(Some(Rule { depfile, text }))
    }

    pub(crate) fn run<T>(
        &mut self,
        settings: &Settings,
        context: &mut Context,
        convert: impl FnOnce(&mut Context) -> Result<T>,
    ) -> Result<T> {
        let depfile = self.depfile;
        depfile
            .lock()
            .named_fonts
            .extend(resources::caller_font_files(settings));
        let converted = {
            let _active = RestoreActive(ACTIVE.replace(Some(depfile.clone())));
            context.with_host_layer(|lent| depfile.layer(lent), convert)?
        };
        self.add_prerequisites(settings, context)?;
        Ok(converted)
    }

    fn add_prerequisites(&mut self, settings: &Settings, context: &mut Context) -> Result<()> {
        let reads = std::mem::take(&mut self.depfile.lock().reads);
        let resolve_links = !context.host().is_sandboxed();
        let diagrams = settings
            .native
            .diagram_cache
            .as_deref()
            .map(|dir| real_path(Path::new(dir), resolve_links));
        let is_drawing = |real: &Path| {
            let key = real
                .file_name()
                .and_then(|name| name.to_str()?.strip_suffix(".svg"));
            real.parent() == diagrams.as_deref()
                && key.is_some_and(|key| {
                    key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())
                })
        };
        let own = Path::new(&self.depfile.path);
        let targets = targets(settings);
        let cwd = real_path(Path::new("."), resolve_links);
        let mut prerequisites = BTreeSet::new();
        for read in &reads {
            let file = Path::new(read);
            if same_file(file, own) {
                return Err(overwrite_error("--depfile", &self.depfile.path, "an input"));
            }
            let real = real_path(file, resolve_links);
            if is_drawing(&real)
                || targets
                    .iter()
                    .any(|target| same_file(file, Path::new(target)))
            {
                continue;
            }
            prerequisites.insert(match real.strip_prefix(&cwd) {
                Ok(relative) => relative.to_string_lossy().into_owned(),
                Err(_) => crate::strip_verbatim_prefix(&real),
            });
        }
        for prerequisite in &prerequisites {
            self.text.push(' ');
            escape(prerequisite, false, cfg!(windows), &mut self.text)?;
        }
        self.text.push('\n');
        Ok(())
    }

    pub(super) fn into_targets(
        self,
        converted: Converted,
        path: Option<&str>,
        media: Vec<output::StagedMedia>,
    ) -> Converted {
        let (mut outputs, media) = match converted {
            Converted::Targets { outputs, media } => (outputs, media),
            converted => (
                vec![(path.unwrap_or_default().to_owned(), converted)],
                media,
            ),
        };
        let rule = Converted::Bytes(self.text.into_bytes());
        outputs.push((self.depfile.path.clone(), rule));
        Converted::Targets { outputs, media }
    }
}

fn targets(settings: &Settings) -> Vec<&str> {
    let outputs = &settings.native.outputs;
    let single = settings.output_file.iter().filter(|_| outputs.is_empty());
    outputs
        .iter()
        .map(|output| &output.path)
        .chain(single)
        .map(String::as_str)
        .filter(|output| *output != "-")
        .collect()
}

/// GNU Make removes each `./` and the slashes after it at the start of a
/// name, and then it reads a leading `~` as a home folder. Make reads `%` in a
/// target as a pattern, so a target gets `\%`.
fn escape(path: &str, target: bool, windows: bool, out: &mut String) -> Result<()> {
    let slashed = if windows {
        std::borrow::Cow::Owned(path.replace('\\', "/"))
    } else {
        std::borrow::Cow::Borrowed(path)
    };
    let mut bare = &*slashed;
    while let Some(rest) = bare.strip_prefix("./") {
        bare = rest.trim_start_matches('/');
    }
    if bare.starts_with('~') && Path::new(path).is_relative() {
        let absolute = std::path::absolute(path).map_err(|_| unwritable(path))?;
        let absolute = crate::strip_verbatim_prefix(&absolute);
        return escape(&absolute, target, windows, out);
    }
    let name = slashed.rsplit('/').next().unwrap_or_default();
    let special = name.len() > 1
        && name.starts_with('.')
        && name
            .at(1..)
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b == b'_');
    if path.is_empty()
        || special
        || path.ends_with(')')
        || path.chars().any(|c| {
            matches!(c, ';' | '=' | '|' | '*' | '?' | '[' | ']')
                || c.is_ascii_control() && (target || c != '\t')
        })
    {
        return Err(unwritable(path));
    }
    let drive = windows
        && slashed
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
        && slashed[1..].starts_with(":/");
    // Make reads a run of backslashes in pairs before an escaped character
    // and at the end of a name, so such a run is written two times. GNU Make
    // 3.81 reads a run at the end of a line as it is.
    let mut backslashes = 0;
    for (index, c) in slashed.char_indices() {
        if c == '\\' {
            backslashes += 1;
            continue;
        }
        let quoted = matches!(c, ' ' | '\t' | '#')
            || c == ':' && !(drive && index == 1)
            || c == '%' && target;
        let run = if quoted { 2 * backslashes } else { backslashes };
        out.extend(std::iter::repeat_n('\\', run));
        backslashes = 0;
        match c {
            '$' => out.push_str("$$"),
            c if quoted => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.extend(std::iter::repeat_n('\\', 2 * backslashes));
    Ok(())
}

#[cold]
#[inline(never)]
fn unwritable(path: &str) -> Error {
    Error::Option(
        format!("weavon: --depfile cannot write the path {path:?}, because GNU Make reads this name in another way.")
            .into_text(),
    )
}

pub(crate) struct RecordingHost<H> {
    inner: H,
    depfile: Depfile,
    temporary: Vec<Text>,
}

macro_rules! recorded {
    ($(fn $name:ident(&mut self, path: &str $(, $arg:ident: $ty:ty)*) -> $ret:ty;)*) => {
        $(fn $name(&mut self, path: &str $(, $arg: $ty)*) -> $ret {
            let result = self.inner.$name(path $(, $arg)*);
            if result.is_ok() {
                self.depfile.record_unless_temporary(&self.temporary, path);
            }
            result
        })*
    };
}

macro_rules! forwarded {
    ($(fn $name:ident(&mut self $(, $arg:ident: $ty:ty)*) -> $ret:ty;)*) => {
        $(fn $name(&mut self $(, $arg: $ty)*) -> $ret {
            self.inner.$name($($arg),*)
        })*
    };
}

impl<H: Host> Host for RecordingHost<H> {
    fn is_sandboxed(&self) -> bool {
        self.inner.is_sandboxed()
    }

    fn supports_single_hop_fetch(&self) -> bool {
        self.inner.supports_single_hop_fetch()
    }

    fn show_log_message(&mut self, message: &weavon::LogMessage) {
        self.inner.show_log_message(message);
    }

    fn show_process_stderr(&mut self, bytes: &[u8]) {
        self.inner.show_process_stderr(bytes);
    }

    fn write_standard_stream(&mut self, stream: StandardStream, bytes: &[u8]) {
        self.inner.write_standard_stream(stream, bytes);
    }

    fn read_font(&mut self, path: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
        let result = self.inner.read_font(path, max_bytes);
        if result.is_ok() && self.depfile.lock().named_fonts.contains(path) {
            self.depfile.record(path);
        }
        result
    }

    fn create_temporary_directory(&mut self, parent: &str, template: &str) -> io::Result<Text> {
        let dir = self.inner.create_temporary_directory(parent, template)?;
        self.temporary.push(dir.clone());
        Ok(dir)
    }

    recorded! {
        fn read_file(&mut self, path: &str) -> io::Result<Vec<u8>>;
        fn read_file_limited(&mut self, path: &str, max_bytes: usize) -> io::Result<Vec<u8>>;
        fn read_regular_file(&mut self, path: &str, max_bytes: Option<usize>) -> io::Result<Vec<u8>>;
    }

    forwarded! {
        fn file_exists(&mut self, path: &str) -> bool;
        fn write_file(&mut self, path: &str, contents: &[u8]) -> io::Result<()>;
        fn write_media_file(&mut self, root_dir: &str, rel_path: &str, contents: &[u8]) -> io::Result<()>;
        fn fetch_url(&mut self, url: &str, headers: &[(Text, Text)]) -> Result<(Vec<u8>, Option<Text>)>;
        fn fetch(&mut self, request: &FetchRequest<'_>) -> Result<FetchResponse>;
        fn fetch_with_idle(&mut self, request: &FetchRequest<'_>, idle_timeout: Option<std::time::Duration>) -> Result<FetchResponse>;
        fn current_time(&mut self) -> Timestamp;
        fn random_bytes(&mut self, count: usize) -> Vec<u8>;
        fn environment_variable(&mut self, name: &str) -> Option<Text>;
        fn list_directory(&mut self, path: &str) -> io::Result<Vec<Text>>;
        fn create_directory(&mut self, path: &str, parents: bool) -> io::Result<()>;
        fn remove_file(&mut self, path: &str) -> io::Result<()>;
        fn remove_directory(&mut self, path: &str, recursive: bool) -> io::Result<()>;
        fn rename(&mut self, from: &str, to: &str) -> io::Result<()>;
        fn copy_file(&mut self, from: &str, to: &str) -> io::Result<()>;
        fn path_kind(&mut self, path: &str, follow_links: bool) -> io::Result<PathKind>;
        fn is_regular_file(&mut self, path: &str) -> io::Result<bool>;
        fn path_times(&mut self, path: &str) -> io::Result<PathTimes>;
        fn canonical_path(&mut self, path: &str) -> io::Result<Text>;
        fn read_link(&mut self, path: &str) -> io::Result<Text>;
        fn entry_access(&mut self, paths: &[&str]) -> io::Result<Vec<EntryAccess>>;
        fn accounts(&mut self) -> io::Result<Accounts>;
        fn user_id(&mut self) -> io::Result<u32>;
        fn working_directory(&mut self) -> io::Result<Text>;
        fn set_working_directory(&mut self, path: &str) -> io::Result<()>;
        fn environment(&mut self) -> io::Result<Vec<(Text, Text)>>;
        fn set_environment_variable(&mut self, name: &str, value: Option<&str>) -> io::Result<()>;
        fn run_process(&mut self, program: &str, arguments: &[Text], input: &[u8]) -> io::Result<ProcessOutput>;
        fn run_process_with(&mut self, request: &ProcessRequest<'_>) -> io::Result<ProcessOutput>;
        fn run_process_until(&mut self, request: &ProcessRequest<'_>, deadline: Option<std::time::Instant>, cancel: Option<&CancelToken>) -> io::Result<ProcessOutput>;
        fn run_process_with_idle(&mut self, request: &ProcessRequest<'_>, idle_timeout: Option<std::time::Duration>) -> io::Result<ProcessOutput>;
        fn processor_time(&mut self) -> io::Result<std::time::Duration>;
    }
}

impl weavon_pdf::PdfHost for RecordingHost<weavon::NativeHost> {
    fn create_new_file(&mut self, path: &str, contents: &[u8]) -> io::Result<()> {
        self.inner.create_new_file(path, contents)?;
        self.temporary.push(path.into_text());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use weavon::PureHost;

    fn escaped(path: &str, target: bool, windows: bool) -> Result<String> {
        let mut out = String::new();
        escape(path, target, windows, &mut out).map(|()| out)
    }

    #[test]
    fn a_name_is_written_as_make_reads_it() {
        for (path, rule) in [
            ("doc.md", "doc.md"),
            ("a b.md", r"a\ b.md"),
            ("a\tb.md", "a\\\tb.md"),
            ("a#b.md", r"a\#b.md"),
            ("a$b.md", "a$$b.md"),
            ("a:b.md", r"a\:b.md"),
            ("100%.md", "100%.md"),
            ("a(b).md", "a(b).md"),
            ("a(b)/c.md", "a(b)/c.md"),
            ("lib(a.o", "lib(a.o"),
            (".git/HEAD", ".git/HEAD"),
            (r"a\b.md", r"a\b.md"),
            (r"a\\b.md", r"a\\b.md"),
            (r"a\$b.md", r"a\$$b.md"),
            (r"a\ b.md", r"a\\\ b.md"),
            (r"a\\#b.md", r"a\\\\\#b.md"),
            (r"a\:b.md", r"a\\\:b.md"),
            (r"a\	b.md", "a\\\\\\\tb.md"),
            (r"end\", r"end\\"),
            (r"end\\", r"end\\\\"),
            ("C:/doc.md", r"C\:/doc.md"),
        ] {
            assert_eq!(escaped(path, false, false).unwrap(), rule, "{path:?}");
        }
    }

    #[test]
    fn a_name_that_make_reads_from_the_home_folder_is_absolute() {
        for (path, home) in [
            ("~doc.md", "~doc.md"),
            ("~/doc.md", "~/doc.md"),
            ("./~/a.html", "~/a.html"),
            ("././~/a.html", "~/a.html"),
            (".///~/a.html", "~/a.html"),
            ("./~", "~"),
            ("./~root/a.html", "~root/a.html"),
        ] {
            for target in [false, true] {
                let rule = escaped(path, target, cfg!(windows)).unwrap();
                assert!(
                    Path::new(&rule).is_absolute() && rule.ends_with(&format!("/{home}")),
                    "{path:?}: {rule:?}"
                );
            }
        }
        let rule = escaped(r".\~/a.html", true, true).unwrap();
        assert!(
            Path::new(&rule).is_absolute() && rule.ends_with("/~/a.html"),
            "{rule:?}"
        );
        for path in [".~/a.html", "../~/a.html", "x/~/a.html"] {
            assert_eq!(escaped(path, true, false).unwrap(), path);
        }
    }

    #[test]
    fn a_target_escapes_the_percent_sign_and_refuses_a_tab() {
        for (path, rule) in [
            ("100%.html", r"100\%.html"),
            (r"a\%.html", r"a\\\%.html"),
            ("a b.html", r"a\ b.html"),
        ] {
            assert_eq!(escaped(path, true, false).unwrap(), rule, "{path:?}");
        }
        assert!(matches!(
            escaped("a\tb.html", true, false),
            Err(Error::Option(_))
        ));
    }

    #[test]
    fn a_windows_name_uses_slashes_and_keeps_the_drive_colon() {
        for (path, rule) in [
            (r"C:\dir\doc.md", "C:/dir/doc.md"),
            ("c:/dir/a b.md", r"c:/dir/a\ b.md"),
            (r"C:\dir\a:b.md", r"C:/dir/a\:b.md"),
            (r"\\server\share\doc.md", "//server/share/doc.md"),
            (r"dir\", "dir/"),
            ("C:doc.md", r"C\:doc.md"),
            ("1:/doc.md", r"1\:/doc.md"),
            ("dir/C:/doc.md", r"dir/C\:/doc.md"),
            ("é:/doc.md", r"é\:/doc.md"),
        ] {
            assert_eq!(escaped(path, false, true).unwrap(), rule, "{path:?}");
        }
    }

    #[test]
    fn a_name_that_make_reads_in_another_way_is_an_option_error() {
        for windows in [false, true] {
            for target in [false, true] {
                for bad in [
                    "",
                    "a;b.md",
                    "a=b.md",
                    "a|b.md",
                    "a*.md",
                    "a?.md",
                    "a[b].md",
                    "a]b.md",
                    "lib.a(doc.o)",
                    "dir/x()",
                    ".PHONY",
                    ".SECONDEXPANSION",
                    "dir/.WAIT",
                    "a\rb.md",
                    "a\nb.md",
                    "a\0b.md",
                    "include\x0cfoo.mk",
                    "define\x0bX",
                    "\x0binclude b.html",
                    "a\x1bb.md",
                    "a\x7fb.md",
                    "b.o)",
                ] {
                    assert!(
                        matches!(escaped(bad, target, windows), Err(Error::Option(_))),
                        "{bad:?}"
                    );
                }
            }
        }
    }

    fn recorded(depfile: &Depfile) -> Vec<String> {
        depfile.lock().reads.iter().cloned().collect()
    }

    #[test]
    fn the_host_records_each_read_that_succeeds_and_nothing_else() {
        let mut inner = PureHost::default();
        for path in ["doc.md", "part.md", "logo.png", "named.ttf", "system.ttf"] {
            inner.files.insert(path.into(), b"bytes".to_vec());
        }
        let depfile = Depfile::new("out.d".into());
        depfile.lock().named_fonts.insert("named.ttf".to_owned());
        let mut host = depfile.host(inner);
        assert!(host.read_file("doc.md").is_ok());
        assert!(host.read_file_limited("part.md", 100).is_ok());
        assert!(host.read_regular_file("logo.png", None).is_ok());
        assert!(host.read_font("named.ttf", 100).is_ok());
        assert!(host.read_font("system.ttf", 100).is_ok());
        assert!(host.read_file("missing.md").is_err());
        assert!(host.read_file_limited("doc.md", 1).is_err());
        assert!(host.read_font("missing.ttf", 100).is_err());
        assert!(host.file_exists("part.md"));
        assert!(host.write_file("new.md", b"bytes").is_ok());
        assert_eq!(
            recorded(&depfile),
            ["doc.md", "logo.png", "named.ttf", "part.md"]
        );
    }

    #[test]
    fn a_read_in_a_temporary_file_or_folder_of_the_run_is_not_recorded() {
        let parent =
            std::env::temp_dir().join(format!("weavon-depfile-temp-{}", std::process::id()));
        std::fs::create_dir_all(&parent).unwrap();
        let depfile = Depfile::new("out.d".into());
        let mut host = depfile.host(weavon::NativeHost);
        let dir = host
            .create_temporary_directory(&parent.to_string_lossy(), "fragment")
            .unwrap();
        let inside = format!("{dir}/fragment.pdf");
        let beside = format!("{dir}x.md");
        let engine = format!("{dir}-1.pdf");
        std::fs::write(&inside, "pdf").unwrap();
        std::fs::write(&beside, "md").unwrap();
        weavon_pdf::PdfHost::create_new_file(&mut host, &engine, b"pdf").unwrap();
        for path in [&inside, &beside, &engine] {
            assert!(host.read_file_limited(path, 100).is_ok(), "{path}");
        }
        assert_eq!(recorded(&depfile), [beside]);
        std::fs::remove_dir_all(&parent).unwrap();
    }

    #[test]
    fn a_font_file_of_the_document_metadata_is_named() {
        let mut meta = Meta::default();
        let text = |text: &str| MetaValue::MetaString(text.into());
        meta.0.insert("mainfont".into(), text("fonts/body.ttf"));
        meta.0.insert(
            "monofont".into(),
            MetaValue::MetaList(vec![text("Noto Mono"), text("fonts/mono.otf#1")]),
        );
        meta.0.insert("title".into(), text("other.ttf"));
        let depfile = Depfile::new("out.d".into());
        depfile.name_fonts(&meta);
        let mut named: Vec<_> = depfile.lock().named_fonts.iter().cloned().collect();
        named.sort();
        assert_eq!(named, ["fonts/body.ttf", "fonts/mono.otf"]);
    }

    fn settings(output_file: Option<&str>, outputs: &[&str]) -> Settings {
        let mut settings = Settings {
            output_file: output_file.map(str::to_owned),
            ..Settings::default()
        };
        settings.native.outputs = outputs
            .iter()
            .map(|output| OutputFile {
                path: (*output).to_owned(),
                map: Vec::new(),
            })
            .collect();
        settings.native.depfile = Some(Depfile::new("out.d".into()));
        settings
    }

    fn head(settings: &Settings, captured: bool) -> Result<String> {
        let inputs = ["doc.md".to_owned()];
        Rule::start(settings, &inputs, captured).map(|rule| rule.unwrap().text)
    }

    #[test]
    fn the_head_names_each_output_file() {
        let mut plain = settings(Some("out.html"), &[]);
        plain.native.depfile = None;
        assert!(Rule::start(&plain, &[], false).unwrap().is_none());
        assert_eq!(
            head(&settings(Some("Out put.html"), &[]), false).unwrap(),
            r"Out\ put.html:"
        );
        assert_eq!(
            head(&settings(None, &["a.html", "-", "b.pdf"]), false).unwrap(),
            "a.html b.pdf:"
        );
        assert_eq!(
            head(&settings(None, &["100%.html", "b.pdf"]), false).unwrap(),
            r"100\%.html b.pdf:"
        );
        for (output, outputs) in [(None, &[][..]), (Some("-"), &[]), (None, &["-", "-"])] {
            assert!(matches!(
                head(&settings(output, outputs), false),
                Err(Error::Option(_))
            ));
        }
        assert!(matches!(
            head(&settings(Some("out.html"), &[]), true),
            Err(Error::Option(_))
        ));
        for target in ["a;b.html", "a=b.html", "out.d", ""] {
            assert!(matches!(
                head(&settings(Some(target), &[]), false),
                Err(Error::Option(_))
            ));
        }
        for outputs in [
            &["include\x0cfoo.mk"][..],
            &["define\x0bX"],
            &["\x0binclude b.html"],
            &["lib(a.o", "b.o)"],
        ] {
            assert!(matches!(
                head(&settings(None, outputs), false),
                Err(Error::Option(_))
            ));
        }
    }

    #[test]
    fn the_dependency_file_is_the_last_target_of_the_commit() {
        let names = |converted| match converted {
            Converted::Targets { outputs, .. } => {
                outputs.into_iter().map(|(path, _)| path).collect()
            }
            _ => Vec::new(),
        };
        let single = settings(Some("out.html"), &[]);
        let rule = Rule::start(&single, &[], false).unwrap().unwrap();
        let bytes = Converted::Bytes(Vec::new());
        assert_eq!(
            names(rule.into_targets(bytes, Some("out.html"), Vec::new())),
            ["out.html", "out.d"]
        );
        let fan_out = settings(None, &["a.html", "b.txt"]);
        let rule = Rule::start(&fan_out, &[], false).unwrap().unwrap();
        let outputs =
            ["a.html", "b.txt"].map(|name| (name.to_owned(), Converted::Bytes(Vec::new())));
        let targets = Converted::Targets {
            outputs: outputs.into(),
            media: Vec::new(),
        };
        assert_eq!(
            names(rule.into_targets(targets, None, Vec::new())),
            ["a.html", "b.txt", "out.d"]
        );
    }

    #[test]
    fn a_first_target_that_make_can_read_as_a_directive_gets_a_folder() {
        for (outputs, rule) in [
            (&["-include", "b.html"][..], "./-include b.html:"),
            (&["export", "b.html"], "./export b.html:"),
            (&["define"], "./define:"),
            (&["vpath x", "b.html"], r"./vpath\ x b.html:"),
            (&["out put.html"], r"./out\ put.html:"),
            (&["b.html", "include"], "b.html include:"),
            (&["Makefile.in"], "Makefile.in:"),
            (&["/out/export"], "/out/export:"),
        ] {
            assert_eq!(head(&settings(None, outputs), false).unwrap(), rule);
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_rule_lists_each_read_file_once_in_order_without_outputs_or_drawings() {
        let dir = std::env::temp_dir().join(format!("weavon-depfile-{}", std::process::id()));
        let drawing = format!("cache/{}.svg", "a".repeat(64));
        std::fs::create_dir_all(dir.join("cache")).unwrap();
        for name in ["b.md", "a b.md", "out.html", "cache/x.svg", &drawing] {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        let link = dir.join("link.md");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(dir.join("b.md"), &link).unwrap();
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
        let real = real_path(&dir, true).to_string_lossy().into_owned();
        let given = real_path(&dir, false).to_string_lossy().into_owned();
        for (sandboxed, expected) in [
            (
                false,
                format!("{real}/a\\ b.md {real}/b.md {real}/cache/x.svg"),
            ),
            (
                true,
                format!("{given}/a\\ b.md {given}/b.md {given}/cache/x.svg {given}/link.md"),
            ),
        ] {
            let depfile = Depfile::new(path("out.d"));
            for name in [
                "b.md",
                "./b.md",
                "link.md",
                "a b.md",
                "out.html",
                "cache/x.svg",
                &drawing,
            ] {
                depfile.record(&path(name));
            }
            let mut settings = settings(Some(&path("out.html")), &[]);
            settings.native.diagram_cache = Some(path("cache"));
            settings.native.depfile = Some(depfile);
            let mut rule = Rule::start(&settings, &[], false).unwrap().unwrap();
            let host = PureHost {
                sandboxed,
                ..PureHost::default()
            };
            let mut context = Context::new(Box::new(host));
            rule.add_prerequisites(&settings, &mut context).unwrap();
            assert_eq!(rule.text, format!("{}: {expected}\n", path("out.html")));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_dependency_file_that_the_run_read_is_an_option_error() {
        let dir = std::env::temp_dir().join(format!("weavon-depfile-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let own = dir.join("tmpl.html").to_string_lossy().into_owned();
        std::fs::write(&own, "x").unwrap();
        let depfile = Depfile::new(own.clone());
        depfile.record(&own);
        let mut settings = settings(Some("out.html"), &[]);
        settings.native.depfile = Some(depfile);
        let mut rule = Rule::start(&settings, &[], false).unwrap().unwrap();
        let mut context = Context::new(Box::new(PureHost::default()));
        let error = rule.add_prerequisites(&settings, &mut context).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("is an input file, so the dependency file"),
            "{error}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

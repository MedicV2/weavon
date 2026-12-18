mod access;
#[cfg(test)]
mod diagnostic_tests;
#[cfg(any(unix, windows))]
mod file_source;
mod files;
mod host;
mod lent;
mod limits;
mod native;
mod net;
#[cfg(any(unix, windows))]
mod pack_store;
mod policy;
mod recording;
mod scoped;
mod start;
mod template;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::sync::Arc;
use std::time::Instant;

use weavon_ast::Text;

use crate::compat::CompatMode;
use crate::control::{CancelToken, ProgressEvent, ProgressSink};
use crate::diagnostics::Diagnostic;
use crate::error::{Error, Result};
use crate::logging::{LogMessage, Verbosity};
use crate::spans::{NodePath, SourceMap, SpanTable};

pub use access::{
    Accounts, EntryAccess, Principal, UnixAccounts, UnixEntry, UnixGroup, WindowsAccount,
    WindowsAccounts, WindowsEntry, WindowsGrant,
};
#[cfg(any(unix, windows))]
pub use file_source::FileByteSource;
pub use files::{
    PureHost, canonicalize_real_path, is_safe_media_segment, open_regular_nofollow,
    read_real_file_limited, read_regular_nofollow_file, write_real_media_file,
};
pub use host::{
    FetchRequest, FetchResponse, Host, PathKind, PathTimes, ProcessOutput, ProcessRequest,
    StandardStream, Timestamp,
};
pub use lent::LentHost;
pub use limits::{ConversionLimits, LOCAL_SERVER_INPUT, Limits, XmlMemory};
pub use native::{
    ConfiguredNativeHost, GuardedNativeHost, NativeHost, NetworkPolicy, set_stream_writer,
};
pub use net::{
    AddressPolicy, LocalResource, NetworkGuard, check_address, effective_address_policy,
    follow_redirects, invalid_scheme_message, local_resource, resolve_redirect,
    resolve_resource_url,
};
#[cfg(any(unix, windows))]
pub use pack_store::FsPackStore;
pub use policy::{CapabilityPolicy, PolicyHost};
pub use recording::{DependencyLog, ReadDigest, RecordingHost};
pub use scoped::ScopedNativeHost;
pub use start::{StartGuard, StartRefusal, find_on_absolute_path};
pub use template::TemplateBody;

/// One file in a [`MediaBag`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaItem {
    /// The MIME type.
    pub mime_type: Text,
    /// The file contents.
    pub contents: Vec<u8>,
}

/// The binary resources of a document, for example images.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaBag {
    items: Vec<(Text, MediaItem)>,
}

impl MediaBag {
    /// Adds a resource and returns the resource that it replaces.
    pub fn insert(&mut self, path: impl Into<Text>, item: MediaItem) -> Option<MediaItem> {
        self.insert_inner(path.into(), item)
    }

    #[inline(never)]
    fn insert_inner(&mut self, path: Text, item: MediaItem) -> Option<MediaItem> {
        match self.items.binary_search_by(|(k, _)| k.cmp(&path)) {
            Ok(idx) => Some(std::mem::replace(&mut self.items[idx].1, item)),
            Err(idx) => {
                self.items.insert(idx, (path, item));
                None
            }
        }
    }

    /// Returns the resource with the given path.
    pub fn get(&self, path: &str) -> Option<&MediaItem> {
        self.items
            .binary_search_by(|(k, _)| k.as_str().cmp(path))
            .ok()
            .map(|idx| &self.items[idx].1)
    }

    /// Removes the resource with the given path.
    pub fn remove(&mut self, path: &str) -> Option<MediaItem> {
        self.items
            .binary_search_by(|(k, _)| k.as_str().cmp(path))
            .ok()
            .map(|idx| self.items.remove(idx).1)
    }

    /// Returns each path with its resource, in path order.
    pub fn iter(&self) -> impl Iterator<Item = (&Text, &MediaItem)> {
        self.items.iter().map(|(k, v)| (k, v))
    }

    /// Returns the number of resources.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Returns `true` when there is no resource.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// A document label that can use a translation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Term {
    /// Label for an abstract.
    Abstract,
    /// Label for a figure.
    Figure,
    /// Label for a table.
    Table,
    /// Heading for the table of contents.
    Contents,
    /// Heading for the reference list.
    References,
    /// Label for a code listing.
    Listing,
    /// Label for an appendix.
    Appendix,
    /// Label for a proof.
    Proof,
    /// Label for a note.
    Note,
    /// Label for a warning.
    Warning,
    /// Label for a tip.
    Tip,
    /// Label for an important notice.
    Important,
    /// Label for a caution.
    Caution,
    /// Heading for a bibliography.
    Bibliography,
    /// Label for a chapter.
    Chapter,
    /// Label for a part.
    Part,
    /// Heading for the list of figures.
    ListOfFigures,
    /// Heading for the list of tables.
    ListOfTables,
    /// Heading for an index.
    Index,
    /// Heading for a preface.
    Preface,
    /// Label for a page.
    Page,
    /// Label for a cross-reference.
    See,
    /// Heading for a glossary.
    Glossary,
    /// Label for letter enclosures.
    Encl,
    /// Label for recipients of a letter copy.
    Cc,
    /// Label for the main recipients of a letter.
    To,
}

impl Term {
    /// Returns the exact key in a translation table.
    pub fn key(self) -> &'static str {
        match self {
            Self::Abstract => "Abstract",
            Self::Figure => "Figure",
            Self::Table => "Table",
            Self::Contents => "Contents",
            Self::References => "References",
            Self::Listing => "Listing",
            Self::Appendix => "Appendix",
            Self::Proof => "Proof",
            Self::Note => "Note",
            Self::Warning => "Warning",
            Self::Tip => "Tip",
            Self::Important => "Important",
            Self::Caution => "Caution",
            Self::Bibliography => "Bibliography",
            Self::Chapter => "Chapter",
            Self::Part => "Part",
            Self::ListOfFigures => "ListOfFigures",
            Self::ListOfTables => "ListOfTables",
            Self::Index => "Index",
            Self::Preface => "Preface",
            Self::Page => "Page",
            Self::See => "See",
            Self::Glossary => "Glossary",
            Self::Encl => "Encl",
            Self::Cc => "Cc",
            Self::To => "To",
        }
    }
}

/// The settings that all steps of one conversion share.
#[derive(Debug, PartialEq, Eq)]
pub struct CommonState {
    /// The level of the messages that the user sees.
    pub verbosity: Verbosity,
    /// The directories that the program searches for resources.
    pub resource_path: Vec<Text>,
    /// The input file paths. The list is empty for standard input.
    pub input_files: Vec<Text>,
    /// The output file path. `None` means standard output.
    pub output_file: Option<Text>,
    /// The user data directory.
    pub user_data_dir: Option<Text>,
    /// Additional absolute data directories from `PANDOC_DATA_DIRS`, searched
    /// in order after `user_data_dir` and before built-in defaults.
    pub data_dirs: Vec<Text>,
    /// The translations for the document language.
    pub translations: Option<BTreeMap<Text, Text>>,
    /// The URL of the source document, for relative resource URLs.
    pub source_url: Option<Text>,
    /// The headers for each network request.
    pub request_headers: Vec<(Text, Text)>,
    /// `true` to skip certificate checks for network requests.
    pub no_check_certificate: bool,
    /// `true` to print parser trace output.
    pub trace: bool,
}

impl Clone for CommonState {
    #[inline(never)]
    fn clone(&self) -> Self {
        Self {
            verbosity: self.verbosity,
            resource_path: self.resource_path.clone(),
            input_files: self.input_files.clone(),
            output_file: self.output_file.clone(),
            user_data_dir: self.user_data_dir.clone(),
            data_dirs: self.data_dirs.clone(),
            translations: self.translations.clone(),
            source_url: self.source_url.clone(),
            request_headers: self.request_headers.clone(),
            no_check_certificate: self.no_check_certificate,
            trace: self.trace,
        }
    }
}

impl Default for CommonState {
    fn default() -> Self {
        CommonState {
            verbosity: Verbosity::default(),
            resource_path: vec![crate::shared::text_from(".")],
            input_files: Vec::new(),
            output_file: None,
            user_data_dir: None,
            data_dirs: Vec::new(),
            translations: None,
            source_url: None,
            request_headers: Vec::new(),
            no_check_certificate: false,
            trace: false,
        }
    }
}

impl CommonState {
    /// Returns all data directories in lookup order: `user_data_dir` first,
    /// followed by each directory in `data_dirs`.
    pub fn all_data_dirs(&self) -> impl Iterator<Item = &str> {
        self.user_data_dir
            .as_deref()
            .into_iter()
            .chain(self.data_dirs.iter().map(Text::as_str))
    }
}

/// A deferred load of the translation table: see [`Context::set_lazy_translations`].
///
/// The loader gets the context and sets the table with
/// [`Context::set_translations`] or [`Context::set_translation_missing`].
pub type TranslationLoader = Box<dyn FnOnce(&mut Context) + Send>;

/// The environment of one conversion.
///
/// A reader or a writer does all input, output and logging through this type.
pub struct Context {
    /// The shared settings of the conversion.
    pub state: CommonState,
    /// The binary resources of the document.
    pub media: MediaBag,
    /// The limits for hostile input.
    pub limits: Limits,
    /// Content-hashed Office package shadow captured by DOCX/PPTX readers in
    /// native mode for lossless round-trip writes (ADR 43). Always `None` in
    /// compat mode.
    pub office_shadow: Option<crate::OfficeShadow>,
    /// The layout model of the source document, which a native DOCX reader
    /// fills when [`Context::capture_scene`] is `true`. A page writer links
    /// the filtered tree to it with `weavon_align::link`.
    pub scene: Option<Arc<weavon_scene::SceneDoc>>,
    inner: Box<ContextPrivate>,
}

struct ContextPrivate {
    host: start::GuardedHost,
    deadline: Option<Instant>,
    log: Vec<LogMessage>,
    held: Vec<MessageHold>,
    /// `false` keeps each new message out of the display of the host.
    show_messages: bool,
    /// `false` skips recording [`Verbosity::Info`] messages when verbosity is
    /// below [`Verbosity::Info`] and no hold is active.
    record_info: bool,
    missing_translation: Option<(Text, Text)>,
    /// The loader of [`Context::set_lazy_translations`], until the first term lookup.
    pending_translations: Option<TranslationLoader>,
    compat: CompatMode,
    source_map: SourceMap,
    span_table: SpanTable,
    /// Readers record source spans (see [`Context::set_track_source_spans`]).
    track_source_spans: bool,
    diagnostics: Vec<Diagnostic>,
    /// The node that a diagnostic is about, by the index of the diagnostic.
    diagnostic_nodes: BTreeMap<usize, NodePath>,
    cancel_token: Option<CancelToken>,
    progress_sink: Option<Arc<dyn ProgressSink>>,
    /// `Some` after [`Context::set_source_date_epoch`]: the value replaces
    /// the environment variable.
    source_date_epoch: Option<Option<i64>>,
    /// Whether native DOCX/PPTX readers should capture [`Context::office_shadow`]
    /// and preserve round-trip style scaffolding. Enabled only when the
    /// conversion target is the matching Office format.
    preserve_office_shadow: bool,
    capture_scene: bool,
    xml_memory: XmlMemory,
    max_xml_memory: Option<u64>,
    /// Trusted PDF fallback mode set explicitly by the CLI, a trusted project
    /// configuration, or the embedding application. Document metadata never
    /// populates this field.
    trusted_pdf_fallback: Option<Text>,
}

#[derive(Default)]
struct MessageHold {
    messages: Vec<LogMessage>,
    reported_missing_translation: bool,
}

impl fmt::Debug for Context {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Context")
            .field("state", &self.state)
            .field("media", &self.media.len())
            .field("limits", &self.limits)
            .field("log", &self.inner.log)
            .field("compat", &self.inner.compat)
            .field("diagnostics", &self.inner.diagnostics)
            .finish_non_exhaustive()
    }
}

impl Context {
    /// Sets or clears the conversion deadline.
    pub fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.inner.deadline = deadline;
    }

    /// Returns the conversion deadline, if set.
    pub fn deadline(&self) -> Option<Instant> {
        self.inner.deadline
    }

    /// Returns an error if the cancel token is set or the conversion
    /// deadline passed. Cancellation gives [`Error::Cancelled`] and an
    /// expired deadline gives [`Error::Timeout`].
    pub fn check_deadline(&self) -> Result<()> {
        if self.is_cancelled() {
            return Err(Error::Cancelled);
        }
        Self::check_deadline_at(self.inner.deadline)
    }

    /// Returns a stop that ends a layout when the cancel token is cancelled
    /// or the deadline passes, or `None` when the context has no cancel
    /// token and no deadline. The stop keeps the token and the deadline
    /// that the context has at this call.
    pub fn layout_stop(&self) -> Option<weavon_layout::Stop> {
        let token = self.inner.cancel_token.clone();
        let deadline = self.inner.deadline;
        (token.is_some() || deadline.is_some()).then(|| {
            weavon_layout::Stop::new(move || {
                token.as_ref().is_some_and(CancelToken::is_cancelled)
                    || Self::check_deadline_at(deadline).is_err()
            })
        })
    }

    /// Checks a saved conversion deadline without borrowing the context.
    pub fn check_deadline_at(deadline: Option<Instant>) -> Result<()> {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err(Error::Timeout);
        }
        Ok(())
    }

    /// Returns the translated label. Uses English when no table is set.
    /// Reports a warning each time a configured table has no entry for the label.
    /// Returns empty text for a missing entry.
    pub fn term(&mut self, term: Term) -> Text {
        self.load_pending_translations();
        self.report_missing_translation();
        let key = term.key();
        let Some(translations) = &self.state.translations else {
            return crate::shared::text_from(
                weavon_data::terms::term_table("en")
                    .and_then(|table| table.iter().find(|(name, _)| *name == key))
                    .map_or(key, |(_, value)| value),
            );
        };
        if let Some(value) = translations.get(key) {
            return value.clone();
        }
        self.report(LogMessage::NoTranslation(crate::shared::text_from(key)));
        Text::default()
    }

    /// Sets the table for a new translation phase. Uses English if the table is absent.
    ///
    /// The call replaces a loader of [`Context::set_lazy_translations`].
    pub fn set_translations(&mut self, translations: Option<BTreeMap<Text, Text>>) {
        self.inner.pending_translations = None;
        self.state.translations = translations;
        self.inner.missing_translation = None;
    }

    /// Starts a new translation phase whose table `loader` sets on the first
    /// term lookup. A conversion that looks up no term does not load the table.
    ///
    /// Until the load, the phase uses English, as after `set_translations(None)`.
    /// [`Context::set_translations`] and [`Context::set_translation_missing`]
    /// replace the loader.
    ///
    /// ```
    /// use weavon_core::{Context, Term};
    ///
    /// let mut context = Context::pure();
    /// context.set_lazy_translations(Box::new(|context: &mut Context| {
    ///     context.set_translations(Some([("Figure".into(), "Abbildung".into())].into()));
    /// }));
    /// assert!(context.state.translations.is_none());
    /// assert_eq!(context.term(Term::Figure), "Abbildung");
    /// ```
    pub fn set_lazy_translations(&mut self, loader: TranslationLoader) {
        self.set_translations(None);
        self.inner.pending_translations = Some(loader);
    }

    /// Runs the loader of [`Context::set_lazy_translations`] now, if it did not
    /// run yet. Call it before a direct read of `state.translations`.
    pub fn load_pending_translations(&mut self) {
        if let Some(loader) = self.inner.pending_translations.take() {
            loader(self);
        }
    }

    /// Returns the translation table of the current phase, after the loader
    /// of [`Context::set_lazy_translations`] ran. `None` means English. Use
    /// it in place of a direct read of `state.translations`, which is still
    /// `None` while the loader waits.
    ///
    /// ```
    /// use weavon_core::Context;
    ///
    /// let mut context = Context::pure();
    /// context.set_lazy_translations(Box::new(|context: &mut Context| {
    ///     context.set_translations(Some([("Figure".into(), "Abbildung".into())].into()));
    /// }));
    /// let table = context.translations_loaded();
    /// assert_eq!(table.and_then(|t| t.get("Figure")).map(|v| v.as_str()), Some("Abbildung"));
    /// ```
    pub fn translations_loaded(&mut self) -> Option<&BTreeMap<Text, Text>> {
        self.load_pending_translations();
        self.state.translations.as_ref()
    }

    /// Returns `true` while a loader of [`Context::set_lazy_translations`] waits
    /// for the first term lookup.
    pub fn has_pending_translations(&self) -> bool {
        self.inner.pending_translations.is_some()
    }

    /// Records a missing table for a new translation phase.
    /// The first term lookup reports the locale and path.
    ///
    /// The call replaces a loader of [`Context::set_lazy_translations`].
    pub fn set_translation_missing(&mut self, locale: Text, path: Text) {
        self.inner.pending_translations = None;
        self.state.translations = Some(BTreeMap::new());
        self.inner.missing_translation = Some((locale, path));
        for hold in &mut self.inner.held {
            hold.reported_missing_translation = false;
        }
    }

    fn report_missing_translation(&mut self) {
        let missing = if let Some(hold) = self.inner.held.last_mut() {
            if hold.reported_missing_translation {
                return;
            }
            hold.reported_missing_translation = true;
            self.inner.missing_translation.clone()
        } else {
            self.inner.missing_translation.take()
        };
        if let Some((locale, path)) = missing {
            self.report(LogMessage::CouldNotLoadTranslations(locale, path));
        }
    }

    /// Makes a context that uses `host` for system access.
    #[inline(never)]
    pub fn new(host: Box<dyn Host>) -> Self {
        Context {
            state: CommonState::default(),
            media: MediaBag::default(),
            limits: Limits::default(),
            office_shadow: None,
            scene: None,
            inner: Box::new(ContextPrivate {
                host: start::GuardedHost { host, guard: None },
                deadline: None,
                log: Vec::new(),
                held: Vec::new(),
                show_messages: true,
                record_info: true,
                missing_translation: None,
                pending_translations: None,
                compat: CompatMode::default(),
                source_map: SourceMap::new(),
                span_table: SpanTable::new(),
                track_source_spans: false,
                diagnostics: Vec::new(),
                diagnostic_nodes: BTreeMap::new(),
                cancel_token: None,
                progress_sink: None,
                source_date_epoch: None,
                preserve_office_shadow: false,
                capture_scene: false,
                xml_memory: XmlMemory::default(),
                max_xml_memory: None,
                trusted_pdf_fallback: None,
            }),
        }
    }

    /// Returns the XML memory count of this conversion. Readers add the
    /// size of each XML tree that they make to it.
    pub fn xml_memory(&self) -> XmlMemory {
        self.inner.xml_memory.clone()
    }

    /// Returns [`Self::limits`] and the XML memory limit of this conversion.
    /// Until [`Self::set_conversion_limits`] sets an XML memory limit, it
    /// follows [`Self::limits`] as [`ConversionLimits`] describes.
    pub fn conversion_limits(&self) -> ConversionLimits {
        match self.inner.max_xml_memory {
            Some(max_xml_memory) => ConversionLimits {
                limits: self.limits,
                max_xml_memory,
            },
            None => ConversionLimits::new(self.limits),
        }
    }

    /// Sets [`Self::limits`] and the XML memory limit of this conversion.
    pub fn set_conversion_limits(&mut self, limits: ConversionLimits) {
        self.limits = limits.limits;
        self.inner.max_xml_memory = Some(limits.max_xml_memory);
    }

    /// Controls whether native DOCX and PPTX readers capture
    /// [`Self::office_shadow`] and preserve round-trip style metadata.
    pub fn set_preserve_office_shadow(&mut self, enable: bool) {
        self.inner.preserve_office_shadow = enable;
    }

    /// Returns `true` when native Office readers should capture a lossless
    /// round-trip shadow. Always `false` in compat mode.
    pub fn preserve_office_shadow(&self) -> bool {
        self.inner.preserve_office_shadow && self.inner.compat.is_native()
    }

    /// Controls whether the native DOCX reader fills [`Self::scene`]. A
    /// caller enables it when the output is a page format, for example PDF.
    pub fn set_capture_scene(&mut self, enable: bool) {
        self.inner.capture_scene = enable;
    }

    /// Returns `true` when the native DOCX reader fills [`Self::scene`].
    /// Always `false` in compat mode.
    pub fn capture_scene(&self) -> bool {
        self.inner.capture_scene && self.inner.compat.is_native()
    }

    /// Sets the trusted PDF fallback mode (`off`, `fragment`, or `document`)
    /// authorized by the CLI, trusted project config, or embedding caller.
    pub fn set_trusted_pdf_fallback(&mut self, mode: Option<Text>) {
        self.inner.trusted_pdf_fallback = mode;
    }

    /// Returns the trusted PDF fallback mode authorized by the caller, if any.
    /// Always `None` in compat mode.
    pub fn trusted_pdf_fallback(&self) -> Option<&str> {
        if self.inner.compat.is_native() {
            self.inner.trusted_pdf_fallback.as_deref()
        } else {
            None
        }
    }

    /// Returns the context with the given conversion mode.
    #[must_use]
    pub fn with_compat(mut self, mode: CompatMode) -> Self {
        self.inner.compat = mode;
        self
    }

    /// Sets the conversion mode. The default is [`CompatMode::Pandoc3_14`].
    pub fn set_compat_mode(&mut self, mode: CompatMode) {
        self.inner.compat = mode;
    }

    /// Returns the conversion mode.
    pub fn compat_mode(&self) -> CompatMode {
        self.inner.compat
    }

    /// Returns the files of the conversion. The map is empty in compat mode.
    pub fn source_map(&self) -> &SourceMap {
        &self.inner.source_map
    }

    /// Returns the files of the conversion, for a change.
    pub fn source_map_mut(&mut self) -> &mut SourceMap {
        &mut self.inner.source_map
    }

    /// Returns the source spans of the AST nodes of the last read. The
    /// table is empty unless [`Context::set_track_source_spans`] is on.
    pub fn span_table(&self) -> &SpanTable {
        &self.inner.span_table
    }

    /// Asks the readers to record the source span of each node in the
    /// span table. The default is off, so a reader that does not need
    /// positions does no extra work.
    pub fn set_track_source_spans(&mut self, on: bool) {
        self.inner.track_source_spans = on;
    }

    /// Returns `true` when the readers record source spans.
    pub fn track_source_spans(&self) -> bool {
        self.inner.track_source_spans
    }

    /// Returns a new recorder when the readers record source spans, else
    /// `None`. A reader calls it at the start of a read.
    pub fn span_recorder(&self) -> Option<crate::SpanRecorder> {
        self.inner.track_source_spans.then(crate::SpanRecorder::new)
    }

    /// Matches the records of a recorder to the finished blocks and puts
    /// the result in the span table. `None` does nothing. When the cancel
    /// token or the deadline stops the match, the span table is empty and
    /// the next call to [`Context::check_deadline`] returns the error.
    pub fn store_spans(
        &mut self,
        recorder: Option<crate::SpanRecorder>,
        blocks: &[weavon_ast::Block],
    ) {
        if let Some(recorder) = recorder {
            self.inner.span_table = recorder
                .finish_with_check(blocks, &mut || self.check_deadline().is_ok())
                .unwrap_or_default();
        }
    }

    /// Returns the source spans of the AST nodes, for a change.
    pub fn span_table_mut(&mut self) -> &mut SpanTable {
        &mut self.inner.span_table
    }

    /// Records a structured diagnostic. The context does not show it: the
    /// program renders the list with the form of `--diagnostics`.
    pub fn emit_diagnostic(&mut self, diagnostic: Diagnostic) {
        self.inner.diagnostics.push(diagnostic);
    }

    /// Records a structured diagnostic about one node of the document that
    /// the writer got. `node` is the path of the node in that document.
    pub fn emit_node_diagnostic(&mut self, diagnostic: Diagnostic, node: NodePath) {
        self.inner
            .diagnostic_nodes
            .insert(self.inner.diagnostics.len(), node);
        self.inner.diagnostics.push(diagnostic);
    }

    /// Returns each structured diagnostic in emit order.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.inner.diagnostics
    }

    /// Returns the node of the diagnostic at `index` of
    /// [`Context::diagnostics`], when [`Context::emit_node_diagnostic`]
    /// recorded it.
    pub fn diagnostic_node(&self, index: usize) -> Option<&NodePath> {
        self.inner.diagnostic_nodes.get(&index)
    }

    /// Removes each structured diagnostic.
    pub fn clear_diagnostics(&mut self) {
        self.truncate_diagnostics(0);
    }

    /// Keeps the first `len` structured diagnostics with their nodes, and
    /// removes the others.
    pub fn truncate_diagnostics(&mut self, len: usize) {
        self.inner.diagnostics.truncate(len);
        self.inner.diagnostic_nodes.retain(|&index, _| index < len);
    }

    /// Sets or removes the cancel token that [`Context::check_deadline`]
    /// checks.
    pub fn set_cancel_token(&mut self, token: Option<CancelToken>) {
        self.inner.cancel_token = token;
    }

    /// Returns the cancel token, if set.
    pub fn cancel_token(&self) -> Option<&CancelToken> {
        self.inner.cancel_token.as_ref()
    }

    /// Returns `true` when the cancel token is set and cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.inner
            .cancel_token
            .as_ref()
            .is_some_and(CancelToken::is_cancelled)
    }

    /// Sets or removes the receiver of progress events.
    pub fn set_progress_sink(&mut self, sink: Option<Arc<dyn ProgressSink>>) {
        self.inner.progress_sink = sink;
    }

    /// Returns the receiver of progress events, if set.
    pub fn progress_sink(&self) -> Option<&Arc<dyn ProgressSink>> {
        self.inner.progress_sink.as_ref()
    }

    /// Sends an event to the progress sink. Does nothing with no sink.
    pub fn report_progress(&self, event: &ProgressEvent) {
        if let Some(sink) = &self.inner.progress_sink {
            sink.on_progress(event);
        }
    }

    /// Sets the time for reproducible output, in seconds since 1970-01-01
    /// 00:00:00 UTC. The value replaces the `SOURCE_DATE_EPOCH` variable in
    /// each mode. `None` means no fixed time, also when the variable is set.
    pub fn set_source_date_epoch(&mut self, seconds: Option<i64>) {
        self.inner.source_date_epoch = Some(seconds);
    }

    /// Returns the time for reproducible archive, HTML and PDF output.
    ///
    /// The value of [`Context::set_source_date_epoch`] comes first. Else, in
    /// native mode, the host variable `SOURCE_DATE_EPOCH` gives the value
    /// when it is a whole number. Compat mode does not read the variable, so
    /// it gives `None`.
    pub fn source_date_epoch(&mut self) -> Option<i64> {
        if let Some(seconds) = self.inner.source_date_epoch {
            return seconds;
        }
        if self.inner.compat.is_compat() {
            return None;
        }
        self.inner
            .host
            .environment_variable("SOURCE_DATE_EPOCH")
            .and_then(|value| value.trim().parse().ok())
    }

    /// Makes a context with no access to the system.
    pub fn pure() -> Self {
        Context::new(Box::new(PureHost::default()))
    }

    /// Makes a context with access to the real system.
    pub fn native() -> Self {
        Context::new(Box::new(NativeHost))
    }

    /// Returns the host, for system access.
    pub fn host(&mut self) -> &mut dyn Host {
        &mut self.inner.host
    }

    /// Returns [`Host::is_sandboxed`] of the host.
    pub fn is_sandboxed(&self) -> bool {
        self.inner.host.is_sandboxed()
    }

    /// Puts `host` in place of the host and returns the old host. A step
    /// that Pandoc runs outside `--sandbox`, such as the citation filter,
    /// uses the host of the program for its time.
    pub fn replace_host(&mut self, host: Box<dyn Host>) -> Box<dyn Host> {
        std::mem::replace(&mut self.inner.host.host, host)
    }

    /// Puts `guard` before each start of a program, also with a host that
    /// [`Context::replace_host`] gives later.
    pub fn set_start_guard(&mut self, guard: std::sync::Arc<dyn StartGuard>) {
        self.inner.host.guard = Some(guard);
    }

    /// Runs `body` with no start guard, and then puts the guard back, also
    /// when `body` panics.
    pub fn without_start_guard<T>(&mut self, body: impl FnOnce(&mut Context) -> T) -> T {
        struct Restore<'a> {
            context: &'a mut Context,
            guard: Option<Arc<dyn StartGuard>>,
        }
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.context.inner.host.guard = self.guard.take();
            }
        }
        let guard = self.inner.host.guard.take();
        let restore = Restore {
            context: self,
            guard,
        };
        body(restore.context)
    }

    /// Checks the file `path` with the start guard, before an interpreter or
    /// the shell runs it as a script. The guard does not see such a start.
    ///
    /// # Errors
    ///
    /// A file that the guard refuses gives the refusal.
    pub fn check_program(&mut self, path: &str) -> io::Result<()> {
        self.inner.host.check_file(path)
    }

    /// Checks `contents`, the bytes of the file `path`, with the start
    /// guard. Use it when the caller runs the bytes itself, for example a
    /// WebAssembly module.
    ///
    /// # Errors
    ///
    /// Bytes that the guard refuses give the refusal.
    pub fn check_contents(&mut self, path: &str, contents: &[u8]) -> io::Result<()> {
        self.inner.host.check_contents(path, contents)
    }

    /// Returns the guard that [`Context::set_start_guard`] set, for a start
    /// with a host outside the context.
    pub fn start_guard(&self) -> Option<std::sync::Arc<dyn StartGuard>> {
        self.inner.host.guard.clone()
    }

    /// Starts a hold for new messages. Held messages stay out of the conversion log.
    pub fn hold_messages(&mut self) {
        self.inner.held.push(MessageHold::default());
    }

    /// Ends the innermost hold and returns its messages in report order.
    pub fn release_messages(&mut self) -> Vec<LogMessage> {
        self.inner
            .held
            .pop()
            .map_or_else(Vec::new, |hold| hold.messages)
    }

    /// Sets whether [`Context::report`] shows each new message. The log
    /// keeps the messages in both cases. A program that writes its messages
    /// in another form, such as one JSON document, turns the display off.
    pub fn set_show_messages(&mut self, show: bool) {
        self.inner.show_messages = show;
    }

    /// Returns `true` when [`Context::report`] shows the messages that the
    /// verbosity level permits.
    pub fn shows_messages(&self) -> bool {
        self.inner.show_messages
    }

    /// Sets whether [`Context::report`] records [`Verbosity::Info`] messages
    /// when [`CommonState::verbosity`] is below [`Verbosity::Info`] and no
    /// [`Context::hold_messages`] hold is active.
    pub fn set_record_info(&mut self, record: bool) {
        self.inner.record_info = record;
    }

    /// Returns `true` when [`Context::report`] records or shows
    /// [`Verbosity::Info`] messages.
    #[inline]
    pub fn records_info(&self) -> bool {
        !self.inner.held.is_empty()
            || self.inner.record_info
            || self.state.verbosity >= Verbosity::Info
    }

    /// Records a message and shows it when the verbosity level permits.
    /// During a hold, adds the message to the innermost hold only.
    pub fn report(&mut self, message: LogMessage) {
        if let Some(hold) = self.inner.held.last_mut() {
            hold.messages.push(message);
            return;
        }
        if !self.records_info() && message.level() == Verbosity::Info {
            return;
        }
        if self.inner.show_messages && message.level() <= self.state.verbosity {
            self.inner.host.show_log_message(&message);
        }
        self.inner.log.push(message);
    }

    /// Returns each message of the conversion in report order.
    pub fn log(&self) -> &[LogMessage] {
        &self.inner.log
    }

    /// Removes the messages from index `at` on from the log and returns them.
    pub fn take_log_from(&mut self, at: usize) -> Vec<LogMessage> {
        self.inner.log.split_off(at.min(self.inner.log.len()))
    }

    /// Adds messages to the end of the log without showing them.
    pub fn append_log(&mut self, mut messages: Vec<LogMessage>) {
        self.inner.log.append(&mut messages);
    }

    /// Reads a file and reports a failure as a Pandoc input and output error.
    pub fn read_file(&mut self, path: &str) -> Result<Vec<u8>> {
        self.inner.host.read_file(path).map_err(|error| {
            Error::Io(crate::shared::text_owned(weavon_ast::join_text!(
                path, ": ", error
            )))
        })
    }

    /// Reads a file of at most `max_bytes` bytes, as
    /// [`Host::read_file_limited`] does, and reports a failure as a Pandoc
    /// input and output error.
    pub fn read_file_limited(&mut self, path: &str, max_bytes: usize) -> Result<Vec<u8>> {
        self.inner
            .host
            .read_file_limited(path, max_bytes)
            .map_err(|error| {
                Error::Io(crate::shared::text_owned(weavon_ast::join_text!(
                    path, ": ", error
                )))
            })
    }
}

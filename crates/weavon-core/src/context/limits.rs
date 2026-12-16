use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Limits that protect the program from hostile input.
///
/// Pandoc has no such limits. The defaults are high enough that a normal
/// document does not reach them.
///
/// A reader or a writer can use recursion that is as deep as the document.
/// The default nesting limit is safe on a thread with a 2 MB stack. The
/// `weavon` program runs on a thread with a large stack and raises the limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The largest nesting depth of blocks and inlines that a reader accepts.
    pub max_nesting_depth: usize,
    /// The largest total size, in bytes, of the entries that a reader extracts from one archive.
    pub max_archive_size: u64,
    /// The largest number of entries that a reader accepts in one archive.
    pub max_archive_entries: usize,
    /// The largest size, in bytes, of one fetched resource.
    pub max_resource_size: u64,
    /// The largest total size, in bytes, that resource embedding adds.
    pub max_embedded_size: u64,
    /// The largest number of table cells and columns that a reader makes for
    /// one document without input text for each one. One span attribute can
    /// ask for them; Pandoc has no limit.
    pub max_table_cells: usize,
    /// The largest size, in bytes, of one input that a reader accepts: a
    /// file, standard input, or an archive file before the reader opens it.
    pub max_input_size: u64,
    /// The largest permitted output size in bytes.
    pub max_output_size: u64,
    /// The base budget, in tokens, of all macro expansions of the LaTeX
    /// reader in one document. The reader adds 20 tokens to the budget for
    /// each token of the input, so that the work stays linear in the input.
    /// A document that uses the budget stops with a macro loop error.
    pub max_macro_expansions: usize,
    /// The largest number of Lua VM instructions that one Lua filter,
    /// custom reader or custom writer can run. The Lua runtime limits also
    /// apply. [`usize::MAX`] adds no limit.
    pub max_filter_steps: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_nesting_depth: 128,
            max_archive_size: 4 << 30,
            max_archive_entries: 100_000,
            max_resource_size: 1 << 30,
            max_embedded_size: 4 << 30,
            max_table_cells: 200_000,
            max_input_size: 4 << 30,
            max_output_size: 4 << 30,
            max_macro_expansions: 1_000_000,
            max_filter_steps: usize::MAX,
        }
    }
}

/// The default `max_input` of `weavon mcp`, which [`ConversionLimits::local_server`] takes.
pub const LOCAL_SERVER_INPUT: u64 = 64 << 20;

impl Limits {
    /// Returns strict limits for a server that converts input from the network.
    pub fn restricted() -> Self {
        Limits {
            max_nesting_depth: 64,
            max_archive_size: 256 << 20,
            max_archive_entries: 10_000,
            max_resource_size: 64 << 20,
            max_embedded_size: 256 << 20,
            max_table_cells: 20_000,
            max_input_size: 64 << 20,
            max_output_size: 64 << 20,
            // The same budget as the default, so that the server output in
            // compat mode does not change. A caller can set a lower budget.
            max_macro_expansions: 1_000_000,
            max_filter_steps: 500_000_000,
        }
    }

    /// Returns `true` when no limit is above the same limit of
    /// [`Limits::restricted`].
    pub fn is_restricted(&self) -> bool {
        self.within(&Limits::restricted())
    }

    fn within(&self, other: &Limits) -> bool {
        let Limits {
            max_nesting_depth,
            max_archive_size,
            max_archive_entries,
            max_resource_size,
            max_embedded_size,
            max_table_cells,
            max_input_size,
            max_output_size,
            max_macro_expansions,
            max_filter_steps,
        } = *self;
        max_nesting_depth <= other.max_nesting_depth
            && max_archive_size <= other.max_archive_size
            && max_archive_entries <= other.max_archive_entries
            && max_resource_size <= other.max_resource_size
            && max_embedded_size <= other.max_embedded_size
            && max_table_cells <= other.max_table_cells
            && max_input_size <= other.max_input_size
            && max_output_size <= other.max_output_size
            && max_macro_expansions <= other.max_macro_expansions
            && max_filter_steps <= other.max_filter_steps
    }
}

/// The [`Limits`] of a conversion and the XML memory limit of its readers.
/// A [`Context`](crate::Context) keeps both, and
/// [`Context::set_conversion_limits`](crate::Context::set_conversion_limits)
/// sets both.
///
/// A context that gets only [`Limits`], for example
/// `context.limits = Limits::restricted()`, has the XML memory limit of
/// [`ConversionLimits::new`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConversionLimits {
    /// The limits of [`Context::limits`](crate::Context::limits).
    pub limits: Limits,
    /// The largest memory, in bytes, of the XML trees that the readers make
    /// for one document, summed over all of its parts. A reader charges each
    /// element, attribute and text node at its size in memory.
    pub max_xml_memory: u64,
}

impl Default for ConversionLimits {
    fn default() -> Self {
        ConversionLimits {
            limits: Limits::default(),
            max_xml_memory: 1 << 30,
        }
    }
}

impl ConversionLimits {
    /// Returns `limits` with an XML memory limit that follows them. It is
    /// the limit of [`ConversionLimits::restricted`] when no limit of
    /// `limits` is above the same limit of [`Limits::restricted`], and the
    /// default otherwise.
    pub fn new(limits: Limits) -> Self {
        let preset = if limits.is_restricted() {
            ConversionLimits::restricted()
        } else {
            ConversionLimits::default()
        };
        ConversionLimits { limits, ..preset }
    }

    /// Returns the same limits with the XML memory limit `max_xml_memory`.
    #[must_use]
    pub fn with_max_xml_memory(self, max_xml_memory: u64) -> Self {
        ConversionLimits {
            max_xml_memory,
            ..self
        }
    }

    /// Returns [`Limits::restricted`] and the XML memory limit of a server
    /// that converts input from the network.
    pub fn restricted() -> Self {
        ConversionLimits {
            limits: Limits::restricted(),
            max_xml_memory: 16 << 20,
        }
    }

    /// Returns the limits of a tool server that a program on the same
    /// computer starts for the files of its user (`weavon mcp`).
    ///
    /// The input and resource limits are `max_input`. The output and embedded
    /// limits are 2 times `max_input`, and the archive and XML memory limits
    /// are 4 times `max_input`. All other limits come from [`Limits::restricted`].
    pub fn local_server(max_input: u64) -> Self {
        let max_output = max_input.saturating_mul(2);
        ConversionLimits {
            limits: Limits {
                max_input_size: max_input,
                max_output_size: max_output,
                max_archive_size: max_input.saturating_mul(4),
                max_resource_size: max_input,
                max_embedded_size: max_output,
                ..Limits::restricted()
            },
            max_xml_memory: max_input.saturating_mul(4),
        }
    }
}

/// The bytes of XML trees that the readers of one conversion made. All
/// clones share one count, so that each part of a document uses the same
/// [`ConversionLimits::max_xml_memory`].
#[derive(Debug, Clone, Default)]
pub struct XmlMemory(Arc<AtomicU64>);

impl XmlMemory {
    /// Returns the bytes that all clones added.
    pub fn used(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }

    /// Adds `bytes` to the shared count.
    pub fn add(&self, bytes: u64) {
        self.0.fetch_add(bytes, Ordering::Relaxed);
    }
}

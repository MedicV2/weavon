use std::collections::BTreeSet;
use std::fmt;
use std::num::NonZeroUsize;
use std::str::FromStr;

/// A list of 1-based page numbers and page spans, as in `5,1,3`, `2-4` or
/// `8-`.
///
/// The span `N-` runs to the last page. The order of the list is the order
/// of the pages in the result, so `3,1` puts page 3 before page 1.
///
/// ```
/// use weavon_cos::{PageRange, PageRangeError};
///
/// let range: PageRange = "4,1-2,6-".parse()?;
/// assert_eq!(range.resolve(7)?, vec![3, 0, 1, 5, 6]);
/// assert_eq!(range.resolve(5), Err(PageRangeError::OutOfRange { page: 6, count: 5 }));
/// assert_eq!("2,2".parse::<PageRange>()?.resolve(3), Err(PageRangeError::Duplicate(2)));
/// # Ok::<(), PageRangeError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRange(Vec<Span>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    first: NonZeroUsize,
    last: Option<NonZeroUsize>,
}

/// An error of a [`PageRange`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PageRangeError {
    /// The list has no page.
    Empty,
    /// The text at this byte offset is not a page number, a span or a
    /// comma.
    Syntax(usize),
    /// The list has page 0. Page numbers start at 1.
    Zero,
    /// A span starts after its end, as in `4-2`.
    Reversed {
        /// The first page of the span.
        first: usize,
        /// The last page of the span.
        last: usize,
    },
    /// A page number is above the page count of the document.
    OutOfRange {
        /// The page number.
        page: usize,
        /// The page count of the document.
        count: usize,
    },
    /// The list names a page two times.
    Duplicate(usize),
}

impl fmt::Display for PageRangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PageRangeError::Empty => f.write_str("the page list has no page"),
            PageRangeError::Syntax(at) => {
                write!(f, "the page list has no page number at byte {at}")
            }
            PageRangeError::Zero => f.write_str("the page list has page 0, and pages start at 1"),
            PageRangeError::Reversed { first, last } => {
                write!(f, "the span {first}-{last} starts after its end")
            }
            PageRangeError::OutOfRange { page, count } => {
                write!(f, "page {page} is above the page count {count}")
            }
            PageRangeError::Duplicate(page) => write!(f, "the page list has page {page} two times"),
        }
    }
}

impl std::error::Error for PageRangeError {}

impl FromStr for PageRange {
    type Err = PageRangeError;

    /// Parses a comma-separated list of page numbers (`3`), spans (`2-4`)
    /// and open spans (`8-`). Spaces around each item are allowed.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.trim().is_empty() {
            return Err(PageRangeError::Empty);
        }
        let mut spans = Vec::new();
        let mut at = 0;
        for item in text.split(',') {
            spans.push(parse_span(item, at)?);
            at += item.len() + 1;
        }
        Ok(PageRange(spans))
    }
}

fn parse_span(item: &str, at: usize) -> Result<Span, PageRangeError> {
    let start = at + (item.len() - item.trim_start().len());
    let (first, last) = match item.split_once('-') {
        None => (item, None),
        Some((first, last)) => (first, Some(last)),
    };
    let first = page_number(first, start)?;
    let last = match last {
        None => Some(first),
        Some(last) if last.trim().is_empty() => None,
        Some(last) => Some(page_number(
            last,
            at + item.find('-').map_or(0, |dash| dash + 1),
        )?),
    };
    if let Some(last) = last
        && last < first
    {
        return Err(PageRangeError::Reversed {
            first: first.get(),
            last: last.get(),
        });
    }
    Ok(Span { first, last })
}

fn page_number(text: &str, at: usize) -> Result<NonZeroUsize, PageRangeError> {
    let digits = text.trim();
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(PageRangeError::Syntax(at));
    }
    let number: usize = digits.parse().map_err(|_| PageRangeError::Syntax(at))?;
    NonZeroUsize::new(number).ok_or(PageRangeError::Zero)
}

impl PageRange {
    /// Returns the list of all pages, `1-`.
    pub fn all() -> Self {
        PageRange(vec![Span {
            first: NonZeroUsize::MIN,
            last: None,
        }])
    }

    /// Returns the 0-based page indexes of the list, in its order, for a
    /// document of `count` pages.
    ///
    /// # Errors
    ///
    /// [`PageRangeError::OutOfRange`] when a page is above `count`,
    /// [`PageRangeError::Duplicate`] when the list names a page two times,
    /// and [`PageRangeError::Empty`] when `count` is 0.
    pub fn resolve(&self, count: usize) -> Result<Vec<usize>, PageRangeError> {
        if count == 0 {
            return Err(PageRangeError::Empty);
        }
        let mut seen = BTreeSet::new();
        let mut indexes = Vec::new();
        for span in &self.0 {
            let last = span.last.map_or(count, NonZeroUsize::get);
            if last > count || span.first.get() > count {
                let page = span.first.get().max(last);
                return Err(PageRangeError::OutOfRange { page, count });
            }
            for page in span.first.get()..=last {
                let index = page - 1;
                if !seen.insert(index) {
                    return Err(PageRangeError::Duplicate(page));
                }
                indexes.push(index);
            }
        }
        Ok(indexes)
    }

    pub(crate) fn select<'p, T>(
        &self,
        items: &'p [T],
    ) -> Result<Vec<(usize, &'p T)>, PageRangeError> {
        let indexes = self.resolve(items.len())?;
        Ok(indexes
            .into_iter()
            .filter_map(|index| Some((index + 1, items.get(index)?)))
            .collect())
    }
}

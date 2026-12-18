//! Cold inline rules (native embeds, tags, CriticMarkup) + re-exports from
//! `weavon-markdown-core`.

pub(crate) mod cold;
mod native;

pub(crate) use cold::{join_abbreviations, parse_attributes, strip_comments};
pub(crate) use weavon_markdown_core::inline::*;

use std::ops::{Deref, DerefMut};
use std::rc::Rc;
use weavon_ast::Inline;

/// Mutable wrapper around `weavon_markdown_core::inline::Inl` for cold methods
/// in `weavon-markdown`.
pub(crate) struct ColdInl<'p, 'a, 's>(pub(crate) &'p mut Inl<'a, 's>);

impl<'a, 's> Deref for ColdInl<'_, 'a, 's> {
    type Target = Inl<'a, 's>;
    #[inline(always)]
    fn deref(&self) -> &Inl<'a, 's> {
        self.0
    }
}

impl<'a, 's> DerefMut for ColdInl<'_, 'a, 's> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut Inl<'a, 's> {
        self.0
    }
}

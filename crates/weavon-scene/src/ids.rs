//! Typed ids of the arenas of a scene.

use std::sync::atomic::{AtomicU32, Ordering};
use weavon_ast::slicing::SliceExt as _;

static NEXT_TAG: AtomicU32 = AtomicU32::new(1);

pub(crate) fn next_tag() -> u32 {
    NEXT_TAG.fetch_add(1, Ordering::Relaxed)
}

macro_rules! id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        ///
        /// Only [`crate::SceneBuilder`] makes this id.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name {
            pub(crate) tag: u32,
            pub(crate) ix: u32,
        }

        impl $name {
            pub(crate) fn index(self) -> usize {
                self.ix as usize
            }
        }
    };
}

id!(
    /// A section of the source.
    SectionId
);
id!(
    /// A story: the body, a header, a footer, a text box, a table cell, a
    /// note or a comment.
    StoryId
);
id!(
    /// A paragraph.
    ParaId
);
id!(
    /// A table of a story.
    TableId
);
id!(
    /// A drawing: a picture, a text box, a shape or a group.
    DrawingId
);
id!(
    /// A footnote or an endnote.
    NoteId
);
id!(
    /// A comment (`w:comment`).
    CommentId
);
id!(
    /// A tracked change.
    RevisionId
);
id!(
    /// A named style.
    StyleId
);
id!(
    /// A font face.
    FontId
);
id!(
    /// A resolved run format.
    RunFormatId
);
id!(
    /// A resolved paragraph format.
    ParaFormatId
);
id!(
    /// A list instance (`w:num`).
    ListId
);
id!(
    /// A list definition (`w:abstractNum`).
    ListDefId
);

/// A node of the key mirror: the preorder index of a block or a meta value
/// of the reader document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeIx(pub(crate) u32);

impl NodeIx {
    /// The preorder index.
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// The key of a block. Equal keys mean equal blocks. The key is opaque, so
/// its hash and its width can change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockKey(pub(crate) u64);

/// A list with at least one item.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NonEmpty<T>(Vec<T>);

impl<T> NonEmpty<T> {
    /// `None` when `items` is empty.
    pub fn new(items: Vec<T>) -> Option<Self> {
        (!items.is_empty()).then_some(Self(items))
    }

    /// A list of one item.
    pub fn one(item: T) -> Self {
        Self(vec![item])
    }

    /// The items.
    pub fn get(&self) -> &[T] {
        &self.0
    }

    /// The first item.
    pub fn first(&self) -> &T {
        self.0.at(0)
    }

    /// The last item.
    pub fn last(&self) -> &T {
        &self.0[self.0.len() - 1]
    }
}

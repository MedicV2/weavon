//! The tagged structure of the embedded engine (PDF/UA).
//!
//! The layout opens a structure element for each block, for example `/P`
//! for a paragraph. Each piece of page content goes into a marked-content
//! sequence: `/Tag <</MCID n>> BDC ... EMC` for document content, and
//! `/Artifact BMC ... EMC` for decoration such as rules, fills and page
//! numbers. The sequences never nest, so each `BDC` and `BMC` has exactly
//! one `EMC`, also across page breaks.

use std::fmt::Write as _;

use weavon_ast::SortCold as _;

use super::pdf::Num;

/// A child of a structure element.
#[derive(Clone, Copy, Debug)]
enum Kid {
    Elem(usize),
    /// A marked-content sequence on a page.
    Mcid {
        page: usize,
        mcid: usize,
    },
    /// A link annotation, by its index in the annotation list.
    Annot(usize),
}

/// One structure element.
#[derive(Debug)]
struct Elem {
    tag: &'static str,
    parent: usize,
    kids: Vec<Kid>,
    alt: Option<String>,
    /// Extra attribute entries, for example `/O /Table /Scope /Column`.
    attributes: Option<String>,
}

/// The kind of the open marked-content sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Open {
    Tagged(usize),
    Artifact,
}

/// What a piece of content belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mark {
    /// The innermost open element.
    Content,
    /// A given element, for example a list label or a link.
    Elem(usize),
    /// Decoration that is not document content.
    Artifact,
}

/// The structure tree while the layout runs.
#[derive(Debug)]
pub(super) struct Tagger {
    elems: Vec<Elem>,
    stack: Vec<usize>,
    open: Option<Open>,
    /// While above zero, all content is artifact content, for example a
    /// table header that repeats on a new page.
    artifact_depth: usize,
    /// For each page, the element of each marked-content identifier.
    parents: Vec<Vec<usize>>,
    /// The horizontal offset of the content, for a second column. Each
    /// marked-content sequence applies it inside itself (`q ... cm`), so
    /// the graphics state stays balanced within the sequence.
    offset: f64,
    /// `true` while the open sequence has the offset applied.
    shifted: bool,
}

/// The identifier of the document element.
pub(super) const DOCUMENT: usize = 0;

impl Default for Tagger {
    fn default() -> Self {
        Tagger {
            elems: vec![Elem {
                tag: "Document",
                parent: DOCUMENT,
                kids: Vec::new(),
                alt: None,
                attributes: None,
            }],
            stack: vec![DOCUMENT],
            open: None,
            artifact_depth: 0,
            parents: Vec::new(),
            offset: 0.0,
            shifted: false,
        }
    }
}

impl Tagger {
    /// Returns the innermost open element.
    pub(super) fn top(&self) -> usize {
        self.stack.last().copied().unwrap_or(DOCUMENT)
    }

    /// Makes a child element of `parent` and returns its identifier. The
    /// element does not open.
    pub(super) fn create(&mut self, tag: &'static str, parent: usize) -> usize {
        let id = self.elems.len();
        self.elems.push(Elem {
            tag,
            parent,
            kids: Vec::new(),
            alt: None,
            attributes: None,
        });
        if let Some(p) = self.elems.get_mut(parent) {
            p.kids.push(Kid::Elem(id));
        }
        id
    }

    /// Makes a child element of the innermost open element and opens it.
    pub(super) fn begin(&mut self, tag: &'static str) -> usize {
        let id = self.create(tag, self.top());
        self.stack.push(id);
        id
    }

    /// Returns the element that takes a `/Note` for a call in the innermost
    /// open element. The note follows that element in its parent, and a
    /// table, a list or a link passes the note up to its own parent.
    pub(super) fn note_parent(&self) -> usize {
        let mut id = self
            .elems
            .get(self.top())
            .map_or(DOCUMENT, |elem| elem.parent);
        while let Some(elem) = self.elems.get(id)
            && id != DOCUMENT
            && weavon_ast::is_name!(
                elem.tag,
                "Table" | "THead" | "TBody" | "TFoot" | "TR" | "L" | "LI" | "Link" | "TOC" | "TOCI"
            )
        {
            id = elem.parent;
        }
        id
    }

    /// Opens an element again, for example a table cell after a page break.
    pub(super) fn push(&mut self, id: usize) {
        self.stack.push(id);
    }

    /// Closes the innermost element. The document element stays open.
    pub(super) fn end(&mut self) {
        if self.stack.len() > 1 {
            self.stack.pop();
        }
    }

    pub(super) fn set_alt(&mut self, id: usize, alt: &str) {
        if let Some(elem) = self.elems.get_mut(id) {
            elem.alt = Some(alt.to_owned());
        }
    }

    pub(super) fn set_attributes(&mut self, id: usize, attributes: String) {
        if let Some(elem) = self.elems.get_mut(id) {
            elem.attributes = Some(attributes);
        }
    }

    /// Records the PDF/UA standard Layout `/WritingMode` (`/RlTb` or `/LrTb`) on
    /// `id` when no custom structure attributes have been set yet.
    pub(super) fn set_writing_mode(&mut self, id: usize, rtl: bool) {
        if let Some(elem) = self.elems.get_mut(id)
            && elem.attributes.is_none()
        {
            elem.attributes = Some(
                if rtl {
                    "/O /Layout /WritingMode /RlTb"
                } else {
                    "/O /Layout /WritingMode /LrTb"
                }
                .to_owned(),
            );
        }
    }

    /// Makes the content that follows artifact content until the matching
    /// [`Tagger::end_artifact`].
    pub(super) fn begin_artifact(&mut self) {
        self.artifact_depth += 1;
    }

    /// Returns `true` while all content is artifact content.
    pub(super) fn is_artifact(&self) -> bool {
        self.artifact_depth > 0
    }

    pub(super) fn end_artifact(&mut self) {
        self.artifact_depth = self.artifact_depth.saturating_sub(1);
    }

    /// Makes sure that the content stream `out` of page `page` has the
    /// right marked-content sequence open for the next content.
    pub(super) fn mark(&mut self, out: &mut String, page: usize, mark: Mark) {
        let want = match mark {
            _ if self.artifact_depth > 0 => Open::Artifact,
            Mark::Artifact => Open::Artifact,
            Mark::Content => Open::Tagged(self.top()),
            Mark::Elem(id) => Open::Tagged(id),
        };
        if self.open == Some(want) {
            return;
        }
        self.close(out);
        match want {
            Open::Artifact => out.push_str("/Artifact BMC\n"),
            Open::Tagged(id) => {
                if self.parents.len() <= page {
                    self.parents.resize_with(page + 1, Vec::new);
                }
                if let (Some(p), Some(elem)) = (self.parents.get_mut(page), self.elems.get_mut(id))
                {
                    let mcid = p.len();
                    p.push(id);
                    elem.kids.push(Kid::Mcid { page, mcid });
                    let _ = writeln!(out, "/{} <</MCID {mcid}>> BDC", elem.tag);
                }
            }
        }
        if self.offset != 0.0 {
            let _ = writeln!(out, "q 1 0 0 1 {} 0 cm", Num(self.offset));
            self.shifted = true;
        }
        self.open = Some(want);
    }

    /// Closes the open marked-content sequence, for example at the end of
    /// a page.
    pub(super) fn close(&mut self, out: &mut String) {
        if self.open.take().is_some() {
            if self.shifted {
                out.push_str("Q\n");
                self.shifted = false;
            }
            out.push_str("EMC\n");
        }
    }

    /// Closes the open sequence and sets the horizontal offset of the
    /// content that follows.
    pub(super) fn set_offset(&mut self, out: &mut String, offset: f64) {
        self.close(out);
        self.offset = offset;
    }

    /// Changes the structure type of an element, for example a `/Link`
    /// element whose target is not in the document.
    pub(super) fn retag(&mut self, id: usize, tag: &'static str) {
        if let Some(elem) = self.elems.get_mut(id) {
            elem.tag = tag;
        }
    }

    /// Adds a link annotation to an element.
    pub(super) fn add_annot(&mut self, id: usize, annot: usize) {
        if let Some(elem) = self.elems.get_mut(id) {
            elem.kids.push(Kid::Annot(annot));
        }
    }

    /// Returns the finished tree.
    pub(super) fn finish(self, pages: usize) -> StructTree {
        let mut parents = self.parents;
        parents.resize_with(pages, Vec::new);
        StructTree {
            elems: self.elems,
            parents,
        }
    }
}

/// The finished structure tree.
#[derive(Debug)]
pub(super) struct StructTree {
    elems: Vec<Elem>,
    parents: Vec<Vec<usize>>,
}

/// A link annotation in the PDF file.
pub(super) struct AnnotRef {
    /// The object number.
    pub(super) obj: u32,
    pub(super) page: usize,
    /// The key of the annotation in the parent tree.
    pub(super) key: usize,
}

/// The PDF objects of a structure tree.
pub(super) struct TreeObjects {
    /// The object number of the structure tree root.
    pub(super) root: u32,
    pub(super) objects: Vec<(u32, String)>,
}

impl StructTree {
    /// Returns the PDF objects of the tree. `alloc` gives new object
    /// numbers, `page_ids` has the object number of each page, and
    /// `annots` has an entry for each annotation of the layout. Elements
    /// without content do not go into the file.
    pub(super) fn objects(
        &self,
        alloc: &mut dyn FnMut() -> u32,
        page_ids: &[u32],
        annots: &[Option<AnnotRef>],
        text_string: &dyn Fn(&str) -> String,
    ) -> TreeObjects {
        let count = self.elems.len();
        let mut owners: Vec<Option<usize>> = vec![None; annots.len()];
        for (id, elem) in self.elems.iter().enumerate() {
            for kid in &elem.kids {
                if let Kid::Annot(index) = kid
                    && let Some(owner) = owners.get_mut(*index)
                {
                    *owner = Some(id);
                }
            }
        }
        // Children come after their parents, so one reverse pass marks each
        // element that has content.
        let mut kept = vec![false; count];
        if let Some(doc) = kept.get_mut(DOCUMENT) {
            *doc = true;
        }
        for id in (1..count).rev() {
            let Some(elem) = self.elems.get(id) else {
                continue;
            };
            let content = elem.kids.iter().any(|kid| match kid {
                Kid::Elem(child) => kept.get(*child).copied().unwrap_or(false),
                Kid::Mcid { .. } => true,
                Kid::Annot(index) => annots.get(*index).is_some_and(Option::is_some),
            });
            if content && let Some(slot) = kept.get_mut(id) {
                *slot = true;
            }
        }
        let root = alloc();
        let parent_tree = alloc();
        let mut ids = vec![0u32; count];
        for (&is_kept, slot) in kept.iter().zip(&mut ids) {
            if is_kept {
                *slot = alloc();
            }
        }
        let id_at = |slice: &[u32], i: usize| slice.get(i).copied().unwrap_or(0);

        let mut objects = Vec::new();
        let mut note_ids = Vec::new();
        for (id, ((elem, &is_kept), &elem_id)) in self.elems.iter().zip(&kept).zip(&ids).enumerate()
        {
            if !is_kept {
                continue;
            }
            let first_page = elem.kids.iter().find_map(|kid| match kid {
                Kid::Mcid { page, .. } => Some(*page),
                _ => None,
            });
            let parent = if id == DOCUMENT {
                root
            } else {
                id_at(&ids, elem.parent)
            };
            let mut body = format!("<< /Type /StructElem /S /{} /P {parent} 0 R", elem.tag);
            if elem.tag == "Note" {
                let note_id = weavon_ast::join_text!("note-", note_ids.len() + 1);
                let _ = write!(body, " /ID ({note_id})");
                note_ids.push((note_id, elem_id));
            }
            if let Some(page) = first_page {
                let _ = write!(body, " /Pg {} 0 R", id_at(page_ids, page));
            }
            let mut kids = Vec::new();
            for kid in &elem.kids {
                match *kid {
                    Kid::Elem(child) if kept.get(child).copied().unwrap_or(false) => {
                        kids.push(weavon_ast::join_text!(id_at(&ids, child), " 0 R"));
                    }
                    Kid::Elem(_) => {}
                    Kid::Mcid { page, mcid } if Some(page) == first_page => {
                        kids.push(mcid.to_string());
                    }
                    Kid::Mcid { page, mcid } => kids.push(format!(
                        "<< /Type /MCR /Pg {} 0 R /MCID {mcid} >>",
                        id_at(page_ids, page)
                    )),
                    Kid::Annot(index) => {
                        if let Some(Some(annot)) = annots.get(index) {
                            kids.push(weavon_ast::join_text!(
                                "<< /Type /OBJR /Pg ",
                                id_at(page_ids, annot.page),
                                " 0 R /Obj ",
                                annot.obj,
                                " 0 R >>"
                            ));
                        }
                    }
                }
            }
            let _ = write!(body, " /K [{}]", kids.join(" "));
            if let Some(alt) = &elem.alt {
                let _ = write!(body, " /Alt {}", text_string(alt));
            }
            if let Some(attributes) = &elem.attributes {
                let _ = write!(body, " /A << {attributes} >>");
            }
            body.push_str(" >>");
            objects.push((elem_id, body));
        }

        let mut nums = String::new();
        for (page, mcids) in self.parents.iter().enumerate() {
            let refs: Vec<String> = mcids
                .iter()
                .map(|id| weavon_ast::join_text!(id_at(&ids, *id), " 0 R"))
                .collect();
            let _ = write!(nums, " {page} [{}]", refs.join(" "));
        }
        let mut next_key = self.parents.len();
        for (annot, owner) in annots.iter().zip(&owners) {
            if let (Some(annot), Some(owner)) = (annot, owner) {
                let _ = write!(nums, " {} {} 0 R", annot.key, id_at(&ids, *owner));
                next_key = next_key.max(annot.key + 1);
            }
        }
        objects.push((
            parent_tree,
            weavon_ast::join_text!("<< /Nums [", nums, " ] >>"),
        ));
        note_ids.sort_cold();
        let id_tree = if note_ids.is_empty() {
            String::new()
        } else {
            let names: Vec<String> = note_ids
                .iter()
                .map(|(note_id, elem_id)| {
                    weavon_ast::join_text!("(", note_id, ") ", elem_id, " 0 R")
                })
                .collect();
            weavon_ast::join_text!(" /IDTree << /Names [", names.join(" "), "] >>")
        };
        objects.push((
            root,
            format!(
                "<< /Type /StructTreeRoot /K {} 0 R /ParentTree {parent_tree} 0 R /ParentTreeNextKey {next_key}{id_tree} >>",
                id_at(&ids, DOCUMENT)
            ),
        ));
        TreeObjects { root, objects }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balances_marked_content_and_prunes_empty_elements() {
        let mut tagger = Tagger::default();
        let mut out = String::new();
        let para = tagger.begin("P");
        tagger.mark(&mut out, 0, Mark::Content);
        tagger.mark(&mut out, 0, Mark::Content);
        tagger.mark(&mut out, 0, Mark::Artifact);
        tagger.mark(&mut out, 0, Mark::Elem(para));
        tagger.end();
        tagger.begin("Div");
        tagger.end();
        tagger.close(&mut out);
        assert_eq!(
            out,
            "/P <</MCID 0>> BDC\nEMC\n/Artifact BMC\nEMC\n/P <</MCID 1>> BDC\nEMC\n"
        );
        let tree = tagger.finish(1);
        let mut next = 10;
        let mut alloc = || {
            next += 1;
            next
        };
        let objects = tree.objects(&mut alloc, &[5], &[], &|text| format!("({text})"));
        let bodies: Vec<&str> = objects
            .objects
            .iter()
            .map(|(_, body)| body.as_str())
            .collect();
        assert!(
            bodies
                .iter()
                .any(|body| body.contains("/S /P ") && body.contains("/K [0 1]"))
        );
        assert!(!bodies.iter().any(|body| body.contains("/S /Div")));
        assert!(bodies.iter().any(|body| body.contains("/Nums [ 0 [")));
    }

    fn tree_bodies(tagger: Tagger) -> Vec<(u32, String)> {
        let mut next = 10;
        let mut alloc = || {
            next += 1;
            next
        };
        tagger
            .finish(1)
            .objects(&mut alloc, &[5], &[], &|text| format!("({text})"))
            .objects
    }

    #[test]
    fn gives_each_note_an_id_in_a_sorted_id_tree() {
        let mut tagger = Tagger::default();
        let mut out = String::new();
        for _ in 0..11 {
            tagger.begin("Note");
            tagger.mark(&mut out, 0, Mark::Content);
            tagger.end();
        }
        tagger.close(&mut out);
        let bodies = tree_bodies(tagger);
        let note = |n: usize| {
            bodies
                .iter()
                .find(|(_, body)| body.contains(&format!("/ID (note-{n})")))
                .map(|(id, _)| *id)
                .unwrap()
        };
        let root = &bodies.last().unwrap().1;
        let names: Vec<String> = ["1", "10", "11", "2", "3", "4", "5", "6", "7", "8", "9"]
            .iter()
            .map(|n| format!("(note-{n}) {} 0 R", note(n.parse().unwrap())))
            .collect();
        assert!(
            root.contains(&format!("/IDTree << /Names [{}] >>", names.join(" "))),
            "{root}"
        );
    }

    #[test]
    fn a_note_follows_its_block_outside_table_and_list_structure() {
        let mut tagger = Tagger::default();
        let div = tagger.begin("Div");
        tagger.begin("P");
        assert_eq!(tagger.note_parent(), div);
        tagger.end();
        tagger.begin("Table");
        let row = tagger.create("TR", tagger.top());
        tagger.push(row);
        tagger.begin("TD");
        assert_eq!(tagger.note_parent(), div);
        tagger.end();
        tagger.end();
        tagger.end();
        tagger.begin("L");
        tagger.begin("LI");
        let body = tagger.begin("LBody");
        tagger.begin("P");
        assert_eq!(tagger.note_parent(), body);
    }

    #[test]
    fn a_tree_without_notes_has_no_ids() {
        let mut tagger = Tagger::default();
        let mut out = String::new();
        tagger.begin("P");
        tagger.mark(&mut out, 0, Mark::Content);
        tagger.end();
        tagger.close(&mut out);
        for (_, body) in tree_bodies(tagger) {
            assert!(!body.contains("/ID") && !body.contains("/IDTree"), "{body}");
        }
    }
}

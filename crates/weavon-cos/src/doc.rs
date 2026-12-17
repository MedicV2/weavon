use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use weavon_core::byte_source::ByteSource;

use crate::cursor::Cursor;
use crate::error::{CosError, Result, skip_damage};
use crate::limits::{CosLimits, Limit};
use crate::object::{Dict, Indirect, ObjRef, Object, PdfString, StreamRef};
use crate::objstm::{ObjStm, ObjStmCache};
use crate::parser::{Parsed, parse_indirect};
use crate::repair;
use crate::stream;
use crate::xref::{self, Chain, Revision, Version, XrefEntry, XrefKind};

/// A PDF file that reads its objects from a [`ByteSource`] when a caller
/// asks for them.
///
/// [`CosDoc::open`] reads the header, the trailers and the
/// cross-reference sections. Each object read takes one small window of
/// the source, so the memory does not grow with the size of the file. The
/// document keeps the last decoded object streams in a cache of a few
/// megabytes.
pub struct CosDoc<'s> {
    source: &'s dyn ByteSource,
    limits: CosLimits,
    version: Version,
    revisions: Vec<Revision>,
    index: HashMap<u32, XrefEntry>,
    cache: Mutex<ObjStmCache>,
}

impl std::fmt::Debug for CosDoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CosDoc")
            .field("version", &self.version)
            .field("revisions", &self.revisions)
            .field("objects", &self.index.len())
            .finish_non_exhaustive()
    }
}

impl<'s> CosDoc<'s> {
    /// Reads the header and the cross-reference chain of the PDF file in
    /// `source`.
    ///
    /// When the cross-reference data is damaged, or the trailer names no
    /// catalog that the index finds, a repair scan reads the whole file
    /// for `N G obj` and `trailer` keywords. [`CosLimits::max_repair_len`]
    /// limits it.
    ///
    /// # Errors
    ///
    /// [`CosError::Encrypted`] for an encrypted file,
    /// [`CosError::Malformed`] for a file that is not a PDF file or that
    /// the repair scan cannot read, [`CosError::Limit`] when the file
    /// passes a limit, and the errors of the source.
    pub fn open(source: &'s dyn ByteSource, limits: CosLimits) -> Result<Self> {
        limits.check()?;
        let version = xref::find_header(source)?;
        let repairable = source.len() <= limits.max_repair_len;
        let chain = match xref::read_chain(source, &limits) {
            Ok(chain) => chain,
            Err(CosError::Malformed { .. }) if repairable => {
                return Self::repaired(source, limits, version);
            }
            Err(error) => return Err(error),
        };
        let doc = Self::with_chain(source, limits, version, chain);
        doc.refuse_encrypted()?;
        match doc.catalog() {
            Ok(_) => Ok(doc),
            Err(CosError::Malformed { .. }) if repairable => {
                Self::repaired(source, doc.limits, version)
            }
            Err(error) => Err(error),
        }
    }

    fn with_chain(
        source: &'s dyn ByteSource,
        limits: CosLimits,
        version: Version,
        chain: Chain,
    ) -> Self {
        CosDoc {
            source,
            limits,
            version,
            revisions: chain.revisions,
            index: chain.index,
            cache: Mutex::new(ObjStmCache::default()),
        }
    }

    fn repaired(source: &'s dyn ByteSource, limits: CosLimits, version: Version) -> Result<Self> {
        let scan = repair::scan(source, &limits)?;
        let revisions = vec![Revision {
            xref: XrefKind::Repaired,
            trailer: Dict::new(),
        }];
        let mut doc = Self::with_chain(
            source,
            limits,
            version,
            Chain {
                revisions,
                index: scan.index,
            },
        );
        let mut findings = repair::inspect(&doc)?;
        doc.index.extend(std::mem::take(&mut findings.compressed));
        let size = doc.index.keys().max().map_or(0, |&num| i64::from(num) + 1);
        doc.revisions[0].trailer = repair::trailer(scan.trailer, findings, size)?;
        doc.refuse_encrypted()?;
        doc.catalog()?;
        Ok(doc)
    }

    fn refuse_encrypted(&self) -> Result<()> {
        if self.revisions.iter().any(|rev| encrypts(&rev.trailer)) {
            return Err(CosError::Encrypted);
        }
        Ok(())
    }

    pub(crate) fn catalog(&self) -> Result<Dict> {
        match self.root().map(|root| self.get_object(root)).transpose()? {
            Some(Indirect::Object(Object::Dict(catalog))) => Ok(catalog),
            _ => Err(CosError::malformed(
                0,
                "the trailer names no catalog dictionary",
            )),
        }
    }

    /// Returns the version of the file header.
    pub fn version(&self) -> Version {
        self.version
    }

    /// Returns the revisions of the file, the newest first.
    pub fn revisions(&self) -> &[Revision] {
        &self.revisions
    }

    /// Returns the trailer of the newest revision.
    pub fn trailer(&self) -> &Dict {
        &self.revisions[0].trailer
    }

    /// Returns the `/Root` reference of the newest trailer, which names the
    /// catalog.
    pub fn root(&self) -> Option<ObjRef> {
        self.trailer().get_ref(b"Root")
    }

    /// Returns the `/Info` reference of the newest trailer.
    pub fn info(&self) -> Option<ObjRef> {
        self.trailer().get_ref(b"Info")
    }

    /// Returns the two strings of the `/ID` array of the newest trailer.
    pub fn id(&self) -> Option<(&PdfString, &PdfString)> {
        match self.trailer().get(b"ID")?.as_array()? {
            [Object::String(first), Object::String(second)] => Some((first, second)),
            _ => None,
        }
    }

    /// Returns one more than the highest object number of the file.
    pub fn size(&self) -> u32 {
        let declared = self
            .trailer()
            .get_int(b"Size")
            .and_then(|size| u32::try_from(size).ok());
        let highest = self
            .index
            .keys()
            .max()
            .map_or(0, |&num| num.saturating_add(1));
        declared.unwrap_or(0).max(highest)
    }

    /// Returns the entry of the newest revision for object `num`.
    pub fn xref_entry(&self, num: u32) -> Option<XrefEntry> {
        self.index.get(&num).copied()
    }

    pub(crate) fn index(&self) -> &HashMap<u32, XrefEntry> {
        &self.index
    }

    pub(crate) fn source(&self) -> &'s dyn ByteSource {
        self.source
    }

    pub(crate) fn limits(&self) -> &CosLimits {
        &self.limits
    }

    /// Returns the indirect object `r`. An object that the index does not
    /// hold, or holds with another generation, is null (ISO 32000-1,
    /// 7.3.10).
    ///
    /// # Errors
    ///
    /// [`CosError::Malformed`] when the bytes at the offset of the object
    /// are not that object, [`CosError::Cycle`] when the `/Length` of a
    /// stream refers back to the stream, and the errors of the source.
    pub fn get_object(&self, r: ObjRef) -> Result<Indirect> {
        self.load(r, &mut Vec::new())
    }

    /// Follows `object` to an object that is not a reference. An object
    /// that is not a reference is its own value.
    ///
    /// # Errors
    ///
    /// [`CosError::Cycle`] when the references come back to one of them,
    /// [`CosError::Limit`] after [`CosLimits::max_ref_depth`] references,
    /// and the errors of [`CosDoc::get_object`].
    pub fn resolve(&self, object: &Object) -> Result<Indirect> {
        Ok(self.resolve_with_holder(object)?.1)
    }

    pub(crate) fn resolve_with_holder(
        &self,
        object: &Object,
    ) -> Result<(Option<ObjRef>, Indirect)> {
        self.resolve_in(object, &mut Vec::new())
    }

    fn resolve_in(
        &self,
        object: &Object,
        stack: &mut Vec<ObjRef>,
    ) -> Result<(Option<ObjRef>, Indirect)> {
        let Object::Ref(mut current) = *object else {
            return Ok((None, Indirect::Object(object.clone())));
        };
        let mut seen = Vec::new();
        loop {
            if seen.contains(&current) {
                return Err(CosError::Cycle(current));
            }
            if seen.len() == self.limits.max_ref_depth {
                return Err(CosError::Limit(Limit::RefDepth));
            }
            seen.push(current);
            match self.load(current, stack)? {
                Indirect::Object(Object::Ref(next)) => current = next,
                found => return Ok((Some(current), found)),
            }
        }
    }

    /// Reads the data of `stream` and decodes it with its filters.
    ///
    /// # Errors
    ///
    /// [`CosError::UnsupportedFilter`] for a filter other than
    /// `FlateDecode`, `ASCIIHexDecode`, `ASCII85Decode` and
    /// `RunLengthDecode`, [`CosError::Limit`] when the decoded data passes
    /// [`CosLimits::max_decoded_len`], and [`CosError::Malformed`] for
    /// data that the filter cannot decode.
    pub fn decode_stream(&self, stream: &StreamRef) -> Result<Vec<u8>> {
        self.decode_in(stream, &mut Vec::new())
    }

    fn decode_in(&self, stream: &StreamRef, stack: &mut Vec<ObjRef>) -> Result<Vec<u8>> {
        let mut resolve = |object: &Object| match self.resolve_in(object, stack)?.1 {
            Indirect::Object(object) => Ok(object),
            Indirect::Stream(_) => Err(CosError::malformed(
                stream.data_offset,
                "a filter value is a stream",
            )),
        };
        let chain = stream::filter_chain(&stream.dict, stream.data_offset, &mut resolve)?;
        stream::decode_data(
            self.source,
            stream.data_offset,
            stream.data_len,
            &chain,
            &self.limits,
        )
    }

    /// Tells whether the index holds `r` at `offset`. A reference in an
    /// object of an earlier revision can name an object that a later
    /// revision replaced (ISO 32000-1, 7.5.6).
    pub(crate) fn is_current(&self, r: ObjRef, offset: u64) -> bool {
        self.index.get(&r.num)
            == Some(&XrefEntry::InUse {
                offset,
                generation: r.generation,
            })
    }

    fn load(&self, r: ObjRef, stack: &mut Vec<ObjRef>) -> Result<Indirect> {
        self.limits.check()?;
        if stack.contains(&r) {
            return Err(CosError::Cycle(r));
        }
        if stack.len() == self.limits.max_ref_depth {
            return Err(CosError::Limit(Limit::RefDepth));
        }
        stack.push(r);
        let found = match self.index.get(&r.num) {
            Some(&XrefEntry::InUse { offset, generation }) if generation == r.generation => {
                self.load_at(r, offset, stack)
            }
            Some(&XrefEntry::Compressed { stream, index }) if r.generation == 0 => self
                .object_stream(stream, stack)
                .and_then(|objstm| objstm.get(r.num, index, &self.limits))
                .map(Indirect::Object),
            _ => Ok(Indirect::Object(Object::Null)),
        };
        stack.pop();
        found
    }

    fn load_at(&self, r: ObjRef, offset: u64, stack: &mut Vec<ObjRef>) -> Result<Indirect> {
        let (found, object) = self.read_at(offset, stack)?;
        if found != r {
            return Err(CosError::malformed(
                offset,
                "the object at the offset of an entry has another number",
            ));
        }
        Ok(object)
    }

    pub(crate) fn object_at(&self, offset: u64) -> Result<(ObjRef, Indirect)> {
        self.limits.check()?;
        self.read_at(offset, &mut Vec::new())
    }

    fn read_at(&self, offset: u64, stack: &mut Vec<ObjRef>) -> Result<(ObjRef, Indirect)> {
        let mut cur = Cursor::new(self.source, offset, &self.limits);
        let (found, parsed) = parse_indirect(&mut cur)?;
        let (dict, data_offset) = match parsed {
            Parsed::Object(object) => return Ok((found, Indirect::Object(object))),
            Parsed::Stream { dict, data_offset } => (dict, data_offset),
        };
        let declared = match dict.get(b"Length") {
            Some(Object::Int(len)) => Some(*len),
            Some(Object::Ref(len)) if self.is_current(found, offset) => {
                self.load(*len, stack)?.as_object().and_then(Object::as_int)
            }
            _ => None,
        };
        let data_len = stream::extent(self.source, data_offset, declared, &self.limits)?;
        let stream = StreamRef {
            dict,
            data_offset,
            data_len,
        };
        Ok((found, Indirect::Stream(stream)))
    }

    pub(crate) fn object_stream(&self, num: u32, stack: &mut Vec<ObjRef>) -> Result<Arc<ObjStm>> {
        if let Some(objstm) = self
            .cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(num)
        {
            return Ok(objstm);
        }
        let Indirect::Stream(stream) = self.load(ObjRef::new(num, 0), stack)? else {
            return Err(CosError::malformed(
                0,
                "a compressed object names an object stream that is not a stream",
            ));
        };
        let data = self.decode_in(&stream, stack)?;
        let objstm = Arc::new(ObjStm::parse(
            data,
            &stream.dict,
            stream.data_offset,
            &self.limits,
        )?);
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .put(num, Arc::clone(&objstm));
        Ok(objstm)
    }
}

pub(crate) fn encrypts(trailer: &Dict) -> bool {
    trailer.get(b"Encrypt").is_some()
}

pub(crate) fn resolve_readable(doc: &CosDoc<'_>, value: Option<&Object>) -> Result<Option<Object>> {
    let Some(value) = value else {
        return Ok(None);
    };
    Ok(match skip_damage(doc.resolve(value))? {
        Some(Indirect::Object(object)) => Some(object),
        _ => None,
    })
}

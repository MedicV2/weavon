//! The standard security handler of encrypted PDF files (ISO 32000-1,
//! 7.6.3). Revisions 2 to 4 use RC4 with keys of 40 to 128 bits, and
//! revision 4 also uses AES-128.

mod crypto;

use std::fmt;
use std::rc::Rc;

use weavon_core::shared::md5_parts;
use weavon_core::{Context, Password};

use self::crypto::{Aes, Decryption, Rc4};
use super::encoding::pdf_doc;
use super::parser::{Dict, Object, parse_error};
use crate::{BoxError, PdfResult as Result};

/// The padding of a password of revisions 2 to 4 (ISO 32000-1, 7.6.3.3,
/// Algorithm 2).
const PADDING: [u8; 32] = [
    0x28, 0xbf, 0x4e, 0x5e, 0x4e, 0x75, 0x8a, 0x41, 0x64, 0x00, 0x4e, 0x56, 0xff, 0xfa, 0x01, 0x08,
    0x2e, 0x2e, 0x00, 0xb6, 0xd0, 0x68, 0x3e, 0x80, 0x2f, 0x0c, 0xa9, 0xfe, 0x64, 0x53, 0x69, 0x7a,
];

/// The cipher of a crypt filter, from its `/CFM` value (ISO 32000-2, 7.6.6).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Method {
    Identity,
    Rc4,
    Aes,
}

/// The cipher and the key of the strings or the stream data of one object.
pub(crate) enum Cipher {
    Rc4(Vec<u8>),
    Aes([u8; 16]),
}

/// The bytes that a cipher decrypts between two checks of the deadline.
const CHUNK: usize = 1 << 16;
const _: () = assert!(CHUNK.is_multiple_of(16));

impl Cipher {
    /// Returns `None` for AES data with a length or a padding that is not
    /// valid.
    pub(crate) fn decrypt(&self, data: &[u8], context: &Context) -> Result<Option<Vec<u8>>> {
        let (mut plain, mut decryption) = match self {
            Self::Rc4(key) => (data.to_vec(), Decryption::Rc4(Rc4::new(key, 0))),
            Self::Aes(key) => match data.split_first_chunk() {
                Some((iv, body)) if body.len() % 16 == 0 => {
                    (body.to_vec(), Decryption::Aes(Aes::new(key), *iv))
                }
                _ => return Ok(data.is_empty().then(Vec::new)),
            },
        };
        for chunk in plain.chunks_mut(CHUNK) {
            context.check_deadline()?;
            decryption.apply(chunk);
        }
        if let Self::Aes(_) = self {
            let pad = plain.last().copied().unwrap_or(0);
            let kept = plain.len().saturating_sub(usize::from(pad));
            if !(1..=16).contains(&pad) || plain[kept..].iter().any(|&byte| byte != pad) {
                return Ok(None);
            }
            plain.truncate(kept);
        }
        Ok(Some(plain))
    }
}

pub(crate) struct Decryptor {
    key: Vec<u8>,
    strings: Method,
    streams: Method,
    embedded_files: Method,
    crypt_filters: Rc<Dict>,
    encrypt_metadata: bool,
    encrypt_object: Option<u32>,
}

#[cold]
#[inline(never)]
fn unsupported(what: &str, value: &dyn fmt::Display) -> BoxError {
    parse_error(format!(
        "the file uses {what}{value}, which the reader does not support"
    ))
}

#[cold]
#[inline(never)]
fn not_valid() -> BoxError {
    parse_error("the encryption dictionary of the file is not valid")
}

#[cold]
#[inline(never)]
fn object_error(id: u32, what: &str) -> BoxError {
    parse_error(format!("object {id} has {what}"))
}

/// Returns the cipher of the crypt filter `name` of `/CF`.
fn method(crypt_filters: &Dict, name: &str) -> Result<Method> {
    if name == "Identity" {
        return Ok(Method::Identity);
    }
    let filter = crypt_filters
        .get(name)
        .and_then(Object::as_dict)
        .ok_or_else(not_valid)?;
    match filter
        .get("CFM")
        .and_then(Object::as_name)
        .unwrap_or("None")
    {
        "None" => Ok(Method::Identity),
        "V2" => Ok(Method::Rc4),
        "AESV2" => Ok(Method::Aes),
        other => Err(unsupported("the crypt filter method /", &other)),
    }
}

impl Decryptor {
    /// Checks `password` as the user password and as the owner password.
    /// `file_id` is the first string of the trailer `/ID`. The error never
    /// contains the password.
    pub(crate) fn new(
        dict: &Dict,
        file_id: &[u8],
        encrypt_object: Option<u32>,
        password: &Password,
    ) -> Result<Self> {
        let int = |key| dict.get(key).and_then(Object::as_i64);
        let string = |key| dict.get(key).and_then(Object::as_bytes).unwrap_or_default();
        let handler = dict.get("Filter").and_then(Object::as_name);
        if handler != Some("Standard") {
            return Err(unsupported(
                "the security handler /",
                &handler.unwrap_or_default(),
            ));
        }
        let revision = int("R").unwrap_or(0);
        match revision {
            2..=4 => {}
            5 | 6 => return Err(unsupported("AES-256 encryption of revision ", &revision)),
            _ => return Err(unsupported("/R ", &revision)),
        }
        let version = int("V").unwrap_or(0);
        if (version == 4) != (revision == 4) {
            return Err(not_valid());
        }
        let encrypt_metadata = !matches!(dict.get("EncryptMetadata"), Some(Object::Bool(false)));
        let crypt_filters = dict
            .get("CF")
            .and_then(Object::shared_dict)
            .cloned()
            .unwrap_or_default();
        let (strings, streams, embedded_files) = match version {
            1 | 2 => (Method::Rc4, Method::Rc4, Method::Rc4),
            4 => {
                let named = |key, default| match dict.get(key).and_then(Object::as_name) {
                    Some(name) => method(&crypt_filters, name),
                    None => Ok(default),
                };
                let streams = named("StmF", Method::Identity)?;
                (
                    named("StrF", Method::Identity)?,
                    streams,
                    named("EFF", streams)?,
                )
            }
            _ => return Err(unsupported("/V ", &version)),
        };
        // ISO 32000-1, 7.6.3.3, Algorithm 2, step f, and Table 20.
        let key_length = match (version, revision, int("Length")) {
            (4, ..) => 16,
            (1, ..) | (_, 2, _) | (_, _, None) => 5,
            (.., Some(bits)) if (40..=128).contains(&bits) && bits % 8 == 0 => bits as usize / 8,
            (.., bits) => return Err(unsupported("the key /Length ", &bits.unwrap_or(0))),
        };
        let (owner, user) = (string("O"), string("U"));
        let (Some(owner), Some(user), Some(permissions)) =
            (owner.first_chunk(), user.first_chunk(), int("P"))
        else {
            return Err(not_valid());
        };
        let check = Md5Check {
            revision,
            key_length,
            owner,
            user,
            permissions: (permissions as i32).to_le_bytes(),
            file_id,
            encrypt_metadata,
        };
        let given = password.as_bytes();
        let other = pdf_doc_password(given).filter(|other| other != given);
        let key = check.key(given).or_else(|| check.key(&other?));
        let Some(key) = key else {
            return Err(parse_error(if given.is_empty() {
                "the file is encrypted and needs a password"
            } else {
                "the password does not open the encrypted file"
            }));
        };
        Ok(Self {
            key,
            strings,
            streams,
            embedded_files,
            crypt_filters,
            encrypt_metadata,
            encrypt_object,
        })
    }

    /// Decrypts the strings of indirect object `id`. The encryption
    /// dictionary stays as it is.
    pub(crate) fn object(
        &self,
        object: &mut Object,
        id: u32,
        generation: u16,
        context: &Context,
    ) -> Result<()> {
        if self.encrypt_object != Some(id)
            && let Some(cipher) = self.cipher(self.strings, id, generation)
        {
            decrypt_strings(object, &cipher, id, context)?;
        }
        Ok(())
    }

    /// Returns the cipher of the data of stream `id` from its `/Type` and
    /// the `/Name` of its `/Crypt` filter. A cross-reference stream and a
    /// metadata stream that the file does not encrypt have none.
    pub(crate) fn stream_cipher(
        &self,
        kind: Option<&str>,
        crypt: Option<&str>,
        id: u32,
        generation: u16,
    ) -> Result<Option<Cipher>> {
        let method = match (kind, crypt) {
            (Some("XRef"), _) => return Ok(None),
            (Some("Metadata"), _) if !self.encrypt_metadata => return Ok(None),
            (_, Some(name)) => method(&self.crypt_filters, name)?,
            (Some("EmbeddedFile"), None) => self.embedded_files,
            _ => self.streams,
        };
        Ok(self.cipher(method, id, generation))
    }

    /// Returns the cipher of the data of object `id` (ISO 32000-1, 7.6.2,
    /// Algorithm 1).
    fn cipher(&self, method: Method, id: u32, generation: u16) -> Option<Cipher> {
        let salt: &[u8] = match method {
            Method::Identity => return None,
            Method::Rc4 => b"",
            Method::Aes => b"sAlT",
        };
        let id = &id.to_le_bytes()[..3];
        let hash = md5_parts(&[&self.key, id, &generation.to_le_bytes(), salt]);
        Some(match method {
            Method::Aes => Cipher::Aes(hash),
            _ => Cipher::Rc4(hash[..(self.key.len() + 5).min(16)].to_vec()),
        })
    }
}

fn decrypt_strings(object: &mut Object, cipher: &Cipher, id: u32, context: &Context) -> Result<()> {
    let shared = || object_error(id, "shared data before decryption");
    match object {
        Object::Str(bytes) => {
            let plain = cipher
                .decrypt(bytes, context)?
                .ok_or_else(|| object_error(id, "an encrypted string that is not valid"))?;
            *bytes = plain.into();
        }
        Object::Array(items) => {
            for item in Rc::get_mut(items).ok_or_else(shared)? {
                decrypt_strings(item, cipher, id, context)?;
            }
        }
        Object::Dict(dict) => {
            let dict = Rc::get_mut(dict).ok_or_else(shared)?;
            // ISO 32000-2, 7.6.2 excludes the signature value from encryption.
            let signature = dict.contains_key("ByteRange")
                || dict.get("Type").and_then(Object::as_name) == Some("Sig");
            for (key, value) in dict.iter_mut() {
                if !signature || key != "Contents" {
                    decrypt_strings(value, cipher, id, context)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// The values of the dictionary of revisions 2 to 4.
struct Md5Check<'a> {
    revision: i64,
    key_length: usize,
    owner: &'a [u8; 32],
    user: &'a [u8; 32],
    permissions: [u8; 4],
    file_id: &'a [u8],
    encrypt_metadata: bool,
}

fn pad(password: &[u8]) -> [u8; 32] {
    let take = password.len().min(32);
    let mut padded = [0u8; 32];
    let (head, tail) = padded.split_at_mut(take);
    head.copy_from_slice(&password[..take]);
    tail.copy_from_slice(&PADDING[..32 - take]);
    padded
}

impl Md5Check<'_> {
    /// Returns the RC4 rounds of revision 2 or of the later revisions.
    fn rounds(&self) -> u8 {
        if self.revision == 2 { 1 } else { 20 }
    }

    /// Returns `hash` after the 50 extra MD5 rounds of revisions 3 and 4,
    /// each over the first `take` bytes of the last hash.
    fn more_md5(&self, mut hash: [u8; 16], take: usize) -> [u8; 16] {
        if self.revision >= 3 {
            for _ in 0..50 {
                hash = md5_parts(&[&hash[..take]]);
            }
        }
        hash
    }

    fn key(&self, password: &[u8]) -> Option<Vec<u8>> {
        let padded = pad(password);
        self.user_key(&padded).or_else(|| {
            // ISO 32000-1, 7.6.3.4, Algorithms 3 and 7. The owner password
            // decrypts `/O` to the padded user password.
            let hash = self.more_md5(md5_parts(&[&padded]), 16);
            let key = &hash[..self.key_length];
            let mut user = *self.owner;
            for round in (0..self.rounds()).rev() {
                Rc4::new(key, round).apply(&mut user);
            }
            self.user_key(&user)
        })
    }

    /// Returns the file key of the padded user password `padded` when it
    /// gives `/U` (ISO 32000-1, 7.6.3.3, Algorithm 2, and 7.6.3.4,
    /// Algorithms 4 to 6).
    fn user_key(&self, padded: &[u8; 32]) -> Option<Vec<u8>> {
        let metadata: &[u8] = if self.revision >= 4 && !self.encrypt_metadata {
            &[0xff; 4]
        } else {
            &[]
        };
        let parts: [&[u8]; 5] = [
            padded,
            self.owner,
            &self.permissions,
            self.file_id,
            metadata,
        ];
        let hash = self.more_md5(md5_parts(&parts), self.key_length);
        let key = &hash[..self.key_length];
        let mut check = PADDING;
        let check = if self.revision == 2 {
            &mut check[..]
        } else {
            check[..16].copy_from_slice(&md5_parts(&[&PADDING, self.file_id]));
            &mut check[..16]
        };
        for round in 0..self.rounds() {
            Rc4::new(key, round).apply(check);
        }
        (*check == self.user[..check.len()]).then(|| key.to_vec())
    }
}

/// Returns the first 32 characters of a UTF-8 password in PDFDocEncoding,
/// which revisions 2 to 4 take (ISO 32000-1, 7.6.3.3, Algorithm 2), or
/// `None` when a character is not in PDFDocEncoding.
fn pdf_doc_password(given: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for c in std::str::from_utf8(given).ok()?.chars().take(32) {
        out.push((0..=u8::MAX).find(|&code| pdf_doc(code) == Some(c))?);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use weavon_core::{CancelToken, Context, Error, Password};

    use crate::reader::document::Document;
    use crate::reader::parser::Object;

    #[test]
    fn a_cancelled_context_stops_the_decryption_of_a_stream() {
        let files: [(&[u8], &str); 2] = [
            (
                include_bytes!("../../tests/fixtures/encrypted/rc4-128.pdf"),
                "user128",
            ),
            (
                include_bytes!("../../tests/fixtures/encrypted/aes-128.pdf"),
                "aes128",
            ),
        ];
        for (bytes, password) in files {
            let token = CancelToken::new();
            let mut context = Context::pure();
            context.set_cancel_token(Some(token.clone()));
            let mut document =
                Document::open(bytes, &context, &Password::new(password)).expect("open");
            let pages = document.pages().expect("pages");
            let stream = match document.lookup(&pages[0].dict, "Contents") {
                Ok(Object::Stream(stream)) => stream,
                Ok(Object::Array(items)) => match document.resolve(&items[0]) {
                    Ok(Object::Stream(stream)) => stream,
                    other => panic!("{password}: the first content is {other:?}"),
                },
                other => panic!("{password}: the contents are {other:?}"),
            };
            token.cancel();
            let read = document.encoded_stream_bytes(&stream);
            let cancelled = matches!(read.map_err(|error| *error.0), Err(Error::Cancelled));
            assert!(
                cancelled,
                "{password}: the stream decrypted after the cancel"
            );
        }
    }

    #[test]
    fn metadata_stays_clear_when_encrypt_metadata_is_false() {
        let bytes = include_bytes!("../../tests/fixtures/encrypted/aes-128.pdf");
        let context = Context::pure();
        let password = Password::new("aes128");
        let mut document = Document::open(bytes, &context, &password).expect("open");
        let catalog = document.catalog().expect("catalog");
        let Ok(Object::Stream(stream)) = document.lookup(&catalog, "Metadata") else {
            panic!("the file has no metadata stream");
        };
        let xml = document.decode_strict(&stream).expect("decode");
        let xml = String::from_utf8_lossy(&xml);
        assert!(xml.contains("<dc:title>Clear metadata</dc:title>"), "{xml}");
    }
}

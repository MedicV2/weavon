use weavon_ast::json::JsonValue;

use super::fields::{self, Object, first_repeat};
use super::manifest::is_safe_path;
use super::{PackError, PackKind, PackManifest};

const ABI: &str = "weavon-plugin-1";
const OUTPUT: &str = "pandoc-json";
const MAX_NAME_LEN: usize = 32;
const MAX_EXTENSION_LEN: usize = 16;
const NAME_RULE: &str = "A format name is a lowercase ASCII letter and at most 31 more \
     lowercase ASCII letters, digits, _ and -.";
const EXTENSION_RULE: &str = "An extension is a lowercase ASCII letter or digit and at most \
     15 more lowercase ASCII letters, digits, _ and -, with no dot.";

/// The descriptor `plugin.json` of a pack of kind `wasm`. The signature of
/// the manifest covers it, as it covers each file of the pack.
///
/// The descriptor is a JSON object with exactly these keys.
///
/// | Key | Value |
/// | --- | --- |
/// | `abi` | `"weavon-plugin-1"`, the plugin interface of `docs/adr/0013-pack-signatures.md` |
/// | `output` | `"pandoc-json"`. The plugin writes the document as Pandoc JSON. |
/// | `formats` | 1 to [`PluginDescriptor::MAX_FORMATS`] objects with exactly the keys `name`, `extensions` and `module` |
///
/// - `name` is a lowercase ASCII letter and at most 31 more lowercase ASCII
///   letters, digits, `_` and `-`.
/// - `extensions` has at most [`PluginDescriptor::MAX_EXTENSIONS`] file
///   extensions with no dot. An extension is a lowercase ASCII letter or
///   digit and at most 15 more lowercase ASCII letters, digits, `_` and `-`.
/// - `module` is the path of a WebAssembly module in the pack. It follows
///   the path rule of the manifest and ends with `.wasm`. Two formats can
///   have the same module.
///
/// No two formats have the same name, and no two extensions are the same.
///
/// ```
/// use weavon_core::pack::PluginDescriptor;
///
/// let descriptor = PluginDescriptor::parse(br#"{
///     "abi": "weavon-plugin-1",
///     "output": "pandoc-json",
///     "formats": [
///         {"name": "pst", "extensions": ["pst", "ost"], "module": "mail.wasm"},
///         {"name": "mbox", "extensions": ["mbox"], "module": "mail.wasm"}
///     ]
/// }"#)?;
/// assert_eq!(descriptor.module_for_extension("OST"), Some("mail.wasm"));
/// assert_eq!(descriptor.module_for_format("eml"), None);
/// # Ok::<(), weavon_core::pack::PackError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginDescriptor {
    formats: Vec<PluginFormat>,
}

/// One input format of a [`PluginDescriptor`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginFormat {
    name: String,
    extensions: Vec<String>,
    module: String,
}

impl PluginDescriptor {
    /// The path of the descriptor in the pack.
    pub const PATH: &str = "plugin.json";
    /// The largest descriptor, in bytes.
    pub const MAX_BYTES: usize = 64 << 10;
    /// The largest number of formats of one descriptor.
    pub const MAX_FORMATS: usize = 64;
    /// The largest number of extensions of one format.
    pub const MAX_EXTENSIONS: usize = 16;

    /// Parses the bytes of `plugin.json` and checks each rule of
    /// [`PluginDescriptor`].
    ///
    /// # Errors
    ///
    /// [`PackError::FileTooLarge`] above [`PluginDescriptor::MAX_BYTES`],
    /// [`PackError::InvalidPath`] for a `module` that breaks the path rule
    /// of the manifest, and [`PackError::InvalidDescriptor`] for each other
    /// rule.
    pub fn parse(bytes: &[u8]) -> Result<PluginDescriptor, PackError> {
        if bytes.len() > Self::MAX_BYTES {
            return Err(PackError::FileTooLarge {
                path: Self::PATH.to_owned(),
                size: bytes.len() as u64,
                limit: Self::MAX_BYTES as u64,
            });
        }
        let invalid = PackError::InvalidDescriptor;
        let tape = fields::parse(bytes, bytes.len().max(1)).map_err(invalid)?;
        let object = Object::new(tape.root(), "The descriptor").map_err(invalid)?;
        object
            .only(&["abi", "output", "formats"])
            .map_err(invalid)?;
        let abi = object.str("abi").map_err(invalid)?;
        if abi != ABI {
            return Err(unsupported("abi", abi, ABI));
        }
        let output = object.str("output").map_err(invalid)?;
        if output != OUTPUT {
            return Err(unsupported("output", output, OUTPUT));
        }
        let mut formats = Vec::new();
        for item in object.array("formats").map_err(invalid)? {
            if formats.len() == Self::MAX_FORMATS {
                return Err(too_many("The descriptor", Self::MAX_FORMATS, "formats"));
            }
            formats.push(PluginFormat::parse(item)?);
        }
        if formats.is_empty() {
            return Err(invalid("The descriptor has no format.".to_owned()));
        }
        if let Some(name) = first_repeat(formats.iter().map(PluginFormat::name).collect()) {
            return Err(repeated("format name", name));
        }
        let extensions = formats
            .iter()
            .flat_map(|format| format.extensions.iter().map(String::as_str))
            .collect();
        if let Some(extension) = first_repeat(extensions) {
            return Err(repeated("extension", extension));
        }
        Ok(PluginDescriptor { formats })
    }

    /// Checks that `manifest` is the manifest of a pack of kind `wasm` that
    /// has the module of each format.
    ///
    /// # Errors
    ///
    /// [`PackError::InvalidDescriptor`] when the kind is not `wasm`, and
    /// [`PackError::NoSuchFile`] for the first module that `manifest` does
    /// not have.
    pub fn validate_against(&self, manifest: &PackManifest) -> Result<(), PackError> {
        if manifest.kind != PackKind::Wasm {
            return Err(PackError::InvalidDescriptor(weavon_ast::join_text!(
                "A plugin descriptor needs a pack of kind wasm, not ",
                manifest.kind.as_str(),
                "."
            )));
        }
        match self
            .formats
            .iter()
            .find(|format| manifest.file(&format.module).is_none())
        {
            Some(format) => Err(PackError::NoSuchFile(format.module.clone())),
            None => Ok(()),
        }
    }

    /// Returns the formats, in the order of the descriptor.
    pub fn formats(&self) -> &[PluginFormat] {
        &self.formats
    }

    /// Returns the module of the format with the name `name`.
    pub fn module_for_format(&self, name: &str) -> Option<&str> {
        self.formats
            .iter()
            .find(|format| format.name == name)
            .map(PluginFormat::module)
    }

    /// Returns the module of the format with the file extension `extension`,
    /// with no dot. The match ignores ASCII case, so `PST` finds `pst`.
    pub fn module_for_extension(&self, extension: &str) -> Option<&str> {
        self.formats
            .iter()
            .find(|format| {
                format
                    .extensions
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(extension))
            })
            .map(PluginFormat::module)
    }
}

impl PluginFormat {
    /// Returns the name of the format, for example `pst`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the file extensions of the format, in lowercase and with no
    /// dot.
    pub fn extensions(&self) -> &[String] {
        &self.extensions
    }

    /// Returns the path of the WebAssembly module of the format in the pack.
    pub fn module(&self) -> &str {
        &self.module
    }

    fn parse(value: JsonValue<'_>) -> Result<PluginFormat, PackError> {
        let invalid = PackError::InvalidDescriptor;
        let object = Object::new(value, "A format of the descriptor").map_err(invalid)?;
        object
            .only(&["name", "extensions", "module"])
            .map_err(invalid)?;
        let name = object.str("name").map_err(invalid)?;
        if !is_token(name, MAX_NAME_LEN, u8::is_ascii_lowercase) {
            return Err(bad_token("format name", name, NAME_RULE));
        }
        let mut extensions = Vec::new();
        for item in object.array("extensions").map_err(invalid)? {
            if extensions.len() == PluginDescriptor::MAX_EXTENSIONS {
                return Err(too_many(
                    "A format",
                    PluginDescriptor::MAX_EXTENSIONS,
                    "extensions",
                ));
            }
            let extension = item.as_str().unwrap_or_default();
            let first = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
            if !is_token(extension, MAX_EXTENSION_LEN, first) {
                return Err(bad_token("extension", extension, EXTENSION_RULE));
            }
            extensions.push(extension.to_owned());
        }
        let module = object.str("module").map_err(invalid)?;
        if !is_safe_path(module) {
            return Err(PackError::InvalidPath(module.to_owned()));
        }
        let file_name = module.rsplit('/').next().unwrap_or_default();
        if file_name.strip_suffix(".wasm").is_none_or(str::is_empty) {
            return Err(invalid(weavon_ast::join_text!(
                "The module ",
                module,
                " is not a .wasm file."
            )));
        }
        Ok(PluginFormat {
            name: name.to_owned(),
            extensions,
            module: module.to_owned(),
        })
    }
}

fn is_token(text: &str, max_len: usize, first: fn(&u8) -> bool) -> bool {
    let mut bytes = text.bytes();
    text.len() <= max_len
        && bytes.next().is_some_and(|byte| first(&byte))
        && bytes.all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

#[cold]
#[inline(never)]
fn unsupported(key: &str, value: &str, expected: &str) -> PackError {
    PackError::InvalidDescriptor(format!(
        "The {key} {value:?} is not supported. Weavon reads only {expected}."
    ))
}

#[cold]
#[inline(never)]
fn too_many(what: &str, limit: usize, items: &str) -> PackError {
    PackError::InvalidDescriptor(format!("{what} has more than {limit} {items}."))
}

#[cold]
#[inline(never)]
fn bad_token(what: &str, value: &str, rule: &str) -> PackError {
    PackError::InvalidDescriptor(format!("The {what} {value:?} is not valid. {rule}"))
}

#[cold]
#[inline(never)]
fn repeated(what: &str, value: &str) -> PackError {
    PackError::InvalidDescriptor(weavon_ast::join_text!(
        "The ",
        what,
        " ",
        value,
        " occurs two times."
    ))
}

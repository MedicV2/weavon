//! The keys of a defaults file and how each key changes the settings.

use super::*;

fn filter(
    node: &Node,
    context: &mut FileContext,
    data_dir: Option<&str>,
) -> std::result::Result<Filter, KeyError> {
    let not_a_filter = || {
        (
            weavon_data::concat2(
                "parsing Filter failed, expected String, but encountered ",
                node.type_name(),
            ),
            node.mark(),
        )
    };
    match &node.kind {
        Kind::Mapping(entries) => {
            let field = |name: &str| {
                entries
                    .iter()
                    .find(|(k, _)| k.as_str() == Some(name))
                    .map(|(_, v)| v)
            };
            // A map without `type` is an error in <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
            let Some(kind) = field("type")
                .filter(|kind| kind.is_string())
                .and_then(|kind| kind.as_str())
            else {
                return Err(not_a_filter());
            };
            if kind == "citeproc" {
                return Ok(Filter::Citeproc);
            }
            let path = match field("path").map(text) {
                Some(Ok(path)) => context.expand_path(&path, data_dir),
                _ => return Err(not_a_filter()),
            };
            match kind {
                "lua" => Ok(Filter::Lua(path)),
                "json" => Ok(Filter::Json(path)),
                _ => Err(not_a_filter()),
            }
        }
        _ if node.is_string() => {
            let path = context.expand_path(&text(node)?, data_dir);
            Ok(if path == "citeproc" {
                Filter::Citeproc
            } else {
                filter_for(&path)
            })
        }
        _ => Err(not_a_filter()),
    }
}

/// Decodes the value of `key` by the table and applies it to the settings.
pub(super) fn apply_key(
    s: &mut Settings,
    key: &str,
    v: &Node,
    c: &mut FileContext,
) -> std::result::Result<(), KeyError> {
    let Some(kind) = value_type(key) else {
        return Err(unknown_key(key, v));
    };
    let decoded = decode(v, kind)?;
    // Only the data folder of the settings affects a path, so no copy of the
    // settings is needed (a copy for each item takes quadratic time).
    let data_dir = s.data_dir.clone();
    if key == "filters" {
        for (index, item) in list(v)?.iter().enumerate() {
            crate::steps::count(1);
            let f = filter(item, c, data_dir.as_deref()).map_err(|e| at(index, e))?;
            s.filters.push(f);
        }
        return Ok(());
    }
    let mut path = |text: String| c.expand_path(&text, data_dir.as_deref());
    set(s, key, decoded, v, &mut path)
}

/// The paths of a decoded value, after `${...}` expansion.
pub(super) fn paths(decoded: Decoded, path: &mut dyn FnMut(String) -> String) -> Vec<String> {
    match decoded {
        Decoded::Texts(list) | Decoded::OptTexts(Some(list)) => {
            list.into_iter().map(path).collect()
        }
        _ => Vec::new(),
    }
}

fn opt_path(decoded: Decoded, path: &mut dyn FnMut(String) -> String) -> Option<String> {
    match decoded {
        Decoded::OptText(Some(t)) | Decoded::Text(t) => Some(path(t)),
        _ => None,
    }
}

fn flag(decoded: &Decoded) -> bool {
    matches!(decoded, Decoded::Bool(true))
}

fn decoded_int(decoded: &Decoded) -> i64 {
    match decoded {
        Decoded::Int(n) => *n,
        _ => 0,
    }
}

fn decoded_name(decoded: &Decoded) -> String {
    match decoded {
        Decoded::Name(n) => n.clone(),
        _ => String::new(),
    }
}

fn text_value(decoded: Decoded) -> Option<String> {
    match decoded {
        Decoded::Text(t) | Decoded::OptText(Some(t)) => Some(t),
        _ => None,
    }
}

fn set(
    s: &mut Settings,
    key: &str,
    decoded: Decoded,
    v: &Node,
    path: &mut dyn FnMut(String) -> String,
) -> std::result::Result<(), KeyError> {
    weavon::ast::match_name! { key,
        // Null removes an earlier value, so the format is guessed again.
        "from" | "reader" => s.from = text_value(decoded),
        "to" | "writer" => s.to = text_value(decoded),
        "output-file" => s.output_file = opt_path(decoded, path),
        "input-file" | "input-files" => set_input_files(s, key, decoded, path),
        "data-dir" => s.data_dir = opt_path(decoded, path),
        "metadata" => set_metadata(s, v),
        "metadata-file" | "metadata-files" => s.metadata_files.extend(paths(decoded, path)),
        "file-scope" => s.file_scope = flag(&decoded),
        "sandbox" => s.sandbox = flag(&decoded),
        "standalone" => s.standalone = flag(&decoded),
        "template" => {
            // A template turns on standalone output (`Settings::is_standalone`).
            s.template = opt_path(decoded, path);
        },
        "variables" => set_variables(s, v)?,
        "wrap" => s.wrap = wrap_option(&decoded),
        "ascii" => s.ascii = flag(&decoded),
        "toc" | "table-of-contents" => s.toc = flag(&decoded),
        "toc-depth" => s.toc_depth = decoded_int(&decoded),
        "lof" | "list-of-figures" => s.lof = flag(&decoded),
        "lot" | "list-of-tables" => s.lot = flag(&decoded),
        "number-sections" => s.number_sections = flag(&decoded),
        "number-offset" => {
            if let Decoded::Ints(values) = decoded {
                s.number_offset = values;
            }
        },
        "top-level-division" => s.top_level_division = top_level_division(&decoded),
        "extract-media" => s.extract_media = opt_path(decoded, path),
        "resource-path" => s.add_resource_path(paths(decoded, path)),
        // An include file turns on standalone output (`Settings::is_standalone`).
        "include-in-header" => s.include_in_header.extend(paths(decoded, path)),
        "include-before-body" => s.include_before_body.extend(paths(decoded, path)),
        "include-after-body" => s.include_after_body.extend(paths(decoded, path)),
        "syntax-highlighting" | "highlight-style" => {
            s.syntax_highlighting = text_value(decoded).unwrap_or_default();
        },
        "syntax-definition" | "syntax-definitions" => {
            s.syntax_definitions.extend(paths(decoded, path));
        },
        "dpi" => s.dpi = decoded_int(&decoded),
        "eol" => s.eol = eol(&decoded),
        "columns" => s.columns = decoded_int(&decoded),
        "preserve-tabs" => s.preserve_tabs = flag(&decoded),
        "tab-stop" => s.tab_stop = decoded_int(&decoded),
        "pdf-engine" => s.pdf_engine = opt_path(decoded, path),
        "pdf-engine-opt" | "pdf-engine-opts" => {
            if let Decoded::Texts(list) | Decoded::OptTexts(Some(list)) = decoded {
                s.pdf_engine_opts = list;
            }
        },
        "reference-doc" => s.reference_doc = opt_path(decoded, path),
        "self-contained" => {
            let on = flag(&decoded);
            s.embed_resources = on;
            s.self_contained = on;
        },
        "embed-resources" => s.embed_resources = flag(&decoded),
        "link-images" => s.link_images = flag(&decoded),
        "request-headers" => set_request_headers(s, v)?,
        "no-check-certificate" => s.no_check_certificate = flag(&decoded),
        "abbreviations" => s.abbreviations = opt_path(decoded, path),
        "indented-code-classes" => {
            if let Decoded::Texts(list) = decoded {
                s.indented_code_classes = list;
            }
        },
        "default-image-extension" => {
            s.default_image_extension = text_value(decoded).unwrap_or_default()
        },
        "citeproc" => {
            if flag(&decoded) {
                s.filters.push(Filter::Citeproc);
            }
        },
        "shift-heading-level-by" => s.shift_heading_level_by = decoded_int(&decoded),
        "track-changes" => s.track_changes = track_changes(&decoded),
        "strip-comments" => s.strip_comments = flag(&decoded),
        "reference-links" => s.reference_links = flag(&decoded),
        "reference-location" => s.reference_location = reference_location(&decoded),
        "figure-caption-position" | "table-caption-position" => {
            set_caption_position(s, key, &decoded)
        },
        // Pandoc takes each value other than `setext` as `atx`.
        "markdown-headings" => s.setext_headings = text_value(decoded).as_deref() == Some("setext"),
        "list-tables" => s.list_tables = flag(&decoded),
        "listings" => {
            if flag(&decoded) {
                s.syntax_highlighting = "idiomatic".to_owned();
            }
        },
        "incremental" => s.incremental = flag(&decoded),
        "slide-level" => {
            if let Decoded::OptInt(level) = decoded {
                s.slide_level = level;
            }
        },
        "section-divs" => s.section_divs = flag(&decoded),
        "html-q-tags" => s.html_q_tags = flag(&decoded),
        "email-obfuscation" => s.email_obfuscation = email_obfuscation(&decoded),
        "identifier-prefix" => s.identifier_prefix = text_value(decoded).unwrap_or_default(),
        "title-prefix" => set_title_prefix(s, decoded),
        "css" => s.css.extend(paths(decoded, path)),
        "epub-subdirectory" => s.epub_subdirectory = text_value(decoded).unwrap_or_default(),
        "epub-cover-image" => s.epub_cover_image = opt_path(decoded, path),
        "epub-title-page" => s.epub_title_page = flag(&decoded),
        "epub-metadata" => s.epub_metadata = opt_path(decoded, path),
        "epub-fonts" => s.epub_fonts.extend(paths(decoded, path)),
        "split-level" | "epub-chapter-level" => s.split_level = decoded_int(&decoded),
        "chunk-template" => s.chunk_template = text_value(decoded).unwrap_or_default(),
        "ipynb-output" => s.ipynb_output = ipynb_output(&decoded),
        "cite-method" => s.cite_method = cite_method(&decoded),
        "bibliography" => s.bibliography.extend(paths(decoded, path)),
        "csl" => s.csl = opt_path(decoded, path),
        "citation-abbreviations" => {
            s.citation_abbreviations = opt_path(decoded, path);
        },
        "html-math-method" | "math-method" => {
            s.html_math_method = html_math_method(v, s.native.mode.is_native())?;
        },
        "trace" => s.trace = flag(&decoded),
        "dump-args" => s.dump_args = flag(&decoded),
        "ignore-args" => s.ignore_args = flag(&decoded),
        "verbosity" => s.verbosity = verbosity(v)?,
        "fail-if-warnings" => s.fail_if_warnings = flag(&decoded),
        "log-file" => s.log_file = opt_path(decoded, path),
        _ => return Err(unknown_key(key, v)),
    }
    Ok(())
}

fn set_input_files(
    s: &mut Settings,
    key: &str,
    decoded: Decoded,
    path: &mut dyn FnMut(String) -> String,
) {
    if let Decoded::OptTexts(Some(_)) = decoded {
        let files = paths(decoded, path);
        s.input_files.get_or_insert_with(Vec::new).extend(files);
    } else if key == "input-files" {
        s.input_files.get_or_insert_with(Vec::new);
    }
}

fn set_metadata(s: &mut Settings, v: &Node) {
    // Pandoc ignores a value that is not a mapping. A key replaces the
    // earlier values of the same key.
    if let Kind::Mapping(entries) = &v.kind {
        let keys: std::collections::HashSet<String> =
            entries.iter().map(|(k, _)| key_text(k)).collect();
        s.metadata.retain(|(k, _)| !keys.contains(k));
        for (k, value) in entries {
            s.metadata.push((key_text(k), meta_value(value)));
        }
    }
}

fn set_variables(s: &mut Settings, v: &Node) -> std::result::Result<(), KeyError> {
    let Kind::Mapping(entries) = &v.kind else {
        return Err(("Expecting MapVal".to_owned(), v.mark()));
    };
    for (k, value) in entries {
        // A value of the key replaces the earlier values, as
        // `--variable-json` does; a scalar keeps its YAML type and
        // exact numeric precision (I-CLI-53).
        let value = VarValue::Json(value.to_variable_json());
        s.variables.push((key_text(k), value));
    }
    Ok(())
}

fn wrap_option(decoded: &Decoded) -> WrapOption {
    match decoded_name(decoded).as_str() {
        "none" => WrapOption::WrapNone,
        "preserve" => WrapOption::WrapPreserve,
        _ => WrapOption::WrapAuto,
    }
}

fn top_level_division(decoded: &Decoded) -> TopLevelDivision {
    weavon::ast::match_name! { decoded_name(decoded).as_str(),
        "section" => TopLevelDivision::TopLevelSection,
        "chapter" => TopLevelDivision::TopLevelChapter,
        "part" => TopLevelDivision::TopLevelPart,
        _ => TopLevelDivision::TopLevelDefault,
    }
}

fn eol(decoded: &Decoded) -> Eol {
    match decoded_name(decoded).as_str() {
        "crlf" => Eol::Crlf,
        "lf" => Eol::Lf,
        _ => Eol::Native,
    }
}

fn set_request_headers(s: &mut Settings, v: &Node) -> std::result::Result<(), KeyError> {
    for (index, item) in list(v)?.iter().enumerate() {
        let Kind::Sequence(pair) = &item.kind else {
            return Err(at(
                index,
                (
                    weavon_data::concat2(
                        "parsing (a, b) failed, expected Array, but encountered ",
                        item.type_name(),
                    ),
                    item.mark(),
                ),
            ));
        };
        let [name, value] = pair.as_slice() else {
            return Err(at(
                index,
                (
                    weavon_data::wrap_u64(
                        "cannot unpack array of length ",
                        pair.len() as u64,
                        " into a tuple of length 2",
                    ),
                    item.mark(),
                ),
            ));
        };
        let name = text(name).map_err(|e| at(index, at(0, e)))?;
        let value = text(value).map_err(|e| at(index, at(1, e)))?;
        s.request_headers.push((name, value));
    }
    Ok(())
}

fn track_changes(decoded: &Decoded) -> TrackChanges {
    match decoded_name(decoded).as_str() {
        "reject" => TrackChanges::RejectChanges,
        "all" => TrackChanges::AllChanges,
        _ => TrackChanges::AcceptChanges,
    }
}

fn reference_location(decoded: &Decoded) -> ReferenceLocation {
    match decoded_name(decoded).as_str() {
        "block" => ReferenceLocation::EndOfBlock,
        "section" => ReferenceLocation::EndOfSection,
        _ => ReferenceLocation::EndOfDocument,
    }
}

fn set_caption_position(s: &mut Settings, key: &str, decoded: &Decoded) {
    let position = if decoded_name(decoded) == "above" {
        CaptionPosition::CaptionAbove
    } else {
        CaptionPosition::CaptionBelow
    };
    if key == "figure-caption-position" {
        s.figure_caption_position = position;
    } else {
        s.table_caption_position = position;
    }
}

fn email_obfuscation(decoded: &Decoded) -> ObfuscationMethod {
    match decoded_name(decoded).as_str() {
        "references" => ObfuscationMethod::ReferenceObfuscation,
        "javascript" => ObfuscationMethod::JavascriptObfuscation,
        _ => ObfuscationMethod::NoObfuscation,
    }
}

fn set_title_prefix(s: &mut Settings, decoded: Decoded) {
    // The key sets standalone output also when the value is null.
    if let Some(text) = text_value(decoded) {
        s.variables
            .push(("title-prefix".to_owned(), VarValue::Text(text)));
    }
    s.standalone = true;
}

fn ipynb_output(decoded: &Decoded) -> IpynbOutput {
    match decoded_name(decoded).as_str() {
        "IpynbOutputAll" => IpynbOutput::All,
        "IpynbOutputNone" => IpynbOutput::None,
        _ => IpynbOutput::Best,
    }
}

fn cite_method(decoded: &Decoded) -> CiteMethod {
    match decoded_name(decoded).as_str() {
        "natbib" => CiteMethod::Natbib,
        "biblatex" => CiteMethod::Biblatex,
        _ => CiteMethod::Citeproc,
    }
}

fn verbosity(v: &Node) -> std::result::Result<Verbosity, KeyError> {
    Ok(match v.resolve() {
        Value::String("ERROR") => Verbosity::Error,
        Value::String("WARNING") => Verbosity::Warning,
        Value::String("INFO") => Verbosity::Info,
        _ => return Err(("mzero".to_owned(), v.mark())),
    })
}

fn unknown_key(key: &str, v: &Node) -> KeyError {
    (
        weavon_data::concat3("Unknown option \"", key, "\""),
        v.mark(),
    )
}

/// Decodes `html-math-method`: a method name, or a mapping with `method` and `url`.
/// Native mode also accepts `mathsvg` without a URL (ADR 31).
fn html_math_method(v: &Node, native: bool) -> std::result::Result<HtmlMathMethod, KeyError> {
    let unknown = || {
        let shown = match v.resolve() {
            Value::String(name) => weavon_data::concat3("\"", name, "\""),
            _ => json_text(v),
        };
        (
            weavon_data::concat2("Unknown HTML math method ", &shown),
            v.mark(),
        )
    };
    let (method, url) = match &v.kind {
        Kind::Mapping(fields) => {
            let field = |name: &str| {
                fields
                    .iter()
                    .find(|(k, _)| k.as_str() == Some(name))
                    .map(|(_, v)| v)
            };
            let get = |name: &str| {
                field(name)
                    .filter(|v| v.is_string())
                    .and_then(NodeExt::as_str)
            };
            let Some(method) = get("method") else {
                return Err(unknown());
            };
            // A null URL is an absent URL.
            if field("url").is_some_and(|url| !url.is_string() && !url.is_null()) {
                return Err(unknown());
            }
            (method.to_owned(), get("url").map(str::to_owned))
        }
        _ if v.is_string() => (text(v)?, None),
        _ => return Err(unknown()),
    };
    // A defaults file needs the lower-case method name alone: the
    // `METHOD:URL` form belongs to the option.
    if method.contains(':') || method.chars().any(char::is_uppercase) {
        return Err(unknown());
    }
    if native
        && (method == crate::cli::MATH_SVG || method == crate::cli::MATH_SVG_ALIAS)
        && url.is_none()
    {
        return Ok(HtmlMathMethod::MathSvg);
    }
    // Without a URL the method gets its default URL; an empty URL stays.
    let spec = match url {
        Some(url) => weavon_data::concat3(&method, ":", &url),
        None => method,
    };
    math_method(&spec).map_err(|_| unknown())
}

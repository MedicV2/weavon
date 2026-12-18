//! Reads the values of the keys of a project file.

use weavon_core::shared::IntoText;
use weavon_core::{Error, did_you_mean};
use weavon_yaml::{Kind, Node, Value};

use crate::lint::RuleLevel;
use crate::{BoxError, WeavonResult as Result};

use super::trust::PdfFallback;
use super::{ConfigOrigin, ExtendedConfig, KNOWN_KEYS, ResolvedConfig, TargetConfig};

#[cold]
#[inline(never)]
/// Finds the line of the first key, value, or tag with a control
/// character, which a message would send to the terminal. A value can hold a
/// tab and a line feed.
pub(super) fn control_character(node: &Node, is_key: bool) -> Option<(usize, char)> {
    let allowed = |c: char| !is_key && matches!(c, '\t' | '\n');
    let found = node
        .tag
        .as_deref()
        .into_iter()
        .chain(node.scalar_text())
        .flat_map(str::chars)
        .find(|&c| c.is_control() && !allowed(c));
    if let Some(c) = found {
        return Some((node.mark.line, c));
    }
    match &node.kind {
        Kind::Scalar { .. } => None,
        Kind::Sequence(items) => items.iter().find_map(|item| control_character(item, false)),
        Kind::Mapping(entries) => entries.iter().find_map(|(key, value)| {
            control_character(key, true).or_else(|| control_character(value, false))
        }),
    }
}

pub(super) fn type_error(path: &str, key: &str, node: &Node, expected: &str) -> BoxError {
    BoxError(Box::new(Error::Option(
        format!(
            "{path}: line {}: `{key}` must be {expected}",
            node.mark.line
        )
        .into_text(),
    )))
}

fn text(path: &str, key: &str, node: &Node) -> Result<String> {
    node.scalar_text()
        .map(str::to_owned)
        .ok_or_else(|| type_error(path, key, node, "a text value"))
}

fn flag(path: &str, key: &str, node: &Node) -> Result<bool> {
    match node.value() {
        Ok(Value::Bool(value)) => Ok(value),
        _ => Err(type_error(path, key, node, "true or false")),
    }
}

fn count(path: &str, key: &str, node: &Node) -> Result<usize> {
    match node.value() {
        Ok(Value::Integer(value)) => {
            usize::try_from(value).map_err(|_| type_error(path, key, node, "a whole number"))
        }
        _ => Err(type_error(path, key, node, "a whole number")),
    }
}

/// Returns a text value or the items of a list of text values.
fn texts(path: &str, key: &str, node: &Node) -> Result<Vec<String>> {
    match &node.kind {
        Kind::Sequence(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(text(path, key, item)?);
            }
            Ok(out)
        }
        Kind::Scalar { text: value, .. } if value.is_empty() => Ok(Vec::new()),
        _ => Ok(vec![text(path, key, node)?]),
    }
}

/// Returns the entries of a map of text values. A list value gives its
/// items joined with `, `.
fn text_map(path: &str, key: &str, node: &Node) -> Result<Vec<(String, String)>> {
    let Kind::Mapping(entries) = &node.kind else {
        return Err(type_error(path, key, node, "a mapping"));
    };
    entries
        .iter()
        .map(|(name, value)| {
            let name = name.scalar_text().unwrap_or_default().to_owned();
            let entry_key = weavon_ast::join_text!(key, ".", name);
            let value = match &value.kind {
                Kind::Sequence(_) => texts(path, &entry_key, value)?.join(", "),
                _ => text(path, &entry_key, value)?,
            };
            Ok((name, value))
        })
        .collect()
}

/// Returns the JSON and Lua filter paths of a `filters` value. An entry is
/// a path or a map with `path` and `type`.
fn filter_paths(path: &str, node: &Node) -> Result<(Vec<String>, Vec<String>)> {
    let items: Vec<&Node> = match &node.kind {
        Kind::Sequence(items) => items.iter().collect(),
        _ => vec![node],
    };
    let (mut json, mut lua) = (Vec::new(), Vec::new());
    for item in items {
        let (file, kind) = match &item.kind {
            Kind::Mapping(_) => {
                let file = item.get("path").ok_or_else(|| {
                    type_error(path, "filters", item, "a path or a map with `path`")
                })?;
                let file = text(path, "filters", file)?;
                let kind = item
                    .get("type")
                    .and_then(Node::scalar_text)
                    .map(str::to_owned);
                (file, kind)
            }
            _ => (text(path, "filters", item)?, None),
        };
        let is_lua = match kind.as_deref() {
            Some("lua") => true,
            Some(_) => false,
            None => file.ends_with(".lua"),
        };
        if is_lua {
            lua.push(file);
        } else {
            json.push(file);
        }
    }
    Ok((json, lua))
}

/// Known keys inside a `targets.<format>` mapping.
const TARGET_KEYS: &[&str] = &[
    "output-file",
    "preset",
    "standard",
    "css",
    "search",
    "template",
    "reference-doc",
    "toc",
    "number-sections",
    "syntax-definitions",
];

/// Parses `targets` as either a list (`[pdf, epub, docx, html]`) or a map
/// (`pdf: { preset: book, standard: "a-2u,ua-1" }`).
fn parse_targets(path: &str, node: &Node, warnings: &mut Vec<String>) -> Result<Vec<TargetConfig>> {
    match &node.kind {
        Kind::Sequence(items) => {
            let mut targets = Vec::with_capacity(items.len());
            for item in items {
                match &item.kind {
                    Kind::Mapping(entries) if entries.len() == 1 => {
                        let (name, body) = &entries[0];
                        let format = text(path, "targets", name)?;
                        targets.push(parse_target_body(path, format, body, warnings)?);
                    }
                    Kind::Mapping(_) => {
                        let fmt_node = item.get("format").ok_or_else(|| {
                            type_error(
                                path,
                                "targets",
                                item,
                                "a target format name or a map with `format`",
                            )
                        })?;
                        let format = text(path, "targets.format", fmt_node)?;
                        targets.push(parse_target_body(path, format, item, warnings)?);
                    }
                    _ => {
                        let format = text(path, "targets", item)?;
                        targets.push(TargetConfig {
                            format,
                            ..TargetConfig::default()
                        });
                    }
                }
            }
            Ok(targets)
        }
        Kind::Mapping(entries) => {
            let mut targets = Vec::with_capacity(entries.len());
            for (name, body) in entries {
                let format = text(path, "targets", name)?;
                targets.push(parse_target_body(path, format, body, warnings)?);
            }
            Ok(targets)
        }
        Kind::Scalar { text: value, .. } if value.trim().is_empty() => Ok(Vec::new()),
        _ => Err(type_error(
            path,
            "targets",
            node,
            "a list of target names or a mapping",
        )),
    }
}

fn parse_target_body(
    path: &str,
    format: String,
    node: &Node,
    warnings: &mut Vec<String>,
) -> Result<TargetConfig> {
    let mut cfg = TargetConfig {
        format: format.clone(),
        ..TargetConfig::default()
    };
    let entries = match &node.kind {
        Kind::Mapping(entries) => entries,
        Kind::Scalar { text: value, .. } if value.trim().is_empty() || value.trim() == "null" => {
            return Ok(cfg);
        }
        _ => {
            return Err(type_error(
                path,
                &weavon_ast::join_text!("targets.", format),
                node,
                "a mapping",
            ));
        }
    };
    for (k_node, v_node) in entries {
        let key = k_node.scalar_text().unwrap_or_default();
        let full_key = weavon_ast::join_text!("targets.", format, ".", key);
        weavon_ast::match_name! { key,
            "format" => {},
            "output-file" => cfg.output_file = Some(text(path, &full_key, v_node)?),
            "preset" | "pdf-preset" => cfg.preset = Some(text(path, &full_key, v_node)?),
            "standard" | "pdf-standard" => {
                let items = texts(path, &full_key, v_node)?;
                cfg.standard = Some(items.join(","));
            },
            "css" => cfg.css = texts(path, &full_key, v_node)?,
            "search" => cfg.search = Some(flag(path, &full_key, v_node)?),
            "template" => cfg.template = Some(text(path, &full_key, v_node)?),
            "reference-doc" => cfg.reference_doc = Some(text(path, &full_key, v_node)?),
            "toc" | "table-of-contents" => cfg.toc = Some(flag(path, &full_key, v_node)?),
            "number-sections" => cfg.number_sections = Some(flag(path, &full_key, v_node)?),
            "syntax-definitions" | "syntax_definitions" | "syntax-definition" => {
                cfg.syntax_definitions = texts(path, &full_key, v_node)?;
            },
            _ => {
                let mut warning = format!(
                    "{path}: line {}: unknown key `{full_key}`",
                    v_node.mark.line
                );
                if let Some(near) = did_you_mean(key, TARGET_KEYS.iter().copied()) {
                    warning.push_str(&format!(". Did you mean `{near}`?"));
                }
                warnings.push(warning);
            }
        }
    }
    Ok(cfg)
}

/// Applies one key. A key that this type does not hold, for example a
/// Pandoc defaults key such as `toc`, has no effect here.
pub(super) fn apply(
    config: &mut ExtendedConfig,
    key: &str,
    node: &Node,
    origin: &ConfigOrigin,
    path: &str,
) -> Result<()> {
    weavon_ast::match_name! { key,
        "pdf-preset" => config.pdf_preset = Some(text(path, key, node)?),
        "pdf-standard" => config.pdf_standard = Some(texts(path, key, node)?.join(",")),
        "pdf-fallback" => config.pdf_fallback = Some(pdf_fallback(path, key, node)?),
        "docx-live-fields" => config.docx_live_fields = Some(flag(path, key, node)?),
        "lint" => config.lint_rules = lint_rules(path, key, node)?,
        _ => return apply_base(&mut config.base, key, node, origin, path),
    }
    config.base.origins.insert(key.to_owned(), origin.clone());
    Ok(())
}

fn apply_base(
    config: &mut ResolvedConfig,
    key: &str,
    node: &Node,
    origin: &ConfigOrigin,
    path: &str,
) -> Result<()> {
    let name = weavon_ast::match_name! { key,
        "from" | "reader" => {
            config.from = Some(text(path, key, node)?);
            "from"
        },
        "to" | "writer" => {
            config.to = Some(text(path, key, node)?);
            "to"
        },
        "standalone" => {
            config.standalone = Some(flag(path, key, node)?);
            key
        },
        "output-file" => {
            config.output_file = Some(text(path, key, node)?);
            key
        },
        "output-dir" => {
            config.output_dir = Some(text(path, key, node)?);
            key
        },
        "title" => {
            config.title = Some(text(path, key, node)?);
            key
        },
        "author" => {
            config.author = texts(path, key, node)?;
            key
        },
        "chapters" => {
            config.chapters = texts(path, key, node)?;
            key
        },
        "targets" => {
            config.targets = parse_targets(path, node, &mut config.unknown_key_warnings)?;
            key
        },
        "search" => {
            config.search = Some(flag(path, key, node)?);
            key
        },
        "citeproc" => {
            config.citeproc = Some(flag(path, key, node)?);
            key
        },
        "toc" | "table-of-contents" => {
            config.toc = Some(flag(path, key, node)?);
            "toc"
        },
        "number-sections" => {
            config.number_sections = Some(flag(path, key, node)?);
            key
        },
        "pdf-engine" => {
            config.pdf_engine = Some(text(path, key, node)?);
            key
        },
        "include-in-header" => {
            config.include_in_header = texts(path, key, node)?;
            key
        },
        "css" => {
            config.css = texts(path, key, node)?;
            key
        },
        "template" => {
            config.template = Some(text(path, key, node)?);
            key
        },
        "syntax-definitions" | "syntax_definitions" | "syntax-definition" => {
            config.syntax_definitions = texts(path, key, node)?;
            "syntax-definitions"
        },
        "columns" => {
            config.columns = Some(count(path, key, node)?);
            key
        },
        "wrap" => {
            config.wrap = Some(text(path, key, node)?);
            key
        },
        "clean" => {
            config.clean = Some(flag(path, key, node)?);
            key
        },
        "main-content" => {
            config.main_content = Some(flag(path, key, node)?);
            key
        },
        "base-url" => {
            config.base_url = Some(text(path, key, node)?);
            key
        },
        "diagnostics" => {
            config.diagnostics = Some(text(path, key, node)?);
            key
        },
        "filter-api" => {
            config.filter_api = Some(filter_api(path, key, node)?);
            key
        },
        "compat" => return Err(compat_error(path, node)),
        "jobs" => {
            config.jobs = Some(count(path, key, node)?);
            key
        },
        "keep-going" => {
            config.keep_going = Some(flag(path, key, node)?);
            key
        },
        "emit-llms-txt" => {
            config.emit_llms_txt = Some(flag(path, key, node)?);
            key
        },
        "optimize-assets" | "optimize_assets" => {
            config.optimize_assets = Some(flag(path, key, node)?);
            "optimize-assets"
        },
        "max-image-width" | "max_image_width" => {
            config.max_image_width = Some(max_image_width(path, key, node)?);
            "max-image-width"
        },
        "csl" => {
            config.csl = Some(text(path, key, node)?);
            key
        },
        "reference-doc" => {
            config.reference_doc = Some(text(path, key, node)?);
            key
        },
        "bibliography" => {
            config.bibliography = texts(path, key, node)?;
            key
        },
        "filters" => return apply_filters(config, node, origin, path),
        "lua-filters" => return apply_lua_filters(config, key, node, origin, path),
        "metadata" | "variables" => return apply_text_map(config, key, node, origin, path),
        _ => {
            warn_unknown_key(config, key, node, path);
            return Ok(());
        }
    };
    config.origins.insert(name.to_owned(), origin.clone());
    Ok(())
}

fn lint_rules(path: &str, key: &str, node: &Node) -> Result<Vec<(String, RuleLevel)>> {
    let Kind::Mapping(entries) = &node.kind else {
        return Err(type_error(path, key, node, "a mapping"));
    };
    let mut levels = Vec::new();
    for (name, value) in entries {
        if name.scalar_text() != Some("rules") {
            return Err(type_error(
                path,
                key,
                name,
                "a mapping with the key `rules`",
            ));
        }
        let Kind::Mapping(rules) = &value.kind else {
            return Err(type_error(path, "lint.rules", value, "a mapping"));
        };
        for (rule, level) in rules {
            let code = rule.scalar_text().unwrap_or_default().to_ascii_uppercase();
            let rule_key = weavon_ast::join_text!("lint.rules.", code);
            if !crate::lint::is_known_rule(&code) {
                return Err(type_error(
                    path,
                    &rule_key,
                    rule,
                    "a rule from W001 to W010",
                ));
            }
            let level = match level.scalar_text() {
                Some("off") => RuleLevel::Off,
                Some("warning") => RuleLevel::Warning,
                Some("error") => RuleLevel::Error,
                _ => return Err(type_error(path, &rule_key, level, "off, warning or error")),
            };
            match levels.iter_mut().find(|(known, _)| *known == code) {
                Some(entry) => entry.1 = level,
                None => levels.push((code, level)),
            }
        }
    }
    Ok(levels)
}

fn pdf_fallback(path: &str, key: &str, node: &Node) -> Result<PdfFallback> {
    let value = text(path, key, node)?;
    PdfFallback::parse(&value).ok_or_else(|| {
        BoxError(Box::new(Error::Option(
            format!(
                "{path}: line {}: unknown `pdf-fallback` value '{value}'. The values are off, fragment and document.",
                node.mark.line
            )
            .into_text(),
        )))
    })
}

fn filter_api(path: &str, key: &str, node: &Node) -> Result<String> {
    let value = text(path, key, node)?;
    let normalized = value.trim();
    if !matches!(normalized, "1.22" | "1.23") {
        return Err(Error::Option(
            format!(
                "{path}: line {}: unknown `filter-api` value '{value}'. The values are 1.22 and 1.23.",
                node.mark.line
            )
            .into_text(),
        )
        .into());
    }
    Ok(normalized.to_owned())
}

fn compat_error(path: &str, node: &Node) -> BoxError {
    Error::Option(format!(
        "{path}: line {}: `compat` is not permitted in a project file. The program selects the mode before it reads the file, so use --compat or WEAVON_COMPAT.",
        node.mark.line
    ).into_text()).into()
}

fn max_image_width(path: &str, key: &str, node: &Node) -> Result<u32> {
    let px = count(path, key, node)?;
    u32::try_from(px)
        .ok()
        .filter(|&w| (1..=16_384).contains(&w))
        .ok_or_else(|| type_error(path, key, node, "a whole number between 1 and 16384"))
}

fn apply_filters(
    config: &mut ResolvedConfig,
    node: &Node,
    origin: &ConfigOrigin,
    path: &str,
) -> Result<()> {
    let (json, lua) = filter_paths(path, node)?;
    config.filters = json;
    config.lua_filters = lua;
    config.origins.remove("lua-filters");
    if config.filters.is_empty() && config.lua_filters.is_empty() {
        config.origins.remove("filters");
        return Ok(());
    }
    config.origins.insert("filters".to_owned(), origin.clone());
    Ok(())
}

fn apply_lua_filters(
    config: &mut ResolvedConfig,
    key: &str,
    node: &Node,
    origin: &ConfigOrigin,
    path: &str,
) -> Result<()> {
    config.lua_filters = texts(path, key, node)?;
    if config.filters.is_empty() {
        config.origins.remove("filters");
    }
    if config.lua_filters.is_empty() {
        config.origins.remove("lua-filters");
        return Ok(());
    }
    config.origins.insert(key.to_owned(), origin.clone());
    Ok(())
}

fn apply_text_map(
    config: &mut ResolvedConfig,
    key: &str,
    node: &Node,
    origin: &ConfigOrigin,
    path: &str,
) -> Result<()> {
    for (name, value) in text_map(path, key, node)? {
        config
            .origins
            .insert(weavon_ast::join_text!(key, ".", name), origin.clone());
        let map = if key == "metadata" {
            &mut config.metadata
        } else {
            &mut config.variables
        };
        map.insert(name, value);
    }
    Ok(())
}

fn warn_unknown_key(config: &mut ResolvedConfig, key: &str, node: &Node, path: &str) {
    if !KNOWN_KEYS.split(' ').any(|k| k == key) {
        let mut warning = format!("{path}: line {}: unknown key `{key}`", node.mark.line);
        if let Some(near) = did_you_mean(key, KNOWN_KEYS.split(' ')) {
            warning.push_str(&weavon_ast::join_text!(". Did you mean `", near, "`?"));
        }
        config.unknown_key_warnings.push(warning);
    }
}

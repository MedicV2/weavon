//! The command line and the configuration of `weavon build`.

use super::*;
use crate::CliResult;
use crate::native::FilterApiVersion;
use crate::native::config::Applied;
use crate::settings::Filter;

/// Options extracted for multi-target project / book builds.
#[derive(Default)]
pub(super) struct BookCli {
    pub(super) targets: Vec<String>,
    pub(super) config: Option<String>,
    pub(super) profile: Option<String>,
    pub(super) output_dir: Option<String>,
    pub(super) jobs: Option<usize>,
    pub(super) keep_going: bool,
    pub(super) no_config: bool,
    pub(super) clean: bool,
    pub(super) clean_output: bool,
    clean_markup: bool,
    pub(super) force: bool,
    pub(super) sandbox: bool,
    pub(super) offline: bool,
    pdf_preset: Option<String>,
    pdf_standard: Option<String>,
    pub(super) optimize_assets: bool,
    pub(super) max_image_width: Option<u32>,
    pub(super) cache_dir: Option<String>,
    pub(super) no_cache: bool,
    pub(super) verbose: bool,
    pub(super) json_summary: bool,
    pub(super) json: crate::JsonMode,
    pub(super) from: Option<String>,
    pub(super) metadata: Vec<(String, String)>,
    pub(super) variables: Vec<(String, String)>,
    pub(super) template: Option<String>,
    pub(super) csl: Option<String>,
    pub(super) bibliography: Vec<String>,
    pub(super) reference_doc: Option<String>,
    pub(super) css: Vec<String>,
    pub(super) syntax_definitions: Vec<String>,
    pub(super) filters: Vec<Filter>,
    pub(super) filter_api: Option<FilterApiVersion>,
    pub(super) toc: Option<bool>,
    pub(super) number_sections: Option<bool>,
    pub(super) positionals: Vec<String>,
    pub(super) has_legacy_flags: bool,
    pub(super) unsupported_book_option: Option<String>,
    pub(super) unknown_option: Option<String>,
}

fn parse_key_value_arg(raw: &str) -> (String, String) {
    if let Some((k, v)) = raw.split_once('=') {
        (k.to_owned(), v.to_owned())
    } else if let Some((k, v)) = raw.split_once(':') {
        (k.to_owned(), v.to_owned())
    } else {
        (raw.to_owned(), "true".to_owned())
    }
}

pub(super) fn scan_build_args(arguments: &[String]) -> CliResult<BookCli> {
    let mut cli = BookCli::default();
    let mut iter = arguments.iter();
    let mut only_pos = false;
    while let Some(arg) = iter.next() {
        if only_pos || arg == "-" || !arg.starts_with('-') {
            cli.positionals.push(arg.clone());
        } else if arg == "--" {
            only_pos = true;
        } else if let Some(long) = arg.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((k, v)) => (k, Some(v)),
                None => (long, None),
            };
            scan_long_option(&mut cli, name, inline, &mut iter)?;
        } else {
            scan_short_option(&mut cli, arg, &mut iter)?;
        }
    }
    Ok(cli)
}

fn next_val(
    name: &str,
    inline: Option<&str>,
    it: &mut std::slice::Iter<'_, String>,
) -> CliResult<String> {
    match inline {
        Some(v) => Ok(v.to_owned()),
        None => it.next().cloned().ok_or_else(|| {
            crate::opt_err_fmt(format_args!(
                "weavon build: option `{name}' requires an argument"
            ))
            .into()
        }),
    }
}

fn scan_long_option(
    cli: &mut BookCli,
    name: &str,
    inline: Option<&str>,
    iter: &mut std::slice::Iter<'_, String>,
) -> CliResult<()> {
    weavon::ast::match_name! { name,
        "target" => cli.targets.push(next_val("--target", inline, iter)?),
        "config" => cli.config = Some(next_val("--config", inline, iter)?),
        "profile" => cli.profile = Some(next_val("--profile", inline, iter)?),
        "output-dir" => cli.output_dir = Some(next_val("--output-dir", inline, iter)?),
        "jobs" => {
            let raw = next_val("--jobs", inline, iter)?;
            cli.jobs = Some(crate::native::parse_jobs(&raw)?);
        },
        "keep-going" => cli.keep_going = true,
        "no-config" => cli.no_config = true,
        "trust-config" => {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon build: {}",
                crate::native::hints::TRUST_CONFIG_REMOVED
            ))
            .into());
        },
        "clean" => cli.clean = true,
        "clean-output" => cli.clean_output = true,
        "clean-markup" => {
            cli.clean_markup = true;
            cli.has_legacy_flags = true;
        },
        "force" => cli.force = true,
        "sandbox" => {
            cli.sandbox = !inline.is_some_and(|v| v.eq_ignore_ascii_case("false"));
        },
        "offline" => cli.offline = true,
        "pdf-preset" => {
            let raw = next_val("--pdf-preset", inline, iter)?;
            cli.pdf_preset = Some(crate::native::parse_pdf_preset(&raw)?);
        },
        "pdf-standard" => {
            let raw = next_val("--pdf-standard", inline, iter)?;
            cli.pdf_standard = Some(crate::native::parse_pdf_standard(&raw)?);
        },
        "optimize-assets" => cli.optimize_assets = true,
        "max-image-width" => {
            let raw = next_val("--max-image-width", inline, iter)?;
            cli.max_image_width = Some(crate::native::parse_max_image_width(&raw)?);
        },
        "cache-dir" => cli.cache_dir = Some(next_val("--cache-dir", inline, iter)?),
        "no-cache" => cli.no_cache = true,
        "verbose" => cli.verbose = true,
        "diagnostics" => {
            let raw = next_val("--diagnostics", inline, iter)?;
            if raw.eq_ignore_ascii_case("json") {
                cli.json_summary = true;
            }
        },
        "from" | "read" => {
            cli.from = Some(next_val(&weavon_data::concat2("--", name), inline, iter)?);
        },
        "metadata" => {
            let raw = next_val("--metadata", inline, iter)?;
            cli.metadata.push(parse_key_value_arg(&raw));
        },
        "variable" => {
            let raw = next_val("--variable", inline, iter)?;
            cli.variables.push(parse_key_value_arg(&raw));
        },
        "template" => {
            cli.template = Some(next_val("--template", inline, iter)?);
        },
        "csl" => {
            cli.csl = Some(next_val("--csl", inline, iter)?);
        },
        "bibliography" => {
            cli.bibliography
                .push(next_val("--bibliography", inline, iter)?);
        },
        "reference-doc" => {
            cli.reference_doc = Some(next_val("--reference-doc", inline, iter)?);
        },
        "css" => {
            cli.css.push(next_val("--css", inline, iter)?);
        },
        "syntax-definition" | "syntax-definitions" => {
            cli.syntax_definitions
                .push(next_val(&weavon_data::concat2("--", name), inline, iter)?);
        },
        "filter" => cli
            .filters
            .push(Filter::Json(next_val("--filter", inline, iter)?)),
        "lua-filter" => {
            cli.filters
                .push(Filter::Lua(next_val("--lua-filter", inline, iter)?));
        },
        "filter-api" => {
            let raw = next_val("--filter-api", inline, iter)?;
            cli.filter_api = Some(crate::native::parse_filter_api(&raw)?);
        },
        "toc" | "table-of-contents" => {
            cli.toc = Some(parse_inline_bool(
                &weavon_data::concat2("--", name),
                inline,
            )?);
        },
        "no-toc" => {
            cli.toc = Some(false);
        },
        "number-sections" => {
            cli.number_sections = Some(parse_inline_bool("--number-sections", inline)?);
        },
        "to" | "write" | "output" | "base-url" | "include-root" | "diagram-cache"
        | "citations-lockfile" | "resolve-citations" | "pdf-fallback" => {
            cli.has_legacy_flags = true;
            if cli.unsupported_book_option.is_none() {
                cli.unsupported_book_option = Some(weavon_data::concat2("--", name));
            }
            if inline.is_none() {
                let _ = iter.next();
            }
        },
        "standalone"
        | "main-content"
        | "emit-llms-txt"
        | "math-svg"
        | "docx-live-fields"
        | "allow-include-outside"
        | "print-config" => {
            cli.has_legacy_flags = true;
            if cli.unsupported_book_option.is_none() {
                cli.unsupported_book_option = Some(weavon_data::concat2("--", name));
            }
        },
        _ => {
            cli.has_legacy_flags = true;
            if cli.unknown_option.is_none() {
                cli.unknown_option = Some(weavon_data::concat2("--", name));
            }
        }
    }
    Ok(())
}

/// A short option can have an attached value, as in `-j4`, `-fgfm` and
/// `-Mtitle=Draft`.
fn scan_short_option(
    cli: &mut BookCli,
    arg: &str,
    iter: &mut std::slice::Iter<'_, String>,
) -> CliResult<()> {
    let short = arg.at(1..);
    let mut chars = short.chars();
    let Some(first) = chars.next() else {
        return Ok(());
    };
    let rest = chars.as_str();
    let take_short_val =
        |flag: &str, rest: &str, it: &mut std::slice::Iter<'_, String>| -> CliResult<String> {
            if !rest.is_empty() {
                Ok(rest.to_owned())
            } else {
                next_val(flag, None, it)
            }
        };
    match first {
        'j' => {
            let raw = take_short_val("-j", rest, iter)?;
            cli.jobs = Some(crate::native::parse_jobs(&raw)?);
        }
        'f' | 'r' => {
            cli.from = Some(take_short_val(
                &weavon::ast::join_text!("-", first),
                rest,
                iter,
            )?);
        }
        'M' => {
            let raw = take_short_val("-M", rest, iter)?;
            cli.metadata.push(parse_key_value_arg(&raw));
        }
        'V' => {
            let raw = take_short_val("-V", rest, iter)?;
            cli.variables.push(parse_key_value_arg(&raw));
        }
        'c' => {
            cli.css.push(take_short_val("-c", rest, iter)?);
        }
        'F' => {
            cli.filters
                .push(Filter::Json(take_short_val("-F", rest, iter)?));
        }
        'L' => {
            cli.filters
                .push(Filter::Lua(take_short_val("-L", rest, iter)?));
        }
        'N' if rest.is_empty() => {
            cli.number_sections = Some(true);
        }
        't' | 'w' | 'o' | 'd' => {
            cli.has_legacy_flags = true;
            if cli.unsupported_book_option.is_none() {
                cli.unsupported_book_option = Some(weavon::ast::join_text!("-", first));
            }
            if rest.is_empty() {
                let _ = iter.next();
            }
        }
        's' if rest.is_empty() => {
            cli.has_legacy_flags = true;
            if cli.unsupported_book_option.is_none() {
                cli.unsupported_book_option = Some("-s".to_owned());
            }
        }
        _ => {
            cli.has_legacy_flags = true;
            if cli.unknown_option.is_none() {
                cli.unknown_option = Some(arg.to_owned());
            }
        }
    }
    Ok(())
}

pub(super) fn load_raw_book_config(
    cli: &BookCli,
    host: &mut dyn weavon::Host,
) -> CliResult<Option<crate::native::config::Loaded>> {
    let native = crate::native::NativeSettings {
        config: cli.config.clone(),
        profile: cli.profile.clone(),
        no_config: cli.no_config,
        ..Default::default()
    };
    crate::native::config::load(&native, cli.sandbox, &cli.positionals, None, host)
        .map_err(Into::into)
}

fn parse_inline_bool(flag: &str, inline: Option<&str>) -> CliResult<bool> {
    match inline {
        None => Ok(true),
        Some(v) if v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes") || v == "1" => {
            Ok(true)
        }
        Some(v) if v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("no") || v == "0" => {
            Ok(false)
        }
        Some(v) => Err(crate::opt_err_fmt(format_args!(
            "weavon build: invalid value '{v}' for {flag} (use true or false)."
        ))
        .into()),
    }
}

pub(super) fn resolve_book_pdf_css_paths(config: &mut ResolvedConfig) {
    let project_dir = config
        .config_path
        .as_deref()
        .map(crate::native::config::parent_folder)
        .unwrap_or_else(|| ".".to_owned());
    for map in [&mut config.metadata, &mut config.variables] {
        if let Some(value) = map.get_mut("pdf-css") {
            let trimmed = value.trim();
            if !trimmed.contains('{')
                && trimmed.to_ascii_lowercase().ends_with(".css")
                && !Path::new(trimmed).is_absolute()
            {
                *value = join(&project_dir, trimmed);
            }
        }
    }
}

pub(super) fn apply_book_trust_policy(loaded: crate::native::config::Loaded) -> CliResult<Applied> {
    let name = loaded.name().to_owned();
    let applied = loaded.apply_trust();
    match applied.refusal {
        Some(Refusal::Changed(what)) if !applied.skipped.is_empty() => Err(crate::opt_err_fmt(
            format_args!("weavon build: {what}, so the build stops."),
        ).into()),
        Some(_) if !applied.skipped.is_empty() => Err(crate::opt_err_fmt(format_args!(
            "weavon build: refused to build with skipped settings from {name} (which would produce incomplete output).\nhint: run 'weavon trust' to trust {name} and its scripts, or pass '--config {name}' to trust it for one build"
        )).into()),
        _ => Ok(applied),
    }
}

pub(super) fn check_book_settings(config: &ExtendedConfig) -> CliResult<()> {
    let ExtendedConfig {
        base,
        pdf_preset,
        pdf_standard,
        pdf_fallback,
        docx_live_fields,
        ..
    } = config;
    let ResolvedConfig {
        from: _,
        chapters: _,
        targets: _,
        title: _,
        author: _,
        output_file: _,
        output_dir: _,
        search: _,
        citeproc: _,
        toc: _,
        number_sections: _,
        css: _,
        template: _,
        syntax_definitions: _,
        csl: _,
        reference_doc: _,
        bibliography: _,
        metadata: _,
        variables: _,
        optimize_assets: _,
        max_image_width: _,
        jobs: _,
        keep_going: _,
        config_path,
        origins: _,
        available_profiles: _,
        unknown_key_warnings: _,
        compat: _,
        to,
        standalone,
        pdf_engine,
        include_in_header,
        columns,
        wrap,
        clean,
        main_content,
        base_url,
        diagnostics,
        filter_api: _,
        emit_llms_txt,
        filters: _,
        lua_filters: _,
    } = base;
    let name = config_path
        .as_deref()
        .and_then(|path| path.rsplit(['/', '\\']).next())
        .unwrap_or("weavon.yaml");
    let unused: Vec<&str> = [
        ("to", to.is_some()),
        ("standalone", standalone.is_some()),
        ("pdf-engine", pdf_engine.is_some()),
        ("pdf-preset", pdf_preset.is_some()),
        ("pdf-standard", pdf_standard.is_some()),
        ("pdf-fallback", pdf_fallback.is_some()),
        ("docx-live-fields", docx_live_fields.is_some()),
        ("include-in-header", !include_in_header.is_empty()),
        ("columns", columns.is_some()),
        ("wrap", wrap.is_some()),
        ("clean", clean.is_some()),
        ("main-content", main_content.is_some()),
        ("base-url", base_url.is_some()),
        ("diagnostics", diagnostics.is_some()),
        ("emit-llms-txt", emit_llms_txt.is_some()),
    ]
    .into_iter()
    .filter_map(|(key, set)| set.then_some(key))
    .collect();
    if !unused.is_empty() {
        note(&format!(
            "[WARNING] {name}: a book with 'targets' does not use '{}'",
            unused.join("', '")
        ));
    }
    Ok(())
}

pub(super) fn apply_book_cli_overrides(config: &mut ResolvedConfig, cli: &BookCli) {
    if let Some(from) = &cli.from {
        config.from = Some(from.clone());
    }
    for (k, v) in &cli.metadata {
        if k == "title" {
            config.title = Some(v.clone());
        }
        config.metadata.insert(k.clone(), v.clone());
    }
    for (k, v) in &cli.variables {
        config.variables.insert(k.clone(), v.clone());
    }
    if let Some(tpl) = &cli.template {
        config.template = Some(tpl.clone());
        for target in &mut config.targets {
            target.template = None;
        }
    }
    if let Some(csl) = &cli.csl {
        config.csl = Some(csl.clone());
    }
    if !cli.bibliography.is_empty() {
        config.bibliography.extend(cli.bibliography.iter().cloned());
    }
    if let Some(ref_doc) = &cli.reference_doc {
        config.reference_doc = Some(ref_doc.clone());
        for target in &mut config.targets {
            target.reference_doc = None;
        }
    }
    if !cli.css.is_empty() {
        config.css.extend(cli.css.iter().cloned());
        for target in &mut config.targets {
            if !target.css.is_empty() {
                target.css.extend(cli.css.iter().cloned());
            }
        }
    }
    if !cli.syntax_definitions.is_empty() {
        config
            .syntax_definitions
            .extend(cli.syntax_definitions.iter().cloned());
    }
    if let Some(toc) = cli.toc {
        config.toc = Some(toc);
        for target in &mut config.targets {
            target.toc = Some(toc);
        }
    }
    if let Some(number_sections) = cli.number_sections {
        config.number_sections = Some(number_sections);
        for target in &mut config.targets {
            target.number_sections = Some(number_sections);
        }
    }
}

pub(super) fn resolve_targets(
    cli: &BookCli,
    config: &ResolvedConfig,
) -> CliResult<Vec<TargetConfig>> {
    let mut requested: Vec<String> = Vec::new();
    for raw in &cli.targets {
        for part in raw.split(',') {
            let token = part.trim().to_ascii_lowercase();
            if token.is_empty() {
                return Err(crate::opt_err("weavon build: empty target in --target.").into());
            }
            requested.push(token);
        }
    }
    let mut selected: Vec<TargetConfig> = Vec::new();
    let normalize_target = |mut target: TargetConfig| -> Result<TargetConfig> {
        let norm = target.format.trim().to_ascii_lowercase();
        if norm != FormatId::Pdf && formats::writer_with_mode(&norm, CompatMode::Native).is_none() {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon build: unknown target format '{norm}'."
            )));
        }
        target.format = norm.clone();
        if norm == FormatId::Pdf {
            if let Some(preset) = &cli.pdf_preset {
                target.preset = Some(preset.clone());
            }
            if let Some(std_val) = &cli.pdf_standard {
                target.standard = Some(std_val.clone());
            }
        }
        Ok(target)
    };

    if requested.is_empty() {
        if config.targets.is_empty() {
            let fallback = config
                .to
                .as_ref()
                .map_or_else(|| "html".to_owned(), |f| f.as_str().to_owned());
            selected.push(normalize_target(TargetConfig {
                format: fallback,
                ..TargetConfig::default()
            })?);
        } else {
            for target in &config.targets {
                selected.push(normalize_target(target.clone())?);
            }
        }
    } else {
        let mut used_config: Vec<usize> = Vec::new();
        let mut seen_cli_ad_hoc: HashSet<String> = HashSet::new();
        for req in requested {
            if req == "all" {
                if config.targets.is_empty() {
                    let fallback = config
                        .to
                        .as_ref()
                        .map_or_else(|| "html".to_owned(), |f| f.as_str().to_owned());
                    if seen_cli_ad_hoc.insert(fallback.to_ascii_lowercase()) {
                        selected.push(normalize_target(TargetConfig {
                            format: fallback,
                            ..TargetConfig::default()
                        })?);
                    }
                } else {
                    for (idx, target) in config.targets.iter().enumerate() {
                        if !used_config.contains(&idx) {
                            used_config.push(idx);
                            selected.push(normalize_target(target.clone())?);
                        }
                    }
                }
                continue;
            }
            let mut matched_any = false;
            for (idx, target) in config.targets.iter().enumerate() {
                if target.format.eq_ignore_ascii_case(&req) {
                    matched_any = true;
                    if !used_config.contains(&idx) {
                        used_config.push(idx);
                        selected.push(normalize_target(target.clone())?);
                    }
                }
            }
            if !matched_any && seen_cli_ad_hoc.insert(req.clone()) {
                selected.push(normalize_target(TargetConfig {
                    format: req,
                    ..TargetConfig::default()
                })?);
            }
        }
    }
    if selected.is_empty() {
        return Err(crate::opt_err("weavon build: no targets selected.").into());
    }
    Ok(selected)
}

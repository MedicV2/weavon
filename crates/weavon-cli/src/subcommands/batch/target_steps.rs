//! The steps that each target of a book runs on its own copy of the book
//! before the writer. The diagrams and the charts come first, then the
//! filters.

use super::*;
use crate::CliResult;
use crate::convert::SandboxHost;
use crate::native::trust::TrustedScripts;
use crate::settings::Filter;
use weavon::shared::IntoText;

pub(super) struct BookFilters {
    settings: Settings,
    chapters: Vec<String>,
    citeproc_from: weavon::Text,
    toc: Option<bool>,
    number_sections: Option<bool>,
    data_dir: String,
}

impl BookFilters {
    pub(super) fn new(
        config: &ResolvedConfig,
        cli: &BookCli,
        scripts: Option<Arc<TrustedScripts>>,
        chapters: &[String],
    ) -> Self {
        let settings = Settings {
            sandbox: cli.sandbox,
            filters: config
                .filters
                .iter()
                .cloned()
                .map(Filter::Json)
                .chain(config.lua_filters.iter().cloned().map(Filter::Lua))
                .chain(cli.filters.iter().cloned())
                .collect(),
            native: crate::native::NativeSettings {
                mode: CompatMode::Native,
                offline: cli.offline || crate::native::offline_from_env(),
                trusted: scripts,
                filter_api: cli.filter_api.or_else(|| {
                    config
                        .filter_api
                        .as_deref()
                        .and_then(crate::native::FilterApiVersion::parse)
                }),
                ..Default::default()
            },
            ..Settings::default()
        };
        let from = config.from.as_deref().unwrap_or("markdown");
        BookFilters {
            settings,
            chapters: chapters.to_vec(),
            citeproc_from: formats::format_spec_with_mode(from, CompatMode::Native).name,
            toc: config.toc,
            number_sections: config.number_sections,
            data_dir: crate::default_user_data_dir(),
        }
    }

    pub(super) fn run(
        &self,
        doc: Pandoc,
        target: &TargetConfig,
        output_path: &Path,
        extensions: Extensions,
        context: &mut Context,
    ) -> Result<Pandoc> {
        if self.settings.filters.is_empty() {
            return Ok(doc);
        }
        let format = match FormatId::from_name(&target.format) {
            Some(FormatId::Pdf) => FormatId::Latex.as_str(),
            _ => target.format.as_str(),
        };
        let mut settings = self.settings.clone();
        settings.output_file = Some(output_path.to_string_lossy().into_owned());
        let mut reader_options = ReaderOptions::default();
        reader_options.extensions = extensions;
        reader_options.native_features = true;
        let mut writer_options = WriterOptions::default();
        writer_options.extensions = default_extensions(format);
        writer_options.native_features = true;
        let toc_by_default = matches!(
            FormatId::from_name(format),
            Some(
                FormatId::Html
                    | FormatId::Html5
                    | FormatId::Html4
                    | FormatId::Epub
                    | FormatId::Epub2
                    | FormatId::Epub3
            )
        );
        writer_options.table_of_contents = target.toc.or(self.toc).unwrap_or(toc_by_default);
        writer_options.number_sections = target
            .number_sections
            .or(self.number_sections)
            .unwrap_or(false);
        if let Some(scripts) = &settings.native.trusted {
            context.set_start_guard(scripts.clone());
        }
        let book_host =
            context.replace_host(filter_host(&settings, &self.chapters, &self.data_dir));
        let input_files = std::mem::replace(
            &mut context.state.input_files,
            self.chapters
                .iter()
                .map(|path| path.as_str().into_text())
                .collect(),
        );
        let output_file = std::mem::replace(
            &mut context.state.output_file,
            settings.output_file.as_deref().map(Into::into),
        );
        let data_dirs = std::mem::replace(
            &mut context.state.data_dirs,
            crate::pandoc_data_dirs()
                .into_iter()
                .map(Into::into)
                .collect(),
        );
        let filtered = crate::convert::apply_filters(
            &settings,
            &self.data_dir,
            &format.into_text(),
            &self.citeproc_from,
            doc,
            &reader_options,
            &writer_options,
            context,
        );
        context.replace_host(book_host);
        context.state.input_files = input_files;
        context.state.output_file = output_file;
        context.state.data_dirs = data_dirs;
        filtered
    }
}

fn filter_host(settings: &Settings, chapters: &[String], data_dir: &str) -> Box<dyn weavon::Host> {
    if settings.sandbox {
        Box::new(SandboxHost::new(settings, chapters, data_dir))
    } else {
        Box::new(ScopedNativeHost::new().with_network(crate::native_host(settings, &[])))
    }
}

/// Draws the diagrams and the charts of `doc` for the writer of `format`.
pub(super) fn expand_target_figures(
    doc: &mut Pandoc,
    format: &str,
    extensions: Extensions,
    canonical_project_root: &Path,
    persistent_cache: Option<&PersistentCache>,
    ctx: &mut Context,
) -> CliResult<()> {
    let Some(diag_out) = DiagramOutput::for_writer(format) else {
        return Ok(());
    };
    if extensions.contains(Extension::XDiagrams) {
        let diag_opts = DiagramOptions {
            output: diag_out,
            ..DiagramOptions::default()
        };
        expand_diagrams_with_cache(doc, &diag_opts, persistent_cache, ctx)?;
    }
    if extensions.contains(Extension::XCharts) {
        let root_str = canonical_project_root.to_string_lossy().into_owned();
        let chart_opts = ChartOptions {
            output: diag_out,
            base_dir: Some(root_str.clone()),
            root: Some(root_str),
            allow_outside_root: false,
            ..ChartOptions::default()
        };
        expand_charts(doc, &chart_opts, ctx)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filter_host_keeps_its_environment_changes_from_other_targets() {
        const NAME: &str = "WEAVON_BOOK_FILTER_HOST_TEST";
        let mut host = filter_host(&Settings::default(), &[], "");
        host.set_environment_variable(NAME, Some("1")).unwrap();
        assert_eq!(host.environment_variable(NAME).as_deref(), Some("1"));
        let mut sibling = filter_host(&Settings::default(), &[], "");
        assert_eq!(sibling.environment_variable(NAME), None);
        assert_eq!(
            weavon::Host::environment_variable(&mut weavon::NativeHost, NAME),
            None
        );
    }
}

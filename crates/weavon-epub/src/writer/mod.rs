mod chapters;
mod embed;
mod metadata;
mod nav;
mod resources;

use crate::CrateResult as Result;
use weavon_archive::media::image_size_and_mime;
use weavon_archive::zip::ArchiveWriter;
use weavon_ast::{Block, Meta, Pandoc};
use weavon_core::{BinaryWriter, Context, Error, WriterOptions};
use weavon_html::{EpubChapter, EpubVersion, write_epub_chapter};
use weavon_templates::{Context as TemplateContext, Template, Val};

use self::chapters::Chapter;
use self::metadata::{DC, Metadata, OPF};
use self::resources::{Resource, Resources, value_text};
use crate::{path, tree};

const XHTML: &str = "application/xhtml+xml";
const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";
const IBOOKS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<display_options>\n  <platform name=\"*\">\n    <option name=\"specified-fonts\">true</option>\n  </platform>\n</display_options>\n";

pub(crate) struct EpubWriter(pub EpubVersion);

impl BinaryWriter for EpubWriter {
    fn renders_template(&self) -> bool {
        true
    }

    fn write(
        &self,
        doc: &Pandoc,
        options: &WriterOptions,
        context: &mut Context,
    ) -> weavon_core::Result<Vec<u8>> {
        (write(doc, options, context, self.0)).map_err(Into::into)
    }
}

fn write(
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
    version: EpubVersion,
) -> Result<Vec<u8>> {
    let subdir = &options.epub_subdirectory;
    if !subdir.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(crate::BoxError::from(Error::EpubSubdirectory(
            subdir.clone(),
        )));
    }
    let depth = context.limits.max_nesting_depth.min(tree::STACK_DEPTH);
    tree::inspect(&doc.blocks, Some(&doc.meta), depth)?;
    let modern = version == EpubVersion::Epub3;
    let mut metadata = Metadata::new(&doc.meta, options, context, modern)?;
    let custom_template = options.template.is_some();
    let template = match &options.template {
        Some(template) => template.clone(),
        None => default_template(version, depth)?,
    };
    let mut resources = Resources::new(context.limits.max_archive_size, context.compat_mode());
    let mut doc = doc.clone();
    embed::embed_media(
        &mut doc,
        &options.html_math_method,
        version,
        &mut resources,
        context,
    )?;
    let (chapters, headings) = chapters::split(
        std::mem::take(&mut doc.blocks),
        &metadata.title_inlines,
        options,
        depth,
        context.compat_mode().is_native(),
    )?;
    let css_var = options.variables.get("css");
    let css_meta = doc.meta.get("css").map(|value| {
        Val::from_meta_value(
            value,
            &mut |blocks| weavon_layout::literal(weavon_core::shared::stringify_blocks(blocks)),
            &mut |inlines| weavon_layout::literal(weavon_core::shared::stringify(inlines)),
        )
    });
    let styles = resources::styles(css_var.or(css_meta.as_ref()), &mut resources, context)?;
    let mut fonts = Vec::new();
    for source in &options.epub_fonts {
        let font = resources::font(source, context)?;
        resources.charge(font.bytes.len())?;
        fonts.push(font);
    }
    let mut base = options.variables.clone();
    base.0.remove("epub-cover-image");
    base.insert("lang", Val::text(path::escape(&metadata.language)));
    for key in ["dir", "csl-css"] {
        if !base.0.contains_key(key)
            && let Some(value) = metadata::text(&doc.meta, key)
        {
            base.insert(
                key,
                if key == "csl-css" {
                    Val::Bool(true)
                } else {
                    Val::text(path::escape(&value))
                },
            );
        }
    }
    base.insert("abstract-title", Val::text("Abstract"));
    let page_limit = usize::try_from(context.limits.max_archive_size).unwrap_or(usize::MAX);
    let pages = Pages {
        template,
        fields: base,
        styles: &styles,
        page_limit,
        custom_template,
    };
    let rendered = render_chapters(&pages, &chapters, options, context, version, &mut resources)?;

    let cover_source = options
        .variables
        .get("epub-cover-image")
        .and_then(value_text)
        .or_else(|| metadata::text(&doc.meta, "cover-image"));
    let cover_page = if let Some(source) = cover_source.as_deref() {
        let fetched = resources::fetch(source, context)?;
        let (width, height) = image_size_and_mime(&fetched.contents, Some(source))
            .0
            .unwrap_or((600, 800));
        resources.add_media(source, fetched)?;
        let mut fields = pages.context(&metadata.title, None, "../");
        fields.insert("coverpage", Val::Bool(true));
        if let Some(resource) = resources.media.last() {
            fields.insert("cover-image", Val::text(path::basename(&resource.href)));
        }
        fields.insert("cover-image-width", Val::text(width.to_string()));
        fields.insert("cover-image-height", Val::text(height.to_string()));
        Some(pages.render(&fields, context)?)
    } else {
        None
    };

    let title_page = if options.epub_title_page {
        let title_content = title_fields(&doc.meta, options, context, version)?;
        let has_title = title_content.get("title").is_some();
        let mut fields = pages.context(&metadata.title, Some("frontmatter"), "../");
        fields.insert("titlepage", Val::Bool(true));
        fields.0.extend(title_content.0);
        Some((pages.render(&fields, context)?, has_title))
    } else {
        None
    };

    let (nav_body, ncx) = nav::documents(
        &headings,
        &metadata,
        options,
        context,
        version,
        cover_source.as_deref(),
    )?;
    let nav = nav_page(
        &pages, nav_body, &metadata, &doc.meta, options, context, version,
    )?;
    let (cover, body_media) = if cover_page.is_some() {
        resources
            .media
            .split_last()
            .map_or((None, &[][..]), |(cover, media)| (Some(cover), media))
    } else {
        (None, resources.media.as_slice())
    };
    metadata.append_package_metadata(&doc.meta, cover.map(|item| item.id.as_str()), modern);
    let files = Files {
        styles: &styles,
        rendered,
        cover_page,
        title_page,
        cover,
        body_media,
        fonts,
        ncx,
        nav,
    };
    let opf = files.package_document(
        &metadata,
        modern,
        options.table_of_contents,
        metadata::text(&doc.meta, "page-progression-direction").as_deref(),
    );
    files.write_package(context, metadata.timestamp, subdir, &opf)
}

fn render_chapters(
    pages: &Pages<'_>,
    chapters: &[Chapter],
    options: &WriterOptions,
    context: &mut Context,
    version: EpubVersion,
    resources: &mut Resources,
) -> Result<Vec<(Resource, String)>> {
    let mut rendered = Vec::new();
    let mut chapter_fields = pages.context("", None, "../");
    for (index, chapter) in chapters.iter().enumerate() {
        let html = write_epub_chapter(&chapter.blocks, options, context, version)?;
        if pages.custom_template
            && options.variables.get("title").is_none()
            && let Some(Block::Header(heading)) = chapter.blocks.first()
        {
            let title = write_epub_chapter(
                &[Block::Plain(heading.2.clone())],
                options,
                context,
                version,
            )?;
            chapter_fields.insert("title", Val::text(title.body));
        }
        chapter_fields.insert("pagetitle", Val::text(chapters::name(index)));
        chapter_fields.insert("body-type", Val::text(chapter.matter));
        let svg_media = context.compat_mode().is_native()
            && resources.media.iter().any(|resource| {
                resource
                    .mime
                    .split(';')
                    .next()
                    .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("image/svg+xml"))
                    && html
                        .body
                        .contains(&weavon_ast::join_text!("\"../", resource.href, "\""))
            });
        chapter_fields.insert("body", Val::text(html.body.as_str()));
        let saved_css = html.highlighting_css.as_ref().map(|css| {
            chapter_fields
                .0
                .insert("highlighting-css".into(), Val::text(css.as_str()))
        });
        let output = pages.render(&chapter_fields, context)?;
        if let Some(saved_css) = saved_css {
            if let Some(css) = saved_css {
                chapter_fields.insert("highlighting-css", css);
            } else {
                chapter_fields.0.remove("highlighting-css");
            }
        }
        resources.charge(output.len())?;
        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> does not mark a chapter with a script. EPUB 3 requires
        // the mark, so a native book has it.
        let scripted = html.has_script && context.compat_mode().is_native();
        rendered.push((
            chapter_resource(index, output),
            properties(&html, html.has_svg || svg_media, scripted),
        ));
    }
    Ok(rendered)
}

fn nav_page(
    pages: &Pages<'_>,
    nav_body: String,
    metadata: &Metadata,
    meta: &Meta,
    options: &WriterOptions,
    context: &mut Context,
    version: EpubVersion,
) -> Result<String> {
    let page_title = options.variables.get("pagetitle").and_then(value_text);
    let fallback = source_stem(options, context);
    let nav_title = page_title
        .as_deref()
        .or(metadata.document_title.as_deref())
        .filter(|title| !title.is_empty())
        .unwrap_or(&fallback);
    let mut nav_fields = pages.context(nav_title, Some("frontmatter"), "");
    for key in ["include-before", "include-after"] {
        nav_fields.0.remove(key);
    }
    if pages.custom_template
        && options.variables.get("title").is_none()
        && let Some(value) = meta.get("title")
    {
        nav_fields.insert("title", metadata_value(value, options, context, version)?);
    }
    nav_fields.insert("body", Val::text(nav_body));
    pages.render(&nav_fields, context)
}

/// Returns the name of the source file without its folder and its extension,
/// or `-` for standard input.
fn source_stem(options: &WriterOptions, context: &Context) -> String {
    let source = match options.variables.get("sourcefile") {
        Some(Val::List(files)) => files.first().and_then(value_text),
        Some(value) => value_text(value),
        None => context.state.input_files.first().map(|s| s.to_string()),
    };
    let filename = path::basename(source.as_deref().unwrap_or("-"));
    filename
        .rsplit_once('.')
        .map_or(filename, |(stem, _)| stem)
        .to_owned()
}

struct Files<'a> {
    styles: &'a [Resource],
    rendered: Vec<(Resource, String)>,
    cover_page: Option<String>,
    title_page: Option<(String, bool)>,
    cover: Option<&'a Resource>,
    body_media: &'a [Resource],
    fonts: Vec<Resource>,
    ncx: String,
    nav: String,
}

impl Files<'_> {
    fn package_document(
        &self,
        metadata: &Metadata,
        modern: bool,
        toc: bool,
        direction: Option<&str>,
    ) -> String {
        let mut opf = PackageDocument::new(metadata, modern);
        opf.item("ncx", "toc.ncx", "application/x-dtbncx+xml", "");
        opf.item("nav", "nav.xhtml", XHTML, "nav");
        for entry in self.styles {
            opf.resource(entry, "");
        }
        if let Some(cover) = &self.cover_page {
            opf.item(
                "cover_xhtml",
                "text/cover.xhtml",
                XHTML,
                if cover.contains("<svg") { "svg" } else { "" },
            );
            opf.spine("cover_xhtml", "");
        }
        if let Some((_, has_title)) = &self.title_page {
            opf.item("title_page_xhtml", "text/title_page.xhtml", XHTML, "");
            opf.spine(
                "title_page_xhtml",
                if *has_title {
                    " linear=\"yes\""
                } else {
                    " linear=\"no\""
                },
            );
        }
        if toc {
            opf.spine("nav", "");
        }
        for (entry, props) in &self.rendered {
            opf.resource(entry, props);
            opf.spine(&entry.id, "");
        }
        if let Some(entry) = self.cover {
            opf.resource(entry, "cover-image");
        }
        for entry in self.body_media.iter().rev() {
            opf.resource(entry, "");
        }
        for entry in &self.fonts {
            opf.resource(entry, "");
        }
        opf.finish(direction, self.cover_page.is_some())
    }

    fn write_package(
        self,
        context: &Context,
        timestamp: i64,
        subdir: &str,
        opf: &str,
    ) -> Result<Vec<u8>> {
        let container = weavon_data::concat4(
            XML,
            "<container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\">\n  <rootfiles>\n    <rootfile full-path=\"",
            &(path::join(subdir, "content.opf")),
            "\" media-type=\"application/oebps-package+xml\" />\n  </rootfiles>\n</container>\n",
        );

        let mut zip = PackageZip::new(context, timestamp)?;
        zip.add("META-INF/container.xml", container.as_bytes())?;
        zip.add(
            "META-INF/com.apple.ibooks.display-options.xml",
            IBOOKS.as_bytes(),
        )?;
        let mut add = |name: &str, bytes: &[u8]| zip.add(&path::join(subdir, name), bytes);
        add("content.opf", opf.as_bytes())?;
        add("toc.ncx", self.ncx.as_bytes())?;
        add("nav.xhtml", self.nav.as_bytes())?;
        if let Some((page, _)) = self.title_page {
            add("text/title_page.xhtml", page.as_bytes())?;
        }
        for entry in self
            .styles
            .iter()
            .chain(self.body_media.iter().rev())
            .chain(self.cover)
        {
            add(&entry.href, &entry.bytes)?;
        }
        if let Some(page) = self.cover_page {
            add("text/cover.xhtml", page.as_bytes())?;
        }
        for (entry, _) in self.rendered {
            add(&entry.href, &entry.bytes)?;
        }
        for (index, entry) in self.fonts.iter().enumerate() {
            if !self
                .fonts
                .get(index + 1..)
                .unwrap_or_default()
                .iter()
                .any(|other| other.href == entry.href)
            {
                add(&entry.href, &entry.bytes)?;
            }
        }
        (zip.archive
            .finish()
            .map_err(|error| Error::App(weavon_core::shared::text_owned(error.to_string()))))
        .map_err(Into::into)
    }
}

fn default_template(version: EpubVersion, depth: usize) -> Result<Template> {
    let format = if version == EpubVersion::Epub3 {
        "epub3"
    } else {
        "epub2"
    };
    let source = weavon_data::default_template(format)
        .ok_or_else(|| Error::NoTemplate(weavon_core::shared::text_from(format)))?;
    (Template::compile(
        &weavon_data::concat2("default.", format),
        source,
        depth,
        &mut |name| {
            weavon_data::data_file(&weavon_data::concat2("templates/", name))
                .and_then(|data| std::str::from_utf8(data).ok())
                .map(str::to_owned)
                .ok_or_else(|| Error::CouldNotFindDataFile(weavon_core::shared::text_from(name)))
        },
    )
    .map_err(|error| Error::Template(weavon_core::shared::text_owned(error.to_string()))))
    .map_err(Into::into)
}

struct Pages<'a> {
    template: Template,
    fields: TemplateContext,
    styles: &'a [Resource],
    page_limit: usize,
    custom_template: bool,
}

impl Pages<'_> {
    fn context(&self, title: &str, matter: Option<&str>, prefix: &str) -> TemplateContext {
        let mut fields = self.fields.clone();
        fields.insert("pagetitle", Val::text(path::escape(title)));
        if let Some(matter) = matter {
            fields.insert("body-type", Val::text(matter));
        }
        fields.insert(
            "css",
            Val::List(
                self.styles
                    .iter()
                    .map(|style| Val::text(weavon_data::concat2(&*prefix, &(style.href))))
                    .collect(),
            ),
        );
        fields
    }

    fn render(&self, fields: &TemplateContext, context: &Context) -> Result<String> {
        let limit = self.page_limit;
        let page = context.render_template_limited(&self.template, fields, None, limit, limit)?;
        (page
            .map(|mut page| {
                weavon_archive::xml::strip_illegal_xml_1_0_chars(&mut page);
                if !self.custom_template && !page.ends_with('\n') {
                    page.push('\n');
                }
                page
            })
            .ok_or_else(|| crate::app_err("The EPUB page exceeds the size limit.")))
        .map_err(Into::into)
    }
}

fn title_fields(
    meta: &Meta,
    options: &WriterOptions,
    context: &mut Context,
    version: EpubVersion,
) -> Result<TemplateContext> {
    let mut fields = TemplateContext::new();
    for key in [
        "title",
        "subtitle",
        "author",
        "creator",
        "publisher",
        "date",
        "rights",
        "abstract",
    ] {
        if let Some(value) = options.variables.get(key) {
            fields.insert(key, value.clone());
        } else if let Some(value) = meta.get(key) {
            fields.insert(key, metadata_value(value, options, context, version)?);
        }
    }
    Ok(fields)
}

fn metadata_value(
    value: &weavon_ast::MetaValue,
    options: &WriterOptions,
    context: &mut Context,
    version: EpubVersion,
) -> Result<Val> {
    use weavon_ast::MetaValue::*;
    Ok(match value {
        MetaString(value) => Val::text(path::escape(value)),
        MetaBool(value) => Val::Bool(*value),
        MetaList(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(metadata_value(item, options, context, version)?);
            }
            Val::List(out)
        }
        MetaMap(items) => {
            let mut map = std::collections::BTreeMap::new();
            for (key, item) in items {
                map.insert(
                    key.to_string(),
                    metadata_value(item, options, context, version)?,
                );
            }
            Val::Map(TemplateContext(map))
        }
        MetaInlines(inlines) => Val::text(
            write_epub_chapter(&[Block::Plain(inlines.clone())], options, context, version)?.body,
        ),
        MetaBlocks(blocks) => {
            Val::text(write_epub_chapter(blocks, options, context, version)?.body)
        }
    })
}

fn chapter_resource(index: usize, page: String) -> Resource {
    let name = chapters::name(index);
    Resource {
        id: name.replace('.', "_"),
        href: weavon_data::concat2("text/", &name),
        mime: XHTML.into(),
        bytes: page.into_bytes(),
    }
}

fn properties(html: &EpubChapter, has_svg: bool, scripted: bool) -> String {
    [
        (html.has_math, "mathml"),
        (has_svg, "svg"),
        (scripted, "scripted"),
    ]
    .into_iter()
    .filter_map(|(has, name)| has.then_some(name))
    .collect::<Vec<_>>()
    .join(" ")
}

struct PackageZip<'a> {
    archive: ArchiveWriter,
    context: &'a Context,
    timestamp: Option<i64>,
    remaining: usize,
}

impl<'a> PackageZip<'a> {
    fn new(context: &'a Context, timestamp: i64) -> Result<Self> {
        let remaining = context
            .limits
            .max_archive_entries
            .checked_sub(1)
            .ok_or_else(|| crate::app_err("The EPUB exceeds the archive entry limit."))?;
        let mut archive = ArchiveWriter::with_input_limit(context.limits.max_archive_size);
        let timestamp = Some(timestamp);
        archive
            .write_stored_with_time("mimetype", b"application/epub+zip", timestamp)
            .map_err(|error| Error::App(weavon_core::shared::text_owned(error.to_string())))?;
        Ok(Self {
            archive,
            context,
            timestamp,
            remaining,
        })
    }

    fn add(&mut self, name: &str, bytes: &[u8]) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or_else(|| crate::app_err("The EPUB exceeds the archive entry limit."))?;
        (self
            .archive
            .write_deflated_checked(name, bytes, self.timestamp, || {
                self.context.check_deadline()
            })?
            .map_err(|error| Error::App(weavon_core::shared::text_owned(error.to_string()))))
        .map_err(Into::into)
    }
}

fn escape_package(text: &str) -> String {
    path::escape(text).replace('\'', "&#39;")
}

struct PackageDocument<'a> {
    metadata: &'a Metadata,
    modern: bool,
    manifest: String,
    spine: String,
}

impl<'a> PackageDocument<'a> {
    fn new(metadata: &'a Metadata, modern: bool) -> Self {
        Self {
            metadata,
            modern,
            manifest: String::new(),
            spine: String::new(),
        }
    }

    fn item(&mut self, id: &str, href: &str, mime: &str, props: &str) {
        self.manifest.push_str("    <item");
        if self.modern && props == "cover-image" {
            self.manifest.push_str(" properties=\"cover-image\"");
        }
        weavon_data::push_slices(
            &mut self.manifest,
            &[
                " id=\"",
                &escape_package(id),
                "\" href=\"",
                &escape_package(href),
                "\" media-type=\"",
                &escape_package(mime),
                "\"",
            ],
        );
        if self.modern && !props.is_empty() && props != "cover-image" {
            weavon_data::push3(&mut self.manifest, " properties=\"", props, "\"");
        }
        self.manifest.push_str(" />\n");
    }

    fn resource(&mut self, entry: &Resource, properties: &str) {
        self.item(&entry.id, &entry.href, &entry.mime, properties);
    }

    fn spine(&mut self, id: &str, linear: &str) {
        weavon_data::push_slices(
            &mut self.spine,
            &["    <itemref idref=\"", id, "\"", linear, " />\n"],
        );
    }

    fn finish(self, direction: Option<&str>, cover: bool) -> String {
        let version = if self.modern { "3.0" } else { "2.0" };
        let prefix = if self.modern {
            " prefix=\"ibooks: http://vocabulary.itunes.apple.com/rdf/ibooks/vocabulary-extensions-1.0/\""
        } else {
            ""
        };
        let language = if self.modern {
            weavon_data::concat3(
                " xml:lang=\"",
                &(escape_package(&self.metadata.language)),
                "\"",
            )
        } else {
            String::new()
        };
        let direction = match direction.filter(|_| self.modern) {
            Some("ltr") => " page-progression-direction=\"ltr\"",
            Some("rtl") => " page-progression-direction=\"rtl\"",
            _ => "",
        };
        let cover = if cover {
            "    <reference type=\"cover\" title=\"Cover\" href=\"text/cover.xhtml\" />\n"
        } else {
            ""
        };
        let title = escape_package(&self.metadata.title);
        weavon_data::concat_slices(&[
            XML,
            "<package version=\"",
            version,
            "\" xmlns=\"",
            OPF,
            "\"",
            &language,
            " unique-identifier=\"epub-id-1\"",
            prefix,
            ">\n  <metadata xmlns:dc=\"",
            DC,
            "\" xmlns:opf=\"",
            OPF,
            "\">\n",
            &self.metadata.xml,
            "  </metadata>\n  <manifest>\n",
            &self.manifest,
            "  </manifest>\n  <spine toc=\"ncx\"",
            direction,
            ">\n",
            &self.spine,
            "  </spine>\n  <guide>\n    <reference type=\"toc\" title=\"",
            &title,
            "\" href=\"nav.xhtml\" />\n",
            cover,
            "  </guide>\n</package>\n",
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epub_chapter_xhtml_strips_illegal_xml_control_characters() {
        let doc = Pandoc {
            meta: Meta::default(),
            blocks: vec![Block::Para(vec![weavon_ast::Inline::Str(
                "A\u{000b}B\u{000c}C\u{0000}D".into(),
            )])],
        };
        let mut ctx = Context::pure();
        let bytes = write(
            &doc,
            &WriterOptions::default(),
            &mut ctx,
            EpubVersion::Epub3,
        )
        .unwrap();
        let mut archive = weavon_archive::zip::Archive::open(
            &bytes,
            weavon_archive::zip::ArchiveLimits::default(),
        )
        .unwrap();
        let ch_bytes = archive.read("EPUB/text/ch001.xhtml").unwrap().unwrap();
        let ch = std::str::from_utf8(&ch_bytes).unwrap();
        assert!(!ch.contains('\u{000b}'), "{ch:?}");
        assert!(!ch.contains('\u{000c}'), "{ch:?}");
        assert!(!ch.contains('\u{0000}'), "{ch:?}");
        assert!(ch.contains("ABCD"), "{ch:?}");
        weavon_archive::xml::parse(
            ch,
            &weavon_archive::xml::XmlLimits::default(),
            weavon_archive::xml::XmlOptions::default(),
        )
        .expect("EPUB chapter XHTML must be valid XML 1.0");
    }

    #[test]
    fn a_cancel_stops_the_package_in_the_zip_writer() {
        let page: Vec<u8> = (0u32..)
            .flat_map(|n| format!("<p>{n}</p>").into_bytes())
            .take(5 << 19)
            .collect();
        let mut expected = ArchiveWriter::new();
        expected
            .write_stored_with_time("mimetype", b"application/epub+zip", Some(0))
            .unwrap();
        expected
            .write_deflated_with_time("EPUB/text/ch001.xhtml", &page, Some(0))
            .unwrap();
        let mut context = Context::pure();
        let token = weavon_core::CancelToken::new();
        context.set_cancel_token(Some(token.clone()));
        let mut zip = PackageZip::new(&context, 0).unwrap();
        zip.add("EPUB/text/ch001.xhtml", &page).unwrap();
        assert!(zip.archive.finish().unwrap() == expected.finish().unwrap());
        token.cancel();
        let mut zip = PackageZip::new(&context, 0).unwrap();
        let error = zip.add("EPUB/text/ch001.xhtml", &page).unwrap_err();
        assert_eq!(Error::from(error), Error::Cancelled);
    }
}

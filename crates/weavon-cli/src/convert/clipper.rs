//! URL-to-Reader Clipper for native mode.
//!
//! When native mode receives a single `http://` or `https://` input with no
//! explicit `-f`, it fetches the resource via [`weavon::Host::fetch`], sniffs
//! the content type, extracts HTML articles with readability (`--main-content`),
//! preserves OpenGraph and JSON-LD metadata, resolves relative URLs against the
//! final URL, and fetches referenced images into `context.media` under strict
//! SSRF and size limits. Compat mode (`--compat=pandoc` and
//! `argv[0] == "pandoc"`) never invokes this module.
//!
//! The page and each image get the same SSRF (server-side request forgery)
//! protection: [`validate_url`] checks each URL of each redirect chain, and
//! the host resolves each host name, refuses each address that is not
//! public, and connects to the checked address only
//! ([`weavon::AddressPolicy`]). A loopback address is permitted only for
//! the loopback authority of the page itself, for example a local test
//! server. After the image fetches, the document keeps an image only when
//! `context.media` has its bytes or when it is a `data:` URI, so that no
//! writer fetches or reads an image that the checks did not see.

use weavon::ast::slicing::EditExt as _;
use weavon::ast::slicing::SliceExt as _;
use weavon::shared::IntoText;
mod html_metadata;

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant};

use weavon::ast::{Block, Inline, MetaValue, Pandoc, Text, walk};
use weavon::formats;
use weavon::{
    AddressPolicy, Context, Error, FetchRequest, FetchResponse, FormatId, LogMessage, MediaItem,
    ReaderOptions, Result, Source, Sources, follow_redirects,
};

use super::input::decode_input;
use crate::settings::Settings;
use html_metadata::{extract_html_metadata, merge_metadata};

/// Maximum number of unique images fetched per clipped article.
const MAX_CLIPPED_IMAGES: usize = 64;

/// Maximum response size per clipped image (16 MiB).
const MAX_CLIPPED_IMAGE_BYTES: u64 = 16 << 20;

/// Maximum redirect hops followed when fetching a clipped image.
const MAX_IMAGE_REDIRECTS: u32 = 5;

/// Maximum total bytes of all images of one clipped article (64 MiB).
const MAX_CLIPPED_TOTAL_BYTES: u64 = 64 << 20;

/// Maximum total time of all image fetches of one clipped article.
const IMAGE_TIME_BUDGET: Duration = Duration::from_secs(30);

/// A fetched remote page ready for article clipping or direct format reading.
pub(crate) struct ClippedPage {
    /// Original URL requested by the user before any redirects.
    pub original_url: String,
    /// Final URL after any HTTP redirects.
    pub final_url: String,
    /// Raw response body bytes.
    pub bytes: Vec<u8>,
    /// Raw `Content-Type` header value, if any.
    pub content_type: Option<String>,
    /// True when the response should go through the HTML readability clipper.
    pub is_html: bool,
    /// Detected input format name (for example `"html"`, `"markdown"`, `"json"`).
    pub format: String,
}

/// Fetches a single `http://` or `https://` URL and sniffs its format.
pub(crate) fn fetch_page(url: &str, context: &mut Context) -> Result<ClippedPage> {
    if url.contains(|c: char| c.is_ascii_control() || c.is_whitespace()) {
        return Err(Error::Http {
            url: url.into_text(),
            message: "URL contains whitespace or control characters".into_text(),
        });
    }
    let headers = context.state.request_headers.clone();
    let max_bytes = context
        .limits
        .max_input_size
        .min(super::input::MAX_HTTP_INPUT_BYTES);
    let mut request = FetchRequest {
        max_bytes,
        timeout: None,
        ..FetchRequest::new(url, &headers)
    };
    if let Some(deadline) = context.deadline() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Error::Timeout);
        }
        request.timeout = Some(remaining);
    }
    context.report(LogMessage::Fetching(url.into_text()));
    let response = guarded_fetch(
        &request,
        Some(FetchRequest::NATIVE_IDLE_TIMEOUT),
        url,
        None,
        context,
    )?;
    if !response.is_success() {
        return Err(Error::Http {
            url: url.into_text(),
            message: weavon::ast::join_text!("HTTP error ", response.status).into_text(),
        });
    }
    let final_url = if response.final_url.is_empty() {
        url.to_owned()
    } else {
        response.final_url.into_string()
    };
    context.state.source_url = Some(final_url.as_str().into_text());
    let media_type = response
        .content_type
        .as_deref()
        .map(parse_media_type)
        .unwrap_or_default();
    let is_html = matches!(media_type.as_str(), "text/html" | "application/xhtml+xml")
        || (matches!(media_type.as_str(), "" | "application/octet-stream")
            && weavon::sniff_format(&response.body).format == FormatId::Html);
    let format = if is_html {
        "html".to_owned()
    } else {
        format_from_media_type(&media_type, &final_url, &response.body)
    };
    Ok(ClippedPage {
        original_url: url.to_owned(),
        final_url,
        bytes: response.body,
        content_type: response.content_type.map(Text::into_string),
        is_html,
        format,
    })
}

/// Parses a fetched HTML page with readability (`--main-content`), merges
/// OpenGraph and JSON-LD metadata, resolves relative URLs against the final
/// URL, and populates `context.media` with safely fetched images.
pub(crate) fn clip_html_article(
    page: ClippedPage,
    settings: &Settings,
    reader_options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let html = decode_input(
        &page.final_url,
        page.bytes,
        page.content_type.as_deref(),
        context,
    )?;
    let extracted = extract_html_metadata(&html);
    let sources = Sources(vec![Source {
        name: page.final_url.as_str().into_text(),
        text: html.into_text(),
    }]);
    let mut doc = formats::read_html_main_content(&sources, reader_options, context)?;
    merge_metadata(&mut doc, extracted);
    let base_url = settings
        .native
        .base_url
        .as_deref()
        .unwrap_or(&page.final_url);
    weavon::rag::resolve_relative_urls(&mut doc, base_url);
    fetch_article_images(&mut doc, &page.original_url, &page.final_url, context);
    Ok(doc)
}

fn parse_media_type(header: &str) -> String {
    header
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn format_from_media_type(media_type: &str, url: &str, body: &[u8]) -> String {
    weavon::ast::match_name! { media_type,
        "text/markdown" | "text/x-markdown" => "markdown".to_owned(),
        "application/json" | "text/json" => {
            let sniffed = weavon::sniff_format(body).format;
            if sniffed == FormatId::Ipynb || sniffed == FormatId::Json {
                sniffed.to_owned()
            } else {
                "json".to_owned()
            }
        },
        "application/x-ipynb+json" => "ipynb".to_owned(),
        "text/csv" => "csv".to_owned(),
        "text/tab-separated-values" => "tsv".to_owned(),
        "application/epub+zip" => "epub".to_owned(),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => {
            "docx".to_owned()
        },
        "application/x-latex" | "text/x-tex" => "latex".to_owned(),
        _ => {
            let path = url.split(['?', '#']).next().unwrap_or(url);
            if let Some(by_ext) = formats::format_from_extension(path) {
                return by_ext.to_owned();
            }
            weavon::sniff_format(body).format.to_owned()
        }
    }
}

/// Fetches `request` and follows its redirects with the SSRF checks of the
/// clipped page at `page_url`: [`validate_url`] approves each URL, and the
/// host connects only to an address that [`address_policy`] permits. When
/// `bytes_left` is given, every received hop body (including redirects and
/// error responses) is charged against the shared byte budget.
fn guarded_fetch(
    request: &FetchRequest<'_>,
    idle_timeout: Option<std::time::Duration>,
    page_url: &str,
    mut bytes_left: Option<&mut u64>,
    context: &mut Context,
) -> Result<FetchResponse> {
    if !context.host().supports_single_hop_fetch() {
        return Err(Error::Http {
            url: request.url.into_text(),
            message: "the host cannot enforce single-hop redirect and address checks".into_text(),
        });
    }
    follow_redirects(
        request,
        |hop| {
            let addresses = address_policy(hop.url, page_url);
            let mut bounded = hop.with_addresses(addresses);
            if let Some(left) = bytes_left.as_deref() {
                if *left == 0 {
                    return Err(Error::Http {
                        url: hop.url.into_text(),
                        message: "the images of the article exceed 64 MiB".into_text(),
                    });
                }
                bounded.max_bytes = bounded.max_bytes.min(*left);
            }
            match context.host().fetch_with_idle(&bounded, idle_timeout) {
                Ok(response) => {
                    if let Some(left) = bytes_left.as_deref_mut() {
                        let received = u64::try_from(response.body.len()).unwrap_or(u64::MAX);
                        *left = left.saturating_sub(received);
                    }
                    Ok(response)
                }
                Err(err) => {
                    // A truncated or oversized transfer may have read up to
                    // `bounded.max_bytes` before failing, so charge that cap
                    // against the shared article budget.
                    if let Some(left) = bytes_left.as_deref_mut() {
                        *left = left.saturating_sub(bounded.max_bytes);
                    }
                    Err(err)
                }
            }
        },
        |url| {
            validate_url(url, page_url).map_err(|reason| Error::Http {
                url: url.into_text(),
                message: reason.into_text(),
            })
        },
    )
}

/// Returns the addresses that a fetch of `url` for the page at `page_url`
/// can reach by delegating to the single shared [`weavon::effective_address_policy`].
fn address_policy(url: &str, page_url: &str) -> AddressPolicy {
    let guard = weavon::NetworkGuard::for_mode(weavon::CompatMode::Native, &[page_url.to_owned()]);
    weavon::effective_address_policy(&guard, AddressPolicy::Any, url)
}

/// The lowercase authority (`host[:port]`) of an `http` or `https` URL.
fn authority(url: &str) -> Option<String> {
    strip_http_scheme(url)
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .filter(|authority| !authority.is_empty() && !authority.contains('@'))
        .map(str::to_ascii_lowercase)
}

/// The scheme, the host and the port of an `http` or `https` URL, with the
/// default port of the scheme.
fn origin(url: &str) -> Option<(bool, String, u16)> {
    let https = url
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("https://"));
    let authority = authority(url)?;
    let host = extract_host(&authority)?.to_owned();
    let port = match authority.rsplit_once(':') {
        Some((_, port)) if !port.contains(']') => port.parse().ok()?,
        _ if https => 443,
        _ => 80,
    };
    Some((https, host, port))
}

/// The limits of the image fetches of one clipped article.
struct ImageBudget {
    started: Instant,
    bytes_left: u64,
}

impl ImageBudget {
    /// The time that is left, or `None` when the time budget is spent.
    fn time_left(&self) -> Option<Duration> {
        IMAGE_TIME_BUDGET
            .checked_sub(self.started.elapsed())
            .filter(|left| !left.is_zero())
    }
}

/// Fetches referenced images from `doc` into `context.media` (up to
/// [`MAX_CLIPPED_IMAGES`], max [`MAX_CLIPPED_IMAGE_BYTES`] each,
/// [`MAX_CLIPPED_TOTAL_BYTES`] and [`IMAGE_TIME_BUDGET`] in all) with strict
/// SSRF and scheme validation. Caller headers go only to images sharing the
/// origin of the originally requested URL (never after a cross-origin page
/// redirect). Then each image that `context.media` does not hold becomes its
/// alt text, and remote-URL attributes are stripped so downstream writers and
/// `--embed-resources` never bypass the checks.
fn fetch_article_images(
    doc: &mut Pandoc,
    original_url: &str,
    page_url: &str,
    context: &mut Context,
) {
    let mut urls = Vec::new();
    let mut seen = HashSet::new();
    walk::query_inlines(doc, |inline| {
        if let Inline::Image(box_img) = inline {
            let url = box_img.2.url.as_str();
            if !url.is_empty() && !is_data_uri(url) && seen.insert(url.to_owned()) {
                urls.push(url.to_owned());
            }
        }
    });

    let headers = context.state.request_headers.clone();
    let original_origin = origin(original_url);
    let max_bytes = MAX_CLIPPED_IMAGE_BYTES.min(context.limits.max_resource_size);
    let mut budget = ImageBudget {
        started: Instant::now(),
        bytes_left: MAX_CLIPPED_TOTAL_BYTES,
    };

    for (index, image_url) in urls.into_iter().enumerate() {
        if context.media.get(&image_url).is_some() {
            continue;
        }
        let skipped = if index >= MAX_CLIPPED_IMAGES {
            Some(weavon::ast::join_text!(
                "the article has more than ",
                MAX_CLIPPED_IMAGES,
                " images"
            ))
        } else if budget.bytes_left == 0 {
            Some("the images of the article exceed 64 MiB".to_owned())
        } else if budget.time_left().is_none() {
            Some("the image fetches of the article exceed 30 seconds".to_owned())
        } else {
            validate_url(&image_url, page_url).err()
        };
        if let Some(reason) = skipped {
            context.report(LogMessage::CouldNotFetchResource(
                image_url.as_str().into_text(),
                reason.into_text(),
            ));
            continue;
        }
        let same_origin = original_origin.is_some() && origin(&image_url) == original_origin;
        let image_headers: &[(Text, Text)] = if same_origin { &headers } else { &[] };
        match fetch_image(
            &image_url,
            page_url,
            image_headers,
            max_bytes,
            &mut budget,
            context,
        ) {
            Ok((bytes, mime)) => {
                context.media.insert(
                    image_url,
                    MediaItem {
                        mime_type: mime.into_text(),
                        contents: bytes,
                    },
                );
            }
            Err(reason) => {
                context.report(LogMessage::CouldNotFetchResource(
                    image_url.as_str().into_text(),
                    reason.into_text(),
                ));
            }
        }
    }

    neutralize_unstored_images(doc, context);
}

/// Returns `true` for a `data:` URI, in any letter case.
fn is_data_uri(url: &str) -> bool {
    url.get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"))
}

/// Fetches one image within the budget, and gives its bytes and its media
/// type, or the reason of the failure.
fn fetch_image(
    url: &str,
    page_url: &str,
    headers: &[(Text, Text)],
    max_bytes: u64,
    budget: &mut ImageBudget,
    context: &mut Context,
) -> std::result::Result<(Vec<u8>, String), String> {
    let request = FetchRequest {
        max_bytes: max_bytes.min(budget.bytes_left),
        timeout: budget.time_left(),
        max_redirects: MAX_IMAGE_REDIRECTS,
        ..FetchRequest::new(url, headers)
    };
    let response = guarded_fetch(
        &request,
        Some(FetchRequest::DEFAULT_IDLE_TIMEOUT),
        page_url,
        Some(&mut budget.bytes_left),
        context,
    )
    .map_err(|error| match error {
        Error::Http { message, .. } => message.into_string(),
        other => other.to_string(),
    })?;
    if !response.is_success() {
        return Err(weavon::ast::join_text!("HTTP status ", response.status));
    }
    if u64::try_from(response.body.len()).unwrap_or(u64::MAX) > request.max_bytes {
        return Err("the image exceeds the clipper limit".into());
    }
    let mime = detect_image_mime(
        response.content_type.as_deref(),
        &response.final_url,
        &response.body,
    );
    Ok((response.body, mime))
}

fn detect_image_mime(header: Option<&str>, url: &str, bytes: &[u8]) -> String {
    if let Some(raw) = header {
        let media = parse_media_type(raw);
        if media.starts_with("image/") {
            return media;
        }
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return "image/png".to_owned();
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return "image/jpeg".to_owned();
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return "image/gif".to_owned();
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return "image/webp".to_owned();
    }
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let ext = path
        .rsplit('/')
        .next()
        .and_then(|file| file.rsplit_once('.'))
        .map(|(_, ext)| ext.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png") => "image/png".to_owned(),
        Some("jpg" | "jpeg") => "image/jpeg".to_owned(),
        Some("gif") => "image/gif".to_owned(),
        Some("webp") => "image/webp".to_owned(),
        Some("svg") => "image/svg+xml".to_owned(),
        _ => "application/octet-stream".to_owned(),
    }
}

/// Removes resource-fetching attributes from clipped AST elements so
/// downstream `--embed-resources` passes cannot bypass clipper SSRF checks.
fn strip_remote_attrs(attr: &mut weavon::ast::Attr) {
    attr.attributes.retain(|(key, value)| {
        let lower = key.to_ascii_lowercase();
        if weavon::ast::is_name!(
            lower.as_str(),
            "src"
                | "srcset"
                | "data-src"
                | "data-srcset"
                | "data-original"
                | "data-background-image"
                | "poster"
                | "longdesc"
                | "background"
        ) {
            return false;
        }
        if lower == "style" && value.to_ascii_lowercase().contains("url(") {
            return false;
        }
        true
    });
}

/// Replaces each image that `context.media` does not hold, other than a
/// `data:` URI, with its alt text, and strips secondary resource-fetching
/// attributes across the document so downstream writers and
/// `--embed-resources` never bypass clipper SSRF checks.
fn neutralize_unstored_images(doc: &mut Pandoc, context: &Context) {
    struct StripUnstored<'a> {
        context: &'a Context,
    }
    impl StripUnstored<'_> {
        fn keeps(&self, url: &str) -> bool {
            is_data_uri(url) || self.context.media.get(url).is_some()
        }
    }
    impl walk::VisitorMut for StripUnstored<'_> {
        fn blocks(&mut self, blocks: &mut Vec<Block>) {
            blocks.retain(|block| match block {
                Block::RawBlock(raw) => !is_html_raw_format(raw.0.0.as_str()),
                _ => true,
            });
        }

        fn block(&mut self, block: &mut Block) {
            match block {
                Block::CodeBlock(b) => strip_remote_attrs(&mut b.0),
                Block::Header(b) => strip_remote_attrs(&mut b.1),
                Block::Div(b) => strip_remote_attrs(&mut b.0),
                Block::Figure(b) => strip_remote_attrs(&mut b.0),
                Block::Table(table) => strip_table_remote_attrs(table),
                _ => {}
            }
        }

        fn inlines(&mut self, inlines: &mut Vec<Inline>) {
            let mut i = 0;
            while i < inlines.len() {
                match inlines.get_mut(i) {
                    Some(Inline::RawInline(raw)) if is_html_raw_format(raw.0.0.as_str()) => {
                        inlines.remove_at(i);
                        continue;
                    }
                    Some(Inline::Image(img)) => {
                        if !self.keeps(img.2.url.as_str()) {
                            let removed = inlines.remove_at(i);
                            if let Inline::Image(img) = removed {
                                let alt = img.1;
                                let count = alt.len();
                                inlines.splice(i..i, alt);
                                i += count;
                            }
                            continue;
                        }
                        strip_remote_attrs(&mut img.0);
                    }
                    Some(Inline::Span(b)) => strip_remote_attrs(&mut b.0),
                    Some(Inline::Code(b)) => strip_remote_attrs(&mut b.0),
                    Some(Inline::Link(b)) => strip_remote_attrs(&mut b.0),
                    _ => {}
                }
                i += 1;
            }
        }
    }
    walk::walk_mut(doc, &mut StripUnstored { context });
}

fn strip_rows_remote_attrs(rows: &mut [weavon::ast::Row]) {
    for row in rows {
        strip_remote_attrs(&mut row.attr);
        for cell in &mut row.cells {
            strip_remote_attrs(&mut cell.attr);
        }
    }
}

fn strip_table_remote_attrs(table: &mut weavon::ast::Table) {
    strip_remote_attrs(&mut table.attr);
    strip_remote_attrs(&mut table.head.attr);
    strip_rows_remote_attrs(&mut table.head.rows);
    for body in &mut table.bodies {
        strip_remote_attrs(&mut body.attr);
        strip_rows_remote_attrs(&mut body.head);
        strip_rows_remote_attrs(&mut body.body);
    }
    strip_remote_attrs(&mut table.foot.attr);
    strip_rows_remote_attrs(&mut table.foot.rows);
}

fn is_html_raw_format(format: &str) -> bool {
    matches!(
        FormatId::from_name(format.to_ascii_lowercase().as_str()),
        Some(FormatId::Html | FormatId::Html4 | FormatId::Html5)
    ) || format.to_ascii_lowercase().as_str() == "xhtml"
}

/// Validates that a URL of the clipper (the page, an image or a redirect
/// target) uses `http://` or `https://`, contains no userinfo credentials,
/// `%` in the host (for example an IPv6 zone ID) or control characters, and
/// does not target private, link-local, or cloud-metadata addresses (SSRF
/// protection). Loopback hosts are permitted only when the clipped article
/// URL itself shares the exact same loopback authority (`host[:port]`), so
/// local servers and tests work without allowing cross-port loopback
/// probing. The host checks the resolved address of a host name again.
pub(crate) fn validate_url(url: &str, page_url: &str) -> std::result::Result<(), String> {
    if url.contains(|c: char| c.is_ascii_control() || c.is_whitespace()) {
        return Err("URL contains invalid whitespace or control characters".to_owned());
    }
    let after_scheme =
        strip_http_scheme(url).ok_or_else(|| "only http and https URLs are allowed".to_owned())?;
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    if authority.is_empty() {
        return Err("URL has an empty host".to_owned());
    }
    if authority.contains('@') {
        return Err("URL must not contain credentials".to_owned());
    }
    if authority.contains(['%', '\\']) {
        return Err("URL host contains a character that is not permitted".to_owned());
    }
    let host = extract_host(authority).ok_or_else(|| "URL has an invalid host".to_owned())?;
    let normalized = host.trim_end_matches('.').to_ascii_lowercase();
    if normalized.is_empty() {
        return Err("URL has an empty host".to_owned());
    }
    if is_blocked_metadata_hostname(&normalized) {
        return Err(weavon_data::concat3("blocked metadata host '", host, "'"));
    }
    let page_authority = strip_http_scheme(page_url)
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .filter(|auth| !auth.contains('@'))
        .map(str::to_ascii_lowercase);
    let same_authority = page_authority.as_deref() == Some(authority.to_ascii_lowercase().as_str());

    if is_loopback_hostname(&normalized) {
        return Err(weavon_data::concat3("blocked loopback host '", host, "'"));
    }

    if let Ok(ip) = normalized.parse::<IpAddr>() {
        return check_ip(ip, &normalized, same_authority);
    }
    // Reject non-standard integer/octal/hex IPv4 encodings such as 0x7f000001
    // or 2130706433 that curl/getaddrinfo could resolve to private IPs.
    if looks_like_numeric_ipv4(&normalized) {
        return Err(weavon_data::concat3("blocked numeric IP host '", host, "'"));
    }
    Ok(())
}

fn strip_http_scheme(url: &str) -> Option<&str> {
    url.get(..7)
        .filter(|p| p.eq_ignore_ascii_case("http://"))
        .and_then(|_| url.get(7..))
        .or_else(|| {
            url.get(..8)
                .filter(|p| p.eq_ignore_ascii_case("https://"))
                .and_then(|_| url.get(8..))
        })
}

fn extract_host(authority: &str) -> Option<&str> {
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest.find(']')?;
        let after = rest.at(end + 1..);
        if !after.is_empty() && !after.starts_with(':') {
            return None;
        }
        Some(rest.at(..end))
    } else {
        Some(authority.split(':').next().unwrap_or(authority))
    }
}

fn is_blocked_metadata_hostname(host: &str) -> bool {
    weavon::ast::is_name!(
        host,
        "metadata.google.internal"
            | "metadata.goog"
            | "metadata"
            | "instance-data"
            | "instance-data.ec2.internal"
    ) || host.ends_with(".internal")
        || host.ends_with(".local")
}

fn is_loopback_hostname(host: &str) -> bool {
    host == "localhost" || host.ends_with(".localhost")
}

fn looks_like_numeric_ipv4(host: &str) -> bool {
    let mut count = 0usize;
    for part in host.split('.') {
        if part.is_empty() {
            return false;
        }
        count += 1;
        let numeric = if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X"))
        {
            !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit())
        } else {
            part.bytes().all(|b| b.is_ascii_digit())
        };
        if !numeric {
            return false;
        }
    }
    (1..=4).contains(&count)
}

fn check_ip(ip: IpAddr, host: &str, same_authority: bool) -> std::result::Result<(), String> {
    match ip {
        IpAddr::V4(v4) => check_ipv4(v4, host, same_authority),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return check_ipv4(mapped, host, same_authority);
            }
            check_ipv6(v6, host, same_authority)
        }
    }
}

fn check_ipv4(ip: Ipv4Addr, host: &str, same_authority: bool) -> std::result::Result<(), String> {
    let [a, b, _, _] = ip.octets();
    if ip.is_loopback() {
        return if same_authority {
            Ok(())
        } else {
            Err(weavon_data::concat3("blocked loopback IP '", host, "'"))
        };
    }
    let blocked = ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || a == 0
        || (a == 100 && (64..=127).contains(&b))
        || (a == 192 && b == 0)
        || (a == 198 && (b == 18 || b == 19))
        || a >= 240;
    if blocked {
        Err(weavon_data::concat3("blocked non-public IP '", host, "'"))
    } else {
        Ok(())
    }
}

fn check_ipv6(ip: Ipv6Addr, host: &str, same_authority: bool) -> std::result::Result<(), String> {
    if ip.is_loopback() {
        return if same_authority {
            Ok(())
        } else {
            Err(weavon_data::concat3("blocked loopback IP '", host, "'"))
        };
    }
    let segments = ip.segments();
    let is_unique_local = (segments[0] & 0xfe00) == 0xfc00;
    let is_link_local = (segments[0] & 0xffc0) == 0xfe80;
    let is_documentation = segments[0] == 0x2001 && segments[1] == 0x0db8;
    if ip.is_unspecified()
        || ip.is_multicast()
        || is_unique_local
        || is_link_local
        || is_documentation
    {
        Err(weavon_data::concat3("blocked non-public IP '", host, "'"))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use weavon::ast::{Attr, Target};

    use super::*;

    /// One request that the test host got.
    #[derive(Debug, Clone)]
    struct Seen {
        url: String,
        headers: Vec<(Text, Text)>,
        addresses: AddressPolicy,
        max_bytes: u64,
    }

    /// A host that gives each URL a PNG image of `max_bytes` bytes, a 404
    /// for each URL with `missing`, and a redirect for `/hop`.
    struct ImageHost {
        seen: Arc<Mutex<Vec<Seen>>>,
        full_size: bool,
    }

    impl weavon::Host for ImageHost {
        fn supports_single_hop_fetch(&self) -> bool {
            true
        }

        fn fetch(&mut self, request: &FetchRequest<'_>) -> Result<FetchResponse> {
            assert_eq!(request.max_redirects, 0, "the clipper follows redirects");
            if let Ok(mut seen) = self.seen.lock() {
                seen.push(Seen {
                    url: request.url.to_owned(),
                    headers: request.headers.to_vec(),
                    addresses: request.addresses,
                    max_bytes: request.max_bytes,
                });
            }
            let (status, location) = if request.url.contains("missing") {
                (404, None)
            } else if request.url.ends_with("/hop") {
                (302, Some("https://other.example/final.png".into()))
            } else {
                (200, None)
            };
            let mut body = b"\x89PNG\r\n\x1a\n".to_vec();
            if self.full_size {
                body.resize(usize::try_from(request.max_bytes).unwrap_or(0), 0);
            }
            Ok(FetchResponse {
                status,
                body,
                content_type: Some("image/png".into()),
                final_url: request.url.into(),
                location,
            })
        }
    }

    fn image(url: &str, alt: &str) -> Inline {
        Inline::Image(Box::new((
            Attr::default(),
            vec![Inline::Str(alt.into())],
            Target {
                url: url.into(),
                title: Text::default(),
            },
        )))
    }

    fn clip(urls: &[String], full_size: bool) -> (Pandoc, Context, Vec<Seen>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut context = Context::new(Box::new(ImageHost {
            seen: Arc::clone(&seen),
            full_size,
        }));
        context.state.request_headers = vec![
            ("Authorization".into(), "Bearer secret".into()),
            ("Cookie".into(), "s=1".into()),
        ];
        let inlines = urls
            .iter()
            .enumerate()
            .map(|(index, url)| image(url, &format!("alt{index}")))
            .collect();
        let mut doc = Pandoc {
            blocks: vec![Block::Para(inlines)],
            ..Pandoc::default()
        };
        fetch_article_images(
            &mut doc,
            "https://news.example/post",
            "https://news.example/post",
            &mut context,
        );
        let seen = seen.lock().map(|seen| seen.clone()).unwrap_or_default();
        (doc, context, seen)
    }

    /// The URLs of the images that the document keeps, and its words.
    fn kept(doc: &Pandoc) -> (Vec<String>, Vec<String>) {
        let mut urls = Vec::new();
        let mut words = Vec::new();
        walk::query_inlines(doc, |inline| match inline {
            Inline::Image(img) => urls.push(img.2.url.to_string()),
            Inline::Str(text) => words.push(text.to_string()),
            _ => {}
        });
        (urls, words)
    }

    #[test]
    fn each_image_that_the_media_bag_does_not_hold_becomes_its_alt_text() {
        // A failed fetch first, then 64 images: the 65th image is past the
        // limit.
        let mut urls = vec!["https://cdn.example/missing.png".to_owned()];
        urls.extend(
            (1..=MAX_CLIPPED_IMAGES).map(|index| format!("https://cdn.example/{index}.png")),
        );
        urls.push("http://169.254.169.254/latest/meta-data/".into());
        urls.push("http://[fe80::1%25en0]/a.png".into());
        urls.push("file:///etc/passwd".into());
        urls.push("data:image/png;base64,iVBORw0KGgo=".into());
        let (doc, context, seen) = clip(&urls, false);
        let (kept_urls, words) = kept(&doc);
        assert_eq!(context.media.len(), MAX_CLIPPED_IMAGES - 1);
        let mut expected: Vec<String> = urls
            .iter()
            .skip(1)
            .take(MAX_CLIPPED_IMAGES - 1)
            .cloned()
            .collect();
        expected.push("data:image/png;base64,iVBORw0KGgo=".into());
        assert_eq!(kept_urls, expected);
        // The failed fetch, the 65th image, the blocked hosts and the local
        // file keep only their alt text, and each gives one warning with its
        // URL and the reason.
        let missed = [
            0,
            MAX_CLIPPED_IMAGES,
            MAX_CLIPPED_IMAGES + 1,
            MAX_CLIPPED_IMAGES + 2,
            MAX_CLIPPED_IMAGES + 3,
        ];
        for index in missed {
            assert!(
                words.contains(&format!("alt{index}")),
                "alt{index}: {words:?}"
            );
        }
        let warnings: Vec<(&str, &str)> = context
            .log()
            .iter()
            .filter_map(|message| match message {
                LogMessage::CouldNotFetchResource(url, reason) => {
                    Some((url.as_str(), reason.as_str()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            warnings.iter().map(|(url, _)| *url).collect::<Vec<_>>(),
            missed.map(|index| urls[index].as_str()),
        );
        assert!(
            warnings.iter().all(|(_, reason)| !reason.is_empty()),
            "{warnings:?}"
        );
        // No request went to the blocked hosts or past the image limit.
        assert_eq!(seen.len(), MAX_CLIPPED_IMAGES);
        assert!(
            seen.iter()
                .all(|request| request.addresses == AddressPolicy::Public)
        );
        assert!(!seen.iter().any(|request| request.url.contains("169.254")
            || request.url.contains("fe80")
            || request.url.ends_with(&format!("/{MAX_CLIPPED_IMAGES}.png"))));
    }

    #[test]
    fn caller_headers_go_only_to_images_of_the_page_origin() {
        let urls = vec![
            "https://news.example/a.png".to_owned(),
            "https://NEWS.example:443/b.png".to_owned(),
            "https://cdn.example/c.png".to_owned(),
            "http://news.example/d.png".to_owned(),
            "https://news.example:8443/e.png".to_owned(),
            "https://news.example/hop".to_owned(),
        ];
        let (_, _, seen) = clip(&urls, false);
        let names = |request: &Seen| -> Vec<String> {
            request
                .headers
                .iter()
                .map(|(name, _)| name.to_string())
                .collect()
        };
        let by_url = |url: &str| seen.iter().find(|request| request.url == url).cloned();
        let same = by_url("https://news.example/a.png").map(|request| names(&request));
        assert_eq!(
            same,
            Some(vec!["Authorization".to_owned(), "Cookie".to_owned()])
        );
        assert_eq!(
            by_url("https://NEWS.example:443/b.png").map(|request| names(&request).len()),
            Some(2)
        );
        for url in [
            "https://cdn.example/c.png",
            "http://news.example/d.png",
            "https://news.example:8443/e.png",
        ] {
            assert_eq!(
                by_url(url).map(|request| request.headers.len()),
                Some(0),
                "{url}"
            );
        }
        // A redirect to another origin removes the credentials.
        assert_eq!(
            by_url("https://other.example/final.png").map(|request| request.headers.len()),
            Some(0)
        );
    }

    #[test]
    fn the_images_of_one_article_share_one_byte_budget() {
        let urls: Vec<String> = (0..6)
            .map(|index| format!("https://cdn.example/{index}.png"))
            .collect();
        let (doc, context, seen) = clip(&urls, true);
        // Four images of 16 MiB use the 64 MiB.
        assert_eq!(context.media.len(), 4);
        assert_eq!(seen.len(), 4);
        assert!(
            seen.iter()
                .all(|request| request.max_bytes <= MAX_CLIPPED_IMAGE_BYTES)
        );
        assert_eq!(kept(&doc).0.len(), 4);
        let left = ImageBudget {
            started: Instant::now() - IMAGE_TIME_BUDGET,
            bytes_left: 1,
        };
        assert_eq!(left.time_left(), None);
    }

    #[test]
    fn loopback_is_permitted_only_for_the_authority_of_the_page() {
        let page = "http://127.0.0.1:8080/post";
        assert_eq!(
            address_policy("http://127.0.0.1:8080/a.png", page),
            AddressPolicy::PublicOrLoopback
        );
        assert_eq!(
            address_policy("http://127.0.0.1:9090/a.png", page),
            AddressPolicy::Public
        );
        assert_eq!(
            address_policy("https://cdn.example/a.png", "https://news.example/"),
            AddressPolicy::Public
        );
        // A public page hostname and `localhost` must never receive PublicOrLoopback.
        assert_eq!(
            address_policy("https://news.example/a.png", "https://news.example/post"),
            AddressPolicy::Public
        );
        assert_eq!(
            address_policy("http://localhost:8080/a.png", "http://localhost:8080/post"),
            AddressPolicy::Public
        );
        assert_eq!(
            address_policy(
                "http://app.localhost:8080/a.png",
                "http://app.localhost:8080/post"
            ),
            AddressPolicy::Public
        );
        assert_eq!(
            address_policy(
                "http://127.0.0.1.:8080/a.png",
                "http://127.0.0.1.:8080/post"
            ),
            AddressPolicy::Public
        );
    }

    #[test]
    fn extracts_opengraph_and_json_ld_metadata() {
        let html = r#"<!doctype html>
<html>
<head>
  <title>Noisy Site | Post</title>
  <meta property="og:title" content="Clean &amp; Crisp Title">
  <meta property="og:description" content="A &quot;short&quot; summary">
  <meta property="article:author" content="Ada Lovelace">
  <meta property="article:published_time" content="2026-04-01T12:00:00Z">
  <script type="application/ld+json">
  {
    "@context": "https://schema.org",
    "@graph": [
      {
        "@type": "Article",
        "headline": "JSON-LD Headline",
        "description": "JSON-LD Description",
        "author": [{"@type": "Person", "name": "Grace Hopper"}],
        "datePublished": "2026-04-02"
      }
    ]
  }
  </script>
</head>
<body><article><p>Body text.</p></article></body>
</html>"#;
        let meta = extract_html_metadata(html);
        assert_eq!(meta.og_title.as_deref(), Some("Clean & Crisp Title"));
        assert_eq!(meta.og_description.as_deref(), Some("A \"short\" summary"));
        assert_eq!(meta.og_authors, vec!["Ada Lovelace"]);
        assert_eq!(meta.og_date.as_deref(), Some("2026-04-01T12:00:00Z"));
        assert_eq!(meta.ld_title.as_deref(), Some("JSON-LD Headline"));
        assert_eq!(meta.ld_description.as_deref(), Some("JSON-LD Description"));
        assert_eq!(meta.ld_authors, vec!["Grace Hopper"]);
        assert_eq!(meta.ld_date.as_deref(), Some("2026-04-02"));

        // Non-ASCII right after `</` inside a script tag must never panic.
        let non_ascii = r#"<script type="application/ld+json">{"headline":"</éüö"}</script>"#;
        assert_eq!(
            extract_html_metadata(non_ascii).ld_title.as_deref(),
            Some("</éüö")
        );
    }

    #[test]
    fn ssrf_validator_blocks_private_metadata_and_non_http_schemes() {
        let public_page = "https://example.org/post";
        assert!(validate_url("https://cdn.example.org/pic.png", public_page).is_ok());
        assert!(validate_url("http://93.184.216.34/pic.png", public_page).is_ok());
        assert!(validate_url("file:///etc/passwd", public_page).is_err());
        assert!(validate_url("ftp://example.org/a.png", public_page).is_err());
        assert!(validate_url("http://169.254.169.254/latest/meta-data/", public_page).is_err());
        assert!(validate_url("http://10.0.0.1/internal.png", public_page).is_err());
        assert!(validate_url("http://172.16.0.1/internal.png", public_page).is_err());
        assert!(validate_url("http://192.168.1.5/internal.png", public_page).is_err());
        assert!(validate_url("http://100.64.0.1/internal.png", public_page).is_err());
        assert!(validate_url("http://[::ffff:169.254.169.254]/a", public_page).is_err());
        assert!(validate_url("http://[fe80::1]/a", public_page).is_err());
        assert!(validate_url("http://[fe80::1%25en0]/a", public_page).is_err());
        assert!(validate_url("http://[fe80::1%en0]:80/a", public_page).is_err());
        assert!(validate_url("http://[::ffff:127.0.0.1]/a", public_page).is_err());
        assert!(validate_url("http://[fc00::1]/a", public_page).is_err());
        assert!(validate_url("http://metadata.google.internal/a", public_page).is_err());
        assert!(validate_url("http://0x7f000001/a", public_page).is_err());
        assert!(validate_url("http://2130706433/a", public_page).is_err());
        assert!(validate_url("https://user:pass@example.org/a.png", public_page).is_err());
        // Loopback is blocked when clipping a remote page, allowed only for same-host local pages.
        assert!(validate_url("http://127.0.0.1:8080/a.png", public_page).is_err());
        assert!(validate_url("http://localhost:8080/a.png", public_page).is_err());
        assert!(validate_url("http://[::1]:8080/a.png", public_page).is_err());
        assert!(validate_url("http://127.0.0.1:8080/a.png", "http://127.0.0.1:8080/post").is_ok());
        assert!(validate_url("http://[::1]:8080/a.png", "http://[::1]:8080/post").is_ok());
        assert!(validate_url("http://localhost:8080/a.png", "http://localhost:8080/post").is_err());
        assert!(validate_url("http://169.254.169.254/a", "http://127.0.0.1:8080/post").is_err());
    }

    #[test]
    fn neutralization_strips_raw_html_and_remote_resource_attributes() {
        let context = Context::pure();
        let mut doc = Pandoc {
            blocks: vec![
                Block::RawBlock(Box::new((
                    weavon::ast::Format("html".into()),
                    r#"<link rel="stylesheet" href="http://169.254.169.254/s.css">"#.into(),
                ))),
                Block::Div(Box::new((
                    Attr {
                        id: Text::new(""),
                        classes: vec![],
                        attributes: vec![
                            (
                                "data-background-image".into(),
                                "http://169.254.169.254/bg.png".into(),
                            ),
                            (
                                "style".into(),
                                "background: url(http://169.254.169.254/x.png)".into(),
                            ),
                            ("data-safe".into(), "ok".into()),
                        ],
                    },
                    vec![Block::Para(vec![
                        Inline::RawInline(Box::new((
                            weavon::ast::Format("html".into()),
                            r#"<img src="http://169.254.169.254/inline.png">"#.into(),
                        ))),
                        Inline::Str("kept".into()),
                    ])],
                ))),
            ],
            ..Pandoc::default()
        };
        neutralize_unstored_images(&mut doc, &context);
        assert_eq!(doc.blocks.len(), 1);
        let Block::Div(div) = &doc.blocks[0] else {
            panic!("expected Div");
        };
        assert_eq!(div.0.attributes, vec![("data-safe".into(), "ok".into())]);
        assert_eq!(div.1, vec![Block::Para(vec![Inline::Str("kept".into())])]);

        // Table cell and row attributes with remote resource URLs are stripped too.
        let mut table = weavon::ast::Table::default();
        table.bodies.push(weavon::ast::TableBody {
            body: vec![weavon::ast::Row {
                attr: Attr {
                    id: Text::new(""),
                    classes: vec![],
                    attributes: vec![("data-src".into(), "http://169.254.169.254/row.png".into())],
                },
                cells: vec![weavon::ast::Cell {
                    attr: Attr {
                        id: Text::new(""),
                        classes: vec![],
                        attributes: vec![
                            ("data-src".into(), "http://169.254.169.254/cell.png".into()),
                            ("data-ok".into(), "1".into()),
                        ],
                    },
                    ..weavon::ast::Cell::default()
                }],
            }],
            ..weavon::ast::TableBody::default()
        });
        let mut tdoc = Pandoc {
            blocks: vec![Block::Table(Box::new(table))],
            ..Pandoc::default()
        };
        neutralize_unstored_images(&mut tdoc, &context);
        let Block::Table(t) = &tdoc.blocks[0] else {
            panic!("expected Table");
        };
        assert!(t.bodies[0].body[0].attr.attributes.is_empty());
        assert_eq!(
            t.bodies[0].body[0].cells[0].attr.attributes,
            vec![("data-ok".into(), "1".into())]
        );
    }

    #[test]
    fn failed_transfers_charge_the_shared_byte_budget() {
        struct FailingHost {
            calls: Arc<Mutex<usize>>,
        }
        impl weavon::Host for FailingHost {
            fn supports_single_hop_fetch(&self) -> bool {
                true
            }
            fn fetch(&mut self, request: &FetchRequest<'_>) -> Result<FetchResponse> {
                if let Ok(mut calls) = self.calls.lock() {
                    *calls += 1;
                }
                Err(Error::Http {
                    url: request.url.into(),
                    message: "truncated body".into(),
                })
            }
        }
        let calls = Arc::new(Mutex::new(0usize));
        let mut context = Context::new(Box::new(FailingHost {
            calls: Arc::clone(&calls),
        }));
        let inlines = (0..6)
            .map(|i| image(&format!("https://cdn.example/{i}.png"), &format!("alt{i}")))
            .collect();
        let mut doc = Pandoc {
            blocks: vec![Block::Para(inlines)],
            ..Pandoc::default()
        };
        fetch_article_images(
            &mut doc,
            "https://news.example/post",
            "https://news.example/post",
            &mut context,
        );
        // Four failed 16 MiB caps exhaust the 64 MiB shared budget; images 4 and 5 never fetch.
        assert_eq!(*calls.lock().unwrap_or_else(|e| e.into_inner()), 4);
    }
}

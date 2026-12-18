use super::*;
use weavon_core::shared::IntoText as _;

const SVG_RASTER_SCALE: f64 = 2.0;

/// Companion PNG path for a MediaBag SVG path (`media/diagram-1.svg` -> `media/diagram-1.png`).
fn companion_png_path(path: &str) -> String {
    if path.len() >= 4 && path.at(path.len() - 4..).eq_ignore_ascii_case(".svg") {
        weavon_ast::join_text!(&path[..path.len() - 4], ".png")
    } else {
        weavon_ast::join_text!(path, ".png")
    }
}

/// Percent-encodes the characters of an image path that Pandoc encodes.
fn encode_image_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        if "[]^`{|}".contains(c) {
            out.push_str(&format!("%{:02X}", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    out
}

impl LatexWriter<'_> {
    pub(super) fn write_image(&mut self, attr: &Attr, description: &[Inline], target: &Target) {
        if contains_code(description, self.max_depth.saturating_sub(self.depth)) {
            // Code in an image description also makes a Beamer frame fragile.
            self.saw_code = true;
        }
        let url = &target.url;
        if url.starts_with("data:") {
            return;
        }
        let width = dimension(Direction::Width, attr);
        let height = dimension(Direction::Height, attr);
        let mut options: Vec<String> = Vec::new();
        let bounded = width.is_none() && height.is_none();
        if bounded {
            options.push("keepaspectratio".into());
        } else {
            options.push(match &width {
                Some(dim) => weavon_ast::join_text!("width=", self.show_dim(dim, Direction::Width)),
                None => "width=\\linewidth".into(),
            });
            options.push(match &height {
                Some(dim) => {
                    weavon_ast::join_text!("height=", self.show_dim(dim, Direction::Height))
                }
                None => "height=\\textheight".into(),
            });
            if width.is_none() || height.is_none() {
                options.push("keepaspectratio".into());
            }
        }
        for key in ["page", "trim"] {
            if let Some(value) = attr.get(key) {
                options.push(weavon_ast::join_text!(key, "=", value));
            }
        }
        let clip = attr.get("clip").is_some();
        let alt = weavon_core::shared::stringify(description);
        let unescaped = weavon_ast::Text::from(weavon_core::shared::image_file_name(url));
        let rasterized_png = if url.contains("://") {
            None
        } else {
            self.rasterize_media_svg(url.as_str()).or_else(|| {
                (unescaped.as_str() != url.as_str())
                    .then(|| self.rasterize_media_svg(unescaped.as_str()))
                    .flatten()
            })
        };
        let (effective_source, svg) = match rasterized_png {
            Some(png_path) => (weavon_ast::Text::from(png_path), false),
            None => (unescaped, url.to_ascii_lowercase().ends_with(".svg")),
        };
        let source = self.escape(StringContext::Url, &encode_image_path(&effective_source));
        let protect = if self.in_heading { "\\protect" } else { "" };
        let command = if svg { "includesvg" } else { "includegraphics" };
        self.usage.graphics = true;
        self.usage.svg |= svg;
        let joined = options.join(",");
        if bounded {
            self.out
                .text_parts(&[protect, "\\pandocbounded{\\", command, "[", &joined]);
        } else {
            self.out.text_parts(&[protect, "\\", command, "[", &joined]);
        }
        if !description.is_empty() && !svg {
            let escaped = self.escape(StringContext::Text, &alt);
            self.out.text(",alt={");
            for (index, word) in escaped.split_whitespace().enumerate() {
                if index > 0 {
                    self.out.space();
                }
                self.out.text(word);
            }
            self.out.text("}");
        }
        if clip {
            self.out.text(",clip");
        }
        if bounded {
            self.out.text_parts(&["]{", &source, "}}"]);
        } else {
            self.out.text_parts(&["]{", &source, "}"]);
        }
    }

    fn rasterize_media_svg(&mut self, raw_path: &str) -> Option<String> {
        if !self.native {
            return None;
        }
        let media = self.media.as_mut()?;
        let lookup_key = if media.get(raw_path).is_some() {
            raw_path
        } else if let Some(stripped) = raw_path.strip_prefix("./")
            && media.get(stripped).is_some()
        {
            stripped
        } else {
            return None;
        };
        let item = media.get(lookup_key)?;
        let is_svg_mime = item
            .mime_type
            .split(';')
            .next()
            .is_some_and(|m| m.trim().eq_ignore_ascii_case("image/svg+xml"));
        let is_svg_ext = lookup_key.to_ascii_lowercase().ends_with(".svg");
        let is_svg_bytes = {
            let prefix = &item.contents[..item.contents.len().min(1024)];
            std::str::from_utf8(prefix).is_ok_and(|head| head.contains("<svg"))
        };
        if !is_svg_mime && !(is_svg_ext && is_svg_bytes) {
            return None;
        }
        let png_path = companion_png_path(lookup_key);
        if media.get(&png_path).is_some() {
            return Some(png_path);
        }
        let (png_bytes, _width, _height, unsupported) =
            weavon_vector::svg_to_png(&item.contents, SVG_RASTER_SCALE, &SvgLimits::default())
                .ok()?;
        if !unsupported.is_empty() {
            let mut features = Vec::new();
            for feat in &unsupported {
                if !features.contains(&feat.feature.as_str()) {
                    features.push(feat.feature.as_str());
                }
            }
            self.diagnostics.push(Diagnostic::warning(
                "W_SVG_FEATURE_UNSUPPORTED",
                format!(
                    "SVG '{lookup_key}' uses unsupported feature(s) skipped during rasterization: {}",
                    features.join(", ")
                ),
            ));
        }
        media.insert(
            png_path.clone(),
            MediaItem {
                mime_type: "image/png".into_text(),
                contents: png_bytes,
            },
        );
        Some(png_path)
    }

    fn show_dim(&self, dim: &Dimension, direction: Direction) -> String {
        match dim {
            Dimension::Pixel(pixels) => {
                let dpi = if self.options.dpi > 0 {
                    self.options.dpi
                } else {
                    96
                };
                weavon_ast::join_text!(show_fl(pixels.floor() / dpi as f64), "in")
            }
            Dimension::Percent(percent) => {
                let base = match direction {
                    Direction::Width => "\\linewidth",
                    Direction::Height => "\\textheight",
                };
                format!("{}{base}", show_fl(percent / 100.0))
            }
            Dimension::Unit(value, unit) => format!("{}{unit}", show_fl(*value)),
        }
    }
}

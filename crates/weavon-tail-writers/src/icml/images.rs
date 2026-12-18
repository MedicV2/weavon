use weavon_archive::media::image_size_and_mime;
use weavon_core::shared::IntoText as _;

use super::*;

impl Renderer<'_> {
    pub(super) fn image(&mut self, attr: &Attr, url: &str) -> String {
        if !self.characters.iter().any(String::is_empty) {
            self.characters.push(String::new());
        }
        let object = attr.get("object-style").map_or_else(String::new, |style| {
            if !self.objects.iter().any(|o| o == style) {
                self.objects.push(style.to_owned());
            }
            weavon_data::concat3(" AppliedObjectStyle=\"ObjectStyle/", &(xml(style)), "\"")
        });
        let (width, height) = match crate::resource::fetch(url, self.context) {
            Ok(bytes) => {
                let (size, mime) = image_size_and_mime(&bytes, Some(url));
                let size = size.map(|(w, h)| (f64::from(w), f64::from(h)));
                let size = if mime == Some("image/svg+xml") {
                    svg_size(&bytes, &self.context.conversion_limits())
                        .or_else(|| size.map(|(w, h)| (w * 0.75, h * 0.75)))
                } else {
                    size
                };
                let (w, h) = size.unwrap_or_else(|| {
                    self.context.report(LogMessage::CouldNotDetermineImageSize(
                        weavon_core::shared::text_from(url),
                        weavon_core::shared::text_from("could not determine image type"),
                    ));
                    (300.0, 200.0)
                });
                if mime == Some("image/jpeg") {
                    jpeg_point_size(&bytes, w, h)
                } else {
                    (w, h)
                }
            }
            Err(error) => {
                let message = match &*error.0 {
                    weavon_core::Error::ResourceNotFound(name) => {
                        LogMessage::resource_not_found(url, name)
                    }
                    weavon_core::Error::Http {
                        url: err_url,
                        message,
                    } => LogMessage::http_error(url, err_url, message),
                    _ => {
                        LogMessage::CouldNotFetchResource(url.into_text(), error.to_string().into())
                    }
                };
                self.context.report(message);
                (300.0, 200.0)
            }
        };
        let dpi = self.options.dpi.max(1) as f64;
        let dims = |name: &str| {
            attr.get(name)
                .and_then(|text| {
                    if let Some(inches) = text.strip_suffix("in") {
                        weavon_data::parse_f64(inches).map(|inches| inches * 72.0)
                    } else {
                        text.strip_suffix("px")
                            .unwrap_or(text)
                            .parse::<f64>()
                            .ok()
                            .map(|pixels| pixels * 72.0 / dpi)
                    }
                })
                .filter(|dim| dim.is_finite() && *dim > 0.0)
        };
        let w = width.max(1.0);
        let h = height.max(1.0);
        let x = w / 2.0;
        let y = h / 2.0;
        let sx = dims("width").map(|dim| dim / w);
        let sy = dims("height").map(|dim| dim / h);
        let scale_x = sx.or(sy).unwrap_or(1.0);
        let scale_y = sy.or(sx).unwrap_or(1.0);
        let decimals = short_number;
        let xs = x.to_string();
        let ys = y.to_string();
        let mut out = weavon_data::concat_slices(&[
            "  <CharacterStyleRange AppliedCharacterStyle=\"",
            NORMAL,
            "\">\n    <Rectangle Self=\"uec\" StrokeWeight=\"0\" ItemTransform=\"",
            &decimals(scale_x),
            " 0 0 ",
            &decimals(scale_y),
            " ",
            &xs,
            " -",
            &ys,
            "\"",
            &object,
            ">\n      <Properties>\n        <PathGeometry>\n          <GeometryPathType PathOpen=\"false\">\n            <PathPointArray>",
        ]);
        for (px, py) in [(-x, -y), (-x, y), (x, y), (x, -y)] {
            let pxs = px.to_string();
            let pys = py.to_string();
            weavon_data::push_slices(
                &mut out,
                &[
                    "\n              <PathPointType Anchor=\"",
                    &pxs,
                    " ",
                    &pys,
                    "\" LeftDirection=\"",
                    &pxs,
                    " ",
                    &pys,
                    "\" RightDirection=\"",
                    &pxs,
                    " ",
                    &pys,
                    "\" />",
                ],
            );
        }
        let (contents, link) = if let Some((_, encoded)) = url
            .strip_prefix("data:")
            .and_then(|data| data.split_once(";base64,"))
        {
            let encoded = encoded.replace("]]>", "]]]]><![CDATA[>");
            (
                weavon_data::concat3(
                    "\n          <Contents>\n            <![CDATA[",
                    &encoded,
                    "]]>\n          </Contents>",
                ),
                String::new(),
            )
        } else {
            let uri = if url.contains("://") {
                xml(url)
            } else {
                weavon_data::concat2("file:", &xml(url))
            };
            (
                String::new(),
                weavon_data::concat3(
                    "\n        <Link Self=\"ueb\" LinkResourceURI=\"",
                    &uri,
                    "\" />",
                ),
            )
        };
        weavon_data::push_slices(
            &mut out,
            &[
                "\n            </PathPointArray>\n          </GeometryPathType>\n        </PathGeometry>\n      </Properties>\n      <Image Self=\"ue6\" ItemTransform=\"",
                &decimals(scale_x),
                " 0 0 ",
                &decimals(scale_y),
                " -",
                &xs,
                " -",
                &ys,
                "\">\n        <Properties>\n          <Profile type=\"string\">\n            $ID/Embedded\n          </Profile>\n          <GraphicBounds Left=\"0\" Top=\"0\" Right=\"",
                &decimals(w / scale_x),
                "\" Bottom=\"",
                &decimals(h / scale_y),
                "\" />",
                &contents,
                "\n        </Properties>",
                &link,
                "\n      </Image>\n    </Rectangle>\n  </CharacterStyleRange>",
            ],
        );
        out
    }
}

fn jpeg_point_size(bytes: &[u8], width: f64, height: f64) -> (f64, f64) {
    let Some(header) = bytes.get(2..18) else {
        return (width, height);
    };
    if !header.starts_with(&[0xff, 0xe0]) || header.get(4..9) != Some(b"JFIF\0") {
        return (width, height);
    }
    let factor = match header[11] {
        1 => 1.0,
        2 => 2.54,
        _ => return (width, height),
    };
    let x = u16::from_be_bytes([header[12], header[13]]);
    let y = u16::from_be_bytes([header[14], header[15]]);
    if x == 0 || y == 0 {
        (width, height)
    } else {
        (
            width * 72.0 / (f64::from(x) * factor),
            height * 72.0 / (f64::from(y) * factor),
        )
    }
}

fn svg_size(bytes: &[u8], limits: &weavon_core::ConversionLimits) -> Option<(f64, f64)> {
    use weavon_archive::xml::{XmlLimits, XmlOptions, parse};
    let text = std::str::from_utf8(bytes).ok()?;
    let limits = XmlLimits::from_conversion_limits(limits);
    let root = parse(text, &limits, XmlOptions::default()).ok()?.root;
    let pixels = |value: &str| {
        let (number, factor) = if let Some(value) = value.strip_suffix("pt") {
            (value, 1.0)
        } else if let Some(value) = value.strip_suffix("in") {
            (value, 72.0)
        } else if let Some(value) = value.strip_suffix("mm") {
            (value, 72.0 / 25.4)
        } else {
            (value.strip_suffix("px").unwrap_or(value), 0.75)
        };
        number
            .parse::<f64>()
            .ok()
            .map(|n| (n * factor / 0.75).floor() * 0.75)
            .filter(|n| n.is_finite() && *n > 0.0)
    };
    let view_box = root.attr_unqualified("viewBox").and_then(|value| {
        let mut fields = value
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .skip(2);
        Some((pixels(fields.next()?)?, pixels(fields.next()?)?))
    });
    let width = root.attr_unqualified("width").and_then(pixels);
    let height = root.attr_unqualified("height").and_then(pixels);
    match (width, height) {
        (Some(w), Some(h)) => Some((w, h)),
        _ => view_box,
    }
}

fn short_number(value: f64) -> String {
    format!("{value:.5}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .into()
}

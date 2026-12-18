//! The color spaces of a content stream (ISO 32000-1, clause 8.6).

use std::rc::Rc;

use crate::shield::color::Rgb;
use crate::shield::{Sink, Site};

use super::Document;
use super::lex::{Dict, Object, get};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Base {
    Gray,
    Rgb,
    Cmyk,
}

impl Base {
    fn count(self) -> usize {
        match self {
            Base::Gray => 1,
            Base::Rgb => 3,
            Base::Cmyk => 4,
        }
    }

    fn color(self, values: &[f32]) -> Rgb {
        let value = |index: usize| values.get(index).copied().unwrap_or(0.0);
        match self {
            Base::Gray => Rgb::new(value(0), value(0), value(0)),
            Base::Rgb => Rgb::new(value(0), value(1), value(2)),
            Base::Cmyk => {
                let black = value(3);
                Rgb::new(
                    (1.0 - value(0)) * (1.0 - black),
                    (1.0 - value(1)) * (1.0 - black),
                    (1.0 - value(2)) * (1.0 - black),
                )
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Space {
    Device(Base),
    /// A CIE L*a*b* space. The scan reads only the lightness.
    Lab,
    /// An indexed space with its base and its color table.
    Indexed(Base, Rc<[u8]>),
    /// A separation or DeviceN space whose colorants are all `None`, which
    /// paints nothing (ISO 32000-1, clauses 8.6.6.4 and 8.6.6.5).
    Nothing,
    /// The separation `All`, which paints on every plate.
    All,
    Other,
}

impl Space {
    /// Returns the color of the components `values` in this space.
    pub(super) fn color(&self, values: &[f64]) -> Option<Rgb> {
        let values: Vec<f32> = values.iter().map(|&value| value as f32).collect();
        match self {
            Space::Device(base) => (values.len() >= base.count()).then(|| base.color(&values)),
            Space::Lab => values.first().map(|lightness| {
                let level = lightness / 100.0;
                Rgb::new(level, level, level)
            }),
            Space::Indexed(base, table) => {
                let index = super::lex::whole(f64::from(values.first()?.round()))?;
                let start = index.checked_mul(base.count())?;
                let bytes = table.get(start..start.checked_add(base.count())?)?;
                let values: Vec<f32> = bytes.iter().map(|&byte| f32::from(byte) / 255.0).collect();
                Some(base.color(&values))
            }
            Space::Nothing => Some(Rgb::WHITE.with_alpha(0.0)),
            Space::All => values.first().map(|tint| {
                let level = 1.0 - tint;
                Rgb::new(level, level, level)
            }),
            Space::Other => None,
        }
    }

    /// Returns the color that the space starts with (ISO 32000-1, clause
    /// 8.6.8).
    pub(super) fn initial(&self) -> Option<Rgb> {
        match self {
            Space::Device(Base::Cmyk) => self.color(&[0.0, 0.0, 0.0, 1.0]),
            Space::Device(_) | Space::Lab => Some(Rgb::new(0.0, 0.0, 0.0)),
            Space::Indexed(..) => self.color(&[0.0]),
            Space::Nothing => self.color(&[]),
            Space::All => self.color(&[1.0]),
            Space::Other => None,
        }
    }
}

fn family(name: &str) -> Option<Space> {
    Some(weavon_ast::match_name! { name,
        "DeviceGray" | "G" | "CalGray" => Space::Device(Base::Gray),
        "DeviceRGB" | "RGB" | "CalRGB" => Space::Device(Base::Rgb),
        "DeviceCMYK" | "CMYK" => Space::Device(Base::Cmyk),
        "Lab" => Space::Lab,
        "Pattern" => Space::Other,
        _ => return None,
    })
}

/// Reads the color space that an operator `cs` or `CS` names.
pub(super) fn read(
    document: &Document<'_>,
    sink: &mut Sink<'_>,
    site: &Site,
    resources: Option<&Dict>,
    name: &str,
) -> Space {
    if let Some(space) = family(name) {
        return space;
    }
    let Some(object) = resources
        .and_then(|resources| document.resolve_dict(get(resources, "ColorSpace")))
        .and_then(|group| get(group, name))
    else {
        return Space::Other;
    };
    parse(document, sink, site, object)
}

fn base(document: &Document<'_>, object: &Object) -> Option<Base> {
    match parse_simple(document, object)? {
        Space::Device(base) => Some(base),
        _ => None,
    }
}

/// Reads a device, CIE or ICC space, which needs no stream data.
fn parse_simple(document: &Document<'_>, object: &Object) -> Option<Space> {
    match document.resolve(object) {
        Object::Name(name) => family(name),
        Object::Array(items) => {
            let item = |index: usize| items.get(index).map(|item| document.resolve(item));
            match item(0).and_then(Object::name)? {
                "ICCBased" => {
                    let components = item(1)
                        .and_then(Object::dict)
                        .and_then(|dict| document.value(dict, "N"))
                        .and_then(Object::number)
                        .and_then(super::lex::whole);
                    Some(match components {
                        Some(1) => Space::Device(Base::Gray),
                        Some(3) => Space::Device(Base::Rgb),
                        Some(4) => Space::Device(Base::Cmyk),
                        _ => Space::Other,
                    })
                }
                name => family(name),
            }
        }
        _ => None,
    }
}

fn parse(document: &Document<'_>, sink: &mut Sink<'_>, site: &Site, object: &Object) -> Space {
    if let Some(space) = parse_simple(document, object) {
        return space;
    }
    let Object::Array(items) = document.resolve(object) else {
        return Space::Other;
    };
    let item = |index: usize| items.get(index).map(|item| document.resolve(item));
    match item(0).and_then(Object::name) {
        Some("Indexed" | "I") => {
            let Some(base) = items.get(1).and_then(|base| self::base(document, base)) else {
                return Space::Other;
            };
            let table = match item(3) {
                Some(Object::String(bytes)) => bytes.clone(),
                Some(stream @ Object::Stream(..)) => {
                    document.stream_data(sink, stream, site).unwrap_or_default()
                }
                _ => return Space::Other,
            };
            Space::Indexed(base, Rc::from(table))
        }
        Some("Separation") => match item(1).and_then(Object::name) {
            Some("None") => Space::Nothing,
            Some("All") => Space::All,
            _ => Space::Other,
        },
        Some("DeviceN") => match item(1).and_then(Object::array) {
            Some(names)
                if !names.is_empty()
                    && names
                        .iter()
                        .all(|name| document.resolve(name).name() == Some("None")) =>
            {
                Space::Nothing
            }
            _ => Space::Other,
        },
        _ => Space::Other,
    }
}

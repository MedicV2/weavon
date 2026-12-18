use std::collections::HashMap;

use crate::shield::color::{Rgb, Shade};
use crate::shield::{Sink, Site};

pub(super) const TINY_POINTS: f32 = 1.5;

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Look {
    pub(super) hidden: Option<bool>,
    pub(super) tiny: Option<bool>,
    pub(super) color: Option<Shade>,
    pub(super) fill: Option<Rgb>,
    pub(super) hidden_table: Option<bool>,
}

impl Look {
    pub(super) fn over(self, base: Look) -> Look {
        Look {
            hidden: self.hidden.or(base.hidden),
            tiny: self.tiny.or(base.tiny),
            color: self.color.or(base.color),
            fill: self.fill.or(base.fill),
            hidden_table: self.hidden_table.or(base.hidden_table),
        }
    }

    pub(super) fn hides(self, page: Option<Rgb>) -> bool {
        self.hidden == Some(true)
            || self.tiny == Some(true)
            || self.color.and_then(Shade::known).is_some_and(|color| {
                self.fill
                    .or(page)
                    .map_or(color.nearly_transparent(), |page| color.hides_on(page))
            })
    }
}

#[derive(Default)]
pub(super) struct Styles {
    pub(super) defaults: Look,
    index: HashMap<String, usize>,
    styles: Vec<Style>,
}

struct Style {
    parent: Option<String>,
    own: Look,
    resolved: Look,
}

impl Styles {
    pub(super) fn add(&mut self, name: &str, parent: Option<&str>, own: Look) {
        let style = Style {
            parent: parent.map(str::to_owned),
            own,
            resolved: Look::default(),
        };
        match self.index.get(name).and_then(|&at| self.styles.get_mut(at)) {
            Some(old) => *old = style,
            None => {
                self.index.insert(name.to_owned(), self.styles.len());
                self.styles.push(style);
            }
        }
    }

    pub(super) fn resolve(&mut self, sink: &mut Sink<'_>, site: &Site) {
        let mut too_deep = false;
        let mut visited = vec![usize::MAX; self.styles.len()];
        for start in 0..self.styles.len() {
            let mut look = Look::default();
            let mut depth = 0;
            let mut next = Some(start);
            while let Some(at) = next {
                let (Some(seen), Some(style)) = (visited.get_mut(at), self.styles.get(at)) else {
                    break;
                };
                if *seen == start {
                    break;
                }
                *seen = start;
                depth += 1;
                if depth > sink.options.limits.max_nesting_depth {
                    too_deep = true;
                    break;
                }
                look = look.over(style.own);
                next = style
                    .parent
                    .as_deref()
                    .and_then(|parent| self.index.get(parent).copied());
            }
            if let Some(style) = self.styles.get_mut(start) {
                style.resolved = look;
            }
        }
        if too_deep {
            sink.incomplete(
                site,
                "The style chain is longer than the nesting limit, so the scan did not read the oldest styles.".to_owned(),
            );
        }
    }

    pub(super) fn get(&self, name: Option<&str>) -> Look {
        name.and_then(|name| self.styles.get(*self.index.get(name)?))
            .map_or_else(Look::default, |style| style.resolved)
    }
}

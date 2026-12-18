use std::collections::HashMap;

use super::{color, number, optional_text, seq, text_of};
use crate::charts::model::{
    ChartError, ChartGrouping, ChartKind, ChartSeries, ChartSpec, LegendPosition,
};
use crate::charts::value::Val;

const VEGA_UNSUPPORTED: &[&str] = &[
    "transform",
    "layer",
    "facet",
    "repeat",
    "concat",
    "hconcat",
    "vconcat",
];

struct Channel<'v> {
    value: &'v Val,
}

impl<'v> Channel<'v> {
    fn field(&self, name: &str) -> Result<&'v str, ChartError> {
        self.value
            .get("field")
            .and_then(Val::as_text)
            .ok_or_else(|| {
                ChartError::invalid(weavon_ast::join_text!(
                    "The Vega-Lite encoding ",
                    name,
                    " has no field"
                ))
            })
    }

    fn kind(&self) -> Option<&'v str> {
        self.value.get("type").and_then(Val::as_text)
    }

    fn is_quantitative(&self) -> bool {
        self.kind() == Some("quantitative")
    }

    fn is_discrete(&self) -> bool {
        matches!(self.kind(), Some("nominal" | "ordinal" | "temporal"))
    }

    fn title(&self) -> Result<Option<String>, ChartError> {
        match self.value.get("title") {
            Some(title) => optional_text(Some(title), "axis title"),
            None => match self.value.get("axis").and_then(|axis| axis.get("title")) {
                Some(title) => optional_text(Some(title), "axis title"),
                None => Ok(self
                    .value
                    .get("field")
                    .and_then(Val::as_text)
                    .map(str::to_owned)),
            },
        }
    }
}

pub(super) fn vega_lite(root: &Val) -> Result<ChartSpec, ChartError> {
    for feature in VEGA_UNSUPPORTED {
        if root.get(feature).is_some() {
            return Err(ChartError::invalid(weavon_ast::join_text!(
                "The Vega-Lite feature ",
                feature,
                " is not supported in a chart block"
            )));
        }
    }
    let data = root
        .get("data")
        .ok_or_else(|| ChartError::invalid("The Vega-Lite specification has no data.values"))?;
    if data.get("url").is_some() {
        return Err(ChartError::invalid(
            "The Vega-Lite feature data.url is not supported in a chart block",
        ));
    }
    let rows = data
        .get("values")
        .ok_or_else(|| ChartError::invalid("The Vega-Lite specification has no data.values"))?;
    let rows = seq(rows, "data.values")?;
    let empty = Val::Map(Vec::new());
    let encoding = root.get("encoding").unwrap_or(&empty);
    for (name, channel) in encoding.as_map().unwrap_or_default() {
        if channel.get("aggregate").is_some() {
            return Err(ChartError::invalid(weavon_ast::join_text!(
                "The Vega-Lite feature aggregate in the encoding ",
                name,
                " is not supported in a chart block"
            )));
        }
    }
    let channel = |name: &str| encoding.get(name).map(|value| Channel { value });
    let mark = root
        .get("mark")
        .map(|mark| mark.get("type").unwrap_or(mark));
    let mark = match mark {
        Some(mark) => text_of(mark, "Vega-Lite mark")?,
        None => return Err(ChartError::parse("The Vega-Lite specification has no mark")),
    };
    let (x, y) = (channel("x"), channel("y"));
    let horizontal = x.as_ref().is_some_and(Channel::is_quantitative)
        && y.as_ref().is_some_and(Channel::is_discrete);
    let kind = match mark.as_str() {
        "bar" if horizontal => ChartKind::Bar,
        "bar" => ChartKind::Column,
        "line" => ChartKind::Line,
        "area" => ChartKind::Area,
        "arc" => ChartKind::Pie,
        "point" | "circle" | "square" => ChartKind::Scatter,
        other => {
            return Err(ChartError::invalid(weavon_ast::join_text!(
                "The Vega-Lite mark ",
                other,
                " is not supported in a chart block"
            )));
        }
    };
    let mut spec = ChartSpec::new(kind);
    spec.title = match root.get("title") {
        Some(title @ Val::Map(_)) => optional_text(title.get("text"), "title")?,
        title => optional_text(title, "title")?,
    };
    let color_channel = channel("color");
    let color_field = match &color_channel {
        Some(color) if color.value.get("field").is_some() => Some(color.field("color")?),
        _ => None,
    };
    let value_channel = if kind == ChartKind::Pie {
        let theta = need(channel("theta"), "theta")?;
        let categories = color_field
            .ok_or_else(|| ChartError::invalid("A Vega-Lite arc needs encoding.color.field"))?;
        let field = theta.field("theta")?;
        let name = theta.title()?.unwrap_or_else(|| field.to_owned());
        let table = categorical(rows, categories, field, None, &name)?;
        spec.categories = table.categories;
        spec.series = table.series;
        theta
    } else if kind == ChartKind::Scatter {
        let (x, y) = (need(x, "x")?, need(y, "y")?);
        spec.series = scatter(rows, x.field("x")?, y.field("y")?, color_field, &y)?;
        spec.x_title = x.title()?;
        spec.y_title = y.title()?;
        y
    } else {
        let (x, y) = (need(x, "x")?, need(y, "y")?);
        let flipped = x.is_quantitative() && y.is_discrete();
        let (category, value) = if flipped { (y, x) } else { (x, y) };
        let field = value.field("value")?;
        let name = value.title()?.unwrap_or_else(|| field.to_owned());
        let table = categorical(rows, category.field("category")?, field, color_field, &name)?;
        spec.categories = table.categories;
        spec.series = table.series;
        spec.x_title = category.title()?;
        spec.y_title = value.title()?;
        value
    };
    spec.grouping = vega_stack(&value_channel, kind, color_field.is_some())?;
    spec.legend = vega_legend(color_channel.as_ref(), color_field.is_some());
    if kind != ChartKind::Pie
        && let Some(range) = color_channel
            .as_ref()
            .and_then(|color| color.value.get("scale"))
            .and_then(|scale| scale.get("range"))
    {
        for (series, value) in spec.series.iter_mut().zip(seq(range, "color range")?) {
            series.color_rgb = color(Some(value))?;
        }
    }
    Ok(spec)
}

fn vega_stack(
    value: &Channel<'_>,
    kind: ChartKind,
    split: bool,
) -> Result<ChartGrouping, ChartError> {
    let unstacked = match kind {
        ChartKind::Bar | ChartKind::Column => ChartGrouping::Clustered,
        _ => ChartGrouping::Standard,
    };
    if matches!(kind, ChartKind::Pie | ChartKind::Scatter) {
        return Ok(unstacked);
    }
    Ok(match value.value.get("stack") {
        None => {
            let stacks =
                split && matches!(kind, ChartKind::Bar | ChartKind::Column | ChartKind::Area);
            if stacks {
                ChartGrouping::Stacked
            } else {
                unstacked
            }
        }
        Some(Val::Null) => unstacked,
        Some(stack) => match stack.as_text().map(str::to_ascii_lowercase).as_deref() {
            Some("normalize") => ChartGrouping::PercentStacked,
            Some("zero" | "true") => ChartGrouping::Stacked,
            Some("false") => unstacked,
            _ => {
                return Err(ChartError::invalid(
                    "The Vega-Lite stack is not normalize, zero, true, false or null",
                ));
            }
        },
    })
}

fn need<'v>(found: Option<Channel<'v>>, name: &str) -> Result<Channel<'v>, ChartError> {
    found.ok_or_else(|| {
        ChartError::invalid(weavon_ast::join_text!(
            "The Vega-Lite specification has no encoding ",
            name
        ))
    })
}

fn vega_legend(color: Option<&Channel<'_>>, split: bool) -> LegendPosition {
    if !split {
        return LegendPosition::None;
    }
    match color.and_then(|color| color.value.get("legend")) {
        Some(Val::Null) => LegendPosition::None,
        Some(legend) => match legend.get("orient").and_then(Val::as_text) {
            Some("left") => LegendPosition::Left,
            Some("top") => LegendPosition::Top,
            Some("bottom") => LegendPosition::Bottom,
            Some("none") => LegendPosition::None,
            _ => LegendPosition::Right,
        },
        None => LegendPosition::Right,
    }
}

struct Table {
    categories: Vec<String>,
    series: Vec<ChartSeries>,
}

fn field_value<'v>(row: &'v Val, field: &str, at: usize) -> Result<&'v Val, ChartError> {
    row.get(field).ok_or_else(|| {
        ChartError::invalid(weavon_ast::join_text!(
            "The data value ",
            at,
            " has no field ",
            field
        ))
    })
}

#[derive(Default)]
struct FirstSeen {
    names: Vec<String>,
    index: HashMap<String, usize>,
}

impl FirstSeen {
    fn position(&mut self, name: &str) -> usize {
        if let Some(&at) = self.index.get(name) {
            return at;
        }
        let at = self.names.len();
        self.names.push(name.to_owned());
        self.index.insert(name.to_owned(), at);
        at
    }
}

fn categorical(
    rows: &[Val],
    category: &str,
    field: &str,
    split: Option<&str>,
    name: &str,
) -> Result<Table, ChartError> {
    let mut categories = FirstSeen::default();
    let mut names = FirstSeen::default();
    let mut cells: HashMap<(usize, usize), f64> = HashMap::new();
    for (at, row) in rows.iter().enumerate() {
        let at = at + 1;
        let label = text_of(field_value(row, category, at)?, "category")?;
        let series = match split {
            Some(split) => text_of(field_value(row, split, at)?, "series name")?,
            None => name.to_owned(),
        };
        let column = categories.position(&label);
        let line = names.position(&series);
        let value = number(field_value(row, field, at)?, &series, at)?;
        if cells.insert((line, column), value).is_some() {
            return Err(ChartError::invalid(weavon_ast::join_text!(
                "The data has two values for the series ",
                series,
                " and the category ",
                label
            )));
        }
    }
    let categories = categories.names;
    let mut series = Vec::new();
    for (line, name) in names.names.into_iter().enumerate() {
        let mut values = Vec::with_capacity(categories.len());
        for (column, label) in categories.iter().enumerate() {
            let value = cells.get(&(line, column)).copied().ok_or_else(|| {
                ChartError::invalid(weavon_ast::join_text!(
                    "The data has no value for the series ",
                    name,
                    " and the category ",
                    label
                ))
            })?;
            values.push(value);
        }
        series.push(ChartSeries::new(name, values));
    }
    Ok(Table { categories, series })
}

fn scatter(
    rows: &[Val],
    x: &str,
    y: &str,
    split: Option<&str>,
    y_channel: &Channel<'_>,
) -> Result<Vec<ChartSeries>, ChartError> {
    let default = y_channel.title()?.unwrap_or_else(|| y.to_owned());
    let mut names = FirstSeen::default();
    let mut points: Vec<(Vec<f64>, Vec<f64>)> = Vec::new();
    for (at, row) in rows.iter().enumerate() {
        let at = at + 1;
        let name = match split {
            Some(split) => text_of(field_value(row, split, at)?, "series name")?,
            None => default.clone(),
        };
        let line = names.position(&name);
        if points.len() <= line {
            points.push((Vec::new(), Vec::new()));
        }
        let xv = number(field_value(row, x, at)?, &name, at)?;
        let yv = number(field_value(row, y, at)?, &name, at)?;
        if let Some((xs, ys)) = points.get_mut(line) {
            xs.push(xv);
            ys.push(yv);
        }
    }
    Ok(names
        .names
        .into_iter()
        .zip(points)
        .map(|(name, (xs, ys))| {
            let mut series = ChartSeries::new(name, ys);
            series.x_values = Some(xs);
            series
        })
        .collect())
}

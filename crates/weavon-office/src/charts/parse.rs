use std::collections::{HashMap, HashSet};

use weavon_core::Limits;

use super::model::{
    ChartError, ChartGrouping, ChartKind, ChartSeries, ChartSpec, LegendPosition, MAX_SERIES,
};
use super::value::{Val, from_json, from_yaml};
use vega::vega_lite;

mod vega;

const VALUES_PER_CELL: usize = 4;

const METADATA_VALUES: usize = 4096;

const NAMED_COLORS: &[(&str, [u8; 3])] = &[
    ("black", [0x00, 0x00, 0x00]),
    ("silver", [0xC0, 0xC0, 0xC0]),
    ("gray", [0x80, 0x80, 0x80]),
    ("grey", [0x80, 0x80, 0x80]),
    ("white", [0xFF, 0xFF, 0xFF]),
    ("maroon", [0x80, 0x00, 0x00]),
    ("red", [0xFF, 0x00, 0x00]),
    ("purple", [0x80, 0x00, 0x80]),
    ("fuchsia", [0xFF, 0x00, 0xFF]),
    ("green", [0x00, 0x80, 0x00]),
    ("lime", [0x00, 0xFF, 0x00]),
    ("olive", [0x80, 0x80, 0x00]),
    ("yellow", [0xFF, 0xFF, 0x00]),
    ("navy", [0x00, 0x00, 0x80]),
    ("blue", [0x00, 0x00, 0xFF]),
    ("teal", [0x00, 0x80, 0x80]),
    ("aqua", [0x00, 0xFF, 0xFF]),
    ("orange", [0xFF, 0xA5, 0x00]),
];

impl ChartSpec {
    /// Reads a chart block. A chart block is the YAML or JSON mapping of a
    /// fenced `chart` block of `x_charts`, or a Vega-Lite specification with
    /// inline data. The result has passed [`ChartSpec::validate`].
    ///
    /// # Errors
    ///
    /// Returns `E_PARSE` for text that is not a mapping or has no chart
    /// type, `E_INVALID_VALUE` for a value that a chart cannot show or a
    /// feature that the block does not support, and `E_LIMIT` for input
    /// larger than `limits.max_input_size` or nested too deeply.
    pub fn parse_block(input: &str, limits: &Limits) -> Result<ChartSpec, ChartError> {
        if input.len() as u64 > limits.max_input_size {
            return Err(ChartError::limit(weavon_ast::join_text!(
                "The chart block has ",
                input.len(),
                " bytes, more than the limit of ",
                limits.max_input_size
            )));
        }
        let text = input.trim();
        if text.is_empty() {
            return Err(ChartError::parse("The chart block is empty"));
        }
        let max_values = limits
            .max_table_cells
            .saturating_mul(VALUES_PER_CELL)
            .saturating_add(METADATA_VALUES);
        let root = if text.starts_with('{') {
            from_json(text, max_values)?
        } else {
            from_yaml(text, max_values)?
        };
        if root.as_map().is_none() {
            return Err(ChartError::parse("The chart block is not a mapping"));
        }
        let vega = root.get("mark").is_some()
            || root
                .get("$schema")
                .and_then(Val::as_text)
                .is_some_and(|schema| schema.contains("vega-lite"));
        let spec = if vega {
            vega_lite(&root)?
        } else {
            block(&root)?
        };
        spec.validate(limits)?;
        Ok(spec)
    }
}

fn text_of(value: &Val, what: &str) -> Result<String, ChartError> {
    value
        .as_text()
        .map(str::to_owned)
        .ok_or_else(|| ChartError::invalid(weavon_ast::join_text!("The ", what, " is not a text")))
}

fn optional_text(value: Option<&Val>, what: &str) -> Result<Option<String>, ChartError> {
    match value {
        None | Some(Val::Null) => Ok(None),
        Some(value) => {
            let text = text_of(value, what)?;
            let text = text.trim();
            Ok((!text.is_empty()).then(|| text.to_owned()))
        }
    }
}

fn number(value: &Val, series: &str, point: usize) -> Result<f64, ChartError> {
    value.as_f64().ok_or_else(|| {
        let shown = value.as_text().unwrap_or("null");
        ChartError::invalid(format!(
            "The series {series} has {shown:?} at point {point}, which is not a number"
        ))
    })
}

fn numbers(value: &Val, series: &str) -> Result<Vec<f64>, ChartError> {
    seq(
        value,
        &weavon_ast::join_text!("data of the series ", series),
    )?
    .iter()
    .enumerate()
    .map(|(at, item)| number(item, series, at + 1))
    .collect()
}

fn seq<'v>(value: &'v Val, what: &str) -> Result<&'v [Val], ChartError> {
    value
        .as_seq()
        .ok_or_else(|| ChartError::invalid(weavon_ast::join_text!("The ", what, " is not a list")))
}

fn color(value: Option<&Val>) -> Result<Option<[u8; 3]>, ChartError> {
    let Some(value) = value.filter(|value| **value != Val::Null) else {
        return Ok(None);
    };
    let text = text_of(value, "color")?;
    let text = text.trim();
    let bad = || ChartError::invalid(format!("The color {text:?} is not a known color"));
    if let Some(hex) = text.strip_prefix('#') {
        let digits: Vec<u8> = hex
            .chars()
            .map(|ch| ch.to_digit(16).and_then(|digit| u8::try_from(digit).ok()))
            .collect::<Option<_>>()
            .ok_or_else(bad)?;
        return match digits.as_slice() {
            [r, g, b] => Ok(Some([r * 17, g * 17, b * 17])),
            [r1, r2, g1, g2, b1, b2] => Ok(Some([r1 * 16 + r2, g1 * 16 + g2, b1 * 16 + b2])),
            _ => Err(bad()),
        };
    }
    NAMED_COLORS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(text))
        .map(|(_, rgb)| Some(*rgb))
        .ok_or_else(bad)
}

fn block_kind(root: &Val) -> Result<ChartKind, ChartError> {
    let raw = root
        .get_any(&["type", "chart", "kind"])
        .ok_or_else(|| ChartError::parse("The chart block has no type"))?;
    let name = text_of(raw, "chart type")?.trim().to_ascii_lowercase();
    Ok(weavon_ast::match_name! { name.as_str(),
        "bar" | "bars" | "column" | "columns" => ChartKind::Column,
        "hbar" | "barh" | "horizontal-bar" | "horizontal_bar" => ChartKind::Bar,
        "line" | "lines" => ChartKind::Line,
        "area" => ChartKind::Area,
        "pie" => ChartKind::Pie,
        "scatter" | "points" | "xy" => ChartKind::Scatter,
        _ => {
            return Err(ChartError::invalid(format!(
                "The chart type {name:?} is not bar, hbar, line, area, pie or scatter"
            )));
        }
    })
}

fn block_legend(value: Option<&Val>) -> Result<LegendPosition, ChartError> {
    let Some(value) = value else {
        return Ok(LegendPosition::Right);
    };
    let name = text_of(value, "legend")?.trim().to_ascii_lowercase();
    Ok(weavon_ast::match_name! { name.as_str(),
        "true" | "right" => LegendPosition::Right,
        "false" | "none" => LegendPosition::None,
        "bottom" => LegendPosition::Bottom,
        "top" => LegendPosition::Top,
        "left" => LegendPosition::Left,
        _ => {
            return Err(ChartError::invalid(format!(
                "The legend {name:?} is not true, false, none, right, bottom, top or left"
            )));
        }
    })
}

fn block_grouping(root: &Val, kind: ChartKind) -> Result<ChartGrouping, ChartError> {
    let unstacked = match kind {
        ChartKind::Bar | ChartKind::Column => ChartGrouping::Clustered,
        _ => ChartGrouping::Standard,
    };
    if let Some(value) = root.get("stacked") {
        let stacked = value
            .as_bool()
            .ok_or_else(|| ChartError::invalid("The key stacked is not true or false"))?;
        return Ok(if stacked {
            ChartGrouping::Stacked
        } else {
            unstacked
        });
    }
    let Some(value) = root.get_any(&["stack", "grouping"]) else {
        return Ok(unstacked);
    };
    let name = text_of(value, "grouping")?.trim().to_ascii_lowercase();
    Ok(weavon_ast::match_name! { name.as_str(),
        "stacked" | "true" => ChartGrouping::Stacked,
        "percent" | "percent_stacked" | "percentstacked" | "normalize" => {
            ChartGrouping::PercentStacked
        },
        "clustered" => ChartGrouping::Clustered,
        "standard" | "none" | "false" => ChartGrouping::Standard,
        _ => {
            return Err(ChartError::invalid(format!(
                "The grouping {name:?} is not stacked, percent, clustered or standard"
            )));
        }
    })
}

fn block(root: &Val) -> Result<ChartSpec, ChartError> {
    let kind = block_kind(root)?;
    if root.get_any(&["source", "file"]).is_some() {
        return Err(ChartError::invalid(
            "External chart data is not available here, so put the data in the block",
        ));
    }
    let mut spec = ChartSpec::new(kind);
    spec.title = optional_text(root.get("title"), "title")?;
    spec.x_title = optional_text(
        root.get_any(&["x_label", "x-label", "xlabel", "x_title"]),
        "x axis title",
    )?;
    spec.y_title = optional_text(
        root.get_any(&["y_label", "y-label", "ylabel", "y_title"]),
        "y axis title",
    )?;
    spec.legend = block_legend(root.get("legend"))?;
    spec.grouping = block_grouping(root, kind)?;
    let mut labels = match root.get("labels") {
        Some(value) => Some(
            seq(value, "labels")?
                .iter()
                .map(|label| text_of(label, "label"))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        None => None,
    };
    spec.series = block_data(root, kind, &mut labels)?;
    spec.categories = match labels {
        Some(labels) => labels,
        None if kind.is_categorical() => {
            let count = spec
                .series
                .iter()
                .map(|series| series.values.len())
                .max()
                .unwrap_or(0);
            (1..=count).map(|n| n.to_string()).collect()
        }
        None => Vec::new(),
    };
    Ok(spec)
}

struct Points {
    values: Vec<f64>,
    xs: Vec<f64>,
    labels: Vec<String>,
}

fn points(value: &Val, kind: ChartKind, series: &str) -> Result<Points, ChartError> {
    let mut out = Points {
        values: Vec::new(),
        xs: Vec::new(),
        labels: Vec::new(),
    };
    for (at, item) in seq(
        value,
        &weavon_ast::join_text!("data of the series ", series),
    )?
    .iter()
    .enumerate()
    {
        let point = at + 1;
        let pair = match item {
            Val::Seq(pair) => match pair.as_slice() {
                [x, y] => Some((x, y)),
                _ => {
                    return Err(ChartError::invalid(weavon_ast::join_text!(
                        "The point ",
                        point,
                        " of the series ",
                        series,
                        " is not an [x, y] pair"
                    )));
                }
            },
            Val::Map(_) => match (item.get("x"), item.get("y")) {
                (Some(x), Some(y)) => Some((x, y)),
                _ => {
                    return Err(ChartError::invalid(weavon_ast::join_text!(
                        "The point ",
                        point,
                        " of the series ",
                        series,
                        " has no x and y"
                    )));
                }
            },
            _ => None,
        };
        match pair {
            Some((x, y)) => {
                out.values.push(number(y, series, point)?);
                if kind.is_categorical() {
                    out.labels.push(text_of(x, "label")?);
                } else {
                    out.xs.push(number(x, series, point)?);
                }
            }
            None if kind.is_categorical() => out.values.push(number(item, series, point)?),
            None => {
                return Err(ChartError::invalid(weavon_ast::join_text!(
                    "The scatter series ",
                    series,
                    " needs x and y at point ",
                    point
                )));
            }
        }
    }
    if !out.labels.is_empty() && out.labels.len() != out.values.len() {
        return Err(ChartError::invalid(weavon_ast::join_text!(
            "The series ",
            series,
            " has labels at some points only"
        )));
    }
    Ok(out)
}

fn series_of(name: String, points: Points, kind: ChartKind) -> ChartSeries {
    let mut series = ChartSeries::new(name, points.values);
    if !kind.is_categorical() {
        series.x_values = Some(points.xs);
    }
    series
}

fn x_y_series(
    name: String,
    xs: &Val,
    ys: &Val,
    kind: ChartKind,
) -> Result<(ChartSeries, Vec<String>), ChartError> {
    let xs = seq(xs, "x list")?;
    let values = numbers(ys, &name)?;
    if xs.len() != values.len() {
        return Err(ChartError::invalid(format!(
            "The series {name} has {} x values and {} y values",
            xs.len(),
            values.len()
        )));
    }
    if kind.is_categorical() {
        let labels = xs
            .iter()
            .map(|x| text_of(x, "label"))
            .collect::<Result<_, _>>()?;
        return Ok((ChartSeries::new(name, values), labels));
    }
    let mut series = ChartSeries::new(name.clone(), values);
    series.x_values = Some(
        xs.iter()
            .enumerate()
            .map(|(at, x)| number(x, &name, at + 1))
            .collect::<Result<_, _>>()?,
    );
    Ok((series, Vec::new()))
}

fn join_labels(
    known: &mut Option<Vec<String>>,
    labels: Vec<String>,
    series: &str,
) -> Result<(), ChartError> {
    match known {
        _ if labels.is_empty() => Ok(()),
        None => {
            *known = Some(labels);
            Ok(())
        }
        Some(known) if *known == labels => Ok(()),
        Some(_) => Err(ChartError::invalid(weavon_ast::join_text!(
            "The series ",
            series,
            " has other categories than the chart"
        ))),
    }
}

fn block_data(
    root: &Val,
    kind: ChartKind,
    labels: &mut Option<Vec<String>>,
) -> Result<Vec<ChartSeries>, ChartError> {
    let root_name = |default: &str| -> Result<String, ChartError> {
        Ok(optional_text(root.get("name"), "series name")?.unwrap_or_else(|| default.to_owned()))
    };
    if let Some(list) = root.get("series") {
        let mut series = Vec::new();
        match list {
            Val::Seq(items) => {
                for (at, item) in items.iter().enumerate() {
                    let default = weavon_ast::join_text!("Series ", at + 1);
                    if item.as_seq().is_some() {
                        let mut points = points(item, kind, &default)?;
                        join_labels(labels, std::mem::take(&mut points.labels), &default)?;
                        series.push(series_of(default, points, kind));
                        continue;
                    }
                    if item.as_map().is_none() {
                        return Err(ChartError::invalid(weavon_ast::join_text!(
                            "The series ",
                            at + 1,
                            " is not a mapping or a list"
                        )));
                    }
                    let name = optional_text(item.get_any(&["name", "label"]), "series name")?
                        .unwrap_or(default);
                    let color = color(item.get("color"))?;
                    let mut one = if let (Some(xs), Some(ys)) = (item.get("x"), item.get("y")) {
                        let (one, found) = x_y_series(name, xs, ys, kind)?;
                        join_labels(labels, found, &one.name)?;
                        one
                    } else {
                        let values =
                            item.get_any(&["values", "data", "points"]).ok_or_else(|| {
                                ChartError::invalid(weavon_ast::join_text!(
                                    "The series ",
                                    name,
                                    " has no values"
                                ))
                            })?;
                        let mut points = points(values, kind, &name)?;
                        join_labels(labels, std::mem::take(&mut points.labels), &name)?;
                        series_of(name, points, kind)
                    };
                    one.color_rgb = color;
                    series.push(one);
                }
            }
            Val::Map(entries) => {
                for (name, values) in entries {
                    let mut points = points(values, kind, name)?;
                    join_labels(labels, std::mem::take(&mut points.labels), name)?;
                    series.push(series_of(name.clone(), points, kind));
                }
            }
            _ => {
                return Err(ChartError::invalid(
                    "The series are not a list or a mapping",
                ));
            }
        }
        return Ok(series);
    }
    if let (Some(xs @ Val::Seq(_)), Some(ys @ Val::Seq(_))) = (root.get("x"), root.get("y")) {
        let (mut one, found) = x_y_series(root_name("Series 1")?, xs, ys, kind)?;
        one.color_rgb = color(root.get("color"))?;
        join_labels(labels, found, &one.name)?;
        return Ok(vec![one]);
    }
    let Some(data) = root.get("data") else {
        return Err(ChartError::parse(
            "The chart block has no series, no x and y lists and no data",
        ));
    };
    if let Val::Map(entries) = data {
        let name = root_name("Value")?;
        let mut values = Vec::new();
        let mut keys = Vec::new();
        for (at, (key, value)) in entries.iter().enumerate() {
            values.push(number(value, &name, at + 1)?);
            keys.push(key.clone());
        }
        let mut one = ChartSeries::new(name.clone(), values);
        if !kind.is_categorical() {
            one.x_values = Some(
                keys.iter()
                    .enumerate()
                    .map(|(at, key)| number(&Val::Plain(key.clone()), &name, at + 1))
                    .collect::<Result<_, _>>()?,
            );
        }
        one.color_rgb = color(root.get("color"))?;
        if kind.is_categorical() {
            join_labels(labels, keys, &one.name)?;
        }
        return Ok(vec![one]);
    }
    let rows = seq(data, "data")?;
    let scatter_points = |row: &Val| {
        row.as_map().is_some_and(|entries| {
            entries.len() == 2 && row.get("x").is_some() && row.get("y").is_some()
        })
    };
    if rows.first().is_some_and(|row| row.as_map().is_some())
        && !(kind == ChartKind::Scatter && rows.iter().all(scatter_points))
    {
        return row_objects(root, rows, kind, labels);
    }
    let name = root_name("Series 1")?;
    let mut points = points(data, kind, &name)?;
    join_labels(labels, std::mem::take(&mut points.labels), &name)?;
    let mut one = series_of(name, points, kind);
    one.color_rgb = color(root.get("color"))?;
    Ok(vec![one])
}

fn row_objects(
    root: &Val,
    rows: &[Val],
    kind: ChartKind,
    labels: &mut Option<Vec<String>>,
) -> Result<Vec<ChartSeries>, ChartError> {
    let mut maps = Vec::with_capacity(rows.len());
    let mut keys: Vec<&str> = Vec::new();
    let mut known: HashSet<&str> = HashSet::new();
    for row in rows {
        let entries = row
            .as_map()
            .ok_or_else(|| ChartError::invalid("A row of the data is not a mapping"))?;
        for (key, _) in entries {
            if known.insert(key) {
                keys.push(key);
            }
        }
        maps.push(entries);
    }
    let x_column = match root.get_any(&["x", "x_column", "x-column"]) {
        Some(value) => text_of(value, "x column")?,
        None => keys
            .first()
            .map(|key| (*key).to_owned())
            .unwrap_or_default(),
    };
    let y_columns: Vec<String> = match root.get_any(&["y", "y_columns", "y-columns"]) {
        Some(Val::Seq(items)) => items
            .iter()
            .map(|item| text_of(item, "y column"))
            .collect::<Result<_, _>>()?,
        Some(value) => vec![text_of(value, "y column")?],
        None => keys
            .iter()
            .filter(|key| **key != x_column)
            .map(|key| (*key).to_owned())
            .collect(),
    };
    if y_columns.len() > MAX_SERIES {
        return Err(ChartError::limit(format!(
            "The chart has {} series, more than the limit of {MAX_SERIES}",
            y_columns.len()
        )));
    }
    let mut series_of_column: HashMap<&str, usize> = HashMap::with_capacity(y_columns.len());
    for (at, column) in y_columns.iter().enumerate() {
        if series_of_column.insert(column, at).is_some() {
            return Err(ChartError::invalid(weavon_ast::join_text!(
                "The y columns name ",
                column,
                " twice"
            )));
        }
    }
    let missing = |row: usize, column: &str| {
        ChartError::invalid(weavon_ast::join_text!(
            "The data row ",
            row,
            " has no value for ",
            column
        ))
    };
    let mut row_labels = Vec::new();
    let mut xs = Vec::new();
    let mut values = vec![Vec::with_capacity(maps.len()); y_columns.len()];
    for (at, entries) in maps.iter().enumerate() {
        let row = at + 1;
        let mut x = None;
        let mut found = 0;
        for (key, value) in entries.iter() {
            if *key == x_column {
                x = Some(value);
            }
            if let Some(list) = series_of_column
                .get(key.as_str())
                .and_then(|&series| values.get_mut(series))
            {
                list.push(number(value, key, row)?);
                found += 1;
            }
        }
        let x = x.ok_or_else(|| missing(row, &x_column))?;
        if kind.is_categorical() {
            row_labels.push(text_of(x, "label")?);
        } else {
            xs.push(number(x, &x_column, row)?);
        }
        if found < y_columns.len() {
            let column = values
                .iter()
                .zip(&y_columns)
                .find(|(list, _)| list.len() < row)
                .map_or("", |(_, column)| column.as_str());
            return Err(missing(row, column));
        }
    }
    if kind.is_categorical() {
        let first = y_columns.first().map_or("", String::as_str);
        join_labels(labels, row_labels, first)?;
    }
    Ok(y_columns
        .into_iter()
        .zip(values)
        .map(|(column, values)| {
            let mut one = ChartSeries::new(column, values);
            if !kind.is_categorical() {
                one.x_values = Some(xs.clone());
            }
            one
        })
        .collect())
}

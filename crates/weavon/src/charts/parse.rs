//! Parser for native `chart` / `weavon-chart` specifications (YAML, JSON, or key-value).

use std::collections::HashSet;

use weavon_ast::json::{JsonKind, JsonTape, JsonValue};

use super::{ChartKind, ChartOptions, Series};

/// Maximum characters allowed in any chart title, axis label, or series/category label.
pub(crate) const MAX_TEXT_CHARS: usize = 256;

/// External tabular data source specification inside a chart block.
#[derive(Debug, Clone)]
pub(crate) struct SourceSpec {
    pub(crate) path: String,
    pub(crate) format: Option<String>,
    #[cfg_attr(
        not(feature = "format-office"),
        allow(dead_code, reason = "only the Excel reader reads the sheet name")
    )]
    pub(crate) sheet: Option<String>,
    #[cfg_attr(
        not(feature = "format-office"),
        allow(dead_code, reason = "only the Excel reader reads the range")
    )]
    pub(crate) range: Option<String>,
    pub(crate) x_col: Option<String>,
    pub(crate) y_cols: Vec<String>,
    pub(crate) header: bool,
    pub(crate) limit: Option<usize>,
}

/// Parsed chart specification before external data loading.
#[derive(Debug, Clone)]
pub(crate) struct ParsedChartSpec {
    pub(crate) kind: ChartKind,
    pub(crate) title: Option<String>,
    pub(crate) x_label: Option<String>,
    pub(crate) y_label: Option<String>,
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) show_grid: bool,
    pub(crate) show_legend: Option<bool>,
    pub(crate) labels: Vec<String>,
    pub(crate) series: Vec<Series>,
    pub(crate) source: Option<SourceSpec>,
}

/// Lightweight normalized value tree shared across YAML, JSON, and key-value parsers.
#[derive(Debug, Clone)]
enum Val {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Seq(Vec<Val>),
    Map(Vec<(String, Val)>),
}

impl Val {
    fn as_map(&self) -> Option<&[(String, Val)]> {
        match self {
            Val::Map(entries) => Some(entries),
            _ => None,
        }
    }

    fn get(&self, key: &str) -> Option<&Val> {
        self.as_map()?
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    fn get_any(&self, keys: &[&str]) -> Option<&Val> {
        for &k in keys {
            if let Some(v) = self.get(k) {
                return Some(v);
            }
        }
        None
    }

    fn as_str(&self) -> Option<String> {
        match self {
            Val::Str(s) => Some(s.clone()),
            Val::Num(n) => Some(format_compact_num(*n)),
            Val::Bool(b) => Some(if *b { "true" } else { "false" }.to_owned()),
            _ => None,
        }
    }

    fn as_f64(&self) -> Option<f64> {
        match self {
            Val::Num(n) if n.is_finite() => Some(*n),
            Val::Str(s) => s.trim().parse::<f64>().ok().filter(|v| v.is_finite()),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            Val::Bool(b) => Some(*b),
            Val::Str(s) => weavon_ast::match_name! { s.trim().to_ascii_lowercase().as_str(),
                "true" | "yes" | "on" => Some(true),
                "false" | "no" | "off" => Some(false),
                _ => None,
            },
            _ => None,
        }
    }
}

fn format_compact_num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// Parses raw chart source text (YAML, JSON, or key-value) into a [`ParsedChartSpec`].
pub(crate) fn parse_spec(
    source: &str,
    options: &ChartOptions,
) -> crate::StrResult<ParsedChartSpec> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return Err("the chart specification is empty".to_owned().into());
    }
    let root = parse_root_val(trimmed)?;
    if root.as_map().is_none() {
        return Err("the chart specification must be a mapping"
            .to_owned()
            .into());
    }

    let kind_raw = root
        .get_any(&["type", "chart", "kind"])
        .and_then(Val::as_str)
        .ok_or_else(|| {
            "the chart specification is missing `type` (bar, line, scatter, or area)".to_owned()
        })?;
    let kind = weavon_ast::match_name! { kind_raw.trim().to_ascii_lowercase().as_str(),
        "bar" | "bars" | "column" => ChartKind::Bar,
        "line" | "lines" => ChartKind::Line,
        "scatter" | "points" | "xy" => ChartKind::Scatter,
        "area" => ChartKind::Area,
        other => {
            return Err(weavon_ast::join_text!(
                "unsupported chart type '",
                other,
                "' (expected bar, line, scatter, or area)"
            )
            .into());
        }
    };

    let title = opt_text(&root, &["title"])?;
    let x_label = opt_text(&root, &["x_label", "x-label", "xlabel"])?;
    let y_label = opt_text(&root, &["y_label", "y-label", "ylabel"])?;
    let width = root
        .get("width")
        .and_then(Val::as_f64)
        .map_or(options.width, |w| w.clamp(240.0, 2400.0));
    let height = root
        .get("height")
        .and_then(Val::as_f64)
        .map_or(options.height, |h| h.clamp(180.0, 1600.0));
    let show_grid = root.get("grid").and_then(Val::as_bool).unwrap_or(true);
    let show_legend = root.get("legend").and_then(Val::as_bool);

    // External data source?
    if let Some(src_val) = root.get_any(&["source", "file"]) {
        let path = src_val
            .as_str()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "`source` must be a non-empty file path".to_owned())?;
        let format = opt_text(&root, &["format"])?;
        let sheet = opt_text(&root, &["sheet"])?;
        let range = opt_text(&root, &["range"])?;
        let x_col = opt_text(&root, &["x", "x_column", "x-column"])?;
        let y_cols = parse_string_list(root.get_any(&["y", "y_columns", "y-columns"]))?;
        let header = root.get("header").and_then(Val::as_bool).unwrap_or(true);
        let limit = match root.get("limit") {
            Some(v) => {
                let n = v
                    .as_f64()
                    .filter(|n| *n >= 0.0 && n.fract() == 0.0)
                    .ok_or_else(|| "`limit` must be a non-negative integer".to_owned())?;
                Some((n as usize).min(options.max_rows))
            }
            None => None,
        };
        return Ok(ParsedChartSpec {
            kind,
            title,
            x_label,
            y_label,
            width,
            height,
            show_grid,
            show_legend,
            labels: Vec::new(),
            series: Vec::new(),
            source: Some(SourceSpec {
                path,
                format,
                sheet,
                range,
                x_col,
                y_cols,
                header,
                limit,
            }),
        });
    }

    // Inline data parsing.
    let (labels, series) = parse_inline_data(&root, kind, options)?;
    if series.is_empty() || series.iter().all(|s| s.points.is_empty()) {
        return Err("the chart has no data points".to_owned().into());
    }

    Ok(ParsedChartSpec {
        kind,
        title,
        x_label,
        y_label,
        width,
        height,
        show_grid,
        show_legend,
        labels,
        series,
        source: None,
    })
}

fn opt_text(root: &Val, keys: &[&str]) -> crate::StrResult<Option<String>> {
    let Some(val) = root.get_any(keys) else {
        return Ok(None);
    };
    let Some(s) = val.as_str() else {
        return Ok(None);
    };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    check_text_len(trimmed)?;
    Ok(Some(trimmed.to_owned()))
}

fn check_text_len(s: &str) -> crate::StrResult<()> {
    if s.chars().count() > MAX_TEXT_CHARS {
        return Err(weavon_ast::join_text!(
            "a chart label exceeds ",
            MAX_TEXT_CHARS,
            " characters (the label limit)"
        )
        .into());
    }
    Ok(())
}

fn parse_string_list(val: Option<&Val>) -> crate::StrResult<Vec<String>> {
    let Some(val) = val else {
        return Ok(Vec::new());
    };
    match val {
        Val::Seq(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                if let Some(s) = item.as_str() {
                    let t = s.trim();
                    if !t.is_empty() {
                        check_text_len(t)?;
                        out.push(t.to_owned());
                    }
                }
            }
            Ok(out)
        }
        _ => {
            if let Some(s) = val.as_str() {
                let t = s.trim();
                if !t.is_empty() {
                    check_text_len(t)?;
                    return Ok(vec![t.to_owned()]);
                }
            }
            Ok(Vec::new())
        }
    }
}

/// Validates an optional user-specified color so no raw SVG markup can be injected.
pub(crate) fn sanitize_color(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        if (hex.len() == 3 || hex.len() == 6) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(trimmed.to_owned());
        }
        return None;
    }
    if !trimmed.is_empty()
        && trimmed.len() <= 24
        && trimmed.bytes().all(|b| b.is_ascii_alphabetic())
    {
        return Some(trimmed.to_ascii_lowercase());
    }
    None
}

fn parse_inline_data(
    root: &Val,
    kind: ChartKind,
    options: &ChartOptions,
) -> crate::StrResult<(Vec<String>, Vec<Series>)> {
    let mut labels = Vec::new();
    if let Some(Val::Seq(items)) = root.get("labels") {
        if items.len() > options.max_rows {
            return Err(weavon_ast::join_text!(
                "the chart has more than ",
                options.max_rows,
                " labels (the row limit)"
            )
            .into());
        }
        for item in items {
            let s = item.as_str().unwrap_or_default();
            check_text_len(&s)?;
            labels.push(s);
        }
    }

    // Form 1: explicit `series:` (sequence of series objects, or mapping of name -> values).
    if let Some(series_val) = root.get("series") {
        let mut series = Vec::new();
        let mut derived_labels: Vec<String> = Vec::new();
        match series_val {
            Val::Seq(items) => {
                if items.len() > options.max_series {
                    return Err(weavon_ast::join_text!(
                        "the chart has more than ",
                        options.max_series,
                        " series (the series limit)"
                    )
                    .into());
                }
                for (idx, item) in items.iter().enumerate() {
                    let (s, lbls) = parse_series_entry(item, idx, kind, options)?;
                    if derived_labels.is_empty() && !lbls.is_empty() {
                        derived_labels = lbls;
                    }
                    series.push(s);
                }
            }
            Val::Map(entries) => {
                if entries.len() > options.max_series {
                    return Err(weavon_ast::join_text!(
                        "the chart has more than ",
                        options.max_series,
                        " series (the series limit)"
                    )
                    .into());
                }
                for (name, vals) in entries {
                    check_text_len(name)?;
                    let (points, lbls) = parse_points_seq(vals, kind, options)?;
                    if derived_labels.is_empty() && !lbls.is_empty() {
                        derived_labels = lbls;
                    }
                    series.push(Series {
                        name: name.clone(),
                        color: None,
                        points,
                    });
                }
            }
            _ => return Err("`series` must be a list or mapping".to_owned().into()),
        }
        if labels.is_empty() && !derived_labels.is_empty() {
            labels = derived_labels;
        }
        fill_default_labels(kind, &mut labels, &series);
        return Ok((labels, series));
    }

    // Form 2: `x: [...]` and `y: [...]` vectors.
    if let (Some(Val::Seq(xs)), Some(Val::Seq(ys))) = (root.get("x"), root.get("y")) {
        let count = xs.len().min(ys.len());
        if count > options.max_rows {
            return Err(weavon_ast::join_text!(
                "the chart has more than ",
                options.max_rows,
                " data points (the row limit)"
            )
            .into());
        }
        let mut numeric_xs = Vec::with_capacity(count);
        let mut all_num_x = true;
        let mut str_xs = Vec::with_capacity(count);
        for item in xs.iter().take(count) {
            if let Some(n) = item.as_f64() {
                numeric_xs.push(n);
            } else {
                all_num_x = false;
            }
            let s = item.as_str().unwrap_or_default();
            check_text_len(&s)?;
            str_xs.push(s);
        }
        if kind == ChartKind::Scatter && !all_num_x {
            return Err("scatter chart `x` values must be numeric".to_owned().into());
        }
        let mut points = Vec::with_capacity(count);
        for (i, yv) in ys.iter().take(count).enumerate() {
            let y = yv
                .as_f64()
                .ok_or_else(|| weavon_ast::join_text!("non-numeric y value at index ", i))?;
            let x = if kind == ChartKind::Scatter
                || (kind != ChartKind::Bar && all_num_x && labels.is_empty())
            {
                numeric_xs.get(i).copied().unwrap_or(i as f64)
            } else {
                i as f64
            };
            points.push((x, y));
        }
        if kind == ChartKind::Bar || (kind != ChartKind::Scatter && !all_num_x && labels.is_empty())
        {
            labels = str_xs;
        }
        let name = root
            .get("name")
            .and_then(Val::as_str)
            .unwrap_or_else(|| "Series 1".to_owned());
        return Ok((
            labels,
            vec![Series {
                name,
                color: root
                    .get("color")
                    .and_then(Val::as_str)
                    .and_then(|c| sanitize_color(&c)),
                points,
            }],
        ));
    }

    // Form 3: `data:` (mapping label->value, sequence of numbers, sequence of [x,y], or sequence of row objects).
    if let Some(data_val) = root.get("data") {
        return parse_data_field(root, data_val, kind, labels, options);
    }

    Err(
        "the chart specification has no `series`, `data`, or `source`"
            .to_owned()
            .into(),
    )
}

fn parse_series_entry(
    entry: &Val,
    idx: usize,
    kind: ChartKind,
    options: &ChartOptions,
) -> crate::StrResult<(Series, Vec<String>)> {
    if let Val::Seq(_) = entry {
        let (points, lbls) = parse_points_seq(entry, kind, options)?;
        return Ok((
            Series {
                name: weavon_ast::join_text!("Series ", idx + 1),
                color: None,
                points,
            },
            lbls,
        ));
    }
    if entry.as_map().is_none() {
        return Err(
            weavon_ast::join_text!("series entry ", idx + 1, " must be a mapping or list").into(),
        );
    }
    let name = entry
        .get_any(&["name", "label"])
        .and_then(Val::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| weavon_ast::join_text!("Series ", idx + 1));
    check_text_len(&name)?;
    let color = entry
        .get("color")
        .and_then(Val::as_str)
        .and_then(|c| sanitize_color(&c));

    // Support `x: [...]` + `y: [...]` inside a series entry.
    if let (Some(Val::Seq(xs)), Some(Val::Seq(ys))) = (entry.get("x"), entry.get("y")) {
        let count = xs.len().min(ys.len());
        if count > options.max_rows {
            return Err(format!(
                "series '{name}' has more than {} points (the row limit)",
                options.max_rows
            )
            .into());
        }
        let mut points = Vec::with_capacity(count);
        let mut derived_labels = Vec::new();
        for (i, (xv, yv)) in xs.iter().zip(ys.iter()).take(count).enumerate() {
            let y = yv.as_f64().ok_or_else(|| {
                weavon_ast::join_text!("series '", name, "' has non-numeric y at index ", i)
            })?;
            if kind == ChartKind::Bar {
                let lbl = xv.as_str().unwrap_or_else(|| (i + 1).to_string());
                check_text_len(&lbl)?;
                derived_labels.push(lbl);
                points.push((i as f64, y));
            } else {
                let x = xv.as_f64().ok_or_else(|| {
                    weavon_ast::join_text!("series '", name, "' has non-numeric x at index ", i)
                })?;
                points.push((x, y));
            }
        }
        return Ok((
            Series {
                name,
                color,
                points,
            },
            derived_labels,
        ));
    }

    let raw_pts = entry
        .get_any(&["values", "data", "points"])
        .ok_or_else(|| {
            weavon_ast::join_text!("series '", name, "' is missing `values` or `points`")
        })?;
    let (points, lbls) = parse_points_seq(raw_pts, kind, options)?;
    Ok((
        Series {
            name,
            color,
            points,
        },
        lbls,
    ))
}

type ParsedPoints = (Vec<(f64, f64)>, Vec<String>);

fn parse_points_seq(
    val: &Val,
    kind: ChartKind,
    options: &ChartOptions,
) -> crate::StrResult<ParsedPoints> {
    let Val::Seq(items) = val else {
        return Err("series values must be a list".to_owned().into());
    };
    if items.len() > options.max_rows {
        return Err(weavon_ast::join_text!(
            "a series has more than ",
            options.max_rows,
            " points (the row limit)"
        )
        .into());
    }
    let mut points = Vec::with_capacity(items.len());
    let mut derived_labels = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        if let Val::Seq(pair) = item
            && let [p0, p1, ..] = pair.as_slice()
        {
            let y = p1
                .as_f64()
                .ok_or_else(|| weavon_ast::join_text!("non-numeric y value at point ", idx))?;
            if kind == ChartKind::Bar {
                let lbl = p0.as_str().unwrap_or_else(|| (idx + 1).to_string());
                check_text_len(&lbl)?;
                while derived_labels.len() < idx {
                    derived_labels.push((derived_labels.len() + 1).to_string());
                }
                derived_labels.push(lbl);
                points.push((idx as f64, y));
            } else {
                let x = p0
                    .as_f64()
                    .ok_or_else(|| weavon_ast::join_text!("non-numeric x value at point ", idx))?;
                points.push((x, y));
            }
        } else if matches!(item, Val::Map(_)) {
            let y = item
                .get("y")
                .and_then(Val::as_f64)
                .ok_or_else(|| weavon_ast::join_text!("point ", idx, " is missing numeric `y`"))?;
            if kind == ChartKind::Bar {
                let lbl = item
                    .get("x")
                    .and_then(Val::as_str)
                    .ok_or_else(|| weavon_ast::join_text!("point ", idx, " is missing `x`"))?;
                check_text_len(&lbl)?;
                while derived_labels.len() < idx {
                    derived_labels.push((derived_labels.len() + 1).to_string());
                }
                derived_labels.push(lbl);
                points.push((idx as f64, y));
            } else {
                let x = item.get("x").and_then(Val::as_f64).ok_or_else(|| {
                    weavon_ast::join_text!("point ", idx, " is missing numeric `x`")
                })?;
                points.push((x, y));
            }
        } else {
            if kind == ChartKind::Scatter {
                return Err(format!(
                    "scatter point {idx} must be an [x, y] pair or {{x, y}} object"
                )
                .into());
            }
            let y = item
                .as_f64()
                .ok_or_else(|| weavon_ast::join_text!("non-numeric value at index ", idx))?;
            points.push((idx as f64, y));
        }
    }
    Ok((points, derived_labels))
}

fn parse_data_field(
    root: &Val,
    data_val: &Val,
    kind: ChartKind,
    mut labels: Vec<String>,
    options: &ChartOptions,
) -> crate::StrResult<(Vec<String>, Vec<Series>)> {
    match data_val {
        // `data: { Q1: 12, Q2: 19, Q3: 15 }`
        Val::Map(entries) => {
            if entries.len() > options.max_rows {
                return Err(weavon_ast::join_text!(
                    "the chart has more than ",
                    options.max_rows,
                    " entries (the row limit)"
                )
                .into());
            }
            let mut points = Vec::with_capacity(entries.len());
            labels.clear();
            for (idx, (k, v)) in entries.iter().enumerate() {
                check_text_len(k)?;
                let y = v
                    .as_f64()
                    .ok_or_else(|| weavon_ast::join_text!("non-numeric value for '", k, "'"))?;
                if kind == ChartKind::Scatter {
                    let x = k
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|n| n.is_finite())
                        .ok_or_else(|| {
                            weavon_ast::join_text!("scatter chart key '", k, "' must be numeric")
                        })?;
                    points.push((x, y));
                } else {
                    labels.push(k.clone());
                    points.push((idx as f64, y));
                }
            }
            Ok((
                labels,
                vec![Series {
                    name: root
                        .get("name")
                        .and_then(Val::as_str)
                        .unwrap_or_else(|| "Value".to_owned()),
                    color: root
                        .get("color")
                        .and_then(Val::as_str)
                        .and_then(|c| sanitize_color(&c)),
                    points,
                }],
            ))
        }
        Val::Seq(items) => {
            if items.is_empty() {
                return Err("the chart `data` list is empty".to_owned().into());
            }
            if items.len() > options.max_rows {
                return Err(weavon_ast::join_text!(
                    "the chart has more than ",
                    options.max_rows,
                    " rows (the row limit)"
                )
                .into());
            }
            // Sequence of row objects: `[{ quarter: Q1, rev: 12, cost: 8 }, ...]`
            if let Some(first) = items.first()
                && first.as_map().is_some()
                && !(kind == ChartKind::Scatter
                    && first.get("x").is_some()
                    && first.get("y").is_some()
                    && first.as_map().is_some_and(|m| m.len() == 2))
            {
                return parse_row_objects(root, items, kind, options);
            }
            let (points, derived_labels) = parse_points_seq(data_val, kind, options)?;
            let series = vec![Series {
                name: root
                    .get("name")
                    .and_then(Val::as_str)
                    .unwrap_or_else(|| "Series 1".to_owned()),
                color: root
                    .get("color")
                    .and_then(Val::as_str)
                    .and_then(|c| sanitize_color(&c)),
                points,
            }];
            if labels.is_empty() && !derived_labels.is_empty() {
                labels = derived_labels;
            }
            fill_default_labels(kind, &mut labels, &series);
            Ok((labels, series))
        }
        _ => Err("`data` must be a list or mapping".to_owned().into()),
    }
}

fn parse_row_objects(
    root: &Val,
    rows: &[Val],
    kind: ChartKind,
    options: &ChartOptions,
) -> crate::StrResult<(Vec<String>, Vec<Series>)> {
    let max_cols = options.max_series.saturating_mul(4).saturating_add(16);
    let mut keys: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for row in rows {
        let Some(entries) = row.as_map() else {
            return Err("each entry in `data` must be an object".to_owned().into());
        };
        for (k, _) in entries {
            if seen.insert(k.clone()) {
                if keys.len() >= max_cols {
                    return Err(weavon_ast::join_text!(
                        "the chart has more than ",
                        max_cols,
                        " columns (the column limit)"
                    )
                    .into());
                }
                keys.push(k.clone());
            }
        }
    }
    if keys.len() < 2 {
        return Err("tabular `data` needs at least two columns"
            .to_owned()
            .into());
    }
    let x_col = opt_text(root, &["x", "x_column", "x-column"])?
        .unwrap_or_else(|| keys.first().cloned().unwrap_or_default());
    let mut y_cols = parse_string_list(root.get_any(&["y", "y_columns", "y-columns"]))?;
    if y_cols.is_empty() {
        y_cols = keys.iter().filter(|k| *k != &x_col).cloned().collect();
    }
    if y_cols.len() > options.max_series {
        return Err(weavon_ast::join_text!(
            "the chart has more than ",
            options.max_series,
            " series (the series limit)"
        )
        .into());
    }

    let mut labels = Vec::new();
    let mut series: Vec<Series> = y_cols
        .iter()
        .map(|col| Series {
            name: col.clone(),
            color: None,
            points: Vec::with_capacity(rows.len()),
        })
        .collect();

    for (row_idx, row) in rows.iter().enumerate() {
        let x_val = row.get(&x_col);
        let x_num = if kind == ChartKind::Scatter {
            x_val.and_then(Val::as_f64).ok_or_else(|| {
                weavon_ast::join_text!("row ", row_idx, " is missing numeric `", x_col, "`")
            })?
        } else {
            let lbl = x_val.and_then(Val::as_str).unwrap_or_default();
            check_text_len(&lbl)?;
            labels.push(lbl);
            row_idx as f64
        };
        for (s, col) in series.iter_mut().zip(&y_cols) {
            if let Some(y) = row.get(col).and_then(Val::as_f64) {
                s.points.push((x_num, y));
            }
        }
    }
    Ok((labels, series))
}

fn fill_default_labels(kind: ChartKind, labels: &mut Vec<String>, series: &[Series]) {
    if kind == ChartKind::Bar && labels.is_empty() {
        let max_len = series.iter().map(|s| s.points.len()).max().unwrap_or(0);
        for i in 0..max_len {
            labels.push((i + 1).to_string());
        }
    }
}

fn parse_root_val(text: &str) -> crate::StrResult<Val> {
    if text.starts_with('{') {
        return parse_json_val(text);
    }
    #[cfg(feature = "format-markdown")]
    {
        let node = weavon_yaml::parse_single(text, weavon_yaml::Limits::default())
            .map_err(|e| weavon_ast::join_text!("invalid YAML in chart spec: ", e))?;
        Ok(from_yaml_node(&node))
    }
    #[cfg(not(feature = "format-markdown"))]
    {
        parse_simple_kv(text)
    }
}

fn parse_json_val(text: &str) -> crate::StrResult<Val> {
    let tape = JsonTape::parse_with_max_values(text.as_bytes(), 100_000)
        .map_err(|e| weavon_ast::join_text!("invalid JSON in chart spec: ", e))?;
    Ok(from_json_val(tape.root()))
}

fn from_json_val(v: JsonValue<'_>) -> Val {
    match v.kind() {
        JsonKind::Null => Val::Null,
        JsonKind::Bool(b) => Val::Bool(b),
        JsonKind::Number(n) => n
            .parse::<f64>()
            .map_or_else(|_| Val::Str(n.to_owned()), Val::Num),
        JsonKind::String(s) => Val::Str(s.to_owned()),
        JsonKind::Array => Val::Seq(v.items().map(from_json_val).collect()),
        JsonKind::Object => Val::Map(
            v.entries()
                .map(|(k, val)| (k.to_owned(), from_json_val(val)))
                .collect(),
        ),
    }
}

#[cfg(feature = "format-markdown")]
fn from_yaml_node(node: &weavon_yaml::Node) -> Val {
    use weavon_yaml::{Kind, Value};
    match &node.kind {
        Kind::Mapping(entries) => Val::Map(
            entries
                .iter()
                .map(|(k, v)| {
                    (
                        k.scalar_text().unwrap_or_default().to_owned(),
                        from_yaml_node(v),
                    )
                })
                .collect(),
        ),
        Kind::Sequence(items) => Val::Seq(items.iter().map(from_yaml_node).collect()),
        Kind::Scalar { text, style } => {
            if !matches!(style, weavon_yaml::Style::Plain) {
                return Val::Str(text.clone());
            }
            match node.value() {
                Ok(Value::Null) => Val::Null,
                Ok(Value::Bool(b)) => Val::Bool(b),
                Ok(Value::Integer(i)) => Val::Num(i as f64),
                Ok(Value::Float(f)) => f
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite())
                    .map_or_else(|| Val::Str(text.clone()), Val::Num),
                _ => Val::Str(text.clone()),
            }
        }
    }
}

#[cfg(not(feature = "format-markdown"))]
fn parse_simple_kv(text: &str) -> crate::StrResult<Val> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once(':') else {
            return Err(weavon_ast::join_text!("cannot parse chart line '", trimmed, "'").into());
        };
        let key = k.trim().to_owned();
        let raw_v = v.trim();
        let val = if raw_v.starts_with('[') || raw_v.starts_with('{') {
            parse_json_val(raw_v)?
        } else if let Ok(n) = raw_v.parse::<f64>() {
            Val::Num(n)
        } else {
            Val::Str(raw_v.trim_matches(['"', '\'']).to_owned())
        };
        entries.push((key, val));
    }
    Ok(Val::Map(entries))
}

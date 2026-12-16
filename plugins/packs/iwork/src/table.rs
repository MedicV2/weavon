//! | Message | Field | Content |
//! | --- | --- | --- |
//! | `TableModelArchive` | 4 | `DataStore` |
//! | `TableModelArchive` | 6, 7 | number of rows, number of columns |
//! | `TableModelArchive` | 8 | table name |
//! | `DataStore` | 3 | `TileStorage` |
//! | `DataStore` | 4 | reference to the `TableDataList` of strings |
//! | `DataStore` | 17 | reference to the `TableDataList` of rich text |
//! | `TileStorage` | 1 | tile, repeated: tile number (1) and reference to a `TST.Tile` (2) |
//! | `Tile` | 5 | `TileRowInfo`, repeated |
//! | `TileRowInfo` | 1 | row number in the tile |
//! | `TileRowInfo` | 6, 7 | cell records and their offsets |
//! | `TileRowInfo` | 3, 4 | cell records and their offsets of the older layout |
//! | `TileRowInfo` | 8 | when set, the offsets count 32-bit words, not bytes |
//! | `TableDataList` | 3 | entry, repeated: key (1), string (3), rich text reference (9) |
//!
//! A tile holds `TILE_ROWS` rows. The offsets are one little-endian `u16`
//! for each column, and `0xFFFF` marks a column with no cell. A cell
//! record of version 5 starts with the version, the cell type, 2 reserved
//! bytes, and a little-endian `u32` of flags. The values that the flags
//! name follow in the order of their bits.

use std::collections::BTreeMap;

use weavon_ast::{Block, Caption, Cell, ColSpec, Row, Table, TableBody};
use weavon_plugin_sdk::Failure;

use crate::MAX_TABLE_CELLS;
use crate::proto::{Message, take};
use crate::store::{ObjectId, Store, types};
use crate::text::{Storage, inlines};

const TILE_ROWS: u64 = 256;
const RICH_TEXT_DEPTH: usize = 2;
const NO_CELL: u16 = 0xFFFF;
const CELL_VERSION: u8 = 5;
/// Seconds from 1970-01-01 to 2001-01-01, the epoch of a date cell.
const APPLE_EPOCH: i64 = 978_307_200;

const FLAG_DECIMAL: u32 = 0x1;
const FLAG_DOUBLE: u32 = 0x2;
const FLAG_SECONDS: u32 = 0x4;
const FLAG_STRING: u32 = 0x8;
const FLAG_RICH_TEXT: u32 = 0x10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CellType {
    Number,
    Text,
    Date,
    Bool,
    Duration,
    Error,
    RichText,
    Currency,
}

impl CellType {
    fn from_byte(byte: u8) -> Option<CellType> {
        match byte {
            2 => Some(CellType::Number),
            3 => Some(CellType::Text),
            5 => Some(CellType::Date),
            6 => Some(CellType::Bool),
            7 => Some(CellType::Duration),
            8 => Some(CellType::Error),
            9 => Some(CellType::RichText),
            10 => Some(CellType::Currency),
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
struct Record {
    decimal: Option<[u8; 16]>,
    double: Option<f64>,
    seconds: Option<f64>,
    string: Option<u64>,
    rich_text: Option<u64>,
}

impl Record {
    fn read(bytes: &[u8]) -> Result<Option<(CellType, Record)>, Failure> {
        let mut pos = 0;
        let header = take(bytes, &mut pos, 8)?;
        let [version, kind, _, _, a, b, c, d] = *header else {
            return Err(Failure::Malformed);
        };
        if version != CELL_VERSION {
            return Ok(None);
        }
        let Some(kind) = CellType::from_byte(kind) else {
            return Ok(None);
        };
        let flags = u32::from_le_bytes([a, b, c, d]);
        let mut field = |flag: u32, len: u64| -> Result<Option<&[u8]>, Failure> {
            (flags & flag != 0)
                .then(|| take(bytes, &mut pos, len))
                .transpose()
        };
        let decimal = field(FLAG_DECIMAL, 16)?.map(array::<16>).transpose()?;
        let double = field(FLAG_DOUBLE, 8)?.map(f64_le).transpose()?;
        let seconds = field(FLAG_SECONDS, 8)?.map(f64_le).transpose()?;
        let string = field(FLAG_STRING, 4)?.map(u32_le).transpose()?;
        let rich_text = field(FLAG_RICH_TEXT, 4)?.map(u32_le).transpose()?;
        let record = Record {
            decimal,
            double,
            seconds,
            string,
            rich_text,
        };
        Ok(Some((kind, record)))
    }
}

fn array<const N: usize>(bytes: &[u8]) -> Result<[u8; N], Failure> {
    bytes.try_into().map_err(|_| Failure::Malformed)
}

fn f64_le(bytes: &[u8]) -> Result<f64, Failure> {
    array(bytes).map(f64::from_le_bytes)
}

fn u32_le(bytes: &[u8]) -> Result<u64, Failure> {
    array(bytes).map(|bytes| u64::from(u32::from_le_bytes(bytes)))
}

struct Lists<'s> {
    store: &'s Store,
    strings: BTreeMap<u64, &'s str>,
    rich_text: BTreeMap<u64, ObjectId>,
}

impl<'s> Lists<'s> {
    fn read(store: &'s Store, data_store: &Message<'s>) -> Result<Self, Failure> {
        let mut strings = BTreeMap::new();
        for entry in entries(store, data_store.reference(4)?) {
            let entry = entry?;
            if let (Some(key), Some(text)) = (entry.uint(1)?, entry.string(3)?) {
                strings.insert(key, text);
            }
        }
        let mut rich_text = BTreeMap::new();
        for entry in entries(store, data_store.reference(17)?) {
            let entry = entry?;
            if let (Some(key), Some(payload)) = (entry.uint(1)?, entry.reference(9)?) {
                rich_text.insert(key, payload);
            }
        }
        Ok(Lists {
            store,
            strings,
            rich_text,
        })
    }

    fn rich_text(&self, key: u64) -> Result<Option<String>, Failure> {
        let Some(payload) = self.rich_text.get(&key) else {
            return Ok(None);
        };
        let found = self
            .store
            .reach(&[*payload], types::TSWP_STORAGE, RICH_TEXT_DEPTH, |_| true);
        let Some(message) = found
            .first()
            .and_then(|id| self.store.message(*id, types::TSWP_STORAGE))
        else {
            return Ok(None);
        };
        Ok(Some(Storage::read(message)?.plain()))
    }

    fn text(&self, kind: CellType, record: &Record) -> Result<Option<String>, Failure> {
        let number = || {
            record
                .decimal
                .as_ref()
                .and_then(decimal_text)
                .or_else(|| record.double.map(|value| value.to_string()))
        };
        Ok(match kind {
            CellType::Number | CellType::Duration | CellType::Currency => number(),
            CellType::Text => record
                .string
                .and_then(|key| self.strings.get(&key))
                .map(|text| (*text).to_owned()),
            CellType::Date => record.seconds.and_then(date_text),
            CellType::Bool => record
                .double
                .map(|value| if value == 0.0 { "FALSE" } else { "TRUE" }.to_owned()),
            CellType::Error => Some("#ERROR".to_owned()),
            CellType::RichText => match record.rich_text {
                Some(key) => self.rich_text(key)?,
                None => None,
            },
        })
    }
}

fn entries<'s>(
    store: &'s Store,
    list: Option<ObjectId>,
) -> impl Iterator<Item = Result<Message<'s>, Failure>> {
    list.and_then(|id| store.message(id, types::TST_DATA_LIST))
        .into_iter()
        .flat_map(|list| list.messages(3))
}

/// Returns the value of a decimal128 cell (IEEE 754-2008, binary integer
/// decimal) as decimal text, or `None` for an infinity, a NaN, or a
/// coefficient that the encoding does not allow.
fn decimal_text(bytes: &[u8; 16]) -> Option<String> {
    const BIAS: i32 = 6176;
    const MAX_PLAIN_EXPONENT: i32 = 40;
    let bits = u128::from_le_bytes(*bytes);
    if (bits >> 125) & 3 == 3 {
        return None;
    }
    let negative = bits >> 127 == 1;
    let exponent = i32::try_from((bits >> 113) & 0x3FFF).ok()? - BIAS;
    let coefficient = bits & ((1 << 113) - 1);
    if coefficient >= 10u128.pow(34) {
        return None;
    }
    let digits = coefficient.to_string();
    let mut text = if coefficient == 0 {
        "0".to_owned()
    } else if exponent.abs() > MAX_PLAIN_EXPONENT {
        format!("{digits}E{exponent}")
    } else if exponent >= 0 {
        format!("{digits}{}", "0".repeat(exponent.unsigned_abs() as usize))
    } else {
        let point = digits.len() as i32 + exponent;
        let (whole, fraction) = if point > 0 {
            let (whole, fraction) = digits.split_at(point as usize);
            (whole.to_owned(), fraction.to_owned())
        } else {
            (
                "0".to_owned(),
                format!("{}{digits}", "0".repeat(point.unsigned_abs() as usize)),
            )
        };
        let fraction = fraction.trim_end_matches('0');
        if fraction.is_empty() {
            whole
        } else {
            format!("{whole}.{fraction}")
        }
    };
    if negative && coefficient != 0 {
        text.insert(0, '-');
    }
    Some(text)
}

/// The fraction of a second has the digits of the shortest decimal that
/// gives back the `f64`, rounded to nanoseconds.
fn date_text(seconds: f64) -> Option<String> {
    const MAX_SECONDS: f64 = 1e12;
    const SECONDS_PER_DAY: i64 = 86_400;
    const NANOS_PER_SECOND: u32 = 1_000_000_000;
    const FRACTION_DIGITS: usize = 9;
    if !seconds.is_finite() || seconds.abs() > MAX_SECONDS {
        return None;
    }
    let magnitude = seconds.abs();
    let mut decimal = magnitude.to_string();
    if decimal
        .split_once('.')
        .is_some_and(|(_, fraction)| fraction.len() > FRACTION_DIGITS)
    {
        decimal = format!("{magnitude:.FRACTION_DIGITS$}");
    }
    let (whole, fraction) = decimal.split_once('.').unwrap_or((&decimal, ""));
    let mut whole: i64 = whole.parse().ok()?;
    let mut nanos: u32 = format!("{fraction:0<FRACTION_DIGITS$}").parse().ok()?;
    if seconds.is_sign_negative() {
        whole = -whole;
        if nanos != 0 {
            whole -= 1;
            nanos = NANOS_PER_SECOND - nanos;
        }
    }
    let total = whole + APPLE_EPOCH;
    let (days, time) = (
        total.div_euclid(SECONDS_PER_DAY),
        total.rem_euclid(SECONDS_PER_DAY),
    );
    let (year, month, day) = civil_from_days(days);
    let date = format!("{year:04}-{month:02}-{day:02}");
    if time == 0 && nanos == 0 {
        return Some(date);
    }
    let (hour, minute, second) = (time / 3600, time / 60 % 60, time % 60);
    let mut text = format!("{date}T{hour:02}:{minute:02}:{second:02}");
    if nanos != 0 {
        text.push('.');
        text.push_str(format!("{nanos:0FRACTION_DIGITS$}").trim_end_matches('0'));
    }
    Some(text)
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    const DAYS_FROM_0000_03_01_TO_1970_01_01: i64 = 719_468;
    const DAYS_PER_4_YEARS: i64 = 1_461;
    const DAYS_PER_100_YEARS: i64 = 36_524;
    const DAYS_PER_400_YEARS: i64 = 146_097;
    let days = days + DAYS_FROM_0000_03_01_TO_1970_01_01;
    let era = days.div_euclid(DAYS_PER_400_YEARS);
    let day_of_era = days.rem_euclid(DAYS_PER_400_YEARS);
    let year_of_era = (day_of_era - day_of_era / (DAYS_PER_4_YEARS - 1)
        + day_of_era / DAYS_PER_100_YEARS
        - day_of_era / (DAYS_PER_400_YEARS - 1))
        / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

type Grid = BTreeMap<(u64, u64), String>;

fn read_row(
    row: Message<'_>,
    first_row: u64,
    size: (u64, u64),
    lists: &Lists<'_>,
    grid: &mut Grid,
) -> Result<(), Failure> {
    let Some(index) = row.uint(1)? else {
        return Ok(());
    };
    let row_number = first_row.checked_add(index).ok_or(Failure::Malformed)?;
    if row_number >= size.0 {
        return Ok(());
    }
    let (records, offsets) = match (row.bytes(6)?, row.bytes(7)?) {
        (Some(records), Some(offsets)) => (records, offsets),
        _ => match (row.bytes(3)?, row.bytes(4)?) {
            (Some(records), Some(offsets)) => (records, offsets),
            _ => return Ok(()),
        },
    };
    let unit = if row.uint(8)?.unwrap_or(0) != 0 { 4 } else { 1 };
    for (column, offset) in offsets.as_chunks::<2>().0.iter().enumerate() {
        let column = column as u64;
        let offset = u16::from_le_bytes(*offset);
        if offset == NO_CELL || column >= size.1 {
            continue;
        }
        let record = records
            .get(usize::from(offset) * unit..)
            .ok_or(Failure::Malformed)?;
        let Some((kind, record)) = Record::read(record)? else {
            continue;
        };
        if let Some(text) = lists
            .text(kind, &record)?
            .filter(|text| !text.trim().is_empty())
        {
            if grid.len() == MAX_TABLE_CELLS {
                return Err(Failure::Limit);
            }
            grid.insert((row_number, column), text);
        }
    }
    Ok(())
}

fn cell(text: Option<&String>) -> Result<Cell, Failure> {
    let inlines = match text {
        Some(text) => inlines(text)?,
        None => Vec::new(),
    };
    Ok(Cell {
        content: if inlines.is_empty() {
            Vec::new()
        } else {
            vec![Block::Plain(inlines)]
        },
        ..Cell::default()
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TableName {
    Caption,
    Hidden,
}

pub(crate) fn table(
    store: &Store,
    id: ObjectId,
    name: TableName,
) -> Result<Option<Block>, Failure> {
    let Some(model) = store.message(id, types::TST_TABLE_MODEL) else {
        return Ok(None);
    };
    let Some(data_store) = model.message(4)? else {
        return Ok(None);
    };
    let size = (
        model.uint(6)?.unwrap_or(u64::MAX),
        model.uint(7)?.unwrap_or(u64::MAX),
    );
    let lists = Lists::read(store, &data_store)?;
    let mut grid = Grid::new();
    if let Some(tiles) = data_store.message(3)? {
        for tile in tiles.messages(1) {
            let tile = tile?;
            let (Some(number), Some(tile)) = (tile.uint(1)?, tile.reference(2)?) else {
                continue;
            };
            let Some(tile) = store.message(tile, types::TST_TILE) else {
                continue;
            };
            let first_row = number.checked_mul(TILE_ROWS).ok_or(Failure::Malformed)?;
            for row in tile.messages(5) {
                read_row(row?, first_row, size, &lists, &mut grid)?;
            }
        }
    }
    let rows = grid.keys().map(|(row, _)| row + 1).max().unwrap_or(0);
    let columns = grid.keys().map(|(_, column)| column + 1).max().unwrap_or(0);
    if rows == 0 {
        return Ok(None);
    }
    if rows.saturating_mul(columns) > MAX_TABLE_CELLS as u64 {
        return Err(Failure::Limit);
    }
    let body = (0..rows)
        .map(|row| {
            Ok(Row {
                cells: (0..columns)
                    .map(|column| cell(grid.get(&(row, column))))
                    .collect::<Result<_, _>>()?,
                ..Row::default()
            })
        })
        .collect::<Result<_, Failure>>()?;
    let caption = match model.string(8)?.filter(|_| name == TableName::Caption) {
        Some(name) => Caption {
            short: None,
            long: vec![Block::Plain(inlines(name)?)],
        },
        None => Caption::default(),
    };
    Ok(Some(Block::Table(Box::new(Table {
        caption,
        col_specs: vec![ColSpec::default(); columns as usize],
        bodies: vec![TableBody {
            body,
            ..TableBody::default()
        }],
        ..Table::default()
    }))))
}

#[cfg(test)]
mod tests {
    use super::{date_text, decimal_text};

    fn decimal(coefficient: u128, exponent: i32, negative: bool) -> [u8; 16] {
        let biased = u128::try_from(exponent + 6176).unwrap_or_default();
        let sign = u128::from(negative) << 127;
        (sign | (biased << 113) | coefficient).to_le_bytes()
    }

    #[test]
    fn decimal_cells_give_exact_decimal_text() {
        assert_eq!(
            decimal_text(&decimal(1200, 0, false)).as_deref(),
            Some("1200")
        );
        assert_eq!(
            decimal_text(&decimal(12, 2, false)).as_deref(),
            Some("1200")
        );
        assert_eq!(
            decimal_text(&decimal(12_345, -2, true)).as_deref(),
            Some("-123.45")
        );
        assert_eq!(
            decimal_text(&decimal(5, -3, false)).as_deref(),
            Some("0.005")
        );
        assert_eq!(
            decimal_text(&decimal(2500, -2, false)).as_deref(),
            Some("25")
        );
        assert_eq!(decimal_text(&decimal(0, 0, true)).as_deref(), Some("0"));
        assert_eq!(
            decimal_text(&decimal(7, 60, false)).as_deref(),
            Some("7E60")
        );
        assert_eq!(decimal_text(&[0xFF; 16]), None);
    }

    #[test]
    fn date_cells_count_seconds_from_2001() {
        assert_eq!(date_text(0.0).as_deref(), Some("2001-01-01"));
        assert_eq!(
            date_text(731_255_400.0).as_deref(),
            Some("2024-03-04T14:30:00")
        );
        assert_eq!(date_text(-86_400.0).as_deref(), Some("2000-12-31"));
        assert_eq!(date_text(f64::NAN), None);
    }

    #[test]
    fn date_cells_keep_fractions_of_a_second() {
        assert_eq!(date_text(0.5).as_deref(), Some("2001-01-01T00:00:00.5"));
        assert_eq!(date_text(-0.5).as_deref(), Some("2000-12-31T23:59:59.5"));
        assert_eq!(
            date_text(731_255_400.125).as_deref(),
            Some("2024-03-04T14:30:00.125")
        );
    }

    #[test]
    fn date_cells_keep_fractions_below_a_millisecond() {
        assert_eq!(
            date_text(0.0004).as_deref(),
            Some("2001-01-01T00:00:00.0004")
        );
        assert_eq!(
            date_text(-0.0004).as_deref(),
            Some("2000-12-31T23:59:59.9996")
        );
        assert_eq!(
            date_text(59.9996).as_deref(),
            Some("2001-01-01T00:00:59.9996")
        );
        assert_eq!(
            date_text(731_255_400.000_001).as_deref(),
            Some("2024-03-04T14:30:00.000001")
        );
        assert_eq!(
            date_text(731_255_400.000_4).as_deref(),
            Some("2024-03-04T14:30:00.0004")
        );
        assert_eq!(
            date_text(0.000_000_001).as_deref(),
            Some("2001-01-01T00:00:00.000000001")
        );
        assert_eq!(date_text(0.000_000_000_4).as_deref(), Some("2001-01-01"));
        assert_eq!(date_text(-0.0).as_deref(), Some("2001-01-01"));
        assert_eq!(
            date_text(59.999_999_999_9).as_deref(),
            Some("2001-01-01T00:01:00")
        );
    }
}

use std::cmp::Ordering;
use std::str::FromStr;

use bigdecimal::{BigDecimal, RoundingMode};
use dayudb_catalog::ColumnType;
use time::macros::format_description;
use time::{Date, Month, Time};

use crate::json::Json;
use crate::{Error, Result};

/// SQL 运行时值。
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    BigInt(i64),
    Double(f64),
    Numeric(BigDecimal),
    Text(String),
    Boolean(bool),
    Date(i32),
    Time(i64),
    Timestamp(i64),
    TimestampTz(i64),
    Interval { months: i32, days: i32, micros: i64 },
    Bytea(Vec<u8>),
    Jsonb(Json),
    Uuid(String),
}

impl Value {
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "NULL",
            Value::BigInt(_) => "BIGINT",
            Value::Double(_) => "DOUBLE PRECISION",
            Value::Numeric(_) => "NUMERIC",
            Value::Text(_) => "TEXT",
            Value::Boolean(_) => "BOOLEAN",
            Value::Date(_) => "DATE",
            Value::Time(_) => "TIME",
            Value::Timestamp(_) => "TIMESTAMP",
            Value::TimestampTz(_) => "TIMESTAMPTZ",
            Value::Interval { .. } => "INTERVAL",
            Value::Bytea(_) => "BYTEA",
            Value::Jsonb(_) => "JSONB",
            Value::Uuid(_) => "UUID",
        }
    }

    /// 运行时值对应的 SQL 类型；NULL 没有类型信息，按 TEXT 处理。
    #[must_use]
    pub fn column_type(&self) -> ColumnType {
        match self {
            Value::Null | Value::Text(_) => ColumnType::Text,
            Value::BigInt(_) => ColumnType::BigInt,
            Value::Double(_) => ColumnType::Double,
            Value::Numeric(_) => ColumnType::Numeric {
                precision: 38,
                scale: 9,
            },
            Value::Boolean(_) => ColumnType::Boolean,
            Value::Date(_) => ColumnType::Date,
            Value::Time(_) => ColumnType::Time,
            Value::Timestamp(_) => ColumnType::Timestamp,
            Value::TimestampTz(_) => ColumnType::TimestampTz,
            Value::Interval { .. } => ColumnType::Interval,
            Value::Bytea(_) => ColumnType::Bytea,
            Value::Jsonb(_) => ColumnType::Jsonb,
            Value::Uuid(_) => ColumnType::Uuid,
        }
    }

    #[must_use]
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    #[must_use]
    pub fn truth(&self) -> Option<bool> {
        match self {
            Value::Null => None,
            Value::Boolean(value) => Some(*value),
            _ => None,
        }
    }

    /// 行编码中的单列内容：类型标记 + 负载。
    #[must_use]
    pub fn encode_cell(&self) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        match self {
            Value::Null => return None,
            Value::BigInt(value) => {
                out.push(1);
                out.extend_from_slice(&value.to_be_bytes());
            }
            Value::Double(value) => {
                out.push(2);
                out.extend_from_slice(&value.to_bits().to_be_bytes());
            }
            Value::Text(value) => {
                out.push(3);
                out.extend_from_slice(value.as_bytes());
            }
            Value::Boolean(value) => {
                out.push(4);
                out.push(u8::from(*value));
            }
            Value::Numeric(value) => {
                out.push(5);
                out.extend_from_slice(value.to_string().as_bytes());
            }
            Value::Date(value) => {
                out.push(6);
                out.extend_from_slice(&value.to_be_bytes());
            }
            Value::Time(value) | Value::Timestamp(value) | Value::TimestampTz(value) => {
                out.push(match self {
                    Value::Time(_) => 7,
                    Value::Timestamp(_) => 8,
                    _ => 9,
                });
                out.extend_from_slice(&value.to_be_bytes());
            }
            Value::Interval {
                months,
                days,
                micros,
            } => {
                out.push(10);
                out.extend_from_slice(&months.to_be_bytes());
                out.extend_from_slice(&days.to_be_bytes());
                out.extend_from_slice(&micros.to_be_bytes());
            }
            Value::Bytea(value) => {
                out.push(11);
                out.extend_from_slice(value);
            }
            Value::Jsonb(value) => {
                out.push(12);
                out.extend_from_slice(value.to_canonical().as_bytes());
            }
            Value::Uuid(value) => {
                out.push(13);
                out.extend_from_slice(value.as_bytes());
            }
        }
        Some(out)
    }

    pub fn decode_cell(ty: ColumnType, bytes: &[u8]) -> Result<Self> {
        let Some((&tag, payload)) = bytes.split_first() else {
            return Err(Error::internal("empty row cell"));
        };
        // 数组列以规范文本字面量存储：单元 tag 是 Text(3)，不是数组标签。
        let expected = match ty {
            ColumnType::BigInt => 1,
            ColumnType::Double => 2,
            ColumnType::Text => 3,
            ColumnType::Boolean => 4,
            ColumnType::Numeric { .. } => 5,
            ColumnType::Date => 6,
            ColumnType::Time => 7,
            ColumnType::Timestamp => 8,
            ColumnType::TimestampTz => 9,
            ColumnType::Interval => 10,
            ColumnType::Bytea => 11,
            ColumnType::Jsonb => 12,
            ColumnType::Uuid => 13,
            ColumnType::Array(_) => 3,
        };
        if tag != expected {
            return Err(Error::internal(format!(
                "row cell type mismatch: expected {}, got tag {tag}",
                ty.name()
            )));
        }
        match ty {
            ColumnType::BigInt if payload.len() == 8 => Ok(Value::BigInt(i64::from_be_bytes(
                payload.try_into().expect("length checked"),
            ))),
            ColumnType::Double if payload.len() == 8 => Ok(Value::Double(f64::from_bits(
                u64::from_be_bytes(payload.try_into().expect("length checked")),
            ))),
            ColumnType::Text | ColumnType::Array(_) => String::from_utf8(payload.to_vec())
                .map(Value::Text)
                .map_err(|_| Error::internal("text cell is not valid UTF-8")),
            ColumnType::Boolean if payload.len() == 1 => Ok(Value::Boolean(payload[0] != 0)),
            ColumnType::Numeric { .. } => {
                let text = std::str::from_utf8(payload)
                    .map_err(|_| Error::internal("numeric cell is not valid UTF-8"))?;
                BigDecimal::from_str(text)
                    .map(Value::Numeric)
                    .map_err(|_| Error::internal("numeric cell is invalid"))
            }
            ColumnType::Date if payload.len() == 4 => Ok(Value::Date(i32::from_be_bytes(
                payload.try_into().expect("length checked"),
            ))),
            ColumnType::Time if payload.len() == 8 => Ok(Value::Time(i64::from_be_bytes(
                payload.try_into().expect("length checked"),
            ))),
            ColumnType::Timestamp if payload.len() == 8 => Ok(Value::Timestamp(
                i64::from_be_bytes(payload.try_into().expect("length checked")),
            )),
            ColumnType::TimestampTz if payload.len() == 8 => Ok(Value::TimestampTz(
                i64::from_be_bytes(payload.try_into().expect("length checked")),
            )),
            ColumnType::Interval if payload.len() == 16 => {
                let months = i32::from_be_bytes(payload[0..4].try_into().expect("length checked"));
                let days = i32::from_be_bytes(payload[4..8].try_into().expect("length checked"));
                let micros = i64::from_be_bytes(payload[8..16].try_into().expect("length checked"));
                Ok(Value::Interval {
                    months,
                    days,
                    micros,
                })
            }
            ColumnType::Bytea => Ok(Value::Bytea(payload.to_vec())),
            ColumnType::Jsonb => {
                let text = std::str::from_utf8(payload)
                    .map_err(|_| Error::internal("jsonb cell is not valid UTF-8"))?;
                Json::parse(text).map(Value::Jsonb)
            }
            ColumnType::Uuid => {
                let text = std::str::from_utf8(payload)
                    .map_err(|_| Error::internal("uuid cell is not valid UTF-8"))?;
                Ok(Value::Uuid(text.to_string()))
            }
            _ => Err(Error::internal(format!(
                "row cell length mismatch for {}",
                ty.name()
            ))),
        }
    }

    /// SQL 比较：NULL 返回 None；数值之间允许 BIGINT/DOUBLE/NUMERIC 跨类型比较。
    #[must_use]
    pub fn compare(&self, other: &Value) -> Option<Ordering> {
        match (self, other) {
            (Value::Null, _) | (_, Value::Null) => None,
            (Value::BigInt(a), Value::BigInt(b)) => Some(a.cmp(b)),
            (Value::Double(a), Value::Double(b)) => Some(a.total_cmp(b)),
            (Value::Text(a), Value::Text(b)) => Some(a.cmp(b)),
            (Value::Boolean(a), Value::Boolean(b)) => Some(a.cmp(b)),
            (Value::Date(a), Value::Date(b)) => Some(a.cmp(b)),
            (Value::Time(a), Value::Time(b)) => Some(a.cmp(b)),
            (Value::Timestamp(a), Value::Timestamp(b)) => Some(a.cmp(b)),
            (Value::TimestampTz(a), Value::TimestampTz(b)) => Some(a.cmp(b)),
            (Value::Bytea(a), Value::Bytea(b)) => Some(a.cmp(b)),
            (Value::Jsonb(a), Value::Jsonb(b)) => Some(a.cmp(b)),
            (Value::Uuid(a), Value::Uuid(b)) => Some(a.cmp(b)),
            (Value::Interval { .. }, Value::Interval { .. }) => None,
            _ => {
                let (a, b) = (numeric_value(self)?, numeric_value(other)?);
                Some(a.cmp(&b))
            }
        }
    }

    /// 排序用全序：NULL 永远最小。
    #[must_use]
    pub fn total_cmp_for_sort(&self, other: &Value) -> Ordering {
        match (self, other) {
            (Value::Null, Value::Null) => Ordering::Equal,
            (Value::Null, _) => Ordering::Less,
            (_, Value::Null) => Ordering::Greater,
            _ => self.compare(other).unwrap_or(Ordering::Equal),
        }
    }

    #[must_use]
    pub fn format(&self) -> String {
        match self {
            Value::Null => "NULL".into(),
            Value::BigInt(value) => value.to_string(),
            Value::Double(value) => {
                if value.fract() == 0.0 && value.is_finite() {
                    format!("{value:.1}")
                } else {
                    value.to_string()
                }
            }
            Value::Numeric(value) => value.to_string(),
            Value::Text(value) => value.clone(),
            Value::Boolean(value) => if *value { "t" } else { "f" }.into(),
            Value::Date(days) => format_date(*days),
            Value::Time(micros) => format_time(*micros),
            Value::Timestamp(micros) | Value::TimestampTz(micros) => format_timestamp(*micros),
            Value::Interval {
                months,
                days,
                micros,
            } => format_interval(*months, *days, *micros),
            Value::Bytea(bytes) => format_bytea(bytes),
            Value::Jsonb(value) => value.to_canonical(),
            Value::Uuid(value) => value.clone(),
        }
    }
}

/// 解析并规范化 UUID：接受带/不带连字符的十六进制，统一输出小写 36 字符形式。
pub fn parse_uuid(text: &str) -> Result<String> {
    let trimmed = text.trim();
    let compact: String = trimmed.chars().filter(|ch| *ch != '-').collect();
    if compact.len() != 32 || !compact.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err(Error::sql(
            "22P02",
            format!("invalid input syntax for type uuid: \"{text}\""),
        ));
    }
    let lower = compact.to_ascii_lowercase();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &lower[0..8],
        &lower[8..12],
        &lower[12..16],
        &lower[16..20],
        &lower[20..32]
    ))
}

/// `CAST(value AS JSONB)`：文本按 JSON 解析，其它类型转成对应的 JSON 标量。
pub fn to_jsonb(value: &Value) -> Result<Json> {
    Ok(match value {
        Value::Null => Json::Null,
        Value::Jsonb(json) => json.clone(),
        Value::Boolean(flag) => Json::Bool(*flag),
        Value::BigInt(number) => Json::Number(BigDecimal::from(*number)),
        Value::Double(number) => Json::Number(
            BigDecimal::from_str(&number.to_string())
                .map_err(|_| Error::sql("22P02", "invalid double"))?,
        ),
        Value::Numeric(number) => Json::Number(number.clone()),
        Value::Text(text) => Json::String(text.clone()),
        Value::Uuid(text) => Json::String(text.clone()),
        other => Json::String(other.format()),
    })
}

fn numeric_value(value: &Value) -> Option<BigDecimal> {
    match value {
        Value::BigInt(value) => Some(BigDecimal::from(*value)),
        Value::Double(value) => BigDecimal::from_str(&value.to_string()).ok(),
        Value::Numeric(value) => Some(value.clone()),
        Value::Text(value) => BigDecimal::from_str(value.trim()).ok(),
        _ => None,
    }
}

/// 按 NUMERIC(p,s) 做校验、舍入与补零。
pub fn coerce_numeric(value: &Value, precision: u8, scale: u8) -> Result<BigDecimal> {
    let raw = match value {
        Value::BigInt(value) => BigDecimal::from(*value),
        Value::Numeric(value) => value.clone(),
        Value::Double(value) => BigDecimal::from_str(&value.to_string())
            .map_err(|_| Error::sql("22P02", "invalid numeric value"))?,
        Value::Text(value) => BigDecimal::from_str(value).map_err(|_| {
            Error::sql(
                "22P02",
                format!("invalid input syntax for type numeric: {value}"),
            )
        })?,
        other => {
            return Err(Error::sql(
                "42804",
                format!("cannot cast {} to numeric", other.type_name()),
            ))
        }
    };
    let rounded = raw.with_scale_round(scale as i64, RoundingMode::HalfUp);
    let text = rounded.abs().to_string();
    let integer_digits = text
        .split('.')
        .next()
        .unwrap_or("0")
        .trim_start_matches('0')
        .len();
    if integer_digits > (precision as usize).saturating_sub(scale as usize) {
        return Err(Error::sql(
            "22003",
            format!("numeric field overflow for NUMERIC({precision},{scale})"),
        ));
    }
    Ok(rounded.with_scale(scale as i64))
}

// ---------------------------------------------------------------------------
// 日期时间辅助
// ---------------------------------------------------------------------------

const MICROS_PER_DAY: i64 = 86_400_000_000;
const EPOCH_JULIAN: i64 = 2_440_588;

fn days_to_date(days: i32) -> Result<Date> {
    Date::from_julian_day(EPOCH_JULIAN as i32 + days)
        .map_err(|_| Error::sql("22008", "date out of range"))
}

/// 当前 UTC 时间（epoch 微秒）。
#[must_use]
pub fn now_micros() -> i64 {
    let now = time::OffsetDateTime::now_utc();
    now.unix_timestamp() * 1_000_000 + i64::from(now.microsecond())
}

/// `extract(field from value)`：与 PostgreSQL 一样返回 `NUMERIC`。
pub fn extract_field(field: &str, value: &Value) -> Result<Value> {
    use bigdecimal::BigDecimal;

    let (date, time_of_day) = match value {
        Value::TimestampTz(micros) | Value::Timestamp(micros) => {
            let nanos = i128::from(*micros) * 1_000;
            let datetime = time::OffsetDateTime::from_unix_timestamp_nanos(nanos)
                .map_err(|_| Error::sql("22008", "timestamp out of range"))?;
            (Some(datetime.date()), Some(datetime.time()))
        }
        Value::Date(days) => {
            let date = Date::from_julian_day(EPOCH_JULIAN as i32 + *days)
                .map_err(|_| Error::sql("22008", "date out of range"))?;
            (Some(date), None)
        }
        Value::Time(micros) => {
            let micros = *micros;
            let seconds = micros.div_euclid(1_000_000);
            let fraction = micros.rem_euclid(1_000_000) as u32;
            let time = Time::from_hms_micro(
                (seconds / 3600) as u8,
                ((seconds / 60) % 60) as u8,
                (seconds % 60) as u8,
                fraction,
            )
            .map_err(|_| Error::sql("22008", "time out of range"))?;
            (None, Some(time))
        }
        Value::Null => return Ok(Value::Null),
        other => {
            return Err(Error::sql(
                "42804",
                format!(
                    "extract expects a date/time value, got {}",
                    other.type_name()
                ),
            ))
        }
    };

    let numeric = |value: i64| Value::Numeric(BigDecimal::from(value));
    let result = match field {
        "year" => numeric(i64::from(
            date.ok_or_else(|| Error::sql("42804", "extract(year) needs a date"))?
                .year(),
        )),
        "month" => numeric(i64::from(u8::from(
            date.ok_or_else(|| Error::sql("42804", "extract(month) needs a date"))?
                .month(),
        ))),
        "day" => numeric(i64::from(
            date.ok_or_else(|| Error::sql("42804", "extract(day) needs a date"))?
                .day(),
        )),
        "quarter" => {
            let month = u8::from(
                date.ok_or_else(|| Error::sql("42804", "extract(quarter) needs a date"))?
                    .month(),
            );
            numeric(i64::from((month - 1) / 3 + 1))
        }
        "doy" => numeric(i64::from(
            date.ok_or_else(|| Error::sql("42804", "extract(doy) needs a date"))?
                .ordinal(),
        )),
        "dow" => numeric(i64::from(
            date.ok_or_else(|| Error::sql("42804", "extract(dow) needs a date"))?
                .weekday()
                .number_days_from_sunday(),
        )),
        "isodow" => numeric(i64::from(
            date.ok_or_else(|| Error::sql("42804", "extract(isodow) needs a date"))?
                .weekday()
                .number_days_from_monday()
                + 1,
        )),
        "hour" => numeric(i64::from(
            time_of_day
                .ok_or_else(|| Error::sql("42804", "extract(hour) needs a time"))?
                .hour(),
        )),
        "minute" => numeric(i64::from(
            time_of_day
                .ok_or_else(|| Error::sql("42804", "extract(minute) needs a time"))?
                .minute(),
        )),
        "second" => {
            let time =
                time_of_day.ok_or_else(|| Error::sql("42804", "extract(second) needs a time"))?;
            let seconds = BigDecimal::from(i64::from(time.second()));
            let fraction =
                BigDecimal::from(i64::from(time.nanosecond())) / BigDecimal::from(1_000_000_000);
            Value::Numeric(seconds + fraction)
        }
        "epoch" => {
            let micros = match value {
                Value::TimestampTz(micros) | Value::Timestamp(micros) => *micros,
                Value::Date(days) => i64::from(*days) * MICROS_PER_DAY,
                Value::Time(micros) => *micros,
                _ => 0,
            };
            let seconds = BigDecimal::from(micros / 1_000_000);
            let fraction = BigDecimal::from(micros % 1_000_000) / BigDecimal::from(1_000_000);
            Value::Numeric(seconds + fraction)
        }
        other => {
            return Err(Error::sql(
                "22023",
                format!("unit \"{other}\" not recognized for extract"),
            ))
        }
    };
    Ok(result)
}

pub fn parse_date(text: &str) -> Result<i32> {
    let date =
        Date::parse(text.trim(), &format_description!("[year]-[month]-[day]")).map_err(|_| {
            Error::sql(
                "22007",
                format!("invalid input syntax for type date: {text}"),
            )
        })?;
    Ok(date.to_julian_day() - EPOCH_JULIAN as i32)
}

pub fn parse_time(text: &str) -> Result<i64> {
    let (base, fraction) = split_fraction(text.trim());
    let time =
        Time::parse(base, &format_description!("[hour]:[minute]:[second]")).map_err(|_| {
            Error::sql(
                "22007",
                format!("invalid input syntax for type time: {text}"),
            )
        })?;
    let micros = time.hour() as i64 * 3_600_000_000
        + time.minute() as i64 * 60_000_000
        + time.second() as i64 * 1_000_000
        + fraction;
    if !(0..MICROS_PER_DAY).contains(&micros) {
        return Err(Error::sql("22008", "time out of range"));
    }
    Ok(micros)
}

pub fn parse_timestamp(text: &str) -> Result<i64> {
    let text = text.trim();
    // 只有日期时按当天 00:00:00 解释（PG 行为）。
    let Some((date_part, time_part)) = text.split_once(' ').or_else(|| text.split_once('T')) else {
        return Ok(parse_date(text)? as i64 * MICROS_PER_DAY);
    };
    let days = parse_date(date_part)? as i64;
    let micros = parse_time(time_part)?;
    Ok(days * MICROS_PER_DAY + micros)
}

pub fn parse_interval(text: &str) -> Result<Value> {
    let mut months = 0i32;
    let mut days = 0i32;
    let mut micros = 0i64;
    let parts: Vec<&str> = text.split_whitespace().collect();
    let mut index = 0;
    while index < parts.len() {
        let part = parts[index];
        if part.contains(':') {
            micros += parse_clock(part)?;
            index += 1;
            continue;
        }
        let amount: i64 = part
            .parse()
            .map_err(|_| Error::sql("22007", format!("invalid interval: {text}")))?;
        let unit = parts
            .get(index + 1)
            .ok_or_else(|| Error::sql("22007", format!("missing interval unit after {part}")))?;
        match unit.to_ascii_lowercase().trim_end_matches('s') {
            "year" => {
                months = months
                    .checked_add(
                        (amount * 12)
                            .try_into()
                            .map_err(|_| Error::sql("22007", "interval out of range"))?,
                    )
                    .ok_or_else(|| Error::sql("22007", "interval out of range"))?
            }
            "month" | "mon" => {
                months = months
                    .checked_add(
                        amount
                            .try_into()
                            .map_err(|_| Error::sql("22007", "interval out of range"))?,
                    )
                    .ok_or_else(|| Error::sql("22007", "interval out of range"))?
            }
            "day" => {
                days = days
                    .checked_add(
                        amount
                            .try_into()
                            .map_err(|_| Error::sql("22007", "interval out of range"))?,
                    )
                    .ok_or_else(|| Error::sql("22007", "interval out of range"))?
            }
            "hour" => {
                micros = micros
                    .checked_add(
                        amount
                            .checked_mul(3_600_000_000)
                            .ok_or_else(|| Error::sql("22007", "interval out of range"))?,
                    )
                    .ok_or_else(|| Error::sql("22007", "interval out of range"))?
            }
            "minute" | "min" => {
                micros = micros
                    .checked_add(
                        amount
                            .checked_mul(60_000_000)
                            .ok_or_else(|| Error::sql("22007", "interval out of range"))?,
                    )
                    .ok_or_else(|| Error::sql("22007", "interval out of range"))?
            }
            "second" | "sec" => {
                micros = micros
                    .checked_add(
                        amount
                            .checked_mul(1_000_000)
                            .ok_or_else(|| Error::sql("22007", "interval out of range"))?,
                    )
                    .ok_or_else(|| Error::sql("22007", "interval out of range"))?
            }
            other => {
                return Err(Error::sql(
                    "22007",
                    format!("unsupported interval unit: {other}"),
                ))
            }
        }
        index += 2;
    }
    Ok(Value::Interval {
        months,
        days,
        micros,
    })
}

fn parse_clock(text: &str) -> Result<i64> {
    let mut pieces = text.split(':');
    let hours: i64 = pieces
        .next()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| Error::sql("22007", "invalid interval clock"))?;
    let minutes: i64 = pieces
        .next()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| Error::sql("22007", "invalid interval clock"))?;
    let seconds_text = pieces
        .next()
        .ok_or_else(|| Error::sql("22007", "invalid interval clock"))?;
    let (second_text, fraction) = split_fraction(seconds_text);
    let seconds: i64 = second_text
        .parse()
        .map_err(|_| Error::sql("22007", "invalid interval clock"))?;
    Ok(hours * 3_600_000_000 + minutes * 60_000_000 + seconds * 1_000_000 + fraction)
}

fn split_fraction(text: &str) -> (&str, i64) {
    match text.split_once('.') {
        Some((base, fraction)) => {
            let mut digits = fraction.chars().take(6).collect::<String>();
            while digits.len() < 6 {
                digits.push('0');
            }
            (base, digits.parse().unwrap_or(0))
        }
        None => (text, 0),
    }
}

pub fn add_interval(timestamp: i64, months: i32, days: i32, micros: i64) -> Result<i64> {
    let day = timestamp.div_euclid(MICROS_PER_DAY) as i32;
    let time = timestamp.rem_euclid(MICROS_PER_DAY);
    let date = days_to_date(day)?;
    let total_months = date.year() * 12 + (date.month() as i32 - 1) + months;
    let year = total_months.div_euclid(12);
    let month = Month::try_from((total_months.rem_euclid(12) + 1) as u8)
        .map_err(|_| Error::sql("22008", "timestamp out of range"))?;
    let mut day_of_month = date.day();
    while day_of_month > 1 && Date::from_calendar_date(year, month, day_of_month).is_err() {
        day_of_month -= 1;
    }
    let new_date = Date::from_calendar_date(year, month, day_of_month)
        .map_err(|_| Error::sql("22008", "timestamp out of range"))?;
    let new_days = (new_date.to_julian_day() - EPOCH_JULIAN as i32) as i64 + days as i64;
    Ok(new_days * MICROS_PER_DAY + time + micros)
}

#[derive(Debug, Clone, Copy)]
enum DateStyleKind {
    Iso,
    Postgres,
    Sql,
    German,
}

#[derive(Debug, Clone, Copy)]
struct DateStyle {
    kind: DateStyleKind,
    mdy: bool,
    dmy: bool,
}

thread_local! {
    static DATE_STYLE: std::cell::Cell<DateStyle> = const {
        std::cell::Cell::new(DateStyle {
            kind: DateStyleKind::Iso,
            mdy: true,
            dmy: false,
        })
    };
}

pub fn set_date_style(setting: &str) {
    let mut parts = setting.split(',');
    let style = parts.next().unwrap_or("ISO").trim().to_ascii_lowercase();
    let order = parts.next().unwrap_or("MDY").trim().to_ascii_uppercase();
    let kind = match style.as_str() {
        "postgres" => DateStyleKind::Postgres,
        "sql" => DateStyleKind::Sql,
        "german" => DateStyleKind::German,
        _ => DateStyleKind::Iso,
    };
    DATE_STYLE.with(|current| {
        current.set(DateStyle {
            kind,
            mdy: order != "DMY",
            dmy: order == "DMY",
        });
    });
}

fn format_date(days: i32) -> String {
    let Ok(date) = days_to_date(days) else {
        return days.to_string();
    };
    let year = date.year();
    let month = u8::from(date.month());
    let day = date.day();
    DATE_STYLE.with(|current| {
        let style = current.get();
        match style.kind {
            DateStyleKind::Iso => format!("{year:04}-{month:02}-{day:02}"),
            DateStyleKind::Postgres => {
                if style.dmy {
                    format!("{day:02}-{month:02}-{year:04}")
                } else if style.mdy {
                    format!("{month:02}-{day:02}-{year:04}")
                } else {
                    format!("{year:04}-{month:02}-{day:02}")
                }
            }
            DateStyleKind::Sql => {
                if style.dmy {
                    format!("{day:02}/{month:02}/{year:04}")
                } else if style.mdy {
                    format!("{month:02}/{day:02}/{year:04}")
                } else {
                    format!("{year:04}/{month:02}/{day:02}")
                }
            }
            DateStyleKind::German => format!("{day:02}.{month:02}.{year:04}"),
        }
    })
}

fn format_time(micros: i64) -> String {
    let micros = micros.rem_euclid(MICROS_PER_DAY);
    let hours = micros / 3_600_000_000;
    let minutes = (micros % 3_600_000_000) / 60_000_000;
    let seconds = (micros % 60_000_000) / 1_000_000;
    let fraction = micros % 1_000_000;
    if fraction == 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{hours:02}:{minutes:02}:{seconds:02}.{fraction:06}")
    }
}

fn format_timestamp(micros: i64) -> String {
    let days = micros.div_euclid(MICROS_PER_DAY) as i32;
    let time = micros.rem_euclid(MICROS_PER_DAY);
    format!("{} {}", format_date(days), format_time(time))
}

fn format_interval(months: i32, days: i32, micros: i64) -> String {
    let hours = micros / 3_600_000_000;
    let minutes = (micros % 3_600_000_000) / 60_000_000;
    let seconds = (micros % 60_000_000) / 1_000_000;
    format!("{months} mons {days} days {hours:02}:{minutes:02}:{seconds:02}")
}

fn format_bytea(bytes: &[u8]) -> String {
    let mut out = String::from("\\x");
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub fn parse_numeric(text: &str) -> Result<BigDecimal> {
    BigDecimal::from_str(text.trim()).map_err(|_| {
        Error::sql(
            "22P02",
            format!("invalid input syntax for type numeric: {text}"),
        )
    })
}

pub fn parse_bytea(text: &str) -> Result<Vec<u8>> {
    let text = text.trim();
    let Some(hex) = text.strip_prefix("\\x") else {
        return Err(Error::sql(
            "22P02",
            format!("invalid input syntax for type bytea: {text}"),
        ));
    };
    if hex.len() % 2 != 0 {
        return Err(Error::sql("22P02", "bytea hex length must be even"));
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for chunk in hex.as_bytes().chunks(2) {
        let value = std::str::from_utf8(chunk)
            .ok()
            .and_then(|part| u8::from_str_radix(part, 16).ok())
            .ok_or_else(|| Error::sql("22P02", "invalid bytea hex"))?;
        bytes.push(value);
    }
    Ok(bytes)
}

/// `to_char(date/time/timestamp, pattern)` 的常用日期时间子集。
fn to_char_numeric(value: &Value, pattern: &str) -> Result<String> {
    let number = match value {
        Value::BigInt(value) => BigDecimal::from(*value),
        Value::Numeric(value) => value.clone(),
        Value::Double(value) => BigDecimal::from_str(&value.to_string())
            .map_err(|_| Error::sql("22003", "numeric value out of range"))?,
        _ => unreachable!(),
    };
    let fill_mode = pattern.to_ascii_uppercase().contains("FM");
    let mut pattern = pattern.replace("FM", "").replace("fm", "");
    let upper = pattern.to_ascii_uppercase();
    // 去掉显式符号/括号标记，只保留数字骨架与前后缀。
    let sign_style = if upper.contains("PR") {
        "pr"
    } else if upper.contains("MI") {
        "mi"
    } else if upper.contains("PL") {
        "pl"
    } else if upper.contains("SG") {
        "sg"
    } else if upper.contains('S') {
        "s"
    } else {
        ""
    };
    for token in ["PR", "MI", "PL", "SG", "S"] {
        pattern = pattern
            .replace(token, "")
            .replace(&token.to_ascii_lowercase(), "");
    }
    let chars: Vec<char> = pattern.chars().collect();
    let is_digit = |ch: char| matches!(ch, '9' | '0');
    let is_numeric = |ch: char| matches!(ch, '9' | '0' | ',' | 'G' | 'D' | '.');
    let Some(first) = chars.iter().position(|ch| is_numeric(*ch)) else {
        return Err(Error::sql(
            "22023",
            format!("invalid number format \"{pattern}\""),
        ));
    };
    let last = chars
        .iter()
        .rposition(|ch| is_numeric(*ch))
        .unwrap_or(first);
    let prefix: String = chars[..first].iter().collect();
    let suffix: String = chars[last + 1..].iter().collect();
    let skeleton: String = chars[first..=last].iter().collect();

    let (integer_pattern, fraction_pattern) = match skeleton.split_once(['.', 'D']) {
        Some((integer, fraction)) => (integer, fraction),
        None => (skeleton.as_str(), ""),
    };
    let integer_digits = integer_pattern.chars().filter(|ch| is_digit(*ch)).count();
    let fraction_digits = fraction_pattern.chars().filter(|ch| is_digit(*ch)).count();
    if integer_digits == 0 {
        return Err(Error::sql(
            "22023",
            format!("invalid number format \"{pattern}\""),
        ));
    }
    let grouping =
        integer_pattern.contains(',') || integer_pattern.to_ascii_uppercase().contains('G');
    let decimal_char = ".";
    let zero_pad = integer_pattern
        .chars()
        .find(|ch| is_digit(*ch))
        .is_some_and(|ch| ch == '0');

    let negative = number < 0;
    let mut rounded = number
        .abs()
        .with_scale_round(fraction_digits as i64, RoundingMode::HalfUp);
    if fraction_digits == 0 {
        rounded = rounded.with_scale(0);
    }
    let rendered = rounded.to_string();
    let (mut integer, fraction) = match rendered.split_once('.') {
        Some((integer, fraction)) => (integer.to_string(), fraction.to_string()),
        None => (rendered, String::new()),
    };
    if integer.is_empty() {
        integer.push('0');
    }
    if integer.len() > integer_digits {
        let overflow = "#".repeat(if fill_mode {
            integer_digits
        } else {
            integer_digits + 1
        });
        return Ok(format!("{prefix}{overflow}{suffix}"));
    }
    if grouping {
        let mut grouped = String::new();
        for (index, ch) in integer.chars().rev().enumerate() {
            if index > 0 && index % 3 == 0 {
                grouped.push(',');
            }
            grouped.push(ch);
        }
        integer = grouped.chars().rev().collect();
    }
    let needed = if zero_pad {
        format!("{integer:0>integer_digits$}")
    } else {
        integer.clone()
    };
    let mut body = if fill_mode {
        if zero_pad {
            needed
        } else {
            integer
        }
    } else {
        format!(" {needed:>integer_digits$}")
    };
    let fraction = if fraction_digits == 0 {
        String::new()
    } else {
        format!(
            "{decimal_char}{:0<width$}",
            fraction.chars().take(fraction_digits).collect::<String>(),
            width = fraction_digits
        )
    };
    let mut output = String::new();
    if negative && sign_style == "pr" {
        output.push('<');
    }
    output.push_str(&prefix);
    if !fill_mode && !(sign_style == "mi" || sign_style == "pl") {
        if negative {
            body.replace_range(0..1, "-");
        } else if matches!(sign_style, "s" | "sg") {
            body.replace_range(0..1, "+");
        }
    }
    output.push_str(&body);
    output.push_str(&fraction);
    output.push_str(&suffix);
    match sign_style {
        "mi" if negative => output.push('-'),
        "pl" if !negative => output.push('+'),
        "pr" if negative => output.push('>'),
        _ => {}
    }
    Ok(output)
}

pub fn to_char(value: &Value, pattern: &str) -> Result<String> {
    if matches!(
        value,
        Value::BigInt(_) | Value::Double(_) | Value::Numeric(_)
    ) {
        return to_char_numeric(value, pattern);
    }
    let (date, time) = match value {
        Value::TimestampTz(micros) | Value::Timestamp(micros) => {
            let nanos = i128::from(*micros) * 1_000;
            let datetime = time::OffsetDateTime::from_unix_timestamp_nanos(nanos)
                .map_err(|_| Error::sql("22008", "timestamp out of range"))?;
            (Some(datetime.date()), Some(datetime.time()))
        }
        Value::Date(days) => {
            let date = Date::from_julian_day(EPOCH_JULIAN as i32 + *days)
                .map_err(|_| Error::sql("22008", "date out of range"))?;
            (Some(date), None)
        }
        Value::Time(micros) => {
            let seconds = micros.div_euclid(1_000_000);
            let fraction = micros.rem_euclid(1_000_000) as u32;
            let time = Time::from_hms_micro(
                (seconds / 3600) as u8,
                ((seconds / 60) % 60) as u8,
                (seconds % 60) as u8,
                fraction,
            )
            .map_err(|_| Error::sql("22008", "time out of range"))?;
            (None, Some(time))
        }
        other => {
            return Err(Error::sql(
                "42804",
                format!(
                    "to_char expects a date/time value, got {}",
                    other.type_name()
                ),
            ))
        }
    };

    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    const DAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    let month_index = date.map(|date| u8::from(date.month()) as usize - 1);
    let month_name = month_index.map(|index| MONTHS[index]);
    let day_index = date.map(|date| date.weekday().number_days_from_sunday() as usize);
    let mut output = String::new();
    let chars: Vec<char> = pattern.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        let rest: String = chars[index..].iter().collect();
        if chars[index] == '"' {
            index += 1;
            while index < chars.len() && chars[index] != '"' {
                output.push(chars[index]);
                index += 1;
            }
            index += usize::from(index < chars.len());
            continue;
        }
        let token = if rest.starts_with("FM") {
            index += 2;
            continue;
        } else if rest.starts_with("YYYY") {
            index += 4;
            date.map_or_else(String::new, |date| format!("{:04}", date.year()))
        } else if rest.starts_with("YYY") {
            index += 3;
            date.map_or_else(String::new, |date| {
                format!("{:03}", date.year().rem_euclid(1000))
            })
        } else if rest.starts_with("YY") {
            index += 2;
            date.map_or_else(String::new, |date| {
                format!("{:02}", date.year().rem_euclid(100))
            })
        } else if rest.starts_with("MONTH") {
            index += 5;
            month_name.map_or_else(String::new, |name| format!("{name:<9}").to_uppercase())
        } else if rest.starts_with("Month") {
            index += 5;
            month_name.map_or_else(String::new, |name| format!("{name:<9}"))
        } else if rest.starts_with("MON") {
            index += 3;
            month_name.map_or_else(String::new, |name| name[..3].to_uppercase())
        } else if rest.starts_with("Mon") {
            index += 3;
            month_name.map_or_else(String::new, |name| name[..3].to_string())
        } else if rest.starts_with("MM") {
            index += 2;
            month_index.map_or_else(String::new, |index| format!("{:02}", index + 1))
        } else if rest.starts_with("DAY") {
            index += 3;
            day_index.map_or_else(String::new, |index| {
                format!("{:<9}", DAYS[index]).to_uppercase()
            })
        } else if rest.starts_with("Day") {
            index += 3;
            day_index.map_or_else(String::new, |index| format!("{:<9}", DAYS[index]))
        } else if rest.starts_with("DY") {
            index += 2;
            day_index.map_or_else(String::new, |index| DAYS[index][..3].to_uppercase())
        } else if rest.starts_with("Dy") {
            index += 2;
            day_index.map_or_else(String::new, |index| DAYS[index][..3].to_string())
        } else if rest.starts_with("DDD") {
            index += 3;
            date.map_or_else(String::new, |date| format!("{:03}", date.ordinal()))
        } else if rest.starts_with("DD") {
            index += 2;
            date.map_or_else(String::new, |date| format!("{:02}", date.day()))
        } else if rest.starts_with("HH24") {
            index += 4;
            time.map_or_else(String::new, |time| format!("{:02}", time.hour()))
        } else if rest.starts_with("HH12") || rest.starts_with("HH") {
            index += if rest.starts_with("HH12") { 4 } else { 2 };
            time.map_or_else(String::new, |time| {
                format!(
                    "{:02}",
                    match time.hour() % 12 {
                        0 => 12,
                        hour => hour,
                    }
                )
            })
        } else if rest.starts_with("MI") {
            index += 2;
            time.map_or_else(String::new, |time| format!("{:02}", time.minute()))
        } else if rest.starts_with("SS") {
            index += 2;
            time.map_or_else(String::new, |time| format!("{:02}", time.second()))
        } else if rest.starts_with("MS") {
            index += 2;
            time.map_or_else(String::new, |time| format!("{:03}", time.millisecond()))
        } else if rest.starts_with("US") {
            index += 2;
            time.map_or_else(String::new, |time| format!("{:06}", time.microsecond()))
        } else if rest.starts_with("AM") || rest.starts_with("PM") {
            index += 2;
            time.map_or_else(String::new, |time| {
                if time.hour() < 12 {
                    "AM".to_string()
                } else {
                    "PM".to_string()
                }
            })
        } else if rest.starts_with("Q") {
            index += 1;
            month_index.map_or_else(String::new, |index| ((index / 3) + 1).to_string())
        } else if rest.starts_with("TZ") {
            index += 2;
            "UTC".to_string()
        } else {
            output.push(chars[index]);
            index += 1;
            continue;
        };
        output.push_str(&token);
    }
    Ok(output)
}

/// 把元素渲染成 PG 数组文本字面量：`{a,"b,c",NULL}`。
pub fn array_literal(items: &[Value]) -> String {
    let mut out = String::from("{");
    for (index, value) in items.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        if value.is_null() {
            out.push_str("NULL");
            continue;
        }
        let text = value.format();
        let needs_quote = text.is_empty()
            || text.eq_ignore_ascii_case("null")
            || text
                .chars()
                .any(|c| matches!(c, '{' | '}' | ',' | '"' | '\\') || c.is_whitespace());
        if needs_quote {
            out.push('"');
            for character in text.chars() {
                if matches!(character, '"' | '\\') {
                    out.push('\\');
                }
                out.push(character);
            }
            out.push('"');
        } else {
            out.push_str(&text);
        }
    }
    out.push('}');
    out
}

/// 解析 PG 数组字面量 `{a,"b,c",NULL}` → 元素原始 token（`None` = NULL）。
/// 兼容 int2vector 风格（`1 2 3`）。
/// 解析 PG 数组字面量 `{a,"b,c",NULL}` → 元素原始 token（`None` = NULL）。
pub fn parse_array_literal(text: &str) -> Result<Vec<Option<String>>> {
    let text = text.trim();
    let Some(inner) = text
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
    else {
        // 兼容 int2vector 风格：`1 2 3`。
        return Ok(text
            .split_whitespace()
            .filter(|token| !token.is_empty())
            .map(|token| Some(token.to_string()))
            .collect());
    };
    let mut tokens: Vec<Option<String>> = Vec::new();
    let mut buffer = String::new();
    let mut quoted = false;
    let mut present = false;
    let mut chars = inner.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '"' if !quoted => {
                quoted = true;
                present = true;
            }
            '"' if quoted => {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    buffer.push('"');
                } else {
                    quoted = false;
                }
            }
            '\\' if quoted => {
                if let Some(next) = chars.next() {
                    buffer.push(next);
                }
            }
            ',' if !quoted => {
                tokens.push(finish_array_token(&mut buffer, present));
                present = false;
            }
            other => {
                if !other.is_whitespace() || quoted {
                    buffer.push(other);
                    present = true;
                }
            }
        }
    }
    if quoted {
        return Err(Error::sql(
            "22P02",
            "malformed array literal: unterminated quote",
        ));
    }
    if present || !buffer.is_empty() {
        tokens.push(finish_array_token(&mut buffer, present));
    }
    Ok(tokens)
}

fn finish_array_token(buffer: &mut String, present: bool) -> Option<String> {
    let token = std::mem::take(buffer);
    if !present || token.eq_ignore_ascii_case("NULL") {
        None
    } else {
        Some(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_type_mismatch_is_error() {
        let cell = Value::BigInt(1).encode_cell().unwrap();
        assert!(Value::decode_cell(ColumnType::Text, &cell).is_err());
        assert!(Value::decode_cell(ColumnType::BigInt, &[9, 0]).is_err());
    }

    #[test]
    fn null_sorts_first_and_truth_is_three_valued() {
        assert_eq!(
            Value::Null.total_cmp_for_sort(&Value::BigInt(0)),
            std::cmp::Ordering::Less
        );
        assert_eq!(Value::Null.truth(), None);
        assert_eq!(Value::Boolean(true).truth(), Some(true));
    }

    #[test]
    fn numeric_comparison_crosses_types() {
        assert_eq!(
            Value::BigInt(2).compare(&Value::Double(2.5)),
            Some(std::cmp::Ordering::Less)
        );
        assert_eq!(Value::Text("a".into()).compare(&Value::BigInt(1)), None);
    }

    #[test]
    fn temporal_roundtrip() {
        let days = parse_date("2026-01-02").unwrap();
        assert_eq!(format_date(days), "2026-01-02");
        let micros = parse_timestamp("2026-01-02 03:04:05.123456").unwrap();
        assert_eq!(format_timestamp(micros), "2026-01-02 03:04:05.123456");
        let interval = parse_interval("1 year 2 mons 3 days 04:05:06").unwrap();
        assert_eq!(
            interval,
            Value::Interval {
                months: 14,
                days: 3,
                micros: 14_706_000_000
            }
        );
    }

    #[test]
    fn numeric_coercion_rounds_and_checks_overflow() {
        let value = coerce_numeric(&Value::Numeric("1234.567".parse().unwrap()), 6, 2).unwrap();
        assert_eq!(value.to_string(), "1234.57");
        assert!(coerce_numeric(&Value::Numeric("1234.56".parse().unwrap()), 4, 2).is_err());
    }

    #[test]
    fn bytea_roundtrip() {
        let bytes = parse_bytea("\\x00ff10").unwrap();
        assert_eq!(bytes, vec![0, 255, 16]);
        assert_eq!(format_bytea(&bytes), "\\x00ff10");
    }
}

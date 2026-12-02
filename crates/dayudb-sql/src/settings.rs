//! 会话参数白名单：`SET` / `SHOW` / `RESET` 的唯一真相。
//!
//! 规则（见 `openspec/specs/sql-core` 的「SET 参数白名单」）：
//! 每个参数要么真正生效，要么返回明确 SQLSTATE，禁止“接受但无效果”。

use std::collections::HashMap;
use std::time::Duration;

use crate::{Error, Result};

/// 只读参数：允许 `SHOW`，`SET` 返回 `55P02`。
const READ_ONLY: &[&str] = &[
    "integer_datetimes",
    "intervalstyle",
    "is_superuser",
    "max_identifier_length",
    "server_encoding",
    "server_version",
    "server_version_num",
    "session_authorization",
    "transaction_isolation",
    "transaction_read_only",
];

/// 已知但未实现的参数：`SET` 返回 `0A000`。
const UNSUPPORTED: &[&str] = &[
    "autovacuum",
    "bytea_output",
    "checkpoint_timeout",
    "default_transaction_read_only",
    "effective_cache_size",
    "fsync",
    "full_page_writes",
    "idle_in_transaction_session_timeout",
    "idle_session_timeout",
    "lc_messages",
    "lc_monetary",
    "lc_numeric",
    "lc_time",
    "lock_timeout",
    "maintenance_work_mem",
    "max_connections",
    "row_security",
    "session_replication_role",
    "shared_buffers",
    "synchronous_standby_names",
    "temp_buffers",
    "timezone_abbreviations",
    "transaction_read_only",
    "wal_buffers",
    "work_mem",
];

/// 规划器/并行/成本 GUC：接受并 `SHOW`，但不改变实际计划。
const PLANNER_DEFAULTS: &[(&str, &str)] = &[
    ("constraint_exclusion", "partition"),
    ("enable_async_append", "on"),
    ("enable_bitmapscan", "on"),
    ("enable_gathermerge", "on"),
    ("enable_hashagg", "on"),
    ("enable_hashjoin", "on"),
    ("enable_incremental_sort", "on"),
    ("enable_indexonlyscan", "on"),
    ("enable_indexscan", "on"),
    ("enable_material", "on"),
    ("enable_memoize", "on"),
    ("enable_mergejoin", "on"),
    ("enable_nestloop", "on"),
    ("enable_parallel_append", "on"),
    ("enable_parallel_hash", "on"),
    ("enable_partition_pruning", "on"),
    ("enable_partitionwise_aggregate", "off"),
    ("enable_partitionwise_join", "off"),
    ("enable_presorted_aggregate", "on"),
    ("enable_seqscan", "on"),
    ("enable_sort", "on"),
    ("enable_tidscan", "on"),
    ("jit", "off"),
    ("jit_above_cost", "100000"),
    ("jit_inline_above_cost", "500000"),
    ("jit_optimize_above_cost", "500000"),
    ("max_parallel_maintenance_workers", "2"),
    ("max_parallel_workers", "8"),
    ("max_parallel_workers_per_gather", "2"),
    ("min_parallel_index_scan_size", "64"),
    ("min_parallel_table_scan_size", "1024"),
    ("parallel_leader_participation", "on"),
    ("parallel_setup_cost", "1000"),
    ("parallel_tuple_cost", "0.1"),
    ("vacuum_cost_delay", "0"),
    ("vacuum_cost_limit", "200"),
    ("vacuum_cost_page_dirty", "20"),
    ("vacuum_cost_page_hit", "1"),
    ("vacuum_cost_page_miss", "10"),
];

fn planner_default(key: &str) -> Option<&'static str> {
    PLANNER_DEFAULTS
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, value)| *value)
}

/// 默认值（键一律小写）。`SHOW ALL` 与 `RESET` 都以此为准。
#[must_use]
pub fn defaults() -> HashMap<String, String> {
    [
        ("application_name", ""),
        ("client_encoding", "UTF8"),
        ("datestyle", "ISO, MDY"),
        ("default_transaction_isolation", "read committed"),
        ("transaction_isolation", "read committed"),
        ("transaction_read_only", "off"),
        ("extra_float_digits", "1"),
        ("integer_datetimes", "on"),
        ("intervalstyle", "postgres"),
        ("is_superuser", "on"),
        ("max_identifier_length", "63"),
        ("search_path", "\"$user\", public"),
        ("server_encoding", "UTF8"),
        ("server_version", "16.0"),
        ("server_version_num", "160000"),
        ("session_authorization", "dayudb"),
        ("standard_conforming_strings", "on"),
        ("statement_timeout", "0"),
        ("synchronous_commit", "on"),
        ("timezone", "UTC"),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_string(), value.to_string()))
    .chain(
        PLANNER_DEFAULTS
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string())),
    )
    .collect()
}

/// 参数默认值；未知参数返回 `None`。
#[must_use]
pub fn default_value(name: &str) -> Option<String> {
    defaults().remove(&normalize_name(name))
}

/// 是否属于白名单（含只读与不支持类，用于 `RESET` 校验）。
#[must_use]
pub fn is_known(name: &str) -> bool {
    let key = normalize_name(name);
    defaults().contains_key(&key) || is_unsupported(&key)
}

fn normalize_name(name: &str) -> String {
    name.trim().trim_matches('"').to_ascii_lowercase()
}

/// 接受但**不影响执行**的参数（无对应实现，`SHOW` 回显）：`jit*`、`enable_*`、
/// `parallel_*`、`vacuum_cost_*`、`constraint_exclusion`。
#[must_use]
pub fn is_accepted_without_effect(name: &str) -> bool {
    let name = normalize_name(name);
    name == "constraint_exclusion"
        || name == "jit"
        || name.starts_with("jit_")
        || name.starts_with("enable_")
        || name.starts_with("parallel_")
        || name.starts_with("vacuum_cost_")
}

fn is_unsupported(name: &str) -> bool {
    let name = normalize_name(name);
    UNSUPPORTED.contains(&name.as_str()) || name.starts_with("log_")
}

/// 解析并规范化一次 `SET`，返回 `(规范名, 规范值)`。
pub fn set(name: &str, raw: &str) -> Result<(String, String)> {
    let key = normalize_name(name);
    let value = unquote(raw);
    let canonical = match key.as_str() {
        "allow_in_place_tablespaces" => match value.to_ascii_lowercase().as_str() {
            "on" | "true" | "1" => "on".to_string(),
            "off" | "false" | "0" => "off".to_string(),
            _ => return Err(invalid_value("allow_in_place_tablespaces", &value)),
        },
        "application_name" => truncate(&value, 63),
        "client_encoding" => match value.trim_matches('\'').to_ascii_uppercase().as_str() {
            "UTF8" | "UTF-8" | "UNICODE" => "UTF8".to_string(),
            _ => {
                return Err(Error::sql(
                    "0A000",
                    format!("client_encoding \"{value}\" is not supported (UTF8 only)"),
                ));
            }
        },
        "datestyle" => normalize_datestyle(&value)?,
        "timezone" => match value.to_ascii_uppercase().as_str() {
            "UTC" | "GMT" | "ETC/UTC" | "UCT" | "Z" | "UNIVERSAL" => "UTC".to_string(),
            _ => {
                return Err(Error::sql(
                    "0A000",
                    format!("TimeZone \"{value}\" is not supported (UTC only)"),
                ));
            }
        },
        "extra_float_digits" => {
            let digits: i32 = value.parse().map_err(|_| {
                Error::sql(
                    "22023",
                    format!("invalid value for parameter \"extra_float_digits\": \"{value}\""),
                )
            })?;
            if !(-15..=3).contains(&digits) {
                return Err(Error::sql(
                    "22023",
                    "extra_float_digits must be between -15 and 3",
                ));
            }
            digits.to_string()
        }
        "standard_conforming_strings" => match value.to_ascii_lowercase().as_str() {
            "on" | "true" | "1" => "on".to_string(),
            "off" | "false" | "0" => {
                return Err(Error::sql(
                    "0A000",
                    "standard_conforming_strings = off is not supported",
                ));
            }
            _ => return Err(invalid_value("standard_conforming_strings", &value)),
        },
        "search_path" => normalize_search_path(&value)?,
        "default_transaction_isolation" => {
            match normalize_spaces(&value).to_ascii_lowercase().as_str() {
                "read committed" | "read-committed" => "read committed".to_string(),
                "repeatable read" | "serializable" => {
                    return Err(Error::sql(
                        "0A000",
                        format!("default_transaction_isolation \"{value}\" is not supported"),
                    ));
                }
                _ => return Err(invalid_value("default_transaction_isolation", &value)),
            }
        }
        "synchronous_commit" => match value.to_ascii_lowercase().as_str() {
            "on" | "local" | "remote_write" | "remote_apply" | "true" | "1" => "on".to_string(),
            "off" | "false" | "0" => "off".to_string(),
            _ => return Err(invalid_value("synchronous_commit", &value)),
        },
        "statement_timeout" => format_duration(parse_duration(&value)?),
        _ if planner_default(&key).is_some() => {
            let default = planner_default(&key).unwrap();
            if matches!(default, "on" | "off") {
                match value.to_ascii_lowercase().as_str() {
                    "on" | "true" | "1" => "on".to_string(),
                    "off" | "false" | "0" => "off".to_string(),
                    "partition" if key == "constraint_exclusion" => "partition".to_string(),
                    _ => return Err(invalid_value(&key, &value)),
                }
            } else if default.parse::<f64>().is_ok() {
                value
                    .parse::<f64>()
                    .map_err(|_| invalid_value(&key, &value))?;
                value
            } else {
                value
            }
        }
        _ if READ_ONLY.contains(&key.as_str()) => {
            return Err(Error::sql(
                "55P02",
                format!("parameter \"{key}\" cannot be changed"),
            ));
        }
        _ if is_unsupported(&key) => {
            return Err(Error::sql(
                "0A000",
                format!("parameter \"{key}\" is not supported"),
            ));
        }
        _ => {
            return Err(Error::sql(
                "42704",
                format!("unrecognized configuration parameter \"{key}\""),
            ));
        }
    };
    Ok((key, canonical))
}

/// `statement_timeout` 的时长解析：纯整数毫秒，或 `Nms` / `Ns`。
pub fn parse_duration(value: &str) -> Result<Duration> {
    let value = unquote(value);
    let (number, millis) = if let Some(rest) = value.strip_suffix("ms") {
        (rest, 1u64)
    } else if let Some(rest) = value.strip_suffix('s') {
        (rest, 1_000u64)
    } else {
        (value.as_str(), 1u64)
    };
    let amount: u64 = number.trim().parse().map_err(|_| {
        Error::sql(
            "22023",
            format!("invalid value for parameter \"statement_timeout\": \"{value}\""),
        )
    })?;
    Ok(Duration::from_millis(amount.saturating_mul(millis)))
}

fn format_duration(duration: Duration) -> String {
    let millis = duration.as_millis();
    if millis == 0 {
        "0".to_string()
    } else if millis.is_multiple_of(1_000) {
        format!("{}s", millis / 1_000)
    } else {
        format!("{millis}ms")
    }
}

fn normalize_datestyle(value: &str) -> Result<String> {
    let mut parts = value
        .split(',')
        .map(|part| part.trim().to_ascii_uppercase());
    let first = parts.next().unwrap_or_default();
    let (style, order) = match first.as_str() {
        "ISO" => ("ISO", "MDY"),
        "POSTGRES" => ("Postgres", "MDY"),
        "SQL" => ("SQL", "MDY"),
        "GERMAN" => ("German", "DMY"),
        "MDY" | "DMY" | "YMD" => ("ISO", first.as_str()),
        _ => {
            return Err(Error::sql(
                "0A000",
                format!("DateStyle \"{value}\" is not supported"),
            ))
        }
    };
    let order = match parts.next().unwrap_or_default() {
        second if second.is_empty() => order.to_string(),
        second if matches!(second.as_str(), "MDY" | "DMY" | "YMD") => second,
        _ => return Err(invalid_value("DateStyle", value)),
    };
    Ok(format!("{style}, {order}"))
}

fn normalize_search_path(value: &str) -> Result<String> {
    let value = value.trim();
    // `SET search_path = ''` 是合法的空路径，不能回退到默认值。
    if value.is_empty() || value == "''" || value == "\"\"" {
        return Ok(String::new());
    }
    let mut elements = Vec::new();
    for element in value.split(',') {
        let mut element = element.trim().trim_matches('"').trim();
        element = element.trim_matches('\'');
        if element.is_empty() {
            continue;
        }
        if element.eq_ignore_ascii_case("$user") {
            elements.push("$user".to_string());
            continue;
        }
        let element = element.to_ascii_lowercase();
        if !element
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '$')
        {
            return Err(Error::sql(
                "22023",
                format!("invalid schema name in search_path: \"{element}\""),
            ));
        }
        elements.push(element);
    }
    Ok(elements.join(", "))
}

fn normalize_spaces(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn unquote(value: &str) -> String {
    let trimmed = value.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\'')
            || (bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"'))
    {
        return trimmed[1..trimmed.len() - 1].to_string();
    }
    trimmed.to_string()
}

fn truncate(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

fn invalid_value(name: &str, value: &str) -> Error {
    Error::sql(
        "22023",
        format!("invalid value for parameter \"{name}\": \"{value}\""),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_and_unsupported() {
        assert_eq!(set("no_such_param", "1").unwrap_err().sqlstate(), "42704");
        assert_eq!(set("work_mem", "4MB").unwrap_err().sqlstate(), "0A000");
        assert_eq!(set("server_version", "15").unwrap_err().sqlstate(), "55P02");
    }

    #[test]
    fn normalizes_values() {
        assert_eq!(set("synchronous_commit", "off").unwrap().1, "off");
        assert_eq!(set("statement_timeout", "30s").unwrap().1, "30s");
        assert_eq!(set("statement_timeout", "'1500'").unwrap().1, "1500ms");
        assert_eq!(set("search_path", "public").unwrap().1, "public");
        assert_eq!(set("search_path", "other").unwrap().1, "other");
        assert_eq!(
            set("client_encoding", "LATIN1").unwrap_err().sqlstate(),
            "0A000"
        );
    }

    #[test]
    fn parses_durations() {
        assert_eq!(parse_duration("0").unwrap(), Duration::ZERO);
        assert_eq!(parse_duration("250ms").unwrap(), Duration::from_millis(250));
        assert_eq!(parse_duration("2s").unwrap(), Duration::from_secs(2));
        assert_eq!(parse_duration("soon").unwrap_err().sqlstate(), "22023");
    }
}

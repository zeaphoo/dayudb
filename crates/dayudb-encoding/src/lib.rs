//! dayudb 的磁盘编码：有序 key 编码、revisioned value 编码、行编码。
//!
//! 设计约束见 `openspec/changes/bootstrap-dayudb/design.md` 的 D2/D3：
//! - key 的字节序必须与逻辑顺序一致；
//! - value 必须带 magic/type/version 头，旧版本可解码。

use std::fmt;

pub const MAGIC: [u8; 2] = *b"DY";
pub const MAX_VERSION: u16 = 1;

/// 编码错误。调用方应把它映射为存储层的 `Corruption`。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("bad magic: found {found:02x?}")]
    BadMagic { found: [u8; 2] },
    #[error("unsupported version {version} for type {type_tag} (max {max})")]
    BadVersion {
        type_tag: u8,
        version: u16,
        max: u16,
    },
    #[error("unexpected type tag {0}")]
    BadTag(u8),
    #[error("truncated buffer: need {needed} bytes, got {got}")]
    Truncated { needed: usize, got: usize },
    #[error("length overflow")]
    LengthOverflow,
    #[error("invalid utf-8")]
    BadUtf8,
}

pub type Result<T> = std::result::Result<T, Error>;

const TAG_NULL: u8 = 0x01;
const TAG_INT: u8 = 0x02;
const TAG_FLOAT: u8 = 0x03;
const TAG_TEXT: u8 = 0x04;
const TAG_BOOL: u8 = 0x05;
const TAG_BYTES: u8 = 0x06;
const TAG_NUMERIC: u8 = 0x07;
const TAG_DATE: u8 = 0x08;
const TAG_TIME: u8 = 0x09;
const TAG_TIMESTAMP: u8 = 0x0A;
const TAG_TIMESTAMP_TZ: u8 = 0x0B;
const TAG_INTERVAL: u8 = 0x0C;

fn encode_numeric(out: &mut Vec<u8>, value: &bigdecimal::BigDecimal) {
    use bigdecimal::Zero;
    if value.is_zero() {
        out.push(0x02);
        return;
    }
    let negative = value < &bigdecimal::BigDecimal::zero();
    let normalized = value.normalized();
    let (int, exponent) = normalized.as_bigint_and_exponent();
    let digits = int.magnitude().to_str_radix(10);
    let digits = digits.trim_end_matches('0');
    let adjusted = digits.len() as i64 - 1 - exponent;
    let mut body = Vec::with_capacity(9 + digits.len());
    body.extend_from_slice(&((adjusted as u64) ^ (1u64 << 63)).to_be_bytes());
    for byte in digits.bytes() {
        body.push(byte - b'0' + 1);
    }
    body.push(0);
    if negative {
        out.push(0x01);
        for byte in body {
            out.push(!byte);
        }
    } else {
        out.push(0x03);
        out.extend_from_slice(&body);
    }
}

/// key 的一个组成部分。同一列在所有行上必须使用相同的变体。
#[derive(Debug, Clone)]
pub enum KeyPart<'a> {
    Null,
    Int(i64),
    Float(f64),
    Text(&'a str),
    /// 运行期生成的文本（如 JSONB 的规范化输出），由编码器接管所有权。
    OwnedText(String),
    Bool(bool),
    Bytes(&'a [u8]),
    Numeric(&'a bigdecimal::BigDecimal),
    Date(i32),
    Time(i64),
    Timestamp(i64),
    TimestampTz(i64),
    Interval(i32, i32, i64),
}

/// 把 `i64` 编码为保持数值顺序的大端字节。
#[must_use]
pub fn encode_i64(value: i64) -> [u8; 8] {
    let flipped = (value as u64) ^ (1u64 << 63);
    flipped.to_be_bytes()
}

/// 把 `f64` 编码为保持全序的大端字节。NaN 的顺序未定义。
#[must_use]
pub fn encode_f64(value: f64) -> [u8; 8] {
    let bits = value.to_bits();
    let ordered = if bits & (1u64 << 63) != 0 {
        !bits
    } else {
        bits ^ (1u64 << 63)
    };
    ordered.to_be_bytes()
}

/// 有序 key 编码。复合 key 逐段拼接，每段带类型标记。
#[must_use]
pub fn encode_key(parts: &[KeyPart<'_>]) -> Vec<u8> {
    let mut out = Vec::with_capacity(parts.len() * 9);
    for part in parts {
        match part {
            KeyPart::Null => out.push(TAG_NULL),
            KeyPart::Int(v) => {
                out.push(TAG_INT);
                out.extend_from_slice(&encode_i64(*v));
            }
            KeyPart::Float(v) => {
                out.push(TAG_FLOAT);
                out.extend_from_slice(&encode_f64(*v));
            }
            KeyPart::Text(v) => {
                out.push(TAG_TEXT);
                push_escaped(&mut out, v.as_bytes());
            }
            KeyPart::OwnedText(v) => {
                out.push(TAG_TEXT);
                push_escaped(&mut out, v.as_bytes());
            }
            KeyPart::Bool(v) => {
                out.push(TAG_BOOL);
                out.push(u8::from(*v));
            }
            KeyPart::Bytes(v) => {
                out.push(TAG_BYTES);
                push_escaped(&mut out, v);
            }
            KeyPart::Numeric(v) => {
                out.push(TAG_NUMERIC);
                encode_numeric(&mut out, v);
            }
            KeyPart::Date(v) => {
                out.push(TAG_DATE);
                out.extend_from_slice(&((*v as u32) ^ (1 << 31)).to_be_bytes());
            }
            KeyPart::Time(v) | KeyPart::Timestamp(v) | KeyPart::TimestampTz(v) => {
                let tag = match part {
                    KeyPart::Time(_) => TAG_TIME,
                    KeyPart::Timestamp(_) => TAG_TIMESTAMP,
                    _ => TAG_TIMESTAMP_TZ,
                };
                out.push(tag);
                out.extend_from_slice(&((*v as u64) ^ (1u64 << 63)).to_be_bytes());
            }
            KeyPart::Interval(months, days, micros) => {
                out.push(TAG_INTERVAL);
                out.extend_from_slice(&((*months as u32) ^ (1 << 31)).to_be_bytes());
                out.extend_from_slice(&((*days as u32) ^ (1 << 31)).to_be_bytes());
                out.extend_from_slice(&((*micros as u64) ^ (1u64 << 63)).to_be_bytes());
            }
        }
    }
    out
}

fn push_escaped(out: &mut Vec<u8>, bytes: &[u8]) {
    for &b in bytes {
        if b == 0 {
            out.push(0);
            out.push(0xFF);
        } else {
            out.push(b);
        }
    }
    out.push(0);
    out.push(0);
}

/// 返回比给定前缀大的最小前缀；用于构造前缀范围的上界。
#[must_use]
pub fn next_prefix(prefix: &[u8]) -> Option<Vec<u8>> {
    let mut out = prefix.to_vec();
    while let Some(last) = out.last_mut() {
        if *last == 0xFF {
            out.pop();
        } else {
            *last += 1;
            return Some(out);
        }
    }
    None
}

/// revisioned 编码：`magic("DY") | type_tag | version(u16 BE) | payload`。
#[must_use]
pub fn encode_revisioned(type_tag: u8, version: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + payload.len());
    out.extend_from_slice(&MAGIC);
    out.push(type_tag);
    out.extend_from_slice(&version.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

/// 校验 revisioned 头并返回 payload。
pub fn decode_revisioned(bytes: &[u8], expected_type: u8, max_version: u16) -> Result<&[u8]> {
    Ok(decode_revisioned_version(bytes, expected_type, max_version)?.1)
}

/// 校验 revisioned 头并返回 `(version, payload)`，供需要版本分支的调用方使用。
pub fn decode_revisioned_version(
    bytes: &[u8],
    expected_type: u8,
    max_version: u16,
) -> Result<(u16, &[u8])> {
    if bytes.len() < 5 {
        return Err(Error::Truncated {
            needed: 5,
            got: bytes.len(),
        });
    }
    let mut magic = [0u8; 2];
    magic.copy_from_slice(&bytes[0..2]);
    if magic != MAGIC {
        return Err(Error::BadMagic { found: magic });
    }
    let type_tag = bytes[2];
    if type_tag != expected_type {
        return Err(Error::BadTag(type_tag));
    }
    let version = u16::from_be_bytes([bytes[3], bytes[4]]);
    if version > max_version {
        return Err(Error::BadVersion {
            type_tag,
            version,
            max: max_version,
        });
    }
    Ok((version, &bytes[5..]))
}

/// 行编码：`u32 列数 | 每列(1B 是否 NULL, 非 NULL 时 u32 长度 + 字节)`。
#[must_use]
pub fn encode_row(cells: &[Option<Vec<u8>>]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(cells.len() as u32).to_be_bytes());
    for cell in cells {
        match cell {
            None => out.push(0),
            Some(value) => {
                out.push(1);
                out.extend_from_slice(&(value.len() as u32).to_be_bytes());
                out.extend_from_slice(value);
            }
        }
    }
    out
}

/// 行解码，返回每列的原始字节（与列顺序一致）。
pub fn decode_row(bytes: &[u8]) -> Result<Vec<Option<Vec<u8>>>> {
    let mut cursor = Cursor::new(bytes);
    let count = cursor.u32()? as usize;
    let mut cells = Vec::with_capacity(count);
    for _ in 0..count {
        match cursor.u8()? {
            0 => cells.push(None),
            1 => {
                let len = cursor.u32()? as usize;
                cells.push(Some(cursor.bytes(len)?.to_vec()));
            }
            tag => return Err(Error::BadTag(tag)),
        }
    }
    Ok(cells)
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes(1)?[0])
    }

    fn u32(&mut self) -> Result<u32> {
        let bytes = self.bytes(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(len).ok_or(Error::LengthOverflow)?;
        if end > self.buf.len() {
            return Err(Error::Truncated {
                needed: len,
                got: self.buf.len().saturating_sub(self.pos),
            });
        }
        let out = &self.buf[self.pos..end];
        self.pos = end;
        Ok(out)
    }
}

impl fmt::Display for KeyPart<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyPart::Null => write!(f, "NULL"),
            KeyPart::Int(v) => write!(f, "{v}"),
            KeyPart::Float(v) => write!(f, "{v}"),
            KeyPart::Text(v) => write!(f, "{v}"),
            KeyPart::OwnedText(v) => write!(f, "{v}"),
            KeyPart::Bool(v) => write!(f, "{v}"),
            KeyPart::Bytes(v) => write!(f, "{v:?}"),
            KeyPart::Numeric(v) => write!(f, "{v}"),
            KeyPart::Date(v) => write!(f, "{v}"),
            KeyPart::Time(v) | KeyPart::Timestamp(v) | KeyPart::TimestampTz(v) => write!(f, "{v}"),
            KeyPart::Interval(m, d, u) => write!(f, "{m} months {d} days {u} micros"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn integer_order_matches_byte_order() {
        let values = [i64::MIN, -100, -1, 0, 1, 2, 10, i64::MAX];
        let mut encoded: Vec<_> = values.iter().map(|v| encode_i64(*v)).collect();
        encoded.sort();
        let decoded: Vec<i64> = encoded
            .iter()
            .map(|b| {
                let raw = u64::from_be_bytes(*b) ^ (1u64 << 63);
                raw as i64
            })
            .collect();
        assert_eq!(decoded, values);
    }

    #[test]
    fn float_order_is_total() {
        let values = [-1.5e300, -1.0, -0.0, 0.0, 1.0, 1.5e300];
        let mut encoded: Vec<_> = values.iter().map(|v| encode_f64(*v)).collect();
        encoded.sort();
        assert_eq!(encoded[0], encode_f64(-1.5e300));
        assert_eq!(encoded[5], encode_f64(1.5e300));
        assert!(encode_f64(-1.0) < encode_f64(-0.0));
    }

    #[test]
    fn text_order_is_lexicographic() {
        assert!(encode_key(&[KeyPart::Text("a")]) < encode_key(&[KeyPart::Text("a\0")]));
        assert!(encode_key(&[KeyPart::Text("a")]) < encode_key(&[KeyPart::Text("ab")]));
        assert!(encode_key(&[KeyPart::Text("ab")]) < encode_key(&[KeyPart::Text("b")]));
    }

    #[test]
    fn null_sorts_first() {
        assert!(encode_key(&[KeyPart::Null]) < encode_key(&[KeyPart::Int(i64::MIN)]));
    }

    #[test]
    fn next_prefix_works() {
        assert_eq!(next_prefix(b"abc"), Some(b"abd".to_vec()));
        assert_eq!(next_prefix(&[0x01, 0xFF]), Some(vec![0x02]));
        assert_eq!(next_prefix(&[0xFF]), None);
    }

    #[test]
    fn revisioned_round_trip() {
        let bytes = encode_revisioned(7, 1, b"hello");
        assert_eq!(decode_revisioned(&bytes, 7, 1).unwrap(), b"hello");
        assert!(decode_revisioned(&bytes, 8, 1).is_err());
        assert!(decode_revisioned(&bytes, 7, 0).is_err());
        assert!(decode_revisioned(b"DX\x07\x00\x01x", 7, 1).is_err());
    }

    #[test]
    fn numeric_order_is_numeric() {
        use bigdecimal::BigDecimal;
        use std::str::FromStr;
        let values = [
            "-100", "-1.5", "-0.001", "0", "0.001", "1.1", "2", "10", "1e10",
        ];
        let mut decimals: Vec<BigDecimal> = values
            .iter()
            .map(|v| BigDecimal::from_str(v).unwrap())
            .collect();
        let mut encoded: Vec<Vec<u8>> = decimals
            .iter()
            .map(|v| encode_key(&[KeyPart::Numeric(v)]))
            .collect();
        encoded.sort();
        decimals.sort();
        let expected: Vec<Vec<u8>> = decimals
            .iter()
            .map(|v| encode_key(&[KeyPart::Numeric(v)]))
            .collect();
        assert_eq!(encoded, expected);
    }

    #[test]
    fn older_version_is_decoded() {
        let bytes = encode_revisioned(7, 0, b"old");
        assert_eq!(decode_revisioned(&bytes, 7, 1).unwrap(), b"old");
    }

    #[test]
    fn row_round_trip() {
        let cells = vec![Some(vec![1, 2, 3]), None, Some(b"text".to_vec())];
        assert_eq!(decode_row(&encode_row(&cells)).unwrap(), cells);
    }

    #[test]
    fn row_truncated_is_error() {
        let bytes = encode_row(&[Some(b"abc".to_vec())]);
        assert!(decode_row(&bytes[..bytes.len() - 1]).is_err());
    }

    proptest::proptest! {
        #[test]
        fn temporal_order_matches_integer_order(a in proptest::prelude::any::<i64>(), b in proptest::prelude::any::<i64>()) {
            let left = encode_key(&[KeyPart::Timestamp(a)]);
            let right = encode_key(&[KeyPart::Timestamp(b)]);
            prop_assert_eq!(a.cmp(&b), left.cmp(&right));
        }

        #[test]
        fn key_roundtrip_is_stable(v in proptest::prelude::any::<i64>()) {
            let encoded = encode_key(&[KeyPart::Int(v)]);
            let raw = u64::from_be_bytes(encoded[1..].try_into().unwrap()) ^ (1u64 << 63);
            assert_eq!(raw as i64, v);
        }
    }
}

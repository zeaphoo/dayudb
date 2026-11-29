//! KV 级物理快照与变更导出/重放。
//!
//! 设计取舍：Fjall 没有 checkpoint API，直接拷贝数据目录会与后台 compaction 竞争，
//! 因此这里做的是**从单个读快照导出的原始 KV 流**（不是文件拷贝）：
//! - 在线：读快照期间读写都继续，不需要写屏障；
//! - 恢复：把 KV 原样批量写回新库，比逻辑备份（重新解析 SQL、重建索引）快得多；
//! - 完整性：流式 SHA-256 + 尾部计数校验；
//! - PITR：快照记录 base CSN，配合 `export_changes` / `replay_changes` 重放到目标 CSN。
//!
//! 文件格式（全部大端）：
//!
//! ```text
//! 快照: magic "DYSNAP01"(8) | version u16 | base_csn u64 | reserved u16
//!       条目重复: 0x00 | key_len u32 | key | value_len u32 | value
//!       尾部: 0xFF | "DYSNAPEND"(9) | count u64 | sha256(32)
//!
//! 变更: magic "DYCHG001"(8) | version u16 | since_csn u64 | to_csn u64
//!       条目重复: 0x00 | csn u64 | seq u16 | has_value u8 | key_len u32 | key
//!                 | value_len u32 | value
//!       尾部: 0xFF | "DYCHGEND"(9) | count u64 | sha256(32)
//! ```

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;

use dayudb_catalog as catalog;
use dayudb_storage::{Engine, KeyRange};
use sha2::{Digest, Sha256};

use crate::{Error, Result};

const SNAPSHOT_MAGIC: &[u8; 8] = b"DYSNAP01";
const SNAPSHOT_TRAILER: &[u8; 9] = b"DYSNAPEND";
const CHANGES_MAGIC: &[u8; 8] = b"DYCHG001";
const CHANGES_TRAILER: &[u8; 8] = b"DYCHGEND";
const FORMAT_VERSION: u16 = 1;
const BATCH: usize = 4096;

/// 一条待重放的变更：(csn, seq, key, value)
type ChangeWrite = (u64, u16, Vec<u8>, Option<Vec<u8>>);

#[derive(Debug, Clone, Copy)]
pub struct SnapshotInfo {
    pub base_csn: u64,
    pub entries: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct ChangesInfo {
    pub since_csn: u64,
    pub to_csn: u64,
    pub entries: u64,
}

fn io_error(error: std::io::Error) -> Error {
    Error::Storage(dayudb_storage::Error::Io(error))
}

fn format_error(message: impl Into<String>) -> Error {
    Error::sql("22P02", format!("invalid backup file: {}", message.into()))
}

fn read_exact<R: Read>(reader: &mut R, buffer: &mut [u8]) -> Result<()> {
    reader.read_exact(buffer).map_err(io_error)
}

fn write_versioned_header<W: Write>(
    writer: &mut W,
    magic: &[u8; 8],
    since_csn: u64,
    to_csn: u64,
) -> Result<()> {
    writer.write_all(magic).map_err(io_error)?;
    writer
        .write_all(&FORMAT_VERSION.to_be_bytes())
        .map_err(io_error)?;
    writer
        .write_all(&since_csn.to_be_bytes())
        .map_err(io_error)?;
    writer.write_all(&to_csn.to_be_bytes()).map_err(io_error)?;
    Ok(())
}

fn read_versioned_header<R: Read>(reader: &mut R, magic: &[u8; 8]) -> Result<(u64, u64)> {
    let mut found = [0u8; 8];
    read_exact(reader, &mut found)?;
    if &found != magic {
        return Err(format_error("bad file magic"));
    }
    let mut version = [0u8; 2];
    read_exact(reader, &mut version)?;
    if u16::from_be_bytes(version) != FORMAT_VERSION {
        return Err(format_error(format!(
            "unsupported version {}",
            u16::from_be_bytes(version)
        )));
    }
    let mut since = [0u8; 8];
    read_exact(reader, &mut since)?;
    let mut to = [0u8; 8];
    read_exact(reader, &mut to)?;
    Ok((u64::from_be_bytes(since), u64::from_be_bytes(to)))
}

fn write_trailer(
    writer: &mut BufWriter<File>,
    trailer: &[u8],
    count: u64,
    hasher: Sha256,
) -> Result<()> {
    writer.write_all(&[0xFF]).map_err(io_error)?;
    writer.write_all(trailer).map_err(io_error)?;
    writer.write_all(&count.to_be_bytes()).map_err(io_error)?;
    writer.write_all(&hasher.finalize()).map_err(io_error)?;
    writer.flush().map_err(io_error)?;
    writer.get_ref().sync_all().map_err(io_error)?;
    Ok(())
}

fn finish_trailer<R: Read>(
    reader: &mut R,
    trailer: &[u8],
    expected_count: u64,
    hasher: Sha256,
) -> Result<()> {
    let mut found = vec![0u8; trailer.len()];
    read_exact(reader, &mut found)?;
    if found != trailer {
        return Err(format_error("bad trailer magic"));
    }
    let mut count = [0u8; 8];
    read_exact(reader, &mut count)?;
    if u64::from_be_bytes(count) != expected_count {
        return Err(format_error("entry count mismatch"));
    }
    let mut digest = [0u8; 32];
    read_exact(reader, &mut digest)?;
    if hasher.finalize().as_slice() != digest {
        return Err(format_error("checksum mismatch"));
    }
    let mut extra = [0u8; 1];
    if reader.read(&mut extra).map_err(io_error)? != 0 {
        return Err(format_error("trailing data after trailer"));
    }
    Ok(())
}

/// 从单个读快照导出全部 KV。
pub fn backup(engine: &dyn Engine, path: &Path) -> Result<SnapshotInfo> {
    let read = engine.begin_read()?;
    let base_csn = catalog::read_csn(&*read);
    let file = File::create(path).map_err(io_error)?;
    let mut writer = BufWriter::new(file);
    writer.write_all(SNAPSHOT_MAGIC).map_err(io_error)?;
    writer
        .write_all(&FORMAT_VERSION.to_be_bytes())
        .map_err(io_error)?;
    writer
        .write_all(&base_csn.to_be_bytes())
        .map_err(io_error)?;
    writer.write_all(&0u16.to_be_bytes()).map_err(io_error)?;

    let mut hasher = Sha256::new();
    let mut entries = 0u64;
    for pair in read.scan(KeyRange::all())? {
        let (key, value) = pair?;
        let mut header = [0u8; 9];
        header[0] = 0;
        header[1..5].copy_from_slice(&(key.len() as u32).to_be_bytes());
        header[5..9].copy_from_slice(&(value.len() as u32).to_be_bytes());
        writer.write_all(&header).map_err(io_error)?;
        writer.write_all(&key).map_err(io_error)?;
        writer.write_all(&value).map_err(io_error)?;
        hasher.update(header);
        hasher.update(&key);
        hasher.update(&value);
        entries += 1;
    }
    write_trailer(&mut writer, SNAPSHOT_TRAILER, entries, hasher)?;
    Ok(SnapshotInfo { base_csn, entries })
}

fn read_snapshot_header<R: Read>(reader: &mut R) -> Result<u64> {
    let mut magic = [0u8; 8];
    read_exact(reader, &mut magic)?;
    if &magic != SNAPSHOT_MAGIC {
        return Err(format_error("bad snapshot magic"));
    }
    let mut version = [0u8; 2];
    read_exact(reader, &mut version)?;
    if u16::from_be_bytes(version) != FORMAT_VERSION {
        return Err(format_error("unsupported snapshot version"));
    }
    let mut base = [0u8; 8];
    read_exact(reader, &mut base)?;
    let mut reserved = [0u8; 2];
    read_exact(reader, &mut reserved)?;
    Ok(u64::from_be_bytes(base))
}

/// 逐条读取快照，交给 `sink`；返回条数并校验尾部。
fn drain_snapshot<R: Read>(
    reader: &mut R,
    mut sink: impl FnMut(&[u8], &[u8]) -> Result<()>,
) -> Result<u64> {
    let mut hasher = Sha256::new();
    let mut entries = 0u64;
    loop {
        let mut kind = [0u8; 1];
        read_exact(reader, &mut kind)?;
        if kind[0] == 0xFF {
            finish_trailer(reader, SNAPSHOT_TRAILER, entries, hasher)?;
            return Ok(entries);
        }
        if kind[0] != 0 {
            return Err(format_error("unknown snapshot record kind"));
        }
        let mut lengths = [0u8; 8];
        read_exact(reader, &mut lengths)?;
        let key_len =
            u32::from_be_bytes(lengths[0..4].try_into().expect("length checked")) as usize;
        let value_len =
            u32::from_be_bytes(lengths[4..8].try_into().expect("length checked")) as usize;
        let mut key = vec![0u8; key_len];
        read_exact(reader, &mut key)?;
        let mut value = vec![0u8; value_len];
        read_exact(reader, &mut value)?;
        hasher.update(kind);
        hasher.update(lengths);
        hasher.update(&key);
        hasher.update(&value);
        sink(&key, &value)?;
        entries += 1;
    }
}

/// 只校验快照文件，不写入数据库。
pub fn verify(path: &Path) -> Result<SnapshotInfo> {
    let file = File::open(path).map_err(io_error)?;
    let mut reader = BufReader::new(file);
    let base_csn = read_snapshot_header(&mut reader)?;
    let entries = drain_snapshot(&mut reader, |_, _| Ok(()))?;
    Ok(SnapshotInfo { base_csn, entries })
}

fn flush_snapshot_batch(engine: &dyn Engine, batch: &mut Vec<(Vec<u8>, Vec<u8>)>) -> Result<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let mut tx = engine.begin_write()?;
    for (key, value) in batch.drain(..) {
        tx.set(&key, &value)?;
    }
    tx.commit()?;
    Ok(())
}

/// 把快照写回一个空引擎；返回快照元信息。
pub fn restore_into(engine: &dyn Engine, path: &Path) -> Result<SnapshotInfo> {
    let file = File::open(path).map_err(io_error)?;
    let mut reader = BufReader::new(file);
    let base_csn = read_snapshot_header(&mut reader)?;
    let mut batch: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    let entries = drain_snapshot(&mut reader, |key, value| {
        batch.push((key.to_vec(), value.to_vec()));
        if batch.len() >= BATCH {
            flush_snapshot_batch(engine, &mut batch)?;
        }
        Ok(())
    })?;
    flush_snapshot_batch(engine, &mut batch)?;
    engine.flush()?;
    Ok(SnapshotInfo { base_csn, entries })
}

/// 导出 CSN 大于 `since_csn` 的变更（可按 `to_csn` 截断，0 表示不截断）。
pub fn export_changes(
    engine: &dyn Engine,
    path: &Path,
    since_csn: u64,
    to_csn: u64,
) -> Result<ChangesInfo> {
    let read = engine.begin_read()?;
    let entries = catalog::list_changes(&*read, since_csn, usize::MAX)?;
    let file = File::create(path).map_err(io_error)?;
    let mut writer = BufWriter::new(file);
    write_versioned_header(&mut writer, CHANGES_MAGIC, since_csn, to_csn)?;

    let mut hasher = Sha256::new();
    let mut count = 0u64;
    for entry in entries {
        if to_csn != 0 && entry.csn > to_csn {
            break;
        }
        let value = entry.value.as_deref().unwrap_or_default();
        let mut header = [0u8; 16];
        header[0] = 0;
        header[1..9].copy_from_slice(&entry.csn.to_be_bytes());
        header[9..11].copy_from_slice(&entry.sequence.to_be_bytes());
        header[11] = u8::from(entry.value.is_some());
        header[12..16].copy_from_slice(&(entry.key.len() as u32).to_be_bytes());
        writer.write_all(&header).map_err(io_error)?;
        writer.write_all(&entry.key).map_err(io_error)?;
        writer
            .write_all(&(value.len() as u32).to_be_bytes())
            .map_err(io_error)?;
        writer.write_all(value).map_err(io_error)?;
        hasher.update(header);
        hasher.update(&entry.key);
        hasher.update((value.len() as u32).to_be_bytes());
        hasher.update(value);
        count += 1;
    }
    write_trailer(&mut writer, CHANGES_TRAILER, count, hasher)?;
    Ok(ChangesInfo {
        since_csn,
        to_csn,
        entries: count,
    })
}

fn flush_change_batch(engine: &dyn Engine, batch: &mut Vec<ChangeWrite>) -> Result<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let mut tx = engine.begin_write()?;
    for (csn, sequence, key, value) in batch.drain(..) {
        match &value {
            Some(value) => tx.set(&key, value)?,
            None => tx.delete(&key)?,
        }
        let change_key = catalog::change_key(csn, sequence);
        if tx.get(&change_key)?.is_none() {
            let entry = catalog::ChangeEntry {
                csn,
                sequence,
                key,
                value,
            };
            catalog::write_change_entry(&mut *tx, &entry)?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// 重放变更文件；`to_csn = 0` 表示全部。返回实际写入的条目数。
pub fn replay_changes(engine: &dyn Engine, path: &Path, to_csn: u64) -> Result<u64> {
    let file = File::open(path).map_err(io_error)?;
    let mut reader = BufReader::new(file);
    let (since_csn, file_limit) = read_versioned_header(&mut reader, CHANGES_MAGIC)?;
    let limit = match (to_csn, file_limit) {
        (0, 0) => 0,
        (0, file) => file,
        (to, 0) => to,
        (to, file) => to.min(file),
    };
    let _ = since_csn;

    let mut hasher = Sha256::new();
    let mut seen = 0u64;
    let mut written = 0u64;
    let mut max_csn = 0u64;
    let mut batch: Vec<ChangeWrite> = Vec::new();
    loop {
        let mut kind = [0u8; 1];
        read_exact(&mut reader, &mut kind)?;
        if kind[0] == 0xFF {
            finish_trailer(&mut reader, CHANGES_TRAILER, seen, hasher)?;
            break;
        }
        if kind[0] != 0 {
            return Err(format_error("unknown change record kind"));
        }
        // 条目头共 16 字节：kind(1) 已在上面读掉，这里读剩余 15 字节。
        let mut header = [0u8; 15];
        read_exact(&mut reader, &mut header)?;
        let csn = u64::from_be_bytes(header[0..8].try_into().expect("length checked"));
        let sequence = u16::from_be_bytes(header[8..10].try_into().expect("length checked"));
        let has_value = header[10] != 0;
        let key_len =
            u32::from_be_bytes(header[11..15].try_into().expect("length checked")) as usize;
        let mut key = vec![0u8; key_len];
        read_exact(&mut reader, &mut key)?;
        let mut value_len = [0u8; 4];
        read_exact(&mut reader, &mut value_len)?;
        let value_len = u32::from_be_bytes(value_len) as usize;
        let mut value = vec![0u8; value_len];
        read_exact(&mut reader, &mut value)?;
        hasher.update(kind);
        hasher.update(header);
        hasher.update(&key);
        hasher.update((value_len as u32).to_be_bytes());
        hasher.update(&value);
        seen += 1;
        if limit != 0 && csn > limit {
            continue;
        }
        written += 1;
        max_csn = max_csn.max(csn);
        batch.push((
            csn,
            sequence,
            key,
            if has_value { Some(value) } else { None },
        ));
        if batch.len() >= BATCH {
            flush_change_batch(engine, &mut batch)?;
        }
    }
    flush_change_batch(engine, &mut batch)?;
    if max_csn > 0 {
        let mut tx = engine.begin_write()?;
        let current = match tx.get(catalog::CSN_KEY)? {
            Some(bytes) if bytes.len() >= 8 => {
                u64::from_be_bytes(bytes[..8].try_into().expect("length checked"))
            }
            _ => 0,
        };
        if max_csn > current {
            tx.set(catalog::CSN_KEY, &max_csn.to_be_bytes())?;
        }
        tx.commit()?;
    }
    Ok(written)
}

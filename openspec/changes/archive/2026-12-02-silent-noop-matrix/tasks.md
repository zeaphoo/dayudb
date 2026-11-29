# Tasks

## 1. 解析器

- [x] 1.1 `CONCURRENTLY` / `BINARY` / `VERBOSE` / `COLLATE` / 序列 `AS type` /
      `PREPARE (types)` 改为 `0A000`
- [x] 1.2 清理 `parse_revoke` 中误放的死代码

## 2. 协议

- [x] 2.1 启动包 `options`/`replication`/非 UTF8 `client_encoding` → 握手 `0A000`

## 3. 门禁

- [x] 3.1 `crates/dayudb/tests/silent_noop.rs` 矩阵断言
- [x] 3.2 `scripts/check-silent` 并接入 `scripts/ci`
- [x] 3.3 协议测试：不支持的启动参数被拒绝
- [x] 3.4 文档：`docs/compatibility.md` 8.8 矩阵表
- [x] 3.5 勾选路线图 1.6；`scripts/ci` 全绿；归档本 change

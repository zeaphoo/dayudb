# Tasks

- [x] 1.1 `dayudb-sql::audit`：`AuditMode`、动作分类、事件编解码
- [x] 1.2 哈希链：`prev_hash`/`hash`（SHA-256）、链头、清理锚点
- [x] 1.3 `append` / `list` / `prune` / `verify`
- [x] 2.1 `Session`：`audit` 模式、`client`、`execute` 采集（失败必记）
- [x] 2.2 `Database` / `Options` 暴露审计配置与查询接口
- [x] 3.1 CDC 跳过 `!audit/` 键；逻辑备份不含审计
- [x] 4.1 CLI：`--audit`、`--audit-since`、`--audit-limit`、`--prune-audit`、`--audit-before`、
      `--verify-audit`、`--audit-mode`
- [x] 4.2 server：`--audit-mode`、记录客户端地址
- [x] 5.1 `crates/dayudb/tests/audit.rs`：采集规则、失败记录、哈希链校验、清理锚点、CDC 排除
- [x] 5.2 更新 `docs/operations.md`、`PLAN.md`、`README.md`
- [x] 5.3 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` / `scripts/compat` 通过
- [x] 5.4 `openspec validate 2026-11-30-audit-log --strict` 通过

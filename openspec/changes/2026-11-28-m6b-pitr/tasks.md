# Tasks

- [x] 1.1 变更日志编码（`!chg/{csn}/{seq}`）与 `append_changes` / `list_changes`
- [x] 1.2 `BufferedTxn::commit_inner` 同事务写日志，跳过日志自身 key
- [x] 1.3 CSN 进程内分配 + 提交串行化（修复并发 `40001` 冲突）
- [x] 2.1 `Database::changes` / `current_csn` / `apply_changes`
- [x] 2.2 CLI `--changes [--since --limit]` 与 `--csn`
- [x] 3.1 测试：日志记录写入、物理基线重放、按 CSN 截断
- [x] 3.2 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 3.3 更新 README 与 docs/operations.md（PITR 边界）
- [x] 3.4 `openspec validate 2026-11-28-m6b-pitr --strict` 通过

# Tasks

## 1. 逻辑备份

- [x] 1.1 `Database::dump` 导出角色、序列、表结构（列/主键/唯一/CHECK/DEFAULT）、数据、索引、外键、RLS 策略、所有权、授权、视图；验证：dump 内容断言
- [x] 1.2 SQL 字面量转义（单引号、bytea、numeric 标度、NULL、时间类型）；验证：含 `'` 的文本与 NUMERIC 往返
- [x] 1.3 `Database::restore` 单事务执行、失败整体回滚、脚本内 `BEGIN/COMMIT` 被忽略、`setval` 延后；验证：原子性测试

## 2. CLI

- [x] 2.1 `--backup FILE` / `--restore FILE` 参数与错误处理；验证：手工执行

## 3. 监控

- [x] 3.1 `activity` 登记表：注册/注销/状态/当前查询；验证：会话 Drop 后消失
- [x] 3.2 `pg_stat_activity` 视图（pid、usename、state、query、backend_start）；验证：两个会话可见
- [x] 3.3 `pg_stat_user_tables` 视图（`n_live_tup`）；验证：行数正确

## 4. 质量与文档

- [x] 4.1 新增 `crates/dayudb/tests/m6.rs`（5 个用例）；验证：`cargo test -p dayudb --test m6`
- [x] 4.2 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 4.3 更新 `README.md` 与 `docs/operations.md`：备份/恢复命令、监控视图、一致性边界
- [x] 4.4 `openspec validate 2026-11-28-m6-backup-and-monitoring --strict` 通过

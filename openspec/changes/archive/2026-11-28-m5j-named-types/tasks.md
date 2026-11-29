# Tasks

- [x] 1.1 `ColumnType::Uuid` + `Value::Uuid` + 规范化解析 + 编码 tag 13 + 协议 OID/二进制
- [x] 1.2 `!cat/en/`、`!cat/dm/` 元数据与 `Column.type_ref`（表编码 7 → 8）
- [x] 1.3 解析 `CREATE TYPE ... AS ENUM`、`CREATE DOMAIN`、`DROP TYPE/DOMAIN`、未知类型名按命名类型处理
- [x] 1.4 执行阶段解析命名类型：ENUM 校验收敛、DOMAIN 约束折叠（`VALUE` 重写）
- [x] 1.5 DML 枚举校验（insert / update / update_child_row）
- [x] 1.6 `DROP TYPE`/`DROP DOMAIN` 的依赖检查（`2BP01`）
- [x] 2.1 `pg_type`/`pg_enum` 真实行、`pg_attribute.atttypid`、`information_schema.columns.udt_name`
- [x] 2.2 逻辑备份导出 `CREATE TYPE`/`CREATE DOMAIN` 与命名类型列
- [x] 3.1 `tests/m5j.rs`（10 个用例：UUID、ENUM、DOMAIN、ADD COLUMN、重开库、备份还原）
- [x] 3.2 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 3.3 更新 README / docs/compatibility.md / PLAN 进度
- [x] 3.4 `openspec validate 2026-11-28-m5j-named-types --strict` 通过

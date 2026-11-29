# Tasks

## 1. 语法与元数据

- [x] 1.1 AST：`ColumnDef.serial/identity`、`IdentityClause`、`Insert.overriding`
- [x] 1.2 parser：serial 类型、`GENERATED ... AS IDENTITY`、`OVERRIDING`
- [x] 1.3 `catalog::OwnedSequence` + 表元数据 v10（向后兼容解码）

## 2. 执行

- [x] 2.1 建表创建序列、默认值、NOT NULL、声明类型
- [x] 2.2 插入/更新的 identity 规则与 `OVERRIDING`
- [x] 2.3 `DROP TABLE`/`DROP COLUMN` 级联序列

## 3. 目录与测试

- [x] 3.1 `pg_attribute.attidentity`、`information_schema.is_identity/identity_generation`
- [x] 3.2 `pg_get_serial_sequence`
- [x] 3.3 `crates/dayudb/tests/serial_identity.rs`（7 例）
- [x] 3.4 文档：`sql-surface`、`type-mapping`、`compatibility`
- [x] 3.5 勾选路线图 2.1；`scripts/ci` 全绿；归档本 change

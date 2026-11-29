# Tasks

## 1. 解析与 Catalog

- [x] 1.1 `parse_type_spec`：保留声明名与 typmod；`VARCHAR(n)`/`CHAR(n)`/`CHARACTER` 语法
- [x] 1.2 `Column` 新增 `declared_type` / `type_modifier`；`Column::plain` 填默认值
- [x] 1.3 表元数据 `version=9` 追加列级声明类型；v1–v8 解码回退
- [x] 1.4 `CREATE TABLE` / `ALTER TABLE ADD COLUMN` 写入声明信息

## 2. 目录视图

- [x] 2.1 `pg_attribute.atttypid`/`atttypmod`/`attlen`/`attbyval` 按声明类型投影
- [x] 2.2 `pg_type` 补齐 `bpchar`/`name`/`json`/`uuid`/`jsonb`/`reg*` 内置行
- [x] 2.3 `format_type(oid, typmod)` 渲染长度/精度/时间精度
- [x] 2.4 `information_schema.columns` 的 `data_type`/长度/精度/`udt_name`
- [x] 2.5 `format_type` 回查 Catalog，ENUM / DOMAIN 显示类型名而不是 `unknown`

## 3. 线协议

- [x] 3.1 `JSONB` 二进制结果带版本字节 `1`
- [x] 3.2 `JSONB`/`UUID` 二进制参数解析

## 4. 测试与文档

- [x] 4.1 `crates/dayudb/tests/type_fidelity.rs`：`\d` 等价查询、`information_schema`、`ALTER TABLE`
- [x] 4.2 协议测试：`JSONB` 二进制往返的版本字节
- [x] 4.3 更新 `docs/type-mapping.md`、`docs/sql-surface.md`、`docs/storage-format.md`
- [x] 4.4 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 4.5 `openspec validate 2026-11-29-type-fidelity --strict` 通过

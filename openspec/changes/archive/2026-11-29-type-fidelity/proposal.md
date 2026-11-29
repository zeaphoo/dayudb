# Proposal: type-fidelity

## Why

`docs/type-mapping.md` 记录了一个明显的兼容缺口：DDL 里的 `SMALLINT` / `INTEGER` / `REAL` /
`VARCHAR(n)` / `CHAR(n)` 全部被折叠成 `BIGINT` / `DOUBLE` / `TEXT`，目录视图回报的也是折叠后的类型。
后果：

- `psql \d` 显示的列类型与建表语句不一致，结构迁移/比对工具会误判。
- `VARCHAR(n)` / `CHAR(n)` 直接是语法错误，很多建表脚本无法执行。
- `information_schema.columns` 的 `data_type`、长度、精度全部缺失。

存储使用规范类型是正确取舍（保持编码简单），但**元数据不应该丢信息**。

## What Changes

- 解析 `VARCHAR(n)` / `CHARACTER VARYING(n)` / `CHAR(n)` / `CHARACTER(n)` / `FLOAT(p)` /
  `TIMESTAMP(p)` / `TIME(p)`，并计算 PostgreSQL 的 `typmod`。
- Catalog 的列元数据新增 `declared_type`（`int4`/`varchar`/`bpchar`/`numeric` ...）与
  `type_modifier`；表元数据编码升到 `version=9`，v1–v8 解码时回退到规范类型的默认值。
- `pg_attribute.atttypid` / `atttypmod` / `attlen` / `attbyval`、`pg_type` 内置行、
  `format_type(oid, typmod)`、`information_schema.columns` 按声明类型投影。
- `JSONB` 二进制结果补上 PostgreSQL 的版本字节 `1`，并支持二进制参数输入。
- **存储不变**：行 key/值仍使用规范类型；声明类型只影响元数据与线协议描述。

**BREAKING**：`\d` 与 `information_schema` 的输出会变化（这正是不兼容的修正）；
新建表的 `pg_attribute.atttypid` 会从 `20`（bigint）变成 `23`（integer）等。
已存在的旧表（v1–v8 元数据）无法恢复原始声明，按规范类型回报。

**明确不做**：`atttypmod` 的运行时校验（`VARCHAR(5)` 不截断/不报错）、`CHAR(n)` 的尾部空格填充、
`ARRAY`、`ALTER COLUMN ... TYPE`。`RowDescription` 的类型 OID 仍按规范类型返回。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `sql-core`：声明类型与 typmod 的解析规则。
- `catalog-compat`：`pg_attribute` / `format_type` / `information_schema` 的声明类型呈现。

## Impact

- Catalog：`Column` 新增两个字段；表元数据 v9（向后兼容解码）。
- 解析器：`parse_type` 拆出 `parse_type_spec`，保留声明名与 typmod。
- 元数据投影：`catalog_views` 的 `pg_attribute`、`pg_type`、`information_schema.columns`。
- 线协议：`JSONB` 二进制格式；`format_type` 支持第二个参数。
- 测试：`crates/dayudb/tests/type_fidelity.rs`、协议层 JSONB 二进制用例。
- 文档：`docs/type-mapping.md`、`docs/sql-surface.md`、`docs/storage-format.md`。

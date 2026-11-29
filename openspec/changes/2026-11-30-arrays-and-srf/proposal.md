# Proposal: arrays-and-srf

## Why

客户端矩阵里 SQLAlchemy 的 `get_pk_constraint` / `get_indexes` 一直失败。根因不是 `pg_catalog`
缺列，而是缺 SQL 能力：

- `unnest(pg_index.indkey)` 与 `generate_subscripts(...)` 是集合返回函数（SRF），
  在 SELECT 列表里会展开成多行；
- `array_agg(x ORDER BY y)` 需要真正返回数组，而不是桩值 `"[]"`；
- `bool_and` 聚合缺失；
- `contype = ANY (ARRAY['p','u','x'])` 需要量化比较；
- `pg_opclass` 视图缺失。

这些能力补齐后，SQLAlchemy 的主键与索引元数据可以完整返回。

## What Changes

- **运行期数组**：新增 `ColumnType::Array(ArrayKind)`（Text/BigInt/Boolean），只用于表达式与
  线协议，不参与存储；文本格式按 PostgreSQL 数组字面量编码（`{a,"b c"}`）。
- **SRF-in-targetlist**：`unnest(array)`、`generate_subscripts(array, 1)` 在 SELECT 列表中展开；
  多个 SRF 按位置 zip，缺位补 `NULL`，空数组产生 0 行。
- **数组聚合**：`array_agg(x [ORDER BY y [DESC]])` 返回真实数组；`bool_and` / `bool_or`。
- **量化比较**：`x = ANY(array)`、`x <> ALL(array)`（含 NULL 三值逻辑）。
- **`array[...]` 构造器**。
- **`pg_opclass` 视图** + `pg_index.indclass` 按列数输出。

**明确不做**：`generate_series`、数组运算符（`@>`/`&&`/下标赋值）、数组类型列存储、
`ARRAY` 参数输入、数组的二进制线格式（仅文本格式）。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `sql-core`：运行期数组、集合返回函数、数组聚合与量化比较。
- `catalog-compat`：`pg_opclass` 与 `pg_index.indclass`。

## Impact

- `dayudb-catalog`：`ColumnType::Array(ArrayKind)`（tag 14，不可存储）。
- `dayudb-sql::value`：数组文本编码（`array_literal`）。
- `dayudb-sql::parser`：函数内 `ORDER BY` 保留在 AST（`Expr::Func.order_by`）。
- `dayudb-sql::exec`：SRF 展开、`array_agg`/`bool_and`/`bool_or`、`ANY`/`ALL`。
- `dayudb-server`：数组 OID（1009/1016/1000）与文本格式编码。
- 测试：`crates/dayudb/tests/arrays.rs`；`tests/compat/sqlalchemy_client.py` 增加主键/索引断言。

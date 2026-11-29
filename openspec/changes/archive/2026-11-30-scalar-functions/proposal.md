# Proposal: scalar-functions

## Why

`docs/sql-surface.md` 记录的「不存在函数」清单太长：`coalesce`、`now()`、`length`、`upper`、
`round` 这类日常 SQL 都报 `42883`。客户端矩阵已经把 SQL 面缺口暴露出来（SQLAlchemy 的
`get_pk_constraint` 依赖 `unnest`/`generate_subscripts`，普通 ORM 查询依赖 `coalesce`/`lower`）。

这一轮先补**标量函数**：不引入新类型、不改执行器结构，纯函数库扩展，风险低、收益直接。

## What Changes

- 条件：`coalesce`（惰性、短路）、`greatest`/`least`（忽略 NULL，全 NULL 返回 NULL）。
- 字符串：`length`/`char_length`/`character_length`、`octet_length`、`upper`、`lower`、
  `substr`/`substring`、`replace`、`trim`/`btrim`/`ltrim`/`rtrim`、`concat`、`left`、`right`、
  `strpos`/`position`、`repeat`、`reverse`、`lpad`、`rpad`。
- 数学：`abs`、`mod`、`sqrt`、`power`、`round`、`floor`、`ceil`/`ceiling`、`trunc`。
- 时间：`now()`、`current_timestamp`、`current_date`、`current_time`、`localtimestamp`，
  以及 `extract(field from value)`（`year`/`month`/`day`/`hour`/`minute`/`second`/`quarter`/
  `doy`/`dow`/`isodow`/`epoch`）。
- 解析器：接受不带括号的 `current_timestamp` 等关键字，以及 `extract(field FROM expr)` 语法。
- `static_type` 同步返回类型，保证 `Describe`/`RowDescription` 的类型正确。

**明确不做**：

- 集合返回函数（`unnest`/`generate_series`/`generate_subscripts`）与 `ARRAY` 类型：
  需要执行器支持 `FROM function(...)` 产生行，是独立改动。
- 格式化类 `to_char`/`to_date`/`to_timestamp`、`date_trunc`、`age`、加密摘要。
- 窗口/CTE。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `sql-core`：常用标量函数的语义与错误码。

## Impact

- `dayudb-sql::exec`：新增 `eval_scalar_function` 与字符串/数学/时间辅助函数；
  `static_type` 增加返回类型。
- `dayudb-sql::parser`：`current_*` 关键字与 `extract(...)`。
- `dayudb-sql::value`：`now_micros()`、`extract_field()`。
- 测试：`crates/dayudb/tests/functions.rs`。
- 文档：`docs/sql-surface.md` 函数清单。

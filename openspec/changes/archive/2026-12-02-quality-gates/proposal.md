# Proposal: 质量门禁（冻结矩阵 / 文档同步 / 性能护栏 / 嵌入式回归）

## Why

阶段 1 的横切任务（路线图 1.7–1.10）没有独立功能，但决定了“不会再退回静默近似”：

- 冻结清单目前只是文档列表，没有回归断言；`INT[]` 列与 `x[1]` 下标此前会被静默忽略。
- “改 SQL 行为必须同步文档”只是口头约定。
- 性能退化没有门禁，加类型检查/声明 OID 后没人量过。
- 嵌入式 API 与协作式服务端共享内核，但没有独立的回归用例。

## What Changes

- `crates/dayudb/tests/frozen.rs`：窗口函数、ARRAY 列/下标、递归 CTE、`SERIALIZABLE`、
  `pg_dump` 依赖函数逐条断言报错。
- 解析器把 `INT[]`、`x[1]`、`(x).y` 从“静默忽略”改为 `0A000`。
- `scripts/check-docs`：改动 `dayudb-sql` 的 parser/exec/value/settings 时，
  必须同时改 `docs/sql-surface.md` 与 `docs/compatibility.md`，接入 `scripts/ci`。
- `scripts/check-perf`：封装 `scripts/bench --check` 作为发布/合入门禁。
- `crates/dayudb/tests/embedded_api.rs`：打开、建表、查询、`describe`、`stream_select`、
  `flush`、重开后读取。

## Impact

- 受影响 capability：`sql-core`（冻结项报错口径收紧）。
- 兼容性：ARRAY 列类型与下标从“静默忽略”变为 `0A000`，属于有意的 BREAKING。

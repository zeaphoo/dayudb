# Design: 质量门禁

## 1. 冻结矩阵

`frozen.rs` 用 `(sql, sqlstate)` 表断言。解析器的两处“静默后缀”改为报错：

- `parse_type_spec` 的 `[]` 后缀 → `0A000`
- `parse_unary` 的 `[expr]` 与 `.field` → `0A000`

## 2. 文档同步

`scripts/check-docs` 比较 `git diff --name-only HEAD`（含 staged）：

- 命中 `crates/dayudb-sql/src/{parser,exec,value,settings}.rs` 时，
  必须同时出现 `docs/sql-surface.md` 与 `docs/compatibility.md`；
- 接入 `scripts/ci`。

## 3. 性能护栏

`scripts/check-perf` 封装 `scripts/bench --check tests/bench/baseline.jsonl`，
供合入前与 `release-check` 调用；默认 CI 不跑（避免长耗时）。

## 4. 嵌入式回归

`embedded_api.rs` 不经过服务端：`Database::open_with` → `connect` → DDL/DML/SELECT →
`describe` → `stream_select` → `flush` → 重新打开读取。

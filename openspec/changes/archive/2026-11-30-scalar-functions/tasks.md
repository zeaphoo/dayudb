# Tasks

- [x] 1.1 条件函数：`coalesce`（惰性）、`greatest`/`least`（忽略 NULL）
- [x] 1.2 字符串函数：`length`/`octet_length`/`upper`/`lower`/`substr`/`replace`/`trim` 系列/
      `concat`/`left`/`right`/`strpos`/`repeat`/`reverse`/`lpad`/`rpad`
- [x] 1.3 数学函数：`abs`/`mod`/`sqrt`/`power`/`round`/`floor`/`ceil`/`trunc`
- [x] 1.4 时间函数：`now`/`current_timestamp`/`current_date`/`current_time`/`localtimestamp`
- [x] 1.5 `extract(field from value)`：解析器语法 + 字段求值
- [x] 1.6 `static_type` 同步返回类型
- [x] 2.1 `crates/dayudb/tests/functions.rs`
- [x] 2.2 更新 `docs/sql-surface.md` 函数清单与语义说明
- [x] 2.3 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` / `scripts/compat` 通过
- [x] 2.4 `openspec validate 2026-11-30-scalar-functions --strict` 通过

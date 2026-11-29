# Tasks

- [x] 1.1 `ColumnType::Array(ArrayKind)` + 线协议 OID（text[]/int8[]/bool[]）
- [x] 1.2 数组文本字面量与解析（`{a,"b c"}`、int2vector `1 2`）
- [x] 1.3 `array[...]` 构造器
- [x] 2.1 SRF：`unnest` / `generate_subscripts` 在 SELECT 列表展开（zip、补 NULL、空数组 0 行）
- [x] 2.2 流式路径拒绝含 SRF 的查询
- [x] 3.1 `array_agg`（含 `ORDER BY`）返回真实数组
- [x] 3.2 `bool_and` / `bool_or`
- [x] 3.3 量化比较 `= ANY(array)` / `<> ALL(array)`
- [x] 4.1 `pg_opclass` 视图与 `pg_index.indclass` 按列数输出
- [x] 5.1 `crates/dayudb/tests/arrays.rs`
- [x] 5.2 `tests/compat/sqlalchemy_client.py` 断言 `get_pk_constraint` / `get_indexes`
- [x] 5.3 更新 `docs/sql-surface.md`、`docs/type-mapping.md`、`docs/compatibility.md`
- [x] 5.4 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` / `scripts/compat` 通过
- [x] 5.5 `openspec validate 2026-11-30-arrays-and-srf --strict` 通过

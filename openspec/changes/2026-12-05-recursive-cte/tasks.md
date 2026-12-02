# Tasks

- [x] 1. parser：`WITH RECURSIVE` 置 `Cte.recursive`
- [x] 2. exec：`materialized_ctes` + `cte_relation` 先查物化 + 作用域清理
- [x] 3. 自引用检测与 UNION 链拆分（限制项 `0A000`）
- [x] 4. 不动点求值（UNION 去重 / UNION ALL、类型与列名、迭代与行数上限 `54001`）
- [x] 5. CTE 体 `ORDER BY`（迭代后排序）、`LIMIT` 拒绝
- [x] 6. 测试 `crates/dayudb/tests/recursive_cte.rs`（树遍历、序列、去重、上限、错误）
- [x] 7. 文档：sql-surface/compatibility/PLAN 冻结清单
- [x] 8. 附带：Parse 期参数推断覆盖 CTE/派生表/JOIN ON；`$n::type[]` 参数按数组 OID 上报
- [x] 9. 附带：`pg_range` 空集视图、`pg_type` 数组类型行、`oid::regtype::text`

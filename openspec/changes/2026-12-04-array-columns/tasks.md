# Tasks

- [x] 1. `ArrayKind::Int` + 类型名/声明名/存储标签（catalog）
- [x] 2. 列定义解析 `TEXT[]`/`INT[]`/`BIGINT[]`/`BOOLEAN[]`/`DOUBLE PRECISION[]`；其他元素类型 `0A000`
- [x] 3. 写入校验与规范化（`coerce`，含 int4 范围、bool/float 解析）
- [x] 4. `arr[i]` 下标（仅数组静态类型生效）
- [x] 5. 函数：`array_length`/`cardinality`/`array_append`/`array_prepend`/`array_cat`/`array_to_string`
- [x] 6. 线协议：数组 OID + 文本/二进制编解码
- [x] 7. 测试 `crates/dayudb/tests/array_columns.rs`；`script/compat` psql 冒烟
- [x] 8. 文档：`sql-surface.md`、`type-mapping.md`、`compatibility.md`、`acid`（无）

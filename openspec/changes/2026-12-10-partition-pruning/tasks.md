# Tasks

- [x] 1. 约束提取（`=`/`IN`/区间；`OR`/`NOT` 放弃）
- [x] 2. `partition_child_may_match`（RANGE 边界求交、LIST 取值集合）
- [x] 3. 接线：`execute_select` → `load_relation`；`update`/`delete` 父表循环
- [x] 4. 测试：裁剪命中单一子表（`scan_rows` 断言）、保守不裁剪（OR/参数/不可比）、正确性
- [x] 5. 文档：sql-surface/compatibility

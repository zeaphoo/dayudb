# Tasks

- [x] 1. ast/parser：`CreateTable.temp`
- [x] 2. exec：TEMP 表落 `pg_temp_<pid>`、按需建 schema、写入路径跳过临时 schema
- [x] 3. exec：跨会话限定名按不存在处理（thread-local `TEMP_SCHEMA`）
- [x] 4. Session：search_path 前置临时 schema、`close()` 清理、`Drop` 兜底
- [x] 5. 测试 `temp_tables`（会话隔离/同名不冲突/持久表不受影响/DDL 可回滚/会话结束清理）
- [x] 6. 文档：sql-surface/compatibility/operations

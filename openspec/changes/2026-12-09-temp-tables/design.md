# Design: 会话临时表

## 命名与解析

- `Session` 在创建时分配 `temp_schema = "pg_temp_<pid>"`（`pid` 即 `pg_stat_activity.pid`）。
- 每条语句执行前把该 schema 插到 search_path 最前面，并写入 thread-local `TEMP_SCHEMA`。
- `resolve_relation_read`：名字限定到**别人的** `pg_temp_*` → 视为不存在（`42P01`）。
- `resolve_relation_write`：同样的限定 → `3F000`；未限定名**跳过** `pg_temp_*`，
  因此 `CREATE TABLE` 永远落在 `public`（PG 同）。
- `CREATE TEMP TABLE` 直接把表名改成 `<temp_schema>.<name>`，并按需创建 schema。

## 生命周期

- DDL 走普通事务路径：`BEGIN; CREATE TEMP TABLE ...; ROLLBACK` 之后表不存在。
- `Session::close()` 删除临时 schema（行、索引、目录），`Drop for Session` 兜底调用；
  进程异常退出会留下 `pg_temp_*` 残留（文档标注，与「无 WAL 归档」的边界一致）。

## 元数据可见性

`pg_namespace`/`pg_tables`/`information_schema` 不按会话过滤（与 PG 一致：临时 schema 与
临时表的元数据对所有会话可见），数据访问由名字解析隔离。

## 不承诺

- 临时表的 `ON COMMIT DELETE ROWS`/`DROP` 子句（`0A000`）。
- 异常退出后的残留清理（需要启动时扫描 `pg_temp_%` 并删除；留待后续）。
- `UNLOGGED` 仍按普通表处理（文档标注）。

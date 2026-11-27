# Proposal: m4e-server-features

## Why

M4 还缺 `COPY`、`LISTEN/NOTIFY`、SQL 游标、SQL 级 `PREPARE/EXECUTE/DEALLOCATE`、
会话参数、TLS、取消键、优雅关闭与回归测试。它们共同决定 dayudb 是否能作为
PostgreSQL 兼容服务端使用。

本 change 收尾 M4 的剩余能力，不进入 M5。

## What Changes

- SQL：`DECLARE/FETCH/MOVE/CLOSE` 游标、`PREPARE/EXECUTE/DEALLOCATE`、
  `SET/SHOW/RESET`、`LISTEN/UNLISTEN/NOTIFY`。
- pgwire：`CopyIn/CopyOut`、异步 `NotificationResponse`、`CancelRequest`。
- 服务端：`--tls-cert` / `--tls-key`、rustls TLS、TLS 下的 SCRAM 与异步通知。
- 运行时：SIGINT/SIGTERM 后停止 accept，关闭活跃连接并等待线程退出。
- 兼容性：`pg_regress` 子集、psql/psycopg2/SQLAlchemy/JDBC 冒烟验证、
  `docs/compatibility.md`。
- PostgreSQL 兼容 SQL 补丁：`LIKE`、`ANY(ARRAY[...])`、窗口函数后缀
  `OVER (...)`、`nullif`、`array_agg(... ORDER BY ...)`、`json_build_object` 等
  元数据查询常用表达式。

**明确不做**：M5 的存储过程/触发器/RLS/分区、M6 备份与 PITR、M7 向量化执行。

## Capabilities

### New Capabilities

- `m4-server-features`：M4 服务端完整能力（COPY、通知、游标、预处理、TLS、取消与关闭）。

### Modified Capabilities

无。现有 SQL/存储/事务规格不变。

## Impact

- `dayudb-sql` 增加游标、预处理、会话参数与 PostgreSQL 兼容表达式解析。
- `dayudb-server` 增加 COPY、通知、TLS、取消与连接生命周期管理。
- 新增 `scripts/pg-regress`、`tests/pg_regress/` 与兼容性文档。

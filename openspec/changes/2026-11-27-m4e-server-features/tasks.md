# Tasks

## 1. SQL 能力

- [x] 1.1 `DECLARE/FETCH/MOVE/CLOSE` 游标；验证：M4 单测
- [x] 1.2 SQL `PREPARE/EXECUTE/DEALLOCATE`；验证：M4 单测
- [x] 1.3 `SET/SHOW/RESET` 会话参数；验证：M4 单测
- [x] 1.4 `LISTEN/UNLISTEN/NOTIFY` 解析与 Session 兼容；验证：服务端通知测试
- [x] 1.5 `LIKE`、`ANY(ARRAY[...])`、`OVER`、`nullif`、`array_agg(... ORDER BY ...)` 等兼容补丁；验证：JDBC/SQLAlchemy 冒烟

## 2. COPY

- [x] 2.1 `COPY ... FROM STDIN`：CopyInResponse/CopyData/CopyDone 与逐行 INSERT；验证：协议测试 + psql
- [x] 2.2 `COPY ... TO STDOUT`：CopyOutResponse/CopyData/CopyDone；验证：协议测试 + psql
- [x] 2.3 文本格式 `\N`、转义与列子集；验证：COPY 测试

## 3. 通知

- [x] 3.1 `NotifyHub` 与 `NotificationResponse` 异步发送；验证：双连接协议测试 + psycopg2
- [x] 3.2 连接断开时清理监听；验证：ConnectionGuard

## 4. TLS

- [x] 4.1 `--tls-cert`/`--tls-key` 与 rustls 配置；验证：psql `sslmode=require`
- [x] 4.2 TLS 下 SCRAM（含 `y,,` GS2 header）；验证：psql 密码连接
- [x] 4.3 TLS 下异步通知；验证：psycopg2 LISTEN/NOTIFY

## 5. 取消与关闭

- [x] 5.1 `CancelRequest` 注册表与目标连接关闭；验证：协议测试
- [x] 5.2 SIGINT/SIGTERM 停止 accept、关闭活跃连接并 join；验证：手工 SIGTERM

## 6. 兼容性验收

- [x] 6.1 `scripts/pg-regress` + `tests/pg_regress`；验证：`dayudb_basic` 通过
- [x] 6.2 psql / psycopg2 / SQLAlchemy / JDBC 冒烟；验证：`docs/compatibility.md`
- [x] 6.3 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 6.4 `openspec validate 2026-11-27-m4e-server-features --strict` 通过
- [x] 6.5 更新 README / docs 的 M4 完成状态

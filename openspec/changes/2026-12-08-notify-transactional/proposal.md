# Proposal: LISTEN/NOTIFY 事务化（提交时生效）

## Why

当前 `LISTEN`/`UNLISTEN`/`NOTIFY` 由协议层用字符串扫描拦截，**语句执行时立即生效**：
事务回滚也会投递通知、订阅无法回滚，且嵌入式 API 里这三个语句是静默无操作。
这与 PG 语义（提交时生效、回滚丢弃）和本仓库的静默无操作规则都不符。

## What Changes

- 通知状态移入 `Session`：`pending_listen` / `pending_notify` / `committed_notify` / `listened`。
- `LISTEN`/`UNLISTEN`/`NOTIFY` 在事务内只入队；**提交成功**才生效；回滚（含 aborted 事务、
  `ROLLBACK TO SAVEPOINT`）丢弃。同一事务内相同 `(channel, payload)` 只投递一次。
- 无事务（嵌入式自动提交）时立即生效。
- 协议层不再字符串扫描：改为语句执行后 `flush_notifications`——按差集同步 hub 订阅，
  并投递已提交通知（`Session::take_notifications`）。
- 新增公共 API：`Session::take_notifications()`、`Session::listened_channels()`。

## Impact

- `crates/dayudb-sql`（Session 通知状态/提交回滚/savepoint）、`crates/dayudb-server`
  （flush 时机）、`docs/sql-surface.md`、`docs/compatibility.md`、`docs/operations.md`。
- 无存储格式变化；通知仍是进程内、重启即丢。

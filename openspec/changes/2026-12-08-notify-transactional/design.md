# Design: 事务化 LISTEN/NOTIFY

## 状态机

`Session` 维护：

| 字段 | 含义 |
| --- | --- |
| `listened` | 已提交的订阅集合 |
| `pending_listen` | 事务内待生效的订阅变更（`Listen`/`Unlisten`/`UnlistenAll`） |
| `pending_notify` | 事务内待投递通知，`(channel,payload)` 去重 |
| `committed_notify` | 已提交、等待宿主 drain 的通知 |
| `savepoint_notify` | savepoint → 待生效状态快照 |

- 语句：只写 `pending_*`；无事务时立刻 `commit_pending_notifications()`（嵌入式自动提交）。
- 提交（`commit_tx` 成功之后）：应用订阅、把 `pending_notify` 去重移入 `committed_notify`。
- 回滚（ROLLBACK / aborted COMMIT / 隐式回滚）：`discard_pending_notifications()`。
- `ROLLBACK TO SAVEPOINT`：恢复该 savepoint 的快照（PG：子事务回滚丢弃其 NOTIFY）；
  `RELEASE` 丢弃快照。

## 投递

协议层在**每次批次提交之后**（Simple Query 批次末尾、Extended Query 的 `Sync`）调用
`flush_notifications`：先按差集更新 hub 订阅（`hub.listen`/`hub.unlisten`），再
`hub.notify` 投递已提交通知。因为 `committed_notify` 只在提交后才有内容，
「提交前不可见、回滚丢弃」由状态机保证，不需要协议层判断事务状态。

## 不承诺

- 通知不持久化：重启后订阅与未投递通知丢失；无跨节点投递。
- `pg_notify(text, text)` 函数（与 `NOTIFY` 等价）仍不在 SQL 函数表内。

## 验证

- `crates/dayudb/tests/notify.rs`（7 个用例）：提交前不可见、回滚/aborted/保存点丢弃、
  去重、自动提交立即生效、订阅事务化、频道小写化。
- `crates/dayudb-server/tests/protocol.rs::notify_is_discarded_on_rollback_and_sent_on_commit`。

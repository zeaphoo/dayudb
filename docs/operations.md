# 运维

## 启动服务端

```bash
dayudb-server --data ./data --listen 127.0.0.1:7890
```

- `--data` 不存在时自动创建；同一目录只允许一个进程打开。
- `--listen` 默认 `127.0.0.1:7890`；端口占用时启动失败。
- 未提供 `--password` 时为 trust 认证；提供后为 SCRAM-SHA-256。
- 提供 `--tls-cert` / `--tls-key` 时启用 TLS；建议公网/共享环境始终启用。
- 服务端在 SIGINT/SIGTERM 后停止 accept、关闭活跃连接并等待线程退出。

## 连接

```bash
psql "host=127.0.0.1 port=7890 user=test dbname=test"
```

当前支持：SELECT/INSERT/UPDATE/DELETE/DDL/事务/EXPLAIN；扩展查询支持 Describe 列元数据、
文本/二进制格式码与 portal 分批。psql 的 `\d`、`\dt`、`\di`、`\dv`、`\dn`、`\l`、`\df`
以及 `information_schema` 元数据查询可用；RLS、发布订阅、继承/分区等高级 Catalog
条目返回空集。

## 限制

- 线程-连接模型，无连接池与限流。
- 未启用 TLS 时口令握手可能被嗅探。
- `COPY` 仅支持文本格式（不支持 CSV/BINARY）；`\N` 表示 NULL。
- 取消请求通过关闭目标连接实现；长查询不会立即收到算子级取消。
- `LISTEN/NOTIFY` 为单机内存实现，重启后监听注册清空。
- 扩展查询的二进制格式覆盖常用类型；NUMERIC 的 NaN/Infinity 暂不支持。


## 逻辑备份与恢复

```bash
dayudb ./data --backup dump.sql     # 导出（在线，单读快照）
dayudb ./data --restore dump.sql    # 恢复（单事务，失败整体回滚）
```

- 备份内容：角色、序列、表结构（默认值/主键/唯一/CHECK）、数据、索引、外键、RLS 策略、
  属主、表级授权、视图。
- 一致性边界：导出在单个读事务快照内完成；期间提交的写入不会出现在本次备份里。
- 恢复：脚本里的 `BEGIN`/`COMMIT` 会被忽略，由恢复器统一控制事务；
  序列 `setval` 在主事务提交后执行，保证恢复后 `nextval` 与备份前一致。
- 未实现：物理备份、增量备份、PITR（需要变更日志与 checkpoint，见 `PLAN.md` M6）。

## 监控

| 视图 | 说明 |
| --- | --- |
| `pg_stat_activity` | 进程内会话：`pid`、`usename`、`state`（active/idle）、`query`、`backend_start` |
| `pg_stat_user_tables` | 每表 `n_live_tup`（实时扫描计数） |
| `pg_settings` | 会话参数 |

统计视图数据在进程内，重启后清空；这是「当前实例状态」而非持久化数据。

## 变更日志与 PITR

每个写事务在提交时把原始写追加到 `/ns/main/db/main/!chg/{csn}/{seq}`，与数据同事务提交。

```bash
dayudb ./data --csn                       # 当前最大 CSN
dayudb ./data --changes --since 0 --limit 20   # 查看变更（CDC）
```

```rust
let base_csn = dayudb::current_csn(&base_db)?;         // 记录物理基线对应的 CSN
let entries = dayudb::changes(&source_db, base_csn, usize::MAX)?;
dayudb::apply_changes(&target_db, &entries)?;           // 重放到基线之后
```

恢复到指定时间点：只重放 `csn <= target` 的条目。

**边界**：

- 基线必须是**物理一致**的目录拷贝（实例关闭或静默时复制）；逻辑 `--backup` 的 SQL 不能作为物理基线。
- 日志暂无清理/归档策略，空间随写入增长。
- 在线物理备份与 CLI 化的 PITR 编排仍属后续工作。

# 运维

## 启动服务端

```bash
dayudb-server --data ./data --listen 127.0.0.1:7890
```

- `--data` 不存在时自动创建；同一目录只允许一个进程打开。
- `--max-txn-age SECS`：长事务上限，默认 300 秒；超限事务在下一条语句前被回滚（`25P03`）；
  `0` 表示不限制。见「长事务与组提交」。
- `--durability sync|buffered`：提交后是否 `fsync`（默认 `sync`）。`buffered` 性能优先，
  掉电可能丢失最近提交；只建议在可重建数据或压测时使用。会话可用
  `SET synchronous_commit = off` 临时降级（只影响该会话，`off` 的语义同上）。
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

完整的兼容性边界（哪些语句/函数/驱动行为承诺一致）见 `docs/compatibility.md`
与 `docs/sql-surface.md`。

### 认证与身份

- 只有单用户模式：`--user` / `--password`。提供密码时启用 SCRAM-SHA-256，否则 trust。
- `CREATE ROLE` 创建的角色**不能用于登录**，只参与权限、属主与 RLS 判定。
- 启动包里的 `database` 参数被忽略，始终是同一个库（`main`）。

## 限制

- 线程-连接模型，无连接池与限流。
- 未启用 TLS 时口令握手可能被嗅探。
- `CREATE TEMP TABLE` 建在会话私有 schema `pg_temp_<pid>`，会话结束自动删除；进程异常退出会
  留下 `pg_temp_*` 残留 schema（需手工 `DROP SCHEMA ... CASCADE`）。
- `COPY` 支持文本（`\N` 表示 NULL）与 CSV（`WITH (FORMAT csv, HEADER, ...)`）格式；`BINARY` 不支持。
- 取消请求通过关闭目标连接实现；长查询不会立即收到算子级取消。
- `LISTEN/NOTIFY` 为单机内存实现，**事务提交时投递**（回滚丢弃），重启后监听注册与未投递通知丢失。
- 扩展查询的二进制格式覆盖常用类型；`JSONB` 的二进制格式与 PG 不一致，
  `NUMERIC` 的 NaN/Infinity 暂不支持。
- 简单查询（无排序/聚合/`DISTINCT`）可流式读取，`LIMIT` 会提前终止；
  排序/聚合/连接仍全量物化，内存与中间结果大小线性相关。
- `server_version` 报 `16.0`，部分工具会据此启用未实现的 PG16 特性；
  用 `SELECT version()` 确认带 `dayudb` 后缀。


## 客户端兼容矩阵

```bash
./scripts/compat                 # 运行本机可用的客户端
./scripts/compat --fast          # 只跑 psql（scripts/ci 使用）
./scripts/compat --full --online # 额外下载 JDBC 驱动与 node-postgres
./scripts/compat --require psql  # 缺 psql 或失败时退出非零
```

- 每次都在临时目录启动一个服务端，退出时清理；`--keep` 保留数据目录与日志。
- 覆盖 psql、psycopg2/3、asyncpg、SQLAlchemy、JDBC、node-postgres；
  缺失的客户端记为 SKIP，实际运行的客户端失败会导致非零退出。
- 这是 `docs/compatibility.md` 里「已验证」的依据。

## 长事务与组提交

- **`max_txn_age`**：事务快照会阻止 LSM 回收旧版本。配置上限后，超限事务在下一次执行语句时
  被强制回滚并返回 SQLSTATE `25P03`，会话回到 `I` 状态，可以继续使用。
  - 服务端：`--max-txn-age SECS`
  - 嵌入式：`Options { max_txn_age: Some(Duration) }` 或 `Database::set_max_txn_age(..)`
  - 诊断：`Database::active_transactions()` 返回活跃事务数与最老事务持续时间
- **组提交**：并发 `COMMIT` 会共享一次 `persist(SyncAll)`。只有「开始持久化之前」到达的提交
  在该轮 fsync 中被确认，期间新到的提交等待下一轮，不会误报已落盘。
  - 单会话顺序提交仍是一次提交一次 fsync；组提交只在并发时生效。

## 审计日志

按会话记录「谁在什么时候执行了什么、成功还是失败」，只追加、带哈希链。

```bash
# 服务端：记录 DDL/权限/角色/管理语句与所有失败语句
dayudb-server --data ./data --listen 127.0.0.1:7890 --audit-mode ddl
# all 会记录所有语句（包括 SELECT 与事务控制），开销与日志量都更大

# 查询（按时间升序，TSV）
dayudb ./data --audit
dayudb ./data --audit --audit-since 2026-11-30T00:00:00Z --audit-limit 200

# 校验哈希链
dayudb ./data --verify-audit

# 清理早于指定时间的事件（会推进链锚点，清理后仍可校验）
dayudb ./data --prune-audit --audit-before 2026-10-01T00:00:00Z
```

- 模式：`off`（默认）、`ddl`、`all`；嵌入式用 `Options { audit: AuditMode::.. }`。
- **失败必记**：越权（`42501`）、约束冲突、语法错误等即使事务回滚也会写入。
- 事件字段：时间、用户、会话 pid、动作类别、语句、SQLSTATE、影响行数、耗时、CSN、
  客户端地址、`application_name`。
- 不记录参数值与 `COPY` 数据；语句长度上限 4096 字符。
- 存储：`!audit/{ts_micros}/{seq}`；链头与清理锚点在 `!cat/meta/audit_head` / `audit_anchor`。
- 审计**不进入 CDC 变更日志**，也不在逻辑备份中。
- 开销：`ddl` 模式只在管理语句/失败时多一次提交；`all` 模式每条语句一次审计提交
  （默认 `sync` 持久化，建议配合 `--durability buffered` 压测时注意数据安全边界）。
- 已知缺口：认证失败目前只写服务端日志，未进入审计表；没有后台自动清理与外部 SIEM 推送。

## 性能基线

```bash
./scripts/bench                                     # point/scan/insert/mixed
./scripts/bench --check tests/bench/baseline.jsonl  # 与基线比较
./scripts/bench --durability sync                   # 每次提交 fsync 的对照
```

- 基准来自 `crates/dayudb/examples/bench.rs`，结果在 `target/bench/results.jsonl`。
- **不进 CI**：时间受机器与负载影响。发版前手动跑，基线随机器更新（见 `tests/bench/README.md`）。
- 当前本机参考值（buffered）：点查 ~249k ops/s、`LIMIT 10` 扫描 ~156k、单行插入 ~70k、
  4 线程混合 ~232k；`sync` 下单行插入约 3.6k。
- 主键等值的 `SELECT`/`UPDATE`/`DELETE` 走一次键查找（`Database` 层无额外扫描）；
  `WHERE` 非主键条件仍可能整表扫描。

## 变更日志清理

```bash
dayudb ./data --csn                        # 当前最大 CSN（含水位）
dayudb ./data --prune-changes --before 120 # 删除 CSN < 120 的日志
```

- 清理在一个写事务内完成，并先把最大 CSN 写入 `!cat/meta/csn`；重启后 CSN 继续递增。
- 清理前请确认不再需要更早的 PITR 起点；`--backup` 逻辑备份不受影响。
- 没有后台自动清理或外部归档。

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
- 大库恢复优先用下节的 **KV 级物理快照**；逻辑备份适合小库/可读导出。

## KV 级物理快照与 PITR

Fjall 没有 checkpoint API，直接拷贝数据目录会与后台 compaction 竞争。因此这里做的是
**从单个读快照导出的原始 KV 流**，不是文件级拷贝：

```bash
# 离线（实例未运行）：导出 / 校验 / 恢复
dayudb ./data    --physical-backup snap.bin
dayudb ./data    --verify-backup snap.bin
dayudb ./newdata --physical-restore snap.bin

# 在线（实例运行中，仅超级用户）
psql ... -c "BACKUP SNAPSHOT TO '/backup/snap.bin'"

# PITR：快照 + 变更重放
dayudb ./data --csn                                  # 记录 base CSN
dayudb ./data --export-changes chg.bin --since BASE  # 导出之后的变更（可加 --to-csn）
dayudb ./newdata --physical-restore snap.bin
dayudb ./newdata --replay-changes chg.bin --to-csn TARGET
```

- 快照在线导出：**读快照期间读写都继续**，不需要写屏障；大小与数据量同量级。
- 恢复要求目标目录不存在或为空；先写临时目录再原子改名，失败不会留下半个库。
- 文件带格式版本、条目计数与 SHA-256；`--verify-backup` / 恢复都会校验。
- 恢复要求与备份**同一二进制/格式版本**；不支持文件级拷贝、增量、压缩、加密与在线恢复。
- CLI 直连数据目录时若服务端正在运行，会因 Fjall 独占锁失败（预期）；此时用 SQL 命令。
- 变更重放会把变更写回 `!chg/` 并推进 CSN 水位，恢复库可以继续分配更大的 CSN。
- 逻辑备份仍然可用；两者区别：逻辑备份可读、可裁剪，KV 快照恢复快、保留全部元数据。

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
- 日志通过 `--prune-changes --before N` 手工清理；没有自动清理与外部归档。
- 在线物理备份已由 `BACKUP SNAPSHOT TO` / `--physical-backup` 覆盖（KV 级，非文件拷贝）。

## 崩渍与并发门禁

- `cargo test -p dayudb --test crash_suite`：子进程在提交后中止，重开校验（10 轮）。
- `cargo test -p dayudb --test concurrency`：并发插入、唯一约束竞争、序列唯一。
- `./scripts/release-check`：发布前一把梭（fmt/clippy/测试、全量 compat、基准、崩溃套件、openspec）。

## 9. 复现与验证
# ACID 契约

> 本文件回答一个问题：**dayudb 承诺的 ACID 到底覆盖到哪里，从哪里开始不承诺。**
> 兼容性边界见 [`compatibility.md`](compatibility.md)，SQL 面见 [`sql-surface.md`](sql-surface.md)。
> 每条承诺都对应一个可执行用例；用例清单见文末第 9 节。

定位：单机、单进程、单库（`main`）、LSM 存储、快照隔离内核。
**不是** PostgreSQL 的实现替代，也不做分布式事务。"ACID" 在这里指
**单数据目录内、单进程内、崩溃可恢复的事务语义**，不是跨节点可串行化。

## 1. 保证总览

| 属性 | 承诺 | 机制 | 验收 |
| --- | --- | --- | --- |
| **A 原子性** | 语句、事务、DDL、`TRUNCATE` 要么全生效要么全不生效；提交前崩溃不留下半行数据 | 写缓冲（`BufferedTxn`）+ 单次 Fjall 写事务提交；失败语句进 aborted；savepoint 恢复写缓冲 | `crates/dayudb/tests/acid.rs`（`atomic_*`） |
| **C 一致性** | 主键/唯一/外键/`CHECK`/`NOT NULL` 在并发提交后仍然成立 | 约束校验读**最新已提交**数据；唯一约束表级串行化；外键父行共享锁 | `acid.rs`（`consistency_*`）、`concurrency.rs` |
| **I 隔离** | `READ COMMITTED` 与 `REPEATABLE READ`（快照隔离）按 PG 语义工作；脏读不可能；写写冲突返回 `40001` | 事务快照 + 写缓冲 + 行/表锁 + 提交时 before-image 校验 | `acid.rs`（`isolation_*`）、`locks.rs`、`m3*` |
| **D 持久性** | `Durability::Sync` 下提交返回成功即已 fsync；`kill -9` 后已提交事务可读 | Fjall WAL + `persist(SyncAll)` + 组提交闸门（`PersistGate`）；变更日志与数据同事务 | `crash_suite.rs`、`acid.rs`（`durability_*`）、`pitr.rs` |

## 2. 并发控制模型（实际实现）

一次写事务的生命周期：

1. **开始**：`BufferedTxn::new` 取一个 Fjall 读快照；分配进程内事务号并登记到 `LockManager`。
2. **读**：读自己的写缓冲 → 读快照（读己之写）。`READ COMMITTED` 在**每条语句**开始时刷新快照；
   `REPEATABLE READ` 全程固定快照。
3. **写**：写入先进内存 `BTreeMap`，同时对行键加排他锁；`READ COMMITTED` 在拿到锁后
   比较「快照里的 before-image」与「最新值」，变化则 `40001`。
4. **约束校验**：唯一/外键/`CHECK` 在写入时校验。**唯一与外键读最新已提交数据**（见第 3 节）。
5. **提交**：进程内 `COMMIT_LOCK` 串行化「before-image 校验 + 写数据 + 分配 CSN + 写变更日志 +
   Fjall 提交 + persist」。数据可见 ⇔ 变更日志存在。
6. **结束**：释放全部行锁/表锁，唤醒等待者。

锁：

| 锁 | 粒度 | 用途 |
| --- | --- | --- |
| 行锁（排他） | 存储行键 | 写写串行化、`FOR UPDATE` |
| 行锁（共享） | 父行键 | 外键插入/更新时锁定父行（PG `FOR KEY SHARE` 的近似） |
| 表锁（共享/排他） | 表名 | 有唯一约束/无主键行表的写入串行化；`DELETE`/`UPDATE`/`TRUNCATE`/`ALTER` |
| `COMMIT_LOCK` | 全局 | CSN 顺序 == 提交顺序；RR before-image 校验与提交原子 |

死锁：等待图 DFS，检测到环时中止**最年轻**事务并返回 `40P01`；等待超过 5 秒返回 `55P03`。

## 3. 一致性：约束为什么不会在并发下破掉

**关键规则：约束校验读「最新已提交 + 本事务写入」，不读事务快照。**

反例（修复前实测）：`REPEATABLE READ` 下事务 B 的快照看不到事务 A 刚提交的唯一值，
B 基于旧快照通过唯一性检查并提交 → 表里出现两行相同 UNIQUE 值。
外键同理：父行已删除、子行基于旧快照仍认为父行存在 → 悬挂外键。
PostgreSQL 的唯一/外键检查读索引页最新状态（`SnapshotDirty`）而不是事务快照，这里对齐该行为。

| 约束 | 校验读源 | 并发保护 |
| --- | --- | --- |
| 主键 | 行键 `get_latest` | 行键排他锁 + 提交前 before-image 校验 |
| 列级 `UNIQUE` / 唯一索引 | `scan_latest` / `get_latest` | 表级排他锁（拿锁后再校验） |
| 外键（引用父主键） | `get_latest`（父行键） | 父行共享锁 ↔ 父行删除/更新的排他行锁 |
| 外键（引用非主键列） | `scan_latest`（父表） | 父表排他锁 ↔ 父表共享/排他表锁 |
| `CHECK` / 枚举 / 声明类型 | 行内求值 | 行级锁 + 同表写入串行化（有唯一约束时） |
| `RLS` / 权限 | Catalog 快照 | 权限变更走同一事务路径 |

**代价（明确记录）**：有唯一约束的表，写入被表级排他锁串行化——这是既有实现选择，
换取不依赖二级唯一索引的可见性比较。外键引用非主键列时同样退化为父表排他锁。
高并发写热点表请优先使用「主键 + 唯一索引」，避免非主键外键引用。

## 4. 隔离级别

| 级别 | 支持 | 快照 | 写冲突 | 说明 |
| --- | --- | --- | --- | --- |
| `READ COMMITTED`（默认） | ✅ | 每条语句刷新 | 行已变化 → `40001` | PG 会「阻塞后重读再更新」，这里返回可重试错误（见 6.1） |
| `REPEATABLE READ` | ✅ | 事务开始固定 | before-image 变化 → `40001`（`UPDATE` 等待行锁后或 `COMMIT` 时） | 快照隔离 |
| `SERIALIZABLE` | ❌ `0A000` | — | — | 无 SSI，不假装支持 |

异常矩阵（✔ 允许，✘ 不可能）：

| 异常 | READ COMMITTED | REPEATABLE READ |
| --- | --- | --- |
| 脏读 | ✘ 写缓冲未提交不可见 | ✘ |
| 脏写 | ✘ 行锁 + before-image | ✘ |
| 不可重复读（同一行值变化） | ✔ | ✘ 固定快照 |
| 幻读（同一谓词行数变化） | ✔ | ✔（快照隔离允许，PG 的 RR 同样允许） |
| 丢失更新（写写） | ✘ | ✘（`40001`） |
| 写偏斜（读偏斜） | ✔ | ✔（**PG 的 RR 也允许**；只有 `SERIALIZABLE` 才排除） |
| 只读事务看到半提交状态 | ✘ 单次 Fjall 提交 | ✘ |

`SET TRANSACTION ISOLATION LEVEL` 必须在事务第一条语句之前：执行过任何语句后返回 `25001`。
事务外执行返回 `25P01`（`SERIALIZABLE` 例外：先报 `0A000`）。

## 5. 持久性

| 场景 | 承诺 |
| --- | --- |
| `Durability::Sync`（默认）/ `synchronous_commit = on` | `COMMIT` 返回成功前已 `persist(SyncAll)`；`kill -9`、掉电后已提交事务可读 |
| `synchronous_commit = off`（`Durability::Buffered`） | 提交只写 journal 缓冲，**可能丢失最近提交**（与 PG 的 `off` 同义） |
| 提交返回错误 | **可能已生效**（见 6.2），客户端必须按"结果未知"处理 |
| 未提交事务 / 崩溃前 | 不留任何行、索引、`rowid` 计数器、Catalog 变更 |
| 恢复后 | 数据目录立即可读写；LSM 重放后行与索引一致 |

组提交：并发提交共享一次 `persist(SyncAll)`；闸门记录 generation，只有本轮的提交被确认，
新到的提交等下一轮，不会把未落盘的数据报成已持久化。

崩溃注入（测试用）：环境变量 `DAYUDB_CRASH_AFTER_COMMIT=1` 让引擎在 persist 之后
`abort()`，用于验证"提交后崩溃"；`acid.rs` 里的子进程用例验证"提交前崩溃"。

## 6. 已知偏离与边界（不影响 ACID，但影响 PG 兼容）

### 6.1 `READ COMMITTED` 的并发更新可能返回 `40001`

PG：第二个 `UPDATE` 等待行锁，锁释放后**重读最新行**再应用表达式，通常成功。
dayudb：拿到锁后发现行已变化就返回 `40001`，由客户端重试。
安全（不会丢失更新），但**错误率与 PG 不同**；ORM 若把 `40001` 当致命错误会看到偶发失败，
应实现重试。根因是缺少 PG 的 `EvalPlanQual` 重读机制。

### 6.2 提交失败的结果歧义

LSM 下「写入已进 memtable/journal，但 persist 报错」无法回滚。因此 `COMMIT` 返回
`58030`/`40001` 时，事务**可能已经生效**。PG 的 WAL 也有类似窗口，但语义更强。
客户端应把提交错误按"未知"处理（重试前先查业务键）。

### 6.3 aborted 事务的 `COMMIT`

PG 在失败事务里执行 `COMMIT` 返回 `ROLLBACK` 命令标签（无错误）。
dayudb 回滚并返回 `25P02` 错误。事务状态是正确的（一定回滚），但驱动的命令标签不同。

### 6.4 锁等待是固定 5 秒

行锁/表锁等待固定 5 秒后 `55P03`；没有 PG 的 `lock_timeout`/`deadlock_timeout` 语义，
也不支持无限等待。

### 6.5 约束校验的内存与时间

唯一约束校验对「列级 UNIQUE」做**全表扫描**（无二级唯一索引时），单行插入的代价与表行数线性相关。
这是性能边界，不是正确性边界。

## 7. 明确不承诺（"无法实现的兼容"）

| 能力 | 状态 | 原因 / 替代 |
| --- | --- | --- |
| `SERIALIZABLE` / SSI | ❌ `0A000` | 内核是快照隔离，没有谓词锁/SSI。需要可串行化时用 `REPEATABLE READ` + 业务锁（`SELECT ... FOR UPDATE`） |
| `DEFERRABLE` / `INITIALLY DEFERRED` 约束 | ❌ `0A000` | 约束即时校验（见第 3 节）；`NOT VALID` + `VALIDATE CONSTRAINT` 可替代批量迁移 |
| 两阶段提交 / XA / 跨库事务 | ❌ | 单库单进程，没有全局事务管理器；多库=多实例，需要外部协调 |
| 跨进程并发写同一目录 | ❌ `55006` | 目录独占锁；正确做法是多数据目录 |
| 导出快照 / `SET TRANSACTION SNAPSHOT` | ❌ | 快照不可跨会话传递（`pg_dump` 类工具因此不兼容） |
| 时间旅行 / 闪回查询 | ❌ | 只有 CSN 变更重放（`--changes`/`--replay-changes`），不是 MVCC 历史表 |
| 任意时间点恢复（PITR） | ◐ | 只能按变更日志重放到某个 CSN，不能按时间戳截断；无 WAL 归档 |
| 逻辑/物理复制 | ❌ | 单机架构；CDC 导出可对接外部同步（非事务复制） |
| `VACUUM` / 多版本回收语义 | ❌ | LSM 压缩替代；没有 `xmin/xmax` |
| 未提交读 / 脏读 | ❌ | 不提供 `READ UNCOMMITTED`（PG 也不真正提供） |
| 串行化冲突的精确判定 | ❌ | 只检测写写冲突（40001），不检测读-写依赖 |
| `SELECT ... FOR UPDATE` 的谓词锁 | ◐ | 只锁命中行；新行插入不被阻塞（幻读），与快照隔离一致 |

## 8. 本轮修复记录（2026-12）

两个**已上线的真实缺陷**（不是"没实现"，是"做错了"），由本轮 ACID 审计实测发现并修复：

| 编号 | 现象（修复前实测） | 根因 | 修复 |
| --- | --- | --- | --- |
| V1 | `REPEATABLE READ` 下两个事务插入不同主键、相同 `UNIQUE` 值，两个都提交成功 → 违反唯一约束 | 唯一校验读事务快照；RC 靠 `refresh_snapshot()` 掩盖，RR 下刷新是 no-op | 唯一/唯一索引校验改用 `LatestRead`（最新已提交） |
| V2 | 并发「父行 `DELETE`」+「子行 `INSERT`」在 RC 与 RR 下都能产生悬挂外键 | 外键校验读快照，且子行写入不锁父行 | 外键校验改最新读 + 父行共享锁（非主键引用退化为父表排他锁） |
| V3 | RR 的 before-image 校验在 `COMMIT_LOCK` 之外（窄窗口，被存储层乐观冲突兜底） | 校验与提交非原子 | 移入 `COMMIT_LOCK` 临界区 |
| V4 | `ROLLBACK TO SAVEPOINT` 之后事务仍是 aborted，后续语句全部 `25P02` | 未清除 aborted 标记 | 回滚到 savepoint 时清除（对齐 PG） |

回归用例：`consistency_unique_rejects_rr_writer_with_stale_snapshot`、
`consistency_foreign_key_check_sees_latest_committed_parent`、
`consistency_no_dangling_foreign_key_under_race`、`atomic_savepoint_recovers_statement_failure`。

## 9. 验证

```bash
# ACID 套件（21 个用例，含崩溃子进程）
cargo test -p dayudb --test acid

# 全套（内存受限：默认 4 GiB 地址空间 + 4 线程）
./scripts/test-mem
DAYUDB_TEST_MEM_MB=2048 ./scripts/test-mem             # 更紧的上限
DAYUDB_TEST_MEM_MB=0 ./scripts/test-mem                # 关闭上限

# 崩溃恢复
cargo test -p dayudb --test crash_suite
cargo test -p dayudb --test concurrency
cargo test -p dayudb --test persistence
```

用例 ↔ 承诺映射：

| 用例 | 承诺 |
| --- | --- |
| `atomic_failed_statement_leaves_no_partial_rows` | 语句原子性（行级 + 隐式批次） |
| `atomic_savepoint_recovers_statement_failure` | savepoint 恢复、aborted 状态 |
| `atomic_ddl_and_truncate_roll_back` | DDL / `TRUNCATE` 可回滚 |
| `atomic_cross_table_commit_survives_reopen` | 跨表提交原子 + 持久 |
| `atomic_crash_before_commit_loses_whole_transaction` | 提交前崩溃 = 零痕迹 |
| `consistency_unique_rejects_rr_writer_with_stale_snapshot` | RR 下唯一约束用最新读（V1 回归） |
| `consistency_unique_holds_under_race` | 并发唯一插入只剩一行 |
| `consistency_foreign_key_check_sees_latest_committed_parent` | RR 下外键用最新读（V2 回归） |
| `consistency_parent_delete_waits_for_inflight_child_insert` | 父行共享锁 ↔ 排他锁 |
| `consistency_no_dangling_foreign_key_under_race` | 并发插入 × 删除后仍无悬挂外键 |
| `isolation_dirty_read_is_impossible` | 无脏读 |
| `isolation_read_committed_sees_new_commit_and_uses_latest_row` | RC 语句快照 + 无丢失更新 |
| `isolation_repeatable_read_keeps_snapshot` | RR 快照稳定 |
| `isolation_no_lost_update_under_concurrent_increment` | 8×20 次并发 +1，最终精确 160（无丢失更新） |
| `isolation_rr_write_conflict_reports_40001` | 写写冲突 `40001` |
| `isolation_serializable_is_rejected_explicitly` | `SERIALIZABLE` → `0A000` |
| `isolation_level_cannot_change_after_statement` | `25001` |
| `durability_*` | 重开/正常退出后可见性 |
| `crash_suite.rs` | `kill -9` 后已提交事务可读 |

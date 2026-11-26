# Design: m1-sql-core

## Context

见 `proposal.md`。M0 已交付单表 SQL、Fjall 持久化与 revisioned 编码；M1 在其上补类型、约束、索引与隔离级别。
现有两条硬约束决定了设计边界：

1. 存储只暴露 `Engine` / `ReadTransaction` / `WriteTransaction`，SQL 层不能感知 Fjall 类型。
2. Fjall 乐观事务提供事务级快照与 SSI 冲突检测，但没有语句级快照，也没有行锁与保存点。

因此 M1 需要在存储抽象之上引入**事务管理器**与**锁管理器**，而不是把所有语义压给 Fjall。

## Goals / Non-Goals

**Goals:**

- 类型、约束、索引、隔离级别四块能力可独立验证，索引与全表扫描结果严格等价。
- 旧 M0 数据在新版本可读；新增元数据与类型不影响旧记录解码。
- `EXPLAIN` 能证明索引被使用，而不是靠日志猜测。
- RC 与 RR 的差异有可重复的并发测试，冲突错误码稳定。

**Non-Goals:**

- 不做 `SERIALIZABLE`（M3 与代价优化器一起做）。
- 不做外键、join、聚合、子查询、视图、序列。
- 不做代价模型、统计信息、直方图（M3）。
- 不做在线建索引、并发 DDL（M6）。
- 不做组提交与写吞吐优化（M2 评估）。
- 不做时区数据库与本地化排序（M6 之前固定 UTC + 字节序）。

## Decisions

### D1. NUMERIC 使用任意精度 decimal

选用 `bigdecimal`（纯 Rust）。`NUMERIC(p,s)` 存储为未标度整数 + 标度，写入时按 `s` 做 half-up 舍入；
`p` 限制为 `1..=1000`，`s` 限制为 `0..=p`。超出精度返回 `22003`，非法精度返回 `22023`。

- 备选：`rust_decimal`（96 位）。否决：不满足 Oracle/PG 级 `NUMERIC` 的位数范围。
- 备选：自研定点数。否决：M1 的时间应花在索引与隔离上，decimal 运算不是差异化点。
- 索引 key 编码：`(sign, adjusted_exponent, digits)` 三段。负数的指数与数字逐字节取反，
  使字典序等于数值序；`0` 单独编码。具体格式见 `docs/storage-format.md` 的 M1 增量。

### D2. 日期时间使用 `time` crate

`DATE` = 自 1970-01-01 起的天数（i32）；`TIME` = 自 00:00:00 起的微秒（i64）；
`TIMESTAMP` = 自 epoch 起的微秒（i64，允许负数）；`TIMESTAMPTZ` 内部存 UTC 微秒；
`INTERVAL` = `(months: i32, days: i32, micros: i64)` 三元组。支持范围 0001-01-01 至 9999-12-31。

- 备选：`chrono`。否决：`time` 的 `no_std`/纯 Rust 边界更清晰，且我们只需要基础类型。
- M1 会话时区固定 UTC；`SET TIME ZONE` 与 tzdata 留到 M6。`TIMESTAMPTZ` 仍按 UTC 存储与显示。
- `INTERVAL` 与 `TIMESTAMP` 的加减按 `(months, days, micros)` 顺序应用；M1 不对 `INTERVAL` 之间排序，
  需要排序时返回 `0A000`。

### D3. BYTEA 与排序

`BYTEA` 直接存字节串，key 编码沿用 `TEXT` 的 `0x00 → 0x00 0xff` 转义 + `0x00 0x00` 终止符。
显示格式使用 PostgreSQL 的 `\x` 十六进制形式，避免与 TEXT 混淆。

### D4. 转换矩阵集中定义

`dayudb-types`（M1 新建或在 `dayudb-sql::value` 内）维护一张 `(from, to) -> CastKind` 表：

- 隐式：`BIGINT → NUMERIC`、`BIGINT → DOUBLE`、`DATE → TIMESTAMP`、`TIMESTAMP → TIMESTAMPTZ`（按 UTC）。
- 显式：数值 ↔ 文本、时间 ↔ 文本、`BYTEA ↔ TEXT`（仅十六进制格式）。
- 其余转换返回 `42846`；值非法返回 `22P02`。

转换表必须用测试覆盖，禁止在执行器里临时判断类型。

### D5. CHECK 约束存表达式 AST

Catalog 保存 `CHECK` 的表达式树（revisioned 编码，限制为 M1 支持的表达式子集：列引用、字面量、
比较、布尔运算、算术，不含子查询/聚合/函数）。写入与更新时对每行求值：

- 结果 `FALSE` → `23514`；`NULL` → 通过；非布尔 → `42804`。
- 表达式只能引用本表列，跨表引用在建表时返回 `42703`。
- 约束名可选，未命名时生成 `{table}_{column}_check` 或 `{table}_check{n}`。

### D6. 复合主键与唯一约束

主键列顺序即 key 编码顺序；所有主键列隐式 `NOT NULL`。复合唯一约束在 Catalog 中记录列组，
写入时通过索引或全表扫描检查。`UNIQUE` 的 NULL 语义按 SQL 标准：含 NULL 的组合不参与判重。

### D7. 索引 Key 编码

```
/ns/{ns}/db/{db}/ix/{index}/v/{per-column encoded values}/{encoded_pk}
```

- 每列按 D1/D2/D3 的有序编码写入；`DESC` 列对该列编码整体按位取反（`b ^ 0xFF`）。
- `encoded_pk` 附在末尾，保证同值行的条目唯一；唯一索引不额外加标记，靠 key 判重。
- 索引定义（名称、表、列、方向、是否唯一）存 Catalog，`type_tag` 新增一项，version=1。
- 索引条目 value 为空，避免重复存储行数据；查询命中后按 pk 回表。

### D8. 索引维护与构建

- `INSERT`：先做约束检查，再写行，再写所有索引条目（同一事务）。
- `UPDATE`：若索引列或主键变化，删除旧条目、写新条目；否则只更新行。
- `DELETE`：删除行与所有索引条目。
- 唯一索引冲突在写索引前用 `get(index_key)` 检查，冲突返回 `23505`。
- `CREATE INDEX`：单事务内全表扫描建条目；执行期间对表加排他 lock，并发写入等待或 `55P03`。
  M1 允许阻塞写入；在线构建留到 M6。
- `DROP TABLE`：按 Catalog 中的索引列表删除所有索引条目与定义。

### D9. 规则化索引选择

不做代价模型。选择规则按优先级：

1. `WHERE` 中等值条件覆盖索引前导列 → `IndexScan`（可组合多个等值列）。
2. 前导列有范围条件（`<`/`<=`/`>`/`>=`/`BETWEEN`）→ `IndexScan` + 范围。
3. `ORDER BY` 与索引列顺序/方向完全匹配 → 用索引满足排序。
4. 否则 `SeqScan`。

多个候选索引时按「等值列数 > 范围列数 > 索引列数」排序，取第一个；不做代价比较。
`EXPLAIN` 输出选择的索引与残留过滤条件；`EXPLAIN ANALYZE` 不在 M1。

### D10. READ COMMITTED：语句级快照 + 行锁 + 写缓冲

RC 事务不长期持有 Fjall 写事务，而是：

- 每条语句开始时取一个 `read_tx` 快照（Fjall `read_tx()`，owned）。
- 事务内写入进入本地 `BTreeMap` 写缓冲；读取时先看缓冲，再读语句快照。
- 写入前通过锁管理器获取行级排他锁；`SELECT ... FOR UPDATE/FOR SHARE` 获取对应锁。
- `COMMIT` 时开一个 Fjall 写事务，按键应用写缓冲并提交；提交失败映射 `40001`。
- 锁从首次写入/显式加锁持有到事务结束，防止丢失更新。

备选：每语句直接开 Fjall 写事务并提交——破坏多语句原子性，否决。
备选：长期持有 Fjall 写事务——快照固定在 BEGIN，等价于 RR，无法满足 RC，否决。

RC 的已知限制：等待行锁后**不重新求值** `UPDATE` 表达式（PostgreSQL 会），
冲突时可能返回 `40001` 要求重试；M2 再实现 re-check。

### D11. REPEATABLE READ：复用 Fjall 乐观事务

RR 直接使用 Fjall `OptimisticTxDatabase::write_tx()`：事务开始即固定快照，读己之写由内部 memtable 提供，
提交时冲突返回 `Conflict` → `40001`。行锁仍用于 `FOR UPDATE/FOR SHARE` 与跨事务等待，
但不依赖它做冲突检测。

`SERIALIZABLE` 在 M1 返回 `0A000`；M3 在 Fjall SSI 基础上补齐读集校验后再开放。

### D12. 保存点

- RC：`SAVEPOINT` 记录写缓冲的不可变快照（`BTreeMap` clone 或持久化结构共享）；`ROLLBACK TO` 恢复快照。
- RR：Fjall 无 savepoint，使用 undo log：每次首次修改某 key 前记录 before-image；
  `ROLLBACK TO` 逆序写回 before-image（含删除的 key），并丢弃对应 undo 记录。
- 锁不随保存点释放（与 PostgreSQL 一致）。
- 保存点名称重复时覆盖旧保存点（PG 行为），并记录错误码 `3B001` 仅用于不存在的保存点。

### D13. 锁管理器与死锁检测

- 锁粒度：`(table_id, encoded_pk)`；模式：Shared / Exclusive。
- 兼容矩阵：S-S 兼容，S-X、X-X 冲突。
- 等待队列 + 条件变量；`lock_timeout` 默认 5s（可配置），超时 `55P03`。
- 等待图：txn → 持有者；插入等待边后做 DFS，发现环则中止**最年轻**的事务并返回 `40P01`。
- 事务结束释放全部锁；会话断开时由 Drop 兜底释放。
- 锁管理器是进程内组件，嵌入式与服务端共用；M1 不做跨进程锁。

### D14. 组提交与写放大

M1 不实现组提交。索引维护会放大写入，先保证正确性；M2 用 `pgbench` 量化后再决定批次与 fsync 策略。

### D15. 向后兼容

- Catalog 新增 `type_tag` 与 version；M0 的 `type_tag` 解码分支保留。
- 行 value 新增类型标记，旧行解码路径不变。
- M1 二进制可读 M0 数据；M0 二进制读 M1 数据不在承诺范围内（文档明确）。
- 索引缺失时不允许退化：如果索引元数据存在但条目不全，启动时 MUST 报 `XX000` 而不是静默返回错误结果；
  修复手段是导出数据后重建（M1 不提供 `REINDEX`）。

## Risks / Trade-offs

- [两条事务路径（RC/RR）增加复杂度] → 抽出 `TransactionState` trait，SQL 执行器只依赖 `ReadView`/`WriteBuffer`；
  两套路径跑同一组隔离测试。
- [NUMERIC 有序编码易错] → 用 `proptest` 对随机 decimal 验证「编码字节序 == bigdecimal 数值序」。
- [索引维护放大写入] → M1 接受；基准记录在 `docs/benchmarks.md`，M2 优化。
- [CREATE INDEX 阻塞写入] → M1 明确为离线构建，文档标注；M6 实现在线 DDL。
- [RC 不重新求值] → 文档标注为限制，冲突返回 `40001`；M2 补 re-check 与测试。
- [死锁检测误判/漏判] → 等待图实现配确定性并发测试与超时兜底。
- [时区仅 UTC] → `SET TIME ZONE` 返回 `0A000`，M6 引入 tzdata。

## Migration Plan

M0 → M1 无需人工迁移：Catalog 版本追加、行编码向后兼容。启动时若检测到旧版本元数据，
按当前 version 解码并保持只读兼容；写回时使用新 version。回滚到 M0 不承诺（新类型数据不可读）。

## Open Questions

- `NUMERIC` 的最大精度是否放宽到 1000（当前设计）还是先 38，待性能测试。
- `lock_timeout` 的默认值与配置入口（会话参数 vs 引擎配置），M1 先固定 5s + `SET lock_timeout`。
- 索引是否支持 covering index（仅索引扫描），M2 评估。

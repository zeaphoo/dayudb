# Design: bootstrap-dayudb

## Context

见 `proposal.md`。当前仓库只有 `PLAN.md` 与 OpenSpec 脚手架，没有任何 Rust 代码。
M0 要在不引入网络、优化器、join 的前提下，把「嵌入式打开 → 执行 SQL → 提交 → 崩溃恢复」这条链路跑通，
并固定磁盘格式与 crate 边界，供 M1–M7 在其上扩展。

三条现场约束直接影响设计：

1. 存储只允许 Fjall，且必须精确 pin 版本；不能依赖其内部 API。
2. 核心保持同步，避免为未来 pgwire 预埋 async 泄漏。
3. 磁盘格式从第一天版本化，M0 的测试就要覆盖「旧版本数据可读」。

## Goals / Non-Goals

**Goals:**

- 一个 `dayudb` 二进制 + 一套嵌入式库 API，共用同一 Session/执行路径。
- 最小 SQL 闭环（DDL、INSERT、SELECT/WHERE/ORDER/LIMIT、UPDATE、DELETE、显式事务）。
- 已提交数据在 `kill -9` 后可恢复；目录独占锁可用；编码可演进。
- 依赖方向由脚本校验，`cargo test` 覆盖编码、事务、恢复与 SQL 错误码。

**Non-Goals:**

- 不做 pgwire、优化器、统计信息、join/聚合/子查询、二级索引（M1+）。
- 不做 REPEATABLE READ / SERIALIZABLE 语义（M0 只有自动提交与显式事务，隔离由单写者保证）。
- 不做多进程共享、复制、分布式。
- 不做性能调优与基准门禁（M1 起建立基线）。

## Decisions

### D1. 存储后端：Fjall `OptimisticTxDatabase`

使用 Fjall 的乐观事务：`write_tx()` 返回**自持有**（owned）的 `WriteTransaction`，可以跨语句
保存在 `Session` 中；事务内读己之写、提交原子，提交冲突映射为 SQLSTATE `40001`。

- 备选：`SingleWriterTxDatabase`。它写串行、无冲突，但 `write_tx()` 返回的
  `WriteTransaction<'_>` 借用了内部写锁 guard，无法跨 `Session` 调用保存；绕开只能做客户端写缓冲，
  会得到更弱的事务语义。否决。
- 备选：直接用 `Database` + 自研事务层。否决理由：需要自己做版本化 key 与冲突管理，M0 不需要。
- 代价：并发提交可能冲突，上层必须处理 `40001`；M1 评估组提交与重试策略。

### D2. Key 布局：统一前缀 + 有序编码

```
/ns/{ns}/db/{db}/!cat/tb/{table}                     表定义
/ns/{ns}/db/{db}/!cat/col/{table}/{col}              列定义
/ns/{ns}/db/{db}/tb/{table}/id/{encoded_pk}          行
/ns/{ns}/db/{db}/!seq/{name}                         序列（M1）
/ns/{ns}/db/{db}/!chg/{csn}                          变更日志（M6）
```

M0 固定 `ns = "main"`、`db = "main"`，但 key 中保留层级，避免 M1 加库/模式时重写布局。

有序编码规则：

- 有符号整数：`(v as u64) ^ (1 << 63)` 后大端，保证负数在前、正数在后且字典序等于数值序。
- 浮点：IEEE-754 位模式；负数按位取反，正数置符号位，得到全序。
- 文本：原始 UTF-8 字节；排序即字节序（M0 不支持 collation）。
- NULL：单独的类型标记 + 空 payload，编码上排在所有非 NULL 值之前。
- 复合主键：逐列编码后拼接，每段带长度前缀，保证可逆且不产生歧义。

### D3. Value 编码：revisioned

```
magic "DY" (2B) | type_tag (1B) | version (u16 BE) | payload
```

- 行、Catalog 元数据、类型值各用独立 `type_tag`；version 独立演进。
- 解码先校验 magic 与长度，再按 `(type_tag, version)` 分派；未知组合返回 `Corruption` 错误。
- 只做向后兼容（新读旧），不做向前兼容（旧读新）；向前兼容失败必须显式报错。
- payload 内字段带长度前缀，禁止依赖 Rust 结构体布局或 `serde` 默认格式。

### D4. SQL 前端：手写 lexer + 递归下降

- Lexer 产出带位置（字节偏移）的 token，便于 `42601` 错误定位。
- Parser 直接构造 AST，不做语法树到 CST 的双层结构；M0 语句少，手写更可控。
- 标识符折叠：未加引号转小写，双引号保留。
- 语义分析阶段完成：表/列解析、类型检查、约束检查、权限占位。
- 计划与执行：`SeqScan → Filter → Project → Sort → Limit`，`ORDER BY` 在内存排序（M0 允许；
  M5 再引入 `work_mem` 与外部排序）。
- 不引入解析器生成器：M0 的语法量不值得承担 build 依赖与错误定位成本。

### D5. 类型系统（M0 子集）

`BIGINT`、`DOUBLE PRECISION`、`TEXT`、`BOOLEAN` + NULL。内部统一为 `Value` 枚举，
比较与布尔运算实现 SQL 三值逻辑；类型转换只允许文档化的拓宽转换（如 `BIGINT → DOUBLE`），
其余返回 `42804`。`NUMERIC`、日期时间、`JSONB` 等按 PLAN 在 M1+ 引入。

### D6. Catalog 自举

表与列元数据以 revisioned 记录存于 `!cat/` 前缀下，与用户数据同一事务提交。
启动时不缓存全量 Catalog：每次 DDL 读当前定义，执行器按需读取并做进程内缓存（M1 再加失效机制）。
收益：DDL 与 DML 原子一致，备份/恢复天然包含元数据；代价：M0 的 Catalog 查询有额外 KV 读，可接受。

### D7. 错误模型

`dayudb-core` 定义 `Error` 枚举（`Sql { sqlstate, message, position }`、`Io`、`Corruption`、
`LockConflict`、`Unsupported`），库 crate 用 `thiserror`，CLI 负责渲染。
SQLSTATE 在抛出处就固定，禁止在 CLI 层重新推断。内部不丢原始 IO 错误（`source()` 保留）。

### D8. 崩溃测试与持久化模式

- 单测与集成测试默认 `synchronous_commit = on`，提交后调用 `persist(PersistMode::SyncAll)`。
- 崩溃测试用子进程：父进程启动 `dayudb` 子进程写入 N 行并逐条输出「已提交」，父进程 `kill -9`，
  再重新打开校验行数。测试标记为 `#[ignore]` 之外的可重复用例，CI 单独跑。
- 恢复不依赖我们自己的 WAL：Fjall journal 负责物理恢复；我们只验证对外语义。
- 目录锁由 Fjall 的 lockfile 提供；我们只负责把错误映射成 `LockConflict`。

### D9. Crate 边界与依赖方向

```
dayudb-cli → dayudb（嵌入式 API / 会话装配）→ dayudb-sql → dayudb-catalog → dayudb-storage ← dayudb-storage-fjall
                                                      ↘ dayudb-encoding ↗
```

- `dayudb` 是嵌入式门面 crate：只做 `Database`/`Session`/`Transaction` 装配，不实现 SQL 语义。
- `dayudb-storage` 只定义 trait 与内存实现，不依赖 fjall。
- `dayudb-storage-fjall` 依赖 `dayudb-storage` + fjall，向上只暴露 trait 实现。
- `dayudb-sql` 不依赖 fjall；`dayudb-cli` 负责装配。
- 用 `scripts/check-deps` 解析 `cargo metadata` 校验允许边，纳入 `cargo test`/CI。

### D10. 事务与自动提交

- 会话持有可选的显式事务对象；没有显式事务时，每条语句创建并提交一个 Fjall 写事务。
- 显式事务在 `BEGIN` 时创建 Fjall 写事务，`COMMIT`/`ROLLBACK` 结束；drop 时回滚。
- 读路径用 `read_tx()` 快照；写事务内的读己之写由 Fjall 保证；提交冲突返回 `40001`。
- 语句失败：自动提交模式下整条语句回滚；显式事务内标记为 aborted，除 `ROLLBACK` 外拒绝后续语句
  （与 PG 行为一致，M0 先返回 `25P02`）。

### D11. CLI 与输出

- `dayudb <path> -c "<SQL>"`：执行单条 SQL，成功退出 0，失败退出 1。
- REPL 用 `rustyline`；支持 `\q`、`\?`；语句错误后继续。
- 交互模式输出对齐表格 + `(N rows)`；非交互模式输出 TSV，NULL 用 `\N`（与 PG COPY 文本格式一致）。
- 参数解析用 `clap`，未知参数直接失败，不触碰数据目录。

## Risks / Trade-offs

- [乐观事务冲突导致重试] → 冲突返回 `40001` 由调用方重试；M1 评估组提交与自动重试上限。
- [`kill -9` 测试在 CI 上偶发] → 固定提交确认协议（子进程打印已提交计数）、重试 3 次、单独 job。
- [手写 parser 后续膨胀] → AST 与 lexer 保持独立；M4 前若语法量过大，再评估 `sqlparser-rs` 只替换前端。
- [磁盘格式早期不稳定] → revisioned 头 + 编码 round-trip/旧版本样本测试；M0 起禁止破坏性修改。
- [Catalog 每次读 KV 变慢] → M0 接受；M1 引入按表缓存与 DDL 版本号失效。
- [Fjall 版本升级破坏 API] → 精确 pin、适配器隔离、升级必须过完整回归与崩溃测试。

## Migration Plan

全新项目，无历史数据迁移。磁盘格式从 M0 起版本化：
新增版本时保留旧解码分支与样本文件；废弃版本至少保留一个大版本。
回滚策略：M0 不承诺跨版本降级，降级需从备份恢复；上线前删数据目录即可重置。

## Open Questions

- REPEATABLE READ 的会话级快照与 `max_txn_age` 默认值，留到 M1 定。
- 组提交的具体批次与唤醒策略，M1 用 benchmark 决定。
- `NUMERIC` 的十进制库选型（`bigdecimal` / `rust_decimal` / 自研定点），M1 定。

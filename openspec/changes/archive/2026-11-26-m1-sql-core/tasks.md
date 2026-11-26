# Tasks

## 1. 依赖与类型骨架

- [x] 1.1 在 workspace 增加 `bigdecimal = "0.4"`、`time = { version = "0.3", features = ["macros", "parsing", "formatting"] }`，仅 `dayudb-sql`（或新建 `dayudb-types`）使用；验证：`cargo tree -p dayudb-sql` 中不出现 C 依赖，`cargo check` 通过
- [x] 1.2 扩展 `Value` 枚举与 `ColumnType`：Numeric、Date、Time、Timestamp、TimestampTz、Interval、Bytea；验证：`cargo check` 通过，新增变体在所有 `match` 中显式处理，无 `_ =>` 兜底
- [x] 1.3 Catalog/行编码版本迁移：旧 `type_tag` 解码分支保留，新增类型标记与 version；验证：用 M0 样本数据打开后可读，单测断言未知版本返回 `XX000`

## 2. 类型系统

- [x] 2.1 `NUMERIC(p,s)` 解析、格式化、half-up 舍入、精度/标度校验；验证：单测覆盖 `1234.567 → NUMERIC(6,2)=1234.57`、超范围 `22003`、非法精度 `22023`
- [x] 2.2 NUMERIC 有序 key 编码（符号、调整指数、有效数字；负数取反）；验证：proptest 随机 decimal 验证「字节序 == 数值序」，含 `0`、负数、不同标度
- [x] 2.3 日期时间类型与运算：DATE/TIME/TIMESTAMP/TIMESTAMPTZ 的解析、格式化、比较、微秒精度；验证：单测覆盖闰年、边界 0001-01-01/9999-12-31、负时间戳
- [x] 2.4 日期时间有序 key 编码（天数/微秒符号位翻转）；验证：proptest 与 `time` 的比较结果一致
- [x] 2.5 INTERVAL 三元组存储、`TIMESTAMP ± INTERVAL`、格式化；验证：单测覆盖月/日/微秒跨月加法与负 interval；`ORDER BY interval` 返回 `0A000`
- [x] 2.6 BYTEA 字面量 `\x...`、显示、字典序与 key 编码；验证：单测覆盖空字节、`0x00`、`0xff`、往返不失真
- [x] 2.7 `CAST(expr AS type)` 与转换矩阵：隐式/显式/禁止三类；验证：表驱动测试覆盖全部类型对，错误码 `42846`/`22P02`
- [x] 2.8 CLI 输出新类型：decimal 保留标度、timestamp 微秒、bytea `\x`；验证：CLI 集成测试断言输出格式，NULL 仍为 `\N`

## 3. 约束

- [x] 3.1 Catalog 约束模型：命名约束、`CHECK` 表达式树、复合 `UNIQUE` 列组；验证：round-trip 编码测试，未知/损坏表达式返回 `XX000`
- [x] 3.2 Parser 支持命名约束与复合约束：`CONSTRAINT name CHECK (...)`、`UNIQUE (a, b)`、`PRIMARY KEY (a, b)`；验证：AST 测试与错误位置
- [x] 3.3 `CHECK` 在 INSERT/UPDATE 逐行求值：FALSE → `23514`，NULL → 通过，非布尔 → `42804`；验证：单测覆盖三种结果与多行原子性
- [x] 3.4 复合主键/唯一：key 编码顺序、主键非空、唯一含 NULL 不判重；验证：单测覆盖 `(1,NULL)` 重复插入成功、主键 NULL 返回 `23502`
- [x] 3.5 约束错误映射与消息：约束名出现在错误中；验证：断言 `23505`/`23514`/`23502` 的 message 包含约束名或列名

## 4. 索引定义与构建

- [x] 4.1 Catalog 索引元数据：名称、表、列与方向、是否唯一；验证：编码 round-trip、重复名 `42P07`
- [x] 4.2 索引 key 编码：复合列、`DESC` 取反、pk 后缀、前缀上界；验证：单测与 proptest 覆盖 `(a ASC, b DESC)` 排序、不同表不串前缀
- [x] 4.3 `CREATE [UNIQUE] INDEX [IF NOT EXISTS]` / `DROP INDEX [IF EXISTS]` 解析与执行；验证：成功/重复/不存在表列/不存在索引的错误码测试
- [x] 4.4 索引构建：单事务扫描全表写条目，构建期间对表加锁；验证：100 行建索引后全部可查；并发插入等待或 `55P03`
- [x] 4.5 `DROP TABLE` 级联删除索引定义与条目；验证：重建同名索引不冲突，旧索引前缀扫描为空

## 5. 索引维护与选择

- [x] 5.1 INSERT 写行后写全部索引；UPDATE 按列变化增删条目；DELETE 删条目；验证：每种操作后按索引列查询命中正确行，回滚无残留
- [x] 5.2 唯一索引判重：写索引前 `get` 检查，冲突 `23505`；NULL 不判重；验证：单值/复合唯一、并发插入、回滚后释放
- [x] 5.3 规则化索引选择：前导等值 > 范围 > 排序列匹配 > 全表；验证：表驱动测试每种规则与回退
- [x] 5.4 索引扫描执行器：范围迭代 + pk 回表 + 残留过滤；验证：结果与 `SeqScan` 行集合完全一致
- [x] 5.5 索引/全表等价性测试：同一批随机查询在强制索引与强制全表下对拍；验证：至少 100 组随机数据与查询，零差异
- [x] 5.6 索引持久化与一致性检查：重启后索引可用；启动扫描索引元数据发现缺失条目时报 `XX000`；验证：集成测试覆盖重启、手工破坏索引前缀

## 6. 事务、隔离与锁

- [x] 6.1 抽象 `TransactionState`：RC 与 RR 共用读取/写入接口，执行器不感知实现；验证：两种实现跑同一组单测
- [x] 6.2 READ COMMITTED 实现：每语句快照 + 写缓冲 + 读己之写 + 提交合并；验证：语句级可见性、回滚、并发更新不丢数据
- [x] 6.3 REPEATABLE READ 实现：Fjall 乐观事务 + 提交冲突映射 `40001`；验证：可重复读、写写冲突
- [x] 6.4 隔离级别语法：`BEGIN [ISOLATION LEVEL ...]`、`SET TRANSACTION ISOLATION LEVEL`、默认 RC、`SERIALIZABLE → 0A000`；验证：解析与执行测试，事务内修改返回 `25001`
- [x] 6.5 保存点：`SAVEPOINT`/`ROLLBACK TO`/`RELEASE`，RC 用缓冲快照、RR 用 undo log；验证：回滚后行与索引均恢复，锁不释放，未知保存点 `3B001`
- [x] 6.6 锁管理器：`(table, pk)` 共享/排他锁、等待队列、`lock_timeout` 默认 5s → `55P03`；验证：并发测试覆盖 S-S 兼容、S-X 阻塞、超时
- [x] 6.7 死锁检测：等待图 DFS，发现环中止最年轻事务并返回 `40P01`；验证：确定性双事务死锁测试，另一事务成功提交
- [x] 6.8 `SELECT ... FOR UPDATE / FOR SHARE` 解析与加锁；验证：FOR UPDATE 阻塞并发 UPDATE，FOR SHARE 可并发
- [x] 6.9 aborted 事务：失败后除 ROLLBACK/ROLLBACK TO 外返回 `25P02`；COMMIT aborted 等价回滚；验证：单测覆盖
- [x] 6.10 并发压力测试：随机 RC/RR 事务调度，断言无脏读、RR 无不可重复读、无丢失更新；验证：固定种子 200 轮通过

## 7. EXPLAIN

- [x] 7.1 Parser/AST 支持 `EXPLAIN <statement>`；验证：AST 测试与不支持语句的 `0A000`
- [x] 7.2 计划输出：`SeqScan`/`IndexScan`/`Filter`/`Project`/`Sort`/`Limit`/`Insert`/`Update`/`Delete`；验证：每类语句的快照测试
- [x] 7.3 EXPLAIN 不执行、不修改数据；验证：`EXPLAIN INSERT` 后行数不变，事务未开启副作用

## 8. 测试、文档与兼容

- [x] 8.1 sqllogictest 新用例：类型、CHECK、复合约束、索引命中、EXPLAIN、隔离级别；验证：`cargo test --workspace` 全部通过
- [x] 8.2 多后端矩阵：同一批 SQL 金标在 `memory` 与 `fjall` 上执行；验证：CI 矩阵全绿，失败时输出后端名
- [x] 8.3 M0 数据兼容测试：用 M0 代码生成样本数据提交进仓库，M1 打开并查询；验证：样本文件与测试一起提交，读取结果与 M0 期望一致
- [x] 8.4 更新 `docs/storage-format.md`（新类型编码、索引 key、版本策略）、`docs/architecture.md`（事务管理器/锁管理器）、`README.md`（M1 能力）；验证：文档与实现一致，代码评审抽查
- [x] 8.5 扩展 `scripts/ci`：增加 M0 兼容测试与索引等价性测试；验证：`scripts/ci` 全绿
- [x] 8.6 `openspec validate m1-sql-core --strict`；验证：零错误零警告

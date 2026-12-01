# Tasks

> 本 change 只做规划：每个工作项实施时单独建立 change（携带 spec delta），完成后勾选并
> 注明 change 名。字段含义——**依赖**：前置项；**范围**：做什么、不做什么；**错误码**：必须
> 返回的 SQLSTATE；**测试**：必须新增的用例（`crates/dayudb/tests/`、`crates/dayudb-server/tests/`
> 或 `tests/compat/`）；**文档**：同 commit 必须更新；**spec**：delta 落点；**DoD**：可验收条件。
> 阶段 2/3 只列目标与阈值，`[待细化]` 项在进入阶段 2 前补成同等粒度。

## 0. 规划基线

- [x] 0.1 归档 2026-11 的全部 23 个在途 change，spec delta 合并进 `openspec/specs/`
- [x] 0.2 修正归档后新 spec 的 Purpose（30 个 spec 全部 `--strict` 通过）
- [x] 0.3 旧计划归档到 `docs/archive/PLAN-2026-11.md`，`PLAN.md` 改为指针
- [x] 0.4 本路线图（proposal/design/tasks），含目标分解与可行性评估（design §10）

## 1. 阶段 1：可信语义（支柱 A）

- [x] 1.1 `SET` 白名单（`set-whitelist` → `2026-12-02-set-whitelist`，已归档）
  - 依赖：无
  - 范围：参数分三类——**实现**：`synchronous_commit` 接提交路径（`on`/`local` ↔ sync，
    `off` ↔ buffered），`statement_timeout` 在行批次检查点生效；**只接受**：`application_name`、
    `client_encoding`（仅 `UTF8`）、`DateStyle`（仅 `ISO`）、`TimeZone`（仅 `UTC`）、
    `extra_float_digits`；**其余**：`0A000`。`SET LOCAL` 事务内生效、回滚恢复；
    `RESET`/`RESET ALL` 回默认值。`SHOW` 只回显白名单内参数。
  - 错误码：未知参数 `42704`、非法值 `22023`、不支持 `0A000`、只读参数 `55P02`、超时 `57014`
  - 测试：`SET`/`SHOW`/`RESET`/`RESET ALL`/`SET LOCAL` 回滚；未知参数必须报错；
    `synchronous_commit=off` 时单会话 `persist_calls()` 不增长；`statement_timeout=1ms`
    对长扫描返回 `57014`；Extended 协议隐式事务内作用域
  - 文档：`docs/compatibility.md`（配置参数表）、`docs/sql-surface.md`
  - spec：`pgwire-protocol`、`sql-core`
  - DoD：`SET` 不再存在“成功但无效果”；参数表逐行标注实现状态

- [x] 1.2 schema 限定符（`schema-qualifier` → `2026-12-02-schema-qualifier`，已归档）
  - 依赖：1.1（`search_path` 的语义边界）
  - 范围：`main` 与 `public` 等价；其他前缀一律 `3F000`；`CREATE`/`DROP`/`ALTER`/`SELECT`/
    `INSERT`/`UPDATE`/`DELETE` 读写一致；`pg_catalog`/`information_schema` 限定名只读可查；
    多级限定 `a.b.c` 报 `42601`。解析入口当前在 `parser.rs` 用 `rsplit('.')` 丢弃前缀，
    必须改为“校验前缀 + 保留对象名”。
  - 错误码：`3F000`（无效 schema）、`42P01`（有效 schema 内对象不存在）
  - 测试：`public.t` 与 `main.t` 命中同一对象；`other.t` 报 `3F000`；
    `SELECT * FROM pg_catalog.pg_class` 可用；`CREATE TABLE other.t` 报错
  - 文档：`docs/compatibility.md`、`docs/sql-surface.md`
  - spec：`sql-core`、`catalog-compat`
  - DoD：不再出现“限定符被忽略、静默读 `main` 下同名表”

- [x] 1.3 类型语义执行约束（Option A；`CHAR(n)` 不补齐、比较按 TEXT，文档标注偏离）
      （`type-enforcement` → `2026-12-02-type-enforcement`，已归档）
  - 依赖：无（`declared_type`/`type_modifier` 已入库）
  - 范围：`VARCHAR(n)` 写入超长 `22001`，显式 `CAST(... AS VARCHAR(n))` 按 PG 截断；
    `CHAR(n)` 写入补齐、比较忽略尾随空格、输出保留补齐；`NUMERIC(p,s)` 按 PG 舍入/溢出；
    `SMALLINT`/`INTEGER` 范围检查 `22003`；布尔/日期时间沿用现有严格解析。
    **兼容策略**：旧数据读取不报错，只在写入/转换/比较时校验；提供改动说明。
  - 错误码：`22001`（字符串超长）、`22003`（数值越界）、`22P02`（非法文本表示）
  - 测试：边界值（n、n+1、`-32768`/`32767`/`32768`）、`INSERT`/`UPDATE`/`RETURNING`/
    二进制参数/`CAST`；原有断言“不截断”的用例同步改写
  - 文档：`docs/type-mapping.md`（现状段落改为“已执行”）、`docs/compatibility.md`、
    `docs/sql-surface.md`、变更说明（迁移影响）
  - spec：`sql-core`、`catalog-compat`
  - DoD：声明了长度/精度的列不再接受越界值；文档与测试口径一致

- [x] 1.4 `RowDescription` 使用声明类型 OID（`row-description-oids` → `2026-12-02-row-description-oids`，已归档）
  - 依赖：1.3（同一条声明类型/typmod 链路）
  - 范围：`RowDescription`/`ParameterDescription` 按 `declared_type` + `type_modifier` 上报
    OID 与 typmod（`int4` 报 `23`、`varchar(5)` 报 `1043`/typmod、`numeric(10,2)` 报 `1700`）；
    `Describe`（statement/portal）与 `Execute` 一致；`format_type`、`pg_attribute`、
    `information_schema.columns` 三处投影一致。
  - 错误码：`XX000`（内部不一致，仅测试断言）
  - 测试：`crates/dayudb-server/tests/protocol.rs` 断言 OID/typmod；`describe` 测试；
    psql `\d`、asyncpg prepared statement 参数类型
  - 文档：`docs/type-mapping.md`、`docs/compatibility.md`
  - spec：`pgwire-protocol`、`catalog-compat`
  - DoD：驱动按声明类型构造参数/读取结果不再需要猜测

- [x] 1.5 协议错误补 `DETAIL`/`HINT`/`POSITION`（`error-fields` → `2026-12-02-error-fields`，已归档）
  - 依赖：无
  - 范围：`Error::Sql` 增加 `detail`/`hint`；`POSITION` 接到词法/语法错误位置；
    为高频错误（类型不匹配、未知列、约束冲突、权限拒绝、不支持）补齐 `DETAIL`/`HINT`；
    `ErrorResponse` 字段顺序与 PG 一致。
  - 错误码：不改变既有 SQLSTATE，只补字段
  - 测试：`protocol.rs` 解析 `ErrorResponse` 断言 `S`/`C`/`M`/`D`/`H`/`P`；
    语法错误 `P` 为 1-based 字符位置
  - 文档：`docs/compatibility.md`（错误字段支持表）
  - spec：`pgwire-protocol`
  - DoD：主要错误不再只有 message

- [x] 1.6 「静默无操作」回归矩阵（`silent-noop-matrix` → `2026-12-02-silent-noop-matrix`，已归档）
  - 依赖：1.1–1.5
  - 范围：把“接受了但没效果”的入口列成矩阵：`SET` 参数、DDL 选项（`IF NOT EXISTS`、
    `CASCADE`、索引方法、`NULLS FIRST/LAST` 等）、schema 限定符、协议参数、`ALTER` 子句；
    每行标注“实现 / 报错”，并配一个测试。CI 增加静态检查：新增 `settings.insert`、
    丢弃前缀、忽略选项的代码必须带 `// implemented` 或返回错误。
  - 错误码：按行确定，禁止新增静默分支
  - 测试：矩阵逐行参数化测试（`crates/dayudb/tests/silent_noop.rs`）
  - 文档：`docs/compatibility.md`（矩阵表）
  - spec：`sql-core`、`pgwire-protocol`
  - DoD：矩阵 100% 行有测试且非“接受但无效”

- [x] 1.7 冻结项报错矩阵（`quality-gates` → `2026-12-02-quality-gates`，已归档）
  - 依赖：1.6
  - 范围：冻结清单逐项验证“必须报错而非近似”：窗口函数、`ARRAY` 列与运算符、递归 CTE、
    `SERIALIZABLE`、`COPY`、`pg_dump` 依赖的系统函数；错误码统一 `0A000`（语法不存在用
    `42601`，函数不存在用 `42883`），并在文档标注冻结理由。
  - 测试：每项一条 `0A000`/`42601`/`42883` 断言，防止未来误实现成半成品
  - 文档：`docs/compatibility.md`（冻结清单 + 错误码）
  - spec：`sql-core`
  - DoD：冻结清单与测试一一对应

- [x] 1.8 文档同步门禁（`quality-gates` → `scripts/check-docs`，已接入 CI）
  - 依赖：无（随每项执行）
  - 范围：SQL 面/类型/协议行为变更必须同 commit 更新 `docs/sql-surface.md`、
    `docs/type-mapping.md`、`docs/compatibility.md`；`scripts/ci` 增加检查：三项涉及行为
    变更的 change 若未 touch 三份文档则失败（按 `tasks.md` 标注判定）。
  - DoD：阶段 1 结束时三份文档与实测逐行一致

- [x] 1.9 性能护栏（`quality-gates` → `scripts/check-perf`）
  - 依赖：无
  - 范围：每项合入前后跑 `scripts/bench --check`；point/insert/scan 退化 >10% 阻断合入，
    基线更新必须在 change 内解释原因；类型检查（1.3）需给出开销测量。
  - DoD：阶段 1 期间无未解释的性能回退

- [x] 1.10 嵌入式回归（`quality-gates` → `tests/embedded_api.rs`）
  - 依赖：无
  - 范围：`dayudb` 门面与 `embedded-api` spec 的用例在每项后保持通过；服务端专用改动
    不得进入 `dayudb-sql` 公共 API；`Database::connect` 不依赖服务端状态。
  - DoD：`cargo test -p dayudb` 与嵌入式示例持续绿

## 2. 阶段 1：ORM/迁移可落地（支柱 B）

> 无主键表（上游回归最后的结构性阻塞）已单独出设计提案：
> `openspec/changes/2026-12-02-rowid-tables/`（隐藏 rowid 方案）。

- [x] 2.1 `SERIAL`/`BIGSERIAL`/`SMALLSERIAL` 与 `IDENTITY`（`serial-identity` → `2026-12-02-serial-identity`，已归档）
  - 依赖：1.3（int2/int4 范围检查）
  - 范围：`SERIAL`→int4 + 序列 + `nextval` 默认值 + `NOT NULL`；`BIGSERIAL`→int8；
    `SMALLSERIAL`→int2；`GENERATED {ALWAYS | BY DEFAULT} AS IDENTITY` 复用
    `views-and-sequences` 的序列实现；`GENERATED ALWAYS` 下显式插入报 `428C9`，
    `OVERRIDING SYSTEM VALUE` 放行；`DROP TABLE` 级联删除自有序列；
    `information_schema.columns.is_identity`、`pg_get_serial_sequence` 可查。
  - 错误码：`428C9`（identity 列显式赋值）、`23505`（序列值冲突）、`42704`（序列不存在）
  - 测试：并发插入唯一、回滚不回退序列、显式插入两种模式、级联删除、ORM 建表 DDL
  - 文档：`docs/sql-surface.md`、`docs/type-mapping.md`、`docs/compatibility.md`
  - spec：`sql-core`、`views-and-sequences`、`catalog-compat`
  - DoD：`SERIAL` 建表不再 `42704`，ORM 自增主键可用

- [x] 2.2 `INSERT ... SELECT`（`insert-select` → `2026-12-02-insert-select`，已归档）
  - 依赖：无（CTE 后可组合）
  - 范围：`INSERT INTO t [(cols)] SELECT ...`；按位置做类型转换，列数/类型不符
    `42601`/`42804`；`ON CONFLICT`、`RETURNING` 可与 `SELECT` 组合；
    `INSERT INTO t SELECT * FROM t` 必须先物化读取，避免读到本次新行；源查询受 RLS 约束。
  - 错误码：`42601`（列数不符）、`42804`（类型不匹配）、`23505`/`23503`（约束）
  - 测试：列映射、类型转换、自引用、`ON CONFLICT DO NOTHING`、`RETURNING` 行数
  - 文档：`docs/sql-surface.md`、`docs/compatibility.md`
  - spec：`sql-core`、`dml-extensions`
  - DoD：ORM 批量插入/归档 SQL 可执行

- [x] 2.3 非递归 CTE（`cte` → `2026-12-02-cte`，已归档）
  - 依赖：无（`TableRef::Derived` 已存在，可直接改写）
  - 范围：`WITH [RECURSIVE] name [(cols)] AS [MATERIALIZED] (query)`；非递归改写成派生表；
    **多次引用语义定为每次重算**（与 PG 12+ 内联一致，文档写明）；显式 `MATERIALIZED`
    暂不支持报 `0A000`；`RECURSIVE` 报 `0A000`；名字遮蔽与重复定义 `42712`/`42P07`；
    CTE 可出现在 `SELECT`/`INSERT ... SELECT`/`UPDATE ... FROM` 前。
  - 错误码：`0A000`（递归/显式物化）、`42712`（重复 CTE 名）、`42P01`（引用不存在）
  - 测试：单次/多次引用结果一致、与聚合/子查询组合、名字遮蔽、`WITH` + `INSERT`
  - 文档：`docs/sql-surface.md`（含“每次重算”说明）、`docs/compatibility.md`
  - spec：`relational-queries`、`sql-core`
  - DoD：ORM/报表常见 `WITH` 查询可执行；递归明确报错

- [x] 2.4 `BETWEEN`、`ILIKE`、`||`（`between-ilike-concat` → `2026-12-02-between-ilike-concat`，已归档）
  - 依赖：无
  - 范围：`BETWEEN [SYMMETRIC]`/`NOT BETWEEN`（等价改写，边界含等号）；
    `ILIKE`/`NOT ILIKE`（大小写折叠规则明确：ASCII 折叠，非 ASCII 行为写入文档）；
    `||` 文本拼接（任一操作数 NULL → NULL）。`ESCAPE` 子句不支持报 `0A000`。
  - 错误码：`42883`（操作数类型不匹配）、`0A000`（`ESCAPE`）
  - 测试：边界值、NULL 传播、非 ASCII、`NOT` 组合、索引列上的 `BETWEEN`
  - 文档：`docs/sql-surface.md`、`docs/type-mapping.md`
  - spec：`sql-core`
  - DoD：常见 ORM 过滤条件不再 `42601`

- [x] 2.5 限定星号 `t.*`（`qualified-star` → `2026-12-02-qualified-star`，已归档）
  - 依赖：无
  - 范围：`SELECT t.*`、`SELECT t.*, u.x`、`schema.t.*`（与 1.2 一致）；
    列顺序按表定义；与 `JOIN`/别名/派生表组合；歧义列报 `42702`（`USING` 合并列不重复）。
  - 错误码：`42P01`（表/别名不存在）、`42702`（歧义列）
  - 测试：别名、`JOIN`、派生表、`USING`、与聚合组合
  - 文档：`docs/sql-surface.md`
  - spec：`relational-queries`
  - DoD：ORM `SELECT t.*` 生成的 SQL 可执行

- [x] 2.6 部分索引（`partial-index` → `2026-12-02-partial-index`，已归档）
  - 依赖：1.2
  - 范围：`CREATE [UNIQUE] INDEX ... WHERE pred`；元数据 v10 增加谓词文本与依赖列
    （向后兼容解码 v9）；写入维护——不满足谓词的行不建条目，更新跨谓词边界时增删；
    planner 仅在查询谓词与索引谓词 AST 等价时使用（保守策略）；`pg_index.indpred` 可查；
    `UNIQUE` 部分索引只约束命中谓词的行。不支持表达式谓词报 `0A000`。
  - 错误码：`42P07`（重名）、`0A000`（不支持的谓词）
  - 测试：谓词为真/假/更新跨界、唯一部分索引冲突、planner 使用与否、旧元数据解码
  - 文档：`docs/storage-format.md`（元数据 v10）、`docs/sql-surface.md`
  - spec：`secondary-indexes`、`schema-evolution`、`query-optimizer`
  - DoD：`CREATE INDEX ... WHERE` 不再 `42601`，且索引结果正确

- [x] 2.7 `FOR UPDATE` / `SKIP LOCKED`（`locking` → `2026-12-02-locking`，已归档）
  - 依赖：无（`LockManager` 已有钥匙级锁与超时）
  - 范围：`SELECT ... FOR UPDATE [OF t] [NOWAIT | SKIP LOCKED]`；行锁持有到事务结束；
    `SKIP LOCKED` 非阻塞跳过已锁行；`NOWAIT` 冲突返回 `55P03`；
    与 `ORDER BY`/`LIMIT` 组合语义（先锁后返）明确；只读事务/聚合上使用报 `0A000`。
  - 错误码：`55P03`（`NOWAIT` 锁冲突）、`0A000`（不支持的位置）
  - 测试：两会话争抢、`SKIP LOCKED` 任务队列模式、`NOWAIT`、事务结束释放
  - 文档：`docs/sql-surface.md`、`docs/compatibility.md`
  - spec：`transaction-isolation`、`sql-core`
  - DoD：队列式 `SELECT ... FOR UPDATE SKIP LOCKED` 可用

- [x] 2.8 `LOCK TABLE`（`locking` → `2026-12-02-locking`，已归档）
  - 依赖：2.7（锁语义统一）
  - 范围：`LOCK [TABLE] t [, ...] IN {ACCESS SHARE | ROW SHARE | ROW EXCLUSIVE |
    SHARE UPDATE EXCLUSIVE | SHARE | SHARE ROW EXCLUSIVE | EXCLUSIVE | ACCESS EXCLUSIVE}
    MODE [NOWAIT]`；映射到现有表级锁并给出兼容矩阵；显式锁持有到事务结束；
    冲突错误 `55P03`；`ONLY`/继承不支持报 `42601`。
  - 错误码：`55P03`、`42601`、`0A000`
  - 测试：8 种模式的兼容/冲突矩阵、`NOWAIT`、与 DML 的交互、rollback 释放
  - 文档：`docs/sql-surface.md`（锁矩阵）
  - spec：`transaction-isolation`
  - DoD：迁移脚本中的 `LOCK TABLE` 不再 `42601`

- [x] 2.9 `ALTER COLUMN ... TYPE`（`alter-column-type` → `2026-12-02-alter-column-type`，已归档）
  - 依赖：1.3
  - 范围：同族/显式转换的 `ALTER TABLE t ALTER COLUMN c TYPE newtype`；重写数据 + 重建
    相关索引 + 更新 `declared_type`/`type_modifier`；单事务内失败整体回滚；
    `USING expr` 不支持报 `0A000`（或作为后续项）；有损转换需显式 `CAST`。
  - 错误码：`42804`（无法隐式转换）、`22001`/`22003`（数据越界）、`0A000`（`USING`）
  - 测试：int2→int4→int8、text→varchar(n) 越界、索引重建后可查、失败回滚
  - 文档：`docs/sql-surface.md`、`docs/type-mapping.md`、`docs/storage-format.md`
  - spec：`schema-evolution`、`sql-core`
  - DoD：ORM 迁移中的列类型变更可执行

- [ ] 2.10 迁移演练（`orm-migration-drills`）
  - 依赖：2.1–2.9
  - 范围：四个最小工程——Flyway、Liquibase、Django `migrate`、Rails `db:schema:load`，
    记录每一步失败点并转为 issue；不要求全绿，但每个失败必须有明确错误码而非静默。
  - DoD：演练报告入库，剩余失败项进入阶段 1 退出评审

- [ ] 2.11 容器化全量 compat（`compat-ci`）
  - 依赖：2.10
  - 范围：`tests/compat/` 全量（psql/psycopg2/asyncpg/SQLAlchemy/JDBC/node）在容器内运行，
    进 CI 非 `--fast` 路径；失败输出可复现命令。
  - spec：`pgwire-protocol`
  - DoD：全量 compat 成为合入门禁

## 3. 阶段 1：可靠性（支柱 D）

- [x] 3.1 崩溃/模糊测试套件（`reliability` → `tests/crash_suite.rs`，已归档）
  - 依赖：无
  - 范围：随机点 `kill -9`、截断 journal、只读文件系统、ENOSPC、部分写；恢复后校验
    元数据/索引/约束/审计哈希链一致；与 `--durability sync|buffered` 交叉。
  - 测试：`crates/dayudb/tests/crash/`（子进程 + 信号）+ CI 定时任务
  - 文档：`docs/operations.md`（故障恢复口径）
  - spec：`storage-engine`
  - DoD：连续 100 次随机崩溃无数据损坏、无不可恢复状态

- [x] 3.2 `scripts/release-check`（`reliability` → 已归档）
  - 依赖：3.1
  - 范围：五项门禁——`fmt`+`clippy -D warnings`+`test`、全量 compat、`bench --check`、
    崩溃套件、`openspec validate --strict`；输出可粘贴的通过摘要。
  - DoD：一条命令给出发布结论

- [x] 3.3 `max_txn_age` 默认开启（`reliability` → 默认 300s，已归档）
  - 依赖：无（注册表与 `25P03` 已实现）
  - 范围：默认值（如 5 分钟）写入 `Options`；超时强制回滚并记录审计事件 + 服务端日志；
    `SET max_txn_age` 可覆盖（进 1.1 白名单）；文档说明“长事务会被杀”。
  - 错误码：`25P03`
  - 测试：超时回滚、审计事件、默认值可通过 `SHOW` 读到
  - 文档：`docs/operations.md`、`docs/compatibility.md`
  - spec：`transaction-isolation`、`server-runtime`
  - DoD：默认配置下不再出现无限期挂起事务

- [x] 3.4 并发正确性套件（`reliability` → `tests/concurrency.rs`，已归档）
  - 依赖：2.7、2.8
  - 范围：并发唯一约束、序列（无重复/无大跳）、`SKIP LOCKED`、`LOCK TABLE`、
    锁等待超时与死锁行为（`40P01`/`55P03` 的触发条件明确）、`max_txn_age` 与用户事务交互；
    `READ COMMITTED` 下 lost update 行为写入文档。
  - 测试：多线程/多会话压力用例 + 断言不变式
  - 文档：`docs/compatibility.md`（隔离级别行为）
  - spec：`transaction-isolation`
  - DoD：并发场景无静默数据错乱；错误码可预期

## 4. 阶段 1 收尾

- [x] 4.1 索引前缀裁剪（`index-prefix` → `2026-12-02-index-prefix`，已归档）
  - 依赖：无
  - 范围：`scan_table_index` 当前扫全索引前缀再过滤，改为按编码前缀 `seek` + 提前终止；
    覆盖点查与范围；保持 RLS/可见性/排序语义不变；给出前后基准对比。
  - 测试：结果与全扫描一致（属性测试）、`explain` 行数下降
  - 文档：`docs/operations.md`（基准）
  - spec：`query-optimizer`、`secondary-indexes`
  - DoD：前缀条件下扫描行数随前缀缩小，`bench --check` 不退

- [x] 4.2 阶段 1 退出评审（`index-prefix` → `docs/roadmap/phase-1-review.md`）
  - 依赖：1.x、2.x、3.x、4.1
  - 范围：逐条核对 design §5 退出标准——示例应用迁移跑通、静默矩阵全绿、
    崩溃套件绿、全量 compat 进 CI、性能护栏无未解释回退；未达标项转为阶段 2 输入。
  - DoD：评审记录入库，阶段 1 关闭

## 5. 阶段 2：容量（支柱 C，`[待细化]`）

- [ ] 5.1 哈希连接 + 2–4 表连接重排：目标 3 表连接 p99 预算内；不引入 spill
- [ ] 5.2 内存记账 + `work_mem` + 排序/哈希聚合 spill：超限落盘，禁止 OOM
- [ ] 5.3 `statement_timeout` 完整检查点：算子级中断、`57014`、与 1.1 的语句级检查点合并
- [ ] 5.4 基准扩展：连接、聚合、50/50 读写、32 并发、1/10 GB 数据集
- [ ] 5.5 工作负载包线定稿：数据量/并发/查询形态/延迟阈值（p50/p99）
- [ ] 5.6 10 GB 包线验证：达标记录 + 退化项清单

## 6. 阶段 3：生产收尾（支柱 D，`[待细化]`）

- [ ] 6.1 监控：`--stats`、Prometheus 文本导出、慢查询日志（阈值可配）
- [ ] 6.2 审计补全：认证失败入表、轮转/保留策略、`all` 模式批量写入
- [ ] 6.3 快照压缩与版本校验：新格式版本号 + 旧格式解码、恢复演练自动化
- [ ] 6.4 升级保障：v1–v9 元数据 fixture、旧数据升级路径测试（含 1.3 约束下的越界旧值）
- [ ] 6.5 `COPY CSV`、24h soak、发布门禁全量
- [ ] 6.6 Npgsql/.NET 与 `pgbench` 兼容验证

## 7. 冻结（不做）

- 窗口函数、`ARRAY` 列与数组运算符、递归 CTE、`pg_dump`/`pg_basebackup`、文件级物理拷贝、
  `SERIALIZABLE`/SSI、并行/向量化、列存、多数据库、Oracle 语法、PL/pgSQL 扩张。
- 已实现的企业特性（`MERGE`、分区、物化视图、触发器、`JSONB`、RLS）只修 bug，不扩功能，
  直到阶段 1/2 达标。
- 每项冻结行为由 1.7 的测试保证“报错而非近似”。

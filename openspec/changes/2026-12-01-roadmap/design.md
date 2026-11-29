# Design: roadmap

## 1. 目标与主路径

dayudb 是**单机、嵌入式优先、LSM 内核**的关系型数据库，对外提供 PostgreSQL v3 线协议与
一份可测的客户端兼容契约；兼容的是协议与客户端，不是 PostgreSQL 的实现与全部特性。

两条路径：

- **W1 服务端 + 现有 PG 客户端/ORM**（本阶段主路径）
- **W2 Rust 嵌入式**（保留，同一内核，不作为 SQL 面扩张的驱动力）

选择 W1 的理由：已有的 pgwire、catalog 兼容、6 客户端矩阵、类型保真只有在 W1 才能变现；
W2 的短板是绑定、迁移、类型化 API 与异步，那是另一个工程。

## 2. 工作负载包线（初值，待基准校准）

| 维度 | 目标 |
| --- | --- |
| 数据量 | 单机 1–50 GB |
| 并发 | ≤ 64 连接，短事务 OLTP |
| 查询 | 点查、范围扫描、≤ 3 表连接、带过滤的聚合 |
| 持久化 | 默认 `sync`；`buffered` 明确标注掉电风险 |
| 正确性 | 不静默无操作、不静默返回错结果；`kill -9` 可恢复；备份可演练 |
| 不承诺 | 大表全量排序/哈希连接（spill 之前）、并行、列存、窗口分析 |

## 3. 差距分析（实测证据）

### 3.1 P0：静默无操作 / 静默读错

| 现象 | 证据 | 后果 |
| --- | --- | --- |
| `SET synchronous_commit = off` 成功但无效 | `SET` 把任意名字写入 `settings`；引擎只读 `Options.durability` | 用户以为 durability 已改变 |
| `SET statement_timeout/work_mem/search_path` 无效 | 代码中没有读取点 | 超时/内存/schema 隔离是假的 |
| 未知 `SET` 参数被接受 | `SetVariable` 无白名单 | 迁移脚本“成功”但配置没生效 |
| 读路径忽略 schema 限定符 | `SELECT * FROM nonexistent_schema.deep` 读到了 `main.deep` | 多租户/多 schema 应用会跨 schema 读错表（安全级） |
| `RowDescription` 报规范类型 OID | `int4` 列报 `20`（int8） | 驱动/ORM 类型映射变宽 |
| 声明类型不参与语义 | `VARCHAR(5)` 不截断、`SMALLINT` 不查范围、`CHAR(n)` 不补空格 | 与 PG 同 schema 迁移后行为不同 |

### 3.2 P1：ORM/迁移级 SQL 缺口（实测）

| 语法 | 现状 |
| --- | --- |
| `SERIAL` / `BIGSERIAL` / `IDENTITY` | `type "serial" does not exist` |
| `CREATE SCHEMA` / `schema.table`（DDL） | 不支持；读却忽略 schema |
| `INSERT ... SELECT` | 只接受 `VALUES` |
| CTE（`WITH ... AS`） | 不支持 |
| `BETWEEN` / `ILIKE` / `\|\|` / `t.*` | 全部报错 |
| 部分索引 `CREATE INDEX ... WHERE` | 不支持 |
| `SELECT ... FOR UPDATE SKIP LOCKED` | 不支持 |
| `ALTER COLUMN ... TYPE` | 不支持 |
| `LOCK TABLE` | 不支持 |

### 3.3 P1：可靠性与资源治理

- 崩溃测试只有 `DAYUDB_CRASH_AFTER_COMMIT` 与一个持久化测试，没有随机 kill -9、截断 journal、
  只读文件系统、磁盘满等套件。
- 没有 `statement_timeout` 与算子级取消检查点；取消靠关闭连接。
- 没有 `max_connections`、`work_mem`、内存记账；资源耗尽没有明确错误。
- 没有 `SERIALIZABLE`；写冲突返回 `40001`，需要客户端重试（需在客户端示例中明确）。
- 元数据 v1–v9 可解码，但没有跨版本 fixture 与升级测试。

### 3.4 P1：性能与容量

- **索引扫描扫整个索引**：`scan_table_index` 全索引前缀迭代 + 回表，过滤在外层。
- 连接只有嵌套循环；无哈希/归并连接、无连接重排。
- 排序/聚合全内存物化；无 spill、无内存配额。
- 计划缓存实际是 AST 缓存（SQL 文本 → 语法树），不省规划/授权。
- 统计信息靠手工 `ANALYZE`，无自动/增量。
- 基准只有 point/scan/insert/mixed；没有连接、聚合、并发扩展与长稳。

### 3.5 P2：运维与生态

- 监控只有 `pg_stat_activity` / `pg_stat_user_tables`，无指标导出与慢查询日志。
- 审计：认证失败未入表、无轮转、`all` 模式每条语句一次 fsync。
- 快照无压缩/加密、要求同版本；无增量；恢复未自动化演练。
- 客户端矩阵缺 Npgsql/dotnet、`pgbench`；CI 只跑 psql 快速子集。
- `COPY` 只有文本；认证只有单用户；单数据库/单 schema（`main`）。

### 3.6 已有资产（必须保住）

6 客户端矩阵、隐式事务、Describe/参数 OID、类型保真、流式扫描 + portal 分批、
主键点查、组提交、`max_txn_age`、审计哈希链、KV 快照 + PITR、可复现性能基线。

## 4. 四支柱

### A. 可信语义（Trust）

- `SET` 白名单：只接受已实现参数；`synchronous_commit` 映射或报错；`statement_timeout` 实现；
  `work_mem` 在 spill 之前直接 `0A000`。
- Schema 语义：只允许 `main` 与 `public`（`public` 映射到 `main`），其他报 `3F000`；读写一致。
- 类型语义：**执行约束（已定 Option A）**——
  `VARCHAR(n)` 写入超长返回 `22001`（显式 `CAST` 按 PG 语义截断）；
  `CHAR(n)` 写入补齐空格、比较忽略尾随空格；
  `SMALLINT`/`INTEGER` 做范围检查，溢出返回 `22003`。
  这是一次 **BREAKING** 变更，由独立 change `type-enforcement` 实施并更新迁移说明。
- `RowDescription` 使用声明类型 OID。
- 协议错误补 `DETAIL`/`HINT`/`POSITION` 等字段。
- 建立「静默无操作」回归矩阵：任何未实现的 `SET`/限定符/DDL 选项必须报错。

### B. ORM/迁移可落地（Adoption）

- `SERIAL/BIGSERIAL/SMALLSERIAL` 与 `GENERATED ... AS IDENTITY`（复用已有序列）。
- `INSERT ... SELECT`。
- 非递归 CTE（改写为派生表）。
- 高频语法：`BETWEEN`、`ILIKE`、`||`、`t.*`、部分索引谓词、`SKIP LOCKED`、`LOCK TABLE`。
- `ALTER COLUMN ... TYPE`（至少同族/可逆转换；跨类型明确报错）。
- 迁移演练：Flyway/Liquibase + Django `migrate` + Rails `db:schema:load` 最小工程。

### C. 容量与性能（Scale）

- 索引前缀裁剪（等值 + 首列范围），而不是扫整个索引。
- 哈希连接 + 2–4 表连接重排。
- 内存记账 + `work_mem` + 排序/哈希聚合 spill。
- `statement_timeout` + 执行器检查点 + `57014`。
- 基准扩展：连接、聚合、50/50 读写、32 并发、1/10 GB 数据集；写入工作负载包线。

### D. 生产就绪（Ops）

- 崩溃/模糊测试套件（随机 kill -9、截断 journal、只读文件系统、磁盘满）。
- `max_txn_age` 默认开启（例如 1h）与活跃快照指标。
- 监控：`--stats` / Prometheus 文本导出、慢查询日志。
- 审计：认证失败入表、轮转/保留策略、`all` 模式批量写入。
- 备份：压缩、版本校验、恢复演练自动化。
- 升级：v1–v9 元数据 fixture + 旧数据 → 新二进制测试。
- `scripts/release-check`：ci + compat full + bench check + 崩溃/恢复演练。

## 5. 三阶段与退出标准

| 阶段 | 内容 | 退出标准 |
| --- | --- | --- |
| **阶段 1：可信 + 可迁移** | 支柱 A 全部；B1–B4；D1 崩溃套件；release-check 雏形 | 示例应用迁移跑通；静默无操作回归全绿；崩溃套件绿 |
| **阶段 2：容量** | C1–C5；B5–B7；D2/D3 | 10 GB 包线达标；超时可中断；容器化 compat 全量进 CI |
| **阶段 3：生产收尾** | D4–D7；生态补充 | 24h soak、升级 fixture、备份演练、Npgsql/pgbench |

阶段 1 的工作项在 `tasks.md` 中逐条列出，每个工作项由后续独立 change 实施，
并携带对应的 spec delta；本路线图不直接修改系统行为。

## 6. 冻结清单

窗口函数、`ARRAY` 列与数组运算符、递归 CTE、`pg_dump`/`pg_basebackup`、文件级物理拷贝、
`SERIALIZABLE`/SSI、并行/向量化、列存、多数据库、Oracle 语法、PL/pgSQL 扩张。

已实现的企业特性（`MERGE`、分区、物化视图、触发器、`JSONB`、RLS）只修 bug，不扩功能，
直到阶段 1/2 达标。

## 7. 风险与决策

| 风险/决策 | 说明 |
| --- | --- |
| 主路径选择 | 选 W1 意味着暂时不为 W2 做绑定/异步 API；嵌入式仅保证“同一内核可用” |
| 类型约束是 BREAKING | 已决定执行（Option A）：`VARCHAR(n)` 超长 `22001`、`CAST` 截断；`CHAR(n)` 补齐、比较忽略尾随空格；`SMALLINT`/`INTEGER` 范围检查 `22003`。需独立 change 与迁移说明 |
| schema 方案 | 先做 `public` → `main` 别名并拒绝其他 schema，再评估真正的多 schema |
| 性能承诺 | 在 spill/哈希连接之前不承诺分析型负载；包线用基准校准，不写“对标 PG” |
| 特性冻结 | 冻结不是删除；已交付特性保留，但不接受新功能扩张 |

## 8. 发布门禁

`scripts/release-check` 至少包含：

1. `scripts/ci`（fmt、依赖方向、clippy、测试、openspec validate）；
2. `scripts/compat --full`（六客户端，容器化后含 Npgsql/dotnet）；
3. `scripts/bench --check tests/bench/baseline.jsonl`；
4. 崩溃/恢复演练；
5. 备份 → 恢复到空目录 → PITR 重放演练。

阶段 1 先落地 1、2、3 与 5；崩溃套件在阶段 1 内补齐。

## 9. 决策记录

| 日期 | 决策 | 理由 |
| --- | --- | --- |
| 2026-12-01 | 主路径选 W1（服务端 + 现有 PG 客户端/ORM） | 已有 pgwire/catalog/客户端矩阵的投入只有在 W1 才能变现；W2 的短板是绑定与 API |
| 2026-12-01 | 类型语义选 Option A：执行 `VARCHAR(n)`/`CHAR(n)`/`SMALLINT` 约束 | 与 PG 同 schema 迁移时行为一致，避免“声明了但没生效”的数据完整性问题 |
| 2026-12-01 | 冻结清单生效，已实现的企业特性只修 bug 不扩功能 | 先把可信语义与可迁移性做实，避免功能面继续跑在语义面之前 |

## 10. 目标分解与可行性

### 10.1 「能当 SQL 数据库用」分三级

| 级别 | 含义 | 验收方式 | 当前状态 |
| --- | --- | --- | --- |
| **L1 能跑 SQL** | DDL/DML/查询/事务/约束/索引/视图/触发器可用 | 30 个 capability spec + 回归测试 | **已达成**（含 `MERGE`/分区/`JSONB`/RLS 等超出 L1 的能力） |
| **L2 能承接真实应用** | 现有 PG 客户端/ORM 生成的 SQL 与迁移脚本可直接跑 | 驱动矩阵 + 四个 ORM 迁移演练（2.10） | **缺口集中在阶段 1**：`SET` 语义、schema 限定符、类型约束、声明 OID、`SERIAL`/`IDENTITY`、`INSERT ... SELECT`、CTE、高频语法、部分索引、`SKIP LOCKED`、`ALTER COLUMN TYPE` |
| **L3 能生产运维** | 崩溃可恢复、可观测、可备份、可升级 | 崩溃套件 + 门禁 + soak + 升级 fixture | **部分**：备份/审计/PITR/物理快照已在；缺崩溃套件、默认护栏、监控、升级 fixture |

因此“现在能不能实现一个 SQL 数据库的功能”要分开答：
**单个功能能，而且是增量实现**（§10.3 全部有明确落点，无需重写内核）；
**把 L2 补齐才算“一个能用的 SQL 数据库”**，这正是阶段 1 的 13 个 change + 4 个横切门禁。

### 10.2 支柱 → 可验证结果

| 支柱 | 可验证结果（阶段 1 末必须为真） |
| --- | --- |
| A 可信语义 | `SET` 无静默项；`other.t` 报 `3F000`；`VARCHAR(5)` 越界报 `22001`；`RowDescription` OID/typmod 与声明一致；错误带 `DETAIL`/`HINT`/`POSITION`；静默矩阵 100% 有测试 |
| B ORM 迁移 | `SERIAL` 建表成功；`INSERT ... SELECT`、非递归 CTE、`BETWEEN`/`ILIKE`/`\|\|`/`t.*` 可执行；四个 ORM 迁移演练有报告；全量 compat 进 CI |
| C 容量性能 | 索引前缀扫描行数随前缀缩小；`bench --check` 无未解释回退（阶段 1 只做起点） |
| D 生产就绪 | 连续 100 次随机崩溃无损坏；`release-check` 一条命令；`max_txn_age` 默认开启；并发套件覆盖唯一约束/序列/锁 |

### 10.3 可行性：落点、难度、风险

难度：S（≤1 天）、M（2–4 天）、L（≥1 周，含元数据/协议联动）。

| 工作项 | 代码落点（证据） | 难度 | 主要风险 |
| --- | --- | --- | --- |
| `SET` 白名单 | `dayudb-sql/src/lib.rs` 的 `SetVariable` 分支直接 `settings.insert`；`Options.durability` 为唯一持久性来源 | S | `synchronous_commit` 需接到事务提交路径，注意组提交 `PersistGate` 不能被绕过 |
| schema 限定符 | `parser.rs` 用 `rsplit('.').next()` 丢弃前缀 | S | 需同时覆盖 DDL/DML/`pg_catalog`；`search_path` 语义边界 |
| 类型约束 | `catalog::Column` 已有 `declared_type`/`type_modifier`；写入路径统一走 `exec::coerce` | S–M | **BREAKING**：旧数据可能越界，只能“读放行、写校验”，需迁移说明 |
| 声明 OID/typmod | `server::type_oid`/`type_size`/`type_modifier` + `catalog_views::declared_oid` 已存在 | S | 三处投影（`RowDescription`/`format_type`/`pg_attribute`）必须同源 |
| 错误字段 | `Error::Sql` 已有 `position`，`ErrorResponse` 在 `dayudb-server` | S | 字段顺序、`P` 的 1-based 语义 |
| `SERIAL`/`IDENTITY` | `CreateSequence` + `ExecContext::nextval` 已实现；默认值以 SQL 文本存储，插入时 `parse_expression` 求值 | S–M | `ALWAYS` 拦截、级联删除、与 1.3 的 int2/int4 范围 |
| `INSERT ... SELECT` | `ast::Statement::Insert` 目前只有 `rows: Vec<Vec<Expr>>` | M | 列映射/类型转换；自引用需物化；`ON CONFLICT` 组合 |
| 非递归 CTE | `TableRef::Derived` 已存在，可直接改写 | M | 多次引用“每次重算”的语义要在文档写死；递归必须 `0A000` |
| `BETWEEN`/`ILIKE`/`\|\|` | `Expr`/`BinOp` 扩展 | S | `ILIKE` 非 ASCII 折叠规则；NULL 传播 |
| `t.*` | `SelectItem` 扩展 | S | `JOIN`/别名/`USING` 歧义 |
| 部分索引 | `catalog::Index` 无谓词字段（需元数据 v10）；`exec::scan_table_index` 全前缀扫描 | L | 元数据升级 + 写入维护 + planner 保守匹配 + `pg_index.indpred` |
| `SKIP LOCKED` | `LockManager` 已按 key 加锁并提供超时 | M | 锁持有到事务结束；与 `LIMIT`/`ORDER BY` 的顺序语义 |
| `LOCK TABLE` | 同上，需 8 种模式的兼容矩阵 | M | 与 DML 隐式锁的交互 |
| `ALTER COLUMN TYPE` | 需全表重写 + 索引重建 + 元数据更新 | M | 失败回滚；有损转换 |
| 崩溃套件 | 现有 `verify_backup`/扫描校验可复用 | M | 需要子进程 harness；`buffered` 与 `sync` 交叉 |
| 索引前缀裁剪 | `scan_table_index` 现在扫全索引前缀 | S | 编码前缀边界；RLS/可见性不变 |

### 10.4 顺序与并行

- **关键路径**：1.1 → 1.2 → 1.3 → 1.4 → 1.6（可信语义闭环）→ 2.1 → 2.2 → 2.3 → 2.10 →
  3.1 → 4.2。
- **可并行**：2.4/2.5（语法糖）与 2.7/2.8（锁）互不依赖；3.1 崩溃套件可与 2.x 并行；
  4.1 索引前缀裁剪可随时插入。
- **必须串行**：1.3 → 2.1（int2/int4 范围）、1.1 → 1.2（`search_path`）、
  2.7 → 2.8 → 3.4。

### 10.5 结论

1. 当前代码不是“玩具”：L1 已达成，30 个 capability 全部有测试与 spec 基线。
2. 所有阶段 1 工作项都是**增量改造**，没有需要替换存储引擎或重写执行器的项；
   唯一“重”的是部分索引（元数据 v10 + planner）与类型约束（BREAKING）。
3. 因此“现在能实现一个 SQL 数据库的功能”= **能**，按 §10.4 的顺序逐项建 change 即可；
   “变成一个能承接真实应用的 SQL 数据库”= L2 全绿，即阶段 1 的退出标准。

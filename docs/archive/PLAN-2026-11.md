# dayudb（大鱼数据库）规划

纯 Rust 编写的**单机**关系型数据库，嵌入式与服务端共用同一内核。

> **定位**：一个嵌入式优先、单进程、LSM 内核的关系型数据库，对外提供 **PostgreSQL v3 线协议**
> 与一份明确可测的**客户端兼容契约**。
> 兼容的是**协议与客户端**，不是 PostgreSQL 的实现、全部特性与运维生态。

两条使用路径：

- **嵌入式**：作为 Rust 库链接进应用，进程内打开数据目录，无网络、无守护进程。
- **独立服务端**：`dayudb-server` 监听 pgwire，`psql` / JDBC / psycopg / ORM 直接连接。

兼容边界见 `docs/compatibility.md`；SQL 与类型清单见 `docs/sql-surface.md`、`docs/type-mapping.md`；
架构见 `docs/architecture.md`。

**明确不做**：分布式、Raft、复制、自研 LSM/B+Tree、多模型、WASM、`pg_dump` 级生态兼容。

---

## 一、现状（按工作流，不按「PG 特性表」）

| 工作流 | 状态 | 已交付 | 主要缺口 |
| --- | --- | --- | --- |
| **内核** | ✅ 稳定 | encoding、Engine trait、Fjall 适配器、Catalog、行/索引布局、revisioned 编码、崩溃恢复、变更日志、`max_txn_age`、组提交、日志清理 | 自动清理/外部归档 |
| **SQL 核心** | ◐ 可用但有洞 | 表/索引/约束、DML、`RETURNING`、`ON CONFLICT`、`MERGE`、视图、序列、函数与触发器、分区、物化视图、`JSONB`、`UUID`/`ENUM`/`DOMAIN`、声明类型与 typmod、常用标量函数、`unnest`/`array_agg`/`ANY` | `INSERT ... SELECT`、`BETWEEN`、`ILIKE`、`\|\|`、`t.*`、无主键表、CTE、窗口函数、`generate_series`、数组列 |
| **语义正确性** | ◐ 已建报错基线 | 窗口函数 `0A000`、`GROUP BY`/`ORDER BY` 序号按位置解析、字符串字面量按目标类型解析、`IN` 类型不匹配报错 | 更多语义差异按真实客户端报错补齐 |
| **事务** | ◐ | RC/RR、行锁、死锁检测（`40P01`）、锁超时（`55P03`）、savepoint | `SERIALIZABLE` 返回 `0A000`（不做 SSI） |
| **优化器** | ◐ | 采样 `ANALYZE`（MCV + 等深直方图）、代价估算、`SeqScan`/`IndexScan` 选择、`EXPLAIN [ANALYZE]` | 连接重排、`MergeJoin`、位图/仅索引扫描、真正的计划缓存 |
| **执行器** | ◐ 混合形态 | 单表流式扫描 + `LIMIT` 提前终止；portal keyset 分批；嵌套循环/内存聚合/集合运算/子查询 | 全迭代器执行器、内存配额、spill、并行、向量化 |
| **服务端** | ◐ 协议齐、语义有洞 | pgwire v3 全部报文、隐式事务块、`Describe` 纯列推断、参数 OID 推断、portal 生命周期与简单查询流式分批、SCRAM、TLS、COPY 文本、游标、预编译、`LISTEN/NOTIFY`、取消、`pg_catalog` 投影 | 排序/聚合查询的 portal 仍物化 |
| **客户端矩阵** | ✅ | psql / psycopg2·3 / asyncpg / SQLAlchemy / JDBC / node-postgres，由 `scripts/compat` 验证 | Npgsql/dotnet、pgbench 未接入 |
| **类型保真** | ✅ | 声明类型 + typmod 入 Catalog；`pg_attribute`/`format_type`/`information_schema`/`\d` 对齐；`JSONB` 二进制版本字节 | `RowDescription` 仍报规范类型 OID；不校验长度 |
| **运维** | ◐ | 逻辑备份/恢复、KV 级物理快照、CDC、PITR 重放、`max_txn_age`、组提交、变更日志清理、审计日志（哈希链）、`pg_stat_activity`、`pg_stat_user_tables`、`pg_settings` | 文件级物理拷贝、在线 DDL、监控指标导出 |
| **性能** | ◐ 有基线 | `scripts/bench`（point/scan/insert/mixed）+ 主键点查 + 组提交 + `--durability buffered` | 向量化/并行/spill/列存、与 PG 同机对比 |

**关键判断**：功能面已经铺得比语义面宽。继续加 PG 特性（窗口函数、CTE、`ARRAY`、`ALTER COLUMN TYPE`）
只会放大「能跑但结果不对」的风险。**先冻结特性扩张，把语义与客户端契约做实。**

---

## 二、工作流（替代原 M0–M7）

原里程碑 M0–M4 已归档，保留其历史价值。之后不再按 PG 特性表排期，改为：

| 编号 | 工作流 | 范围 | 验收 |
| --- | --- | --- | --- |
| **R0** | 文档校准 | 定位、兼容契约、SQL/类型清单、openspec 配置与规格同步 | 文档与代码零矛盾；`openspec validate` 通过 |
| **R1** | 协议与 SQL 语义 | 隐式事务块（Simple + Extended）、`Describe` 不执行、参数 OID 推断、portal 清理、静默错误改为报错、unknown 字面量 | `psql -f` 半途失败整串回滚；窗口/`GROUP BY 序号` 报错而非错结果 |
| **R2** | 客户端矩阵门禁 | 容器化跑 psql、psycopg、JDBC、SQLAlchemy、asyncpg、Npgsql；接入 CI | 一条命令出通过矩阵；CI 全绿才发版 |
| **R3** | 编解码与类型保真 | Catalog 保存声明类型 + typmod；`ParameterDescription` 真 OID；二进制格式修正（`JSONB` 版本字节） | `\d` 与 PG 对齐；二进制参数用例通过 |
| **R4** | 流式执行与内存治理 | `Relation` → 迭代器；扫描不整表物化；portal 真流式；内存配额与明确报错 | `SELECT * FROM big LIMIT 1` 的常驻内存与表大小无关 |
| **R5** | SQL 面按需补齐 | 按真实客户端报错驱动：字符串/日期函数、`coalesce`、CTE、`ARRAY`（仅目录查询所需最小集） | 每个函数有 PG 参照测试 |
| **R6** | 运维按 Fjall 事实重写 | `max_txn_age`、组提交、逻辑备份/物理 quiesce、PITR 编排、审计 | 崩溃/长事务/备份三类测试 |
| **R7** | 可测量性能 | 写入批量化、点查路径、预编译复用、`EXPLAIN` 真实代价 | 单机 OLTP 基准有数字、有回归门禁 |

依赖：**R0 → R1 → R2** 是主链；R3/R4 可并行；R5/R6/R7 在主链全绿之后。
R5 的排序原则是「客户端真实报错」，不是「PG 文档里有」。

---

## 三、R0–R2 的任务

### R0 文档校准

- [x] 重写本文件：定位、现状、工作流
- [x] 重写 `docs/compatibility.md` 为五层契约 + 客户端分级 + 不承诺清单
- [x] 新增 `docs/sql-surface.md`（实测语句/表达式/函数矩阵，含静默错误清单）
- [x] 新增 `docs/type-mapping.md`（类型折叠、OID、二进制格式、隐式转换）
- [x] 修正 `docs/architecture.md`：补 M5/M6、执行器形态、与 PG 的架构差异
- [x] 修正 `docs/operations.md`：认证单用户、PITR 边界、已知限制
- [x] 重写 `README.md` 定位与状态
- [x] 更新 `openspec/config.yaml` 的定位与「当前阶段」
- [x] 修订 `openspec/specs/pgwire-protocol/spec.md`：多语句原子性、`Describe` 不执行
      （以 delta 形式放在 `2026-11-29-pg-compat-semantics`，不直接改基线）
- [x] 建立 openspec change：`2026-11-29-pg-compat-semantics`（proposal/design/tasks + 两个 delta）

### R1 协议与 SQL 语义

- [x] Simple Query：整个查询串一个隐式事务，任一条失败全部回滚
- [x] Extended Query：一个 `Parse`→`Sync` 周期一个隐式事务
- [x] `Describe`：纯元数据推断，不执行；支持 `RETURNING` 的列
- [x] 参数 OID 推断：`ParameterDescription` 返回真实类型，`Bind` 按 OID 解析
- [x] 事务结束清理 portal（语句保留到 `DEALLOCATE`）
- [x] 静默错误改报错：窗口函数 `0A000`、`GROUP BY`/`ORDER BY` 序号按位置解析
- [x] 字面量按目标类型解析：`DATE`/`TIME`/`TIMESTAMP`/`BOOLEAN` 的赋值、比较与 `IN`
- [ ] DDL 期校验：`DEFAULT now()` 这类不存在的函数在建表时报错

### R7 性能

- [x] 基准工具：`examples/bench.rs` + `scripts/bench`（point/scan/insert/mixed、p50/p99、`--check`）
- [x] 本机基线 `tests/bench/baseline.jsonl` 与阈值说明
- [x] 主键等值点查（`SELECT`/`UPDATE`/`DELETE`），复合主键顺序无关
- [x] 顺带修复 `IndexScan` 绕过 RLS 的问题
- [x] `--durability sync|buffered`
- [ ] 向量化/并行执行、`work_mem`/spill、列存
- [ ] 与 PostgreSQL 同机 TPC-C/TPC-H 对比（需要可比环境）

### R6 运维（Fjall 事实）

- [x] `max_txn_age`：活跃事务注册表 + 语句前强制回滚（`25P03`）
- [x] 组提交：并发提交共享一次 `persist(SyncAll)`，不误报未落盘数据
- [x] 变更日志清理 `prune_changes` + CSN 水位（清理后重启不复用 CSN）
- [x] CLI `--prune-changes --before`、server `--max-txn-age`
- [x] 审计日志：`off|ddl|all`、失败必记、哈希链、清理锚点、CLI/server 入口
- [x] KV 级物理快照（在线读快照、SHA-256、原子恢复）与变更导出/重放 PITR
- [ ] 文件级拷贝 / quiesce 编排

### R5 SQL 面按需补齐

- [x] 标量函数：`coalesce`/`greatest`/`least`、字符串、数学、`now`/`current_*`、`extract`
- [x] `docs/sql-surface.md` 函数清单与语义说明
- [x] 集合返回函数（`unnest`/`generate_subscripts`）、运行期数组、`array_agg`/`bool_and`/`ANY`
- [ ] `generate_series`、数组运算符与数组列存储
- [ ] CTE、`INSERT ... SELECT`、`BETWEEN`、`ILIKE`、`||`
- 排序原则：按真实客户端报错驱动，不按 PG 函数表刷

### R4 流式执行与内存治理

- [x] 单表流式扫描 + `LIMIT` 提前终止 + `OFFSET` 逐行跳过
- [x] portal keyset 分批（`Execute max_rows=N` 只读 N 行）
- [x] `Session::scan_rows()` 诊断计数；`Session::stream_select()`／`StreamBatch`
- [x] 相关子查询与 `ORDER BY`/聚合/DISTINCT 回退到物化路径
- [x] `crates/dayudb/tests/streaming.rs` + 协议层流式分批用例
- [ ] 内存配额 / spill（未做，留待 R7）

### R3 类型保真

- [x] 声明类型 + typmod 入 Catalog（表元数据 v9，向后兼容解码）
- [x] `VARCHAR(n)` / `CHAR(n)` / `FLOAT(p)` / `TIMESTAMP(p)` 语法与 typmod
- [x] `pg_attribute` / `pg_type` / `format_type` / `information_schema.columns` 按声明类型投影
- [x] `JSONB` 二进制版本字节与二进制参数
- [x] `format_type` 对 ENUM/DOMAIN 回查 Catalog（`\d` 显示类型名）
- [x] `crates/dayudb/tests/type_fidelity.rs` + 协议层 JSONB 用例

### R2 客户端矩阵

- [x] `scripts/compat`：起服务端 + 各客户端最小脚本 + 矩阵输出
      （psql / psycopg2 / asyncpg / SQLAlchemy / JDBC / node-postgres）
- [x] 接入 `scripts/ci`（`--fast`）；`--online` 可拉取 JDBC 驱动与 node-postgres
- [x] 矩阵暴露并修复两个协议缺陷：`Execute` 重复发 `RowDescription`、取消注册表泄漏 socket
- [ ] 通过后把 `docs/compatibility.md` 的「手工冒烟」升级为「CI 验证」

---

## 四、存储层决策（持续有效）

### 4.1 不自研 LSM

存储在成熟实现之上做语义：**Fjall** 是唯一生产后端（精确 pin `=3.1.13`），
`Memory` 仅用于测试。不提供第二个生产 KV 后端。

必须始终处理的语义缺口：

1. **长快照钉住旧版本**：LSM 无法回收被快照引用的数据。需要 `max_txn_age`、
   `active_snapshots` 指标、超时强制 abort。
2. **`commit()` ≠ 掉电安全**：默认 `PersistMode::Buffer`；`synchronous_commit=on` 时提交后
   必须 `persist(SyncAll)`。
3. **单写者**：写事务必须短；读路径走 `read_tx`，避免慢查询阻塞全库写入。
4. **无落盘加密**：用文件系统级方案（LUKS/加密卷），不假装有 TDE。
5. **无 checkpoint API**：没有 `pg_basebackup` 类文件拷贝；物理备份是「单读快照导出 KV」，恢复时批量写回。

### 4.2 事务与隔离

| 隔离级别 | 实现 |
| --- | --- |
| `READ COMMITTED` | 每条语句新快照；写前取排他行锁；等待后发现行已变化返回 `40001` |
| `REPEATABLE READ` | 事务级快照；提交前比较每个写键的 before-image |
| `SERIALIZABLE` | **不做**，返回 `0A000` |

`BufferedTxn` 在内存里累积写集与 before-image，提交时用一个 Fjall 写事务原子应用；
savepoint 保存/恢复写缓冲快照（锁不释放）；`LockManager` 做行级共享/排他锁、
等待图 DFS 检测环（`40P01`）、超时（`55P03`）。

### 4.3 磁盘格式

- 有序 key 编码：整数符号位翻转后大端；字符串 UTF-8 字节序；NULL 标记排最前。
- revisioned value：`magic "DY" | type_tag | version(u16) | payload`；
  只保证新代码读旧数据，格式变更必须附旧样本与 round-trip 测试。
- 所有数据、索引、元数据、变更日志走同一套事务与同一 keyspace（`data`），
  key 前缀区分命名空间。

详见 `docs/storage-format.md`。

### 4.4 变更日志

写事务提交时把每条写追加到 `!chg/{csn}/{seq}`，与数据同事务，保证「数据可见 ⇔ 日志存在」。
用途是 PITR 与 CDC，不是复制协议。当前没有清理与归档。

---

## 五、类型与 SQL 面

- 规范类型只有 13 种，DDL 类型名折叠到规范类型（`SMALLINT`→`BIGINT`、`VARCHAR`→`TEXT`）。
- 逐条清单与实测状态见 `docs/type-mapping.md`、`docs/sql-surface.md`。
- **不支持必须报错**：不允许返回近似结果或静默丢弃子句。

---

## 六、优化器与执行器现状

现状（详见 `docs/architecture.md`）：

- 没有独立计划器；`exec.rs` 按固定顺序直接执行。
- `ANALYZE` 采样统计（MCV + 等深直方图）→ 选择率 → 单表访问路径二选一（`SeqScan`/`IndexScan`）。
- `EXPLAIN` 输出估算，不是可复用计划树。
- `Session` 的 `cache` 是 AST 解析缓存，不是计划缓存。
- 执行器是混合形态：简单单表查询流式扫描（`LIMIT` 提前终止），其余算子物化；
  没有 spill、并行、向量化。

因此 R4 与 R7 的目标顺序是：**先流式与内存治理，再谈并行/列式**。
在没有流式执行之前做「向量化 `Batch`」等于重写执行器，不作为当前承诺。

---

## 七、测试与质量

- 单元测试：编码 round-trip、类型转换、表达式求值、协议解析。
- SQL 金标：`crates/dayudb/tests/sqllogictest.rs`（runner + 内联用例），按里程碑累积。
- 协议测试：`crates/dayudb-server/tests/protocol.rs`。
- 崩溃/持久化：`crates/dayudb/tests/persistence.rs`（含 `DAYUDB_CRASH_AFTER_COMMIT`）。
- 客户端矩阵：R2 引入 `scripts/compat`。
- `pg_regress` 只作参考，不作门禁指标（子集小，容易给人错误印象）。
- CI：`./scripts/ci` = fmt + 依赖方向 + clippy `-D warnings` + workspace 测试 + openspec 校验。

---

## 八、非目标

- 多模型（文档/图/时序）：只做关系型，半结构化用 `JSONB`。
- 分布式、Raft、主从/多主、跨节点事务。
- Oracle 兼容语法（`ROWNUM`、`NVL`、`(+)`）：不做。
- PostgreSQL 100% 兼容、`pg_dump`/`pg_upgrade`、扩展生态、`SERIALIZABLE`。
- 自研存储引擎、列存、WASM。

---

## 九、工程原则

1. **语义先于性能**：隔离级别、NULL、类型转换、错误码先定死并测试，再谈优化。
2. **单一代码路径**：嵌入式与服务端共用 `Session`/执行器，禁止「服务端专用语义」。
3. **不支持就报错**：返回错误优于返回错结果；不允许静默丢弃子句。
4. **磁盘格式第一天版本化**：revisioned 头 + key 布局先定，避免全库迁移。
5. **优化器可观测**：没有 `EXPLAIN ANALYZE` 的优化器等于不可维护。
6. **依赖收敛**：生产依赖尽量少且锁定版本；Fjall 是唯一存储依赖。
7. **文档即契约**：SQL 覆盖、类型映射、兼容性、错误码必须可查，且与代码同提交更新。
8. **兼容性用数据说话**：客户端矩阵、SQL 金标结果进 CI，而不是 README 里的形容词。

---

## 十、参考

- PostgreSQL 文档与源码：协议、SQLSTATE、类型转换、`pg_catalog`（兼容性参照）。
- Fjall 文档与源码：事务、快照、持久化模式、keyspace 语义。
- SQL:2016、`sqllogictest`、PostgreSQL 回归测试集（参考，非门禁）。

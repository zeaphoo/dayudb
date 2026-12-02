# dayudb（大鱼数据库）规划

纯 Rust 编写的**单机**关系型数据库，嵌入式与服务端共用同一内核。

> **定位**：嵌入式优先、单进程、LSM 内核的关系型数据库；对外提供 **PostgreSQL v3 线协议**
> 与一份明确可测的**客户端兼容契约**。兼容的是协议与客户端，不是 PostgreSQL 的实现、全部特性与运维生态。

**主路径**：服务端 + 现有 PG 客户端/ORM（W1）。嵌入式 Rust（W2）保留、同一内核，但不作为
SQL 面扩张的驱动力。

**工作负载包线（初值，待基准校准）**：单机 1–50 GB、≤ 64 连接、短事务 OLTP、
≤ 3 表连接与带过滤的聚合；不承诺大表全量排序/哈希连接（spill 之前）、并行、列存、窗口分析。

> 详细路线图、差距分析与工作项在 **`openspec/changes/2026-12-01-roadmap/`**
> （proposal / design / tasks）。本文件只保留摘要；旧计划已归档到
> `docs/archive/PLAN-2026-11.md`。

---

## 目标分解（“能当 SQL 数据库用”的三级）

| 级别 | 含义 | 当前状态 |
| --- | --- | --- |
| **L1 能跑 SQL** | DDL/DML/查询/事务/约束/索引/视图/触发器 | 已达成（30 个 capability 基线 + ACID 一致性套件） |
| **L2 能承接真实应用** | 现有 PG 客户端/ORM 的 SQL 与迁移脚本可直接跑 | 阶段 1 补齐（`SET`、限定符、类型约束、声明 OID、`SERIAL`、`INSERT ... SELECT`、CTE、高频语法、部分索引、`SKIP LOCKED`、`ALTER COLUMN TYPE`） |
| **L3 能生产运维** | 崩溃可恢复、可观测、可备份、可升级 | 部分（备份/审计/PITR 已有；缺崩溃套件、默认护栏、监控、升级 fixture） |

阶段 1 的退出条件就是 **L2 全绿 + L3 的崩溃/门禁项**；每个工作项的落点、难度与风险见
`openspec/changes/2026-12-01-roadmap/design.md` §10，任务与验收字段见同目录 `tasks.md`。

---

## 四支柱

| 支柱 | 目标 | 关键工作 |
| --- | --- | --- |
| **A 可信语义** | 不静默无操作、不静默读错、ACID 约束在并发下成立 | `SET` 白名单、schema 限定符、类型约束口径、`RowDescription` 声明 OID、错误字段、静默矩阵；ACID 契约与并发约束（唯一/外键读最新已提交 + 父行锁，见 `docs/acid.md`） |
| **B ORM/迁移** | 现有应用能迁移 | `SERIAL`/`IDENTITY`、`INSERT ... SELECT`、CTE、`BETWEEN`/`ILIKE`/`\|\|`/`t.*`、部分索引、`SKIP LOCKED`、`ALTER COLUMN TYPE`、迁移演练 |
| **C 容量性能** | 在包线内可预测 | 索引前缀裁剪、哈希连接 + 重排、内存记账 + spill、`statement_timeout`、基准扩展 |
| **D 生产就绪** | 可托付 | 崩溃/模糊套件、`max_txn_age` 默认、指标/慢日志、审计补全、备份压缩与演练、升级 fixture、发布门禁 |

## 三阶段

| 阶段 | 内容 | 退出标准 |
| --- | --- | --- |
| **1 可信 + 可迁移** | A 全部；B 的 `SERIAL`/`INSERT ... SELECT`/CTE/高频语法；崩溃套件；索引前缀裁剪 | 示例应用迁移跑通；静默无操作回归全绿；崩溃套件绿 |
| **2 容量** | C 全部；`ALTER COLUMN TYPE`；容器化 compat 全量 | 10 GB 包线达标；超时可中断；compat 全量进 CI |
| **3 生产收尾** | 指标/慢日志、审计补全、快照压缩、升级 fixture、24h soak | 发布门禁全量通过 |

## 冻结（不做）

窗口函数的**帧子句**（`ROWS/RANGE/GROUPS`）、数组运算符（`@>`/`<@`/`&&`）与切片、
递归 CTE 的 `INTERSECT`/`EXCEPT` 与 `SEARCH`/`CYCLE`、`pg_dump`/`pg_basebackup`、
文件级物理拷贝、`SERIALIZABLE`/SSI、并行/向量化、列存、多数据库、Oracle 语法、
PL/pgSQL 扩张。（`row_number`/`rank`/`dense_rank` 与聚合窗口、常用数组列、
`WITH RECURSIVE ... UNION [ALL]` 已实现，见 `docs/sql-surface.md`。）
已实现的企业特性只修 bug，不扩功能，直到阶段 1/2 达标。

## 文档地图

| 文件 | 内容 |
| --- | --- |
| `openspec/changes/2026-12-01-roadmap/` | **本阶段路线图**：目标分解（L1/L2/L3）、可行性评估、差距分析、支柱、阶段、工作项与验收字段 |
| `openspec/specs/` | 已部署行为基线（30 个 capability） |
| `docs/acid.md` | ACID 契约、隔离级别矩阵、约束并发语义、不承诺的兼容项 |
| `docs/architecture.md` | crate 分层、请求路径、执行器形态、与 PG 的架构差异 |
| `docs/compatibility.md` | 五层兼容契约、客户端分级、已知缺口、不承诺清单 |
| `docs/sql-surface.md` | 语句/表达式/函数的实测支持矩阵 |
| `docs/type-mapping.md` | 类型折叠、OID、二进制格式、隐式转换 |
| `docs/storage-format.md` | key 布局、磁盘编码、快照/审计/变更文件格式 |
| `docs/operations.md` | 启动、认证、备份恢复、监控、PITR、审计、性能基线 |
| `docs/archive/PLAN-2026-11.md` | 旧 R0–R7 计划（历史） |

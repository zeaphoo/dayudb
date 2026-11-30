# pgrust 评估：能借鉴什么、不能复用什么

评估对象：<https://github.com/malisper/pgrust>（2026-11，v0.4-beta，PostgreSQL 18.6）。
dayudb 与其关系：**只做 PG v3 线协议兼容，不共享代码、不共享存储**。

## 1. 事实

| 项 | pgrust |
| --- | --- |
| 许可证 | **AGPL-3.0**（dayudb 是 MIT OR Apache-2.0） |
| 规模 | 938 个 crate，`version = 0.0.0`，`publish = false`，edition 2021 |
| 形态 | PostgreSQL 18.6 的逐模块 Rust 重写（`crates/backend/*`、`crates/common/*`、`_support/*`）+ 自研向量化/JIT 引擎 `gravity` |
| 测试 | `pg_regress` + vendored PostgreSQL 参考树（`crates/postgres-18.6-reference`，按需拉取上游 REL_18_6）+ 自研隔离测试 overlay + `crash-simulator` |
| 定位 | “drop-in replacement”，强调分析型负载、线程模型、调度器、统一内存预算 |

## 2. 代码复用判定

| pgrust 资产 | 可否复用 | 原因 |
| --- | --- | --- |
| `crates/backend/*`（catalog/executor/storage/access） | ❌ | AGPL；且绑定 PG 的 palloc/MCX 内存上下文、页式存储与进程模型，与 dayudb 的 Fjall + 行式执行器不兼容 |
| `gravity`（向量化/JIT） | ❌ | AGPL；架构上与 dayudb 冻结的“并行/向量化”方向冲突 |
| `_support/types/*`、`pagepool`、`memledger` | ❌ | AGPL；API 以 PG 的 `Datum`/内存上下文为前提 |
| `interfaces/pgclient` | ❌ | AGPL；依赖其 file seams/`mcx`，不是独立可用的客户端库 |
| `regress/isolation-overlay` spec | ❌ | AGPL 文本；但**方法**可借鉴（跑 PostgreSQL 官方 isolation suite） |
| `crash-simulator`、`benchmarks` | ❌ | AGPL 代码；dayudb 已有 `crash_suite`/`scripts/bench` |

**结论**：直接把 pgrust 当依赖或复制代码都不可行。若确实要代码级复用，只有两条路：
dayudb 整体改为 AGPL（会影响现有用户与嵌入场景），或向作者取得双许可。均不推荐。

## 3. 可复用的“非代码资产”

1. **PostgreSQL 官方回归语料（PostgreSQL License，不是 AGPL）**
   pgrust 的做法是 vendored 上游 `REL_18_6` 并用 `pg_regress` 跑。
   dayudb 的 `scripts/pg-regress` 已经在跑一个子集，可以改为：
   - 按需下载 PostgreSQL 16/18.6 源码包（固定 sha256），
   - 按 `docs/sql-surface.md` 的支持面挑选 `src/test/regress/sql/*.sql`，
   - 输出通过率报告（不作为全量门禁，避免把 PG 全部特性当目标）。
   这部分与 pgrust 无关，直接来自 PostgreSQL 上游，许可证兼容。

2. **PostgreSQL 隔离测试（`src/test/isolation`）**
   dayudb 已实现 `SKIP LOCKED`/`LOCK TABLE`/并发唯一约束，可以用上游 isolation spec
   验证锁语义；同样使用 PostgreSQL License 的语料。

3. **行为 oracle（内部测试，不分发）**
   CI/本地可下载 pgrust 官方二进制，用同一客户端脚本分别打 pgrust 与 dayudb，diff
   文本输出/错误码。注意：
   - 只作为内部对照，不把 pgrust 二进制或代码随 dayudb 分发；
   - 只记录“观察到的事实”（协议字段、SQLSTATE、结果），不抄其文档文本。

4. **协议行为清单（事实）**
   可作为 dayudb 协议测试的补充检查项，例如：
   - `SET` 引发 `ParameterStatus` 的时机；
   - `NoticeResponse`、`COPY` 二进制格式、`CancelRequest` 的可中断语义；
   - `ErrorResponse` 字段顺序与 `DETAIL`/`HINT`；
   - `pg_stat_activity` 列集合。
   这些与 dayudb 现有 30 个 capability 的重叠部分，可直接转成测试。

5. **设计思路（不复制实现）**
   - 线程模型 + 统一取消令牌 → 对应路线图 5.3（算子级 `statement_timeout`）；
   - 统一内存预算/内存管理器 → 对应 5.2（`work_mem` + spill）；
   - 调度器与慢查询可观测 → 对应 6.1（监控/慢查询日志）。

## 4. 与 dayudb 的边界

- dayudb 的契约仍是 `docs/compatibility.md` 的五层：协议、会话/事务、目录元数据、
  SQL/类型、明确不做；pgrust 只是另一个 PG 兼容实现，不改变该契约。
- `server_version` 目前报 `16.0`；pgrust 报 `18.6`。**不因 pgrust 升级版本号**：
  报高版本会诱导客户端启用未实现特性（现有 8.4 的“版本号伪装”风险已记录）。
- 存储格式、catalog 布局、执行器形态不追求与 pgrust 一致；迁移通过 SQL 层
  （`pg_dump` 级工具仍冻结）。

## 5. 建议的下一步

1. 扩展 `scripts/pg-regress`：固定 PostgreSQL 源码版本与 sha256，按支持面挑选回归文件，
   产出通过率报告（不阻塞 CI）。
2. 新增 `scripts/diff-oracle`（可选、内部）：配置 pgrust 二进制路径，跑同一 SQL 集合并 diff，
   只用于发现协议差异。
3. 把观察到的协议差异转成路线图输入：`NoticeResponse` 支持、`SET` 触发的
   `ParameterStatus`、取消语义（5.3）。
4. 决策项：是否支持 `NOTICE`、是否把取消从“断连”改为“中断查询”、是否调整
   `server_version`（建议保持 16.0）。

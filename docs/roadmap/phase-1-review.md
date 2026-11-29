# 阶段 1 退出评审（2026-12）

对照 `openspec/changes/2026-12-01-roadmap/design.md` §5 的三条退出标准与 A/B 支柱目标。

## 1. 退出标准核对

| 标准 | 证据 | 状态 |
| --- | --- | --- |
| 示例应用迁移跑通 | `SERIAL`/`IDENTITY`、`INSERT ... SELECT`、非递归 CTE、`t.*`、`BETWEEN`/`ILIKE`/`\|\|`、`ALTER COLUMN TYPE`、部分索引、`SKIP LOCKED`、`LOCK TABLE` 全部落地；迁移演练（Flyway/Liquibase/Django/Rails）需要外部工具链 | ◐ 语法就绪，演练待环境 |
| 静默无操作回归全绿 | `tests/silent_noop.rs`（19 条）、`tests/frozen.rs`、`scripts/check-silent`、`scripts/check-docs` 均进 CI | ✅ |
| 崩溃套件绿 | `tests/crash_suite.rs`：10 轮“提交后 abort → 重开校验”（确定性掉电模拟） | ✅（未覆盖 kill -9/磁盘满/截断 journal） |

## 2. 支柱 A（可信语义）

- `SET` 白名单：实现 `synchronous_commit`/`statement_timeout`，其余报错或只读。
- schema 限定符：`main`/`public` 等价，其他 `3F000`，目录 schema 只读。
- 声明类型约束：`VARCHAR(n)`/`CHAR(n)`/`SMALLINT`/`INTEGER`/`REAL`/`NUMERIC(p,s)` 写入校验。
- `RowDescription`：声明类型 OID/typlen/typmod，二进制格式与 OID 对齐。
- 错误字段：`DETAIL`/`HINT`，`POSITION` 为 1-based 字符位置。

## 3. 支柱 B（ORM/迁移）

| 能力 | change |
| --- | --- |
| `SERIAL`/`BIGSERIAL`/`SMALLSERIAL`、`IDENTITY` | `2026-12-02-serial-identity` |
| `INSERT ... SELECT` | `2026-12-02-insert-select` |
| 非递归 CTE | `2026-12-02-cte` |
| `BETWEEN`/`ILIKE`/`\|\|` | `2026-12-02-between-ilike-concat` |
| `t.*` | `2026-12-02-qualified-star` |
| 部分索引 | `2026-12-02-partial-index` |
| `FOR UPDATE ... SKIP LOCKED`、`LOCK TABLE` | `2026-12-02-locking` |
| `ALTER COLUMN TYPE` | `2026-12-02-alter-column-type` |

## 4. 支柱 C（容量性能，起点）

- 索引前缀裁剪：首列等值只扫描匹配前缀（`tests/index_prefix.rs`）。
- 顺序扫描成本改为按整表行数估算，选择性过滤能选中索引。
- 尚未做：哈希连接、连接重排、内存记账/spill、10 GB 包线。

## 5. 支柱 D（生产就绪）

- 默认 `max_txn_age = 300s`（可通过 `--max-txn-age 0` 关闭）。
- 并发不变量：唯一约束、序列、并发插入（`tests/concurrency.rs`）。
- `scripts/release-check`：fmt/clippy/test、全量 compat、性能基线、崩溃套件、openspec。
- 尚未做：监控/慢日志、审计轮转、快照压缩、v1–v9 升级 fixture、24h soak。

## 6. 结论与后续

阶段 1 的**代码侧退出标准已满足**；剩余项都需要外部环境：

1. ORM 迁移演练与容器化全量 compat（Docker + Flyway/Liquibase/Django/Rails）；
2. 10 GB 基准与 24h soak（数据集与长时间运行）；
3. Npgsql/pgbench、监控、审计轮转、快照压缩、升级 fixture（阶段 2/3）。

这些不阻塞进入阶段 2 的执行器工作（哈希连接、spill）。

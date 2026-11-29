# Tasks

> 本 change 只做规划。每个工作项实施时单独建立 change（携带 spec delta），
> 完成后在下面勾选并注明对应的 change 名称。

## 0. 规划基线

- [x] 0.1 归档 2026-11 的全部 23 个在途 change，spec delta 合并进 `openspec/specs/`
- [x] 0.2 修正归档后新 spec 的 Purpose（30 个 spec 全部 `--strict` 通过）
- [x] 0.3 旧计划归档到 `docs/archive/PLAN-2026-11.md`，`PLAN.md` 改为指针
- [x] 0.4 本路线图（proposal/design/tasks）

## 1. 阶段 1：可信语义

- [ ] 1.1 `SET` 白名单：`synchronous_commit`/`work_mem`/`statement_timeout`/`search_path`
      要么实现要么报错（建议 change：`set-whitelist`）
- [ ] 1.2 schema 限定符：`main`/`public` 允许，其他 `3F000`，读写一致（`schema-qualifier`）
- [ ] 1.3 类型语义执行约束（已定 Option A）：`VARCHAR(n)` 超长 `22001`/`CAST` 截断、
      `CHAR(n)` 补齐且比较忽略尾随空格、`SMALLINT`/`INTEGER` 范围 `22003`（`type-enforcement`）
- [ ] 1.4 `RowDescription` 使用声明类型 OID（`row-description-oids`）
- [ ] 1.5 协议错误补 `DETAIL`/`HINT`/`POSITION`（`error-fields`）
- [ ] 1.6 「静默无操作」回归矩阵（`silent-noop-matrix`）

## 2. 阶段 1：ORM/迁移可落地

- [ ] 2.1 `SERIAL`/`BIGSERIAL`/`SMALLSERIAL` 与 `IDENTITY`（`serial-identity`）
- [ ] 2.2 `INSERT ... SELECT`（`insert-select`）
- [ ] 2.3 非递归 CTE（`cte`）
- [ ] 2.4 `BETWEEN`、`ILIKE`、`||`、`t.*`、部分索引、`SKIP LOCKED`、`LOCK TABLE`（`sql-syntax-gaps`）
- [ ] 2.5 `ALTER COLUMN ... TYPE`（同族/可逆）（`alter-column-type`）
- [ ] 2.6 迁移演练：Flyway/Liquibase、Django、Rails（`orm-migration-drills`）
- [ ] 2.7 容器化 compat full + Npgsql/dotnet + `pgbench`（`compat-ci`）

## 3. 阶段 1：可靠性

- [ ] 3.1 崩溃/模糊测试套件：随机 kill -9、截断 journal、只读文件系统、磁盘满（`crash-suite`）
- [ ] 3.2 `scripts/release-check`（`release-check`）
- [ ] 3.3 `max_txn_age` 默认开启（`max-txn-age-default`）

## 4. 阶段 1 收尾：性能起点

- [ ] 4.1 索引前缀裁剪：`IndexScan` 只扫匹配前缀（`index-prefix-pruning`）
- [ ] 4.2 阶段 1 退出评审：示例应用迁移 + 静默矩阵 + 崩溃套件

## 5. 阶段 2：容量（未来）

- [ ] 5.1 哈希连接 + 2–4 表连接重排
- [ ] 5.2 内存记账 + `work_mem` + 排序/哈希聚合 spill
- [ ] 5.3 `statement_timeout` + 执行器检查点 + `57014`
- [ ] 5.4 基准扩展：连接、聚合、50/50 读写、32 并发、1/10 GB
- [ ] 5.5 工作负载包线定稿（数据量/并发/查询形态/延迟目标）

## 6. 阶段 3：生产收尾（未来）

- [ ] 6.1 监控：`--stats` / Prometheus 文本导出、慢查询日志
- [ ] 6.2 审计：认证失败入表、轮转/保留、`all` 模式批量写入
- [ ] 6.3 快照压缩、版本校验、恢复演练自动化
- [ ] 6.4 升级：v1–v9 元数据 fixture + 旧数据升级测试
- [ ] 6.5 `COPY CSV`、24h soak、发布门禁全量

## 7. 冻结（不做）

- 窗口函数、`ARRAY` 列/运算符、递归 CTE、`pg_dump`/`pg_basebackup`、文件级物理拷贝、
  `SERIALIZABLE`/SSI、并行/向量化、列存、多数据库、Oracle 语法、PL/pgSQL 扩张

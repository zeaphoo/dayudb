# Proposal: m1-sql-core

## Why

M0 打通了「嵌入式打开 → 单表 SQL → 提交 → 崩溃恢复」，但类型只有 4 种、没有二级索引、所有查询全表扫描，
事务隔离也只有 Fjall 默认的快照语义。要让 dayudb 具备可用性，M1 必须补齐**类型、约束、索引、隔离级别**，
并让查询能用上索引。这些能力互相依赖：没有索引，约束检查与查询计划都只能全表扫描；没有隔离级别，
索引维护在并发下无法保证正确。

## What Changes

- **类型系统**：新增 `NUMERIC(p,s)`（任意精度 decimal）、`DATE`、`TIME`、`TIMESTAMP`、`TIMESTAMPTZ`、
  `INTERVAL`、`BYTEA`；补齐比较、排序、隐式/显式转换、参数绑定与行编码。
- **约束**：新增 `CHECK`、复合 `PRIMARY KEY`、复合 `UNIQUE`；约束名可显式指定；
  NULL 在 `UNIQUE` 中视为互不相等，`CHECK` 遇 NULL 视为通过。
- **二级索引**：`CREATE [UNIQUE] INDEX` / `DROP INDEX`，支持复合列与 `ASC`/`DESC`；
  写入/更新/删除在同一事务内维护索引；索引可用于等值/范围过滤与 `ORDER BY`；`EXPLAIN` 可见计划。
- **查询计划**：规则化索引选择（前导列等值/范围、排序匹配），不引入代价模型；
  `EXPLAIN <statement>` 输出计划树，不执行语句。
- **事务与并发**：
  - `BEGIN [ISOLATION LEVEL READ COMMITTED | REPEATABLE READ]`、`SET TRANSACTION ISOLATION LEVEL ...`；
  - `READ COMMITTED`：语句级快照 + 行级写锁 + 提交时合并写入；
  - `REPEATABLE READ`：事务级快照（复用 Fjall 乐观事务），写写冲突返回 `40001`；
  - `SAVEPOINT` / `ROLLBACK TO SAVEPOINT` / `RELEASE SAVEPOINT`；
  - `SELECT ... FOR UPDATE / FOR SHARE` 行级锁，死锁检测返回 `40P01`。
- **磁盘格式**：新增索引 key 布局、新类型有序编码、Catalog 索引元数据；旧 M0 数据必须可读。
- **明确不做**：`SERIALIZABLE`（M1 返回 `0A000`）、外键、join、聚合、子查询、代价优化器、pgwire、
  在线 DDL、部分索引/表达式索引。

## Capabilities

### New Capabilities

- `secondary-indexes`：索引 DDL、索引维护、唯一性、查询计划中的索引选择与一致性保证。
- `transaction-isolation`：隔离级别语义、快照、行级锁、死锁检测、保存点与冲突错误码。

### Modified Capabilities

- `sql-core`：新增类型、`CHECK`/复合约束、`EXPLAIN` 与隔离级别语法。
- `storage-engine`：新增索引 key 布局、新类型有序编码、Catalog 元数据版本演进。
- `embedded-api`：`Value` 新增类型与类型化参数、错误码与事务行为的对外契约。

## Impact

- 新增依赖（均为纯 Rust）：`bigdecimal`（decimal 运算）、`time`（日期时间）。
- 新增 SQLSTATE：`23514`（CHECK 失败）、`40P01`（死锁）、`55P03`（锁不可用）、`0A000`（SERIALIZABLE 未支持）。
- Catalog 新增索引定义与约束定义，`type_tag` 与 version 追加；M0 数据文件必须继续可读。
- 写入路径增加索引维护，单语句写放大上升；M1 不做组提交，仅记录为 M2 优化项。
- 测试矩阵扩大：同一套 SQL 金标在 `memory` / `fjall` 两个后端上跑，索引路径与全表扫描结果必须一致。

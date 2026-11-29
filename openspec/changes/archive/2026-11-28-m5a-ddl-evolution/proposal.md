# Proposal: m5a-ddl-evolution

## Why

M4 结束时 dayudb 的 DDL 只有「建」和「删」：`CREATE/DROP TABLE`、`CREATE/DROP INDEX`。
表建好之后任何结构变更都要 `DROP TABLE` 重建，数据与统计信息全部丢失。M5 要求
「复杂业务 schema 可迁移」，迁移必然包含 `ALTER TABLE`；外键、权限、RLS、生成列、
分区这些 M5 能力也都需要「在已有表上追加约束/列」的基础设施，因此必须先把
schema 演进能力补上，否则 M5 后面的 change 无法落地。

遗留工作也一并处理：`TRUNCATE` 是运维与测试最常用的语句，当前缺失导致只能
`DELETE FROM t`（逐行扫描、逐行删索引）或 `DROP TABLE` 重建。

## What Changes

- 新增 `TRUNCATE [TABLE] name [, ...]`：清空行与索引条目，保留表定义与统计信息。
- 新增 `ALTER TABLE`：
  - `RENAME TO new_name`：表改名，并重写行 key、索引元数据中的表名。
  - `RENAME [COLUMN] old TO new`：列改名，同步主键、唯一约束、索引列与
    `CHECK`/`DEFAULT` 表达式文本。
  - `ADD [COLUMN] col type [NOT NULL] [DEFAULT expr]`：追加列并回填已有行。
  - `DROP [COLUMN] col [CASCADE | RESTRICT]`：删除列，依赖对象按 `CASCADE` 处理。
  - `ALTER [COLUMN] col SET DEFAULT expr` / `DROP DEFAULT`。
  - `ALTER [COLUMN] col SET NOT NULL` / `DROP NOT NULL`。
  - `ADD CONSTRAINT name UNIQUE (cols)` / `ADD CONSTRAINT name CHECK (expr)`。
  - `DROP CONSTRAINT name [IF EXISTS] [CASCADE | RESTRICT]`。
- Catalog 增加覆盖写入能力（`put_table` / `put_index` / 删除统计信息），保证
  `ALTER TABLE` 与 DML 在同一事务内原子生效。
- 虚拟 Catalog 视图（`pg_class`、`pg_attribute`、`info_schema`）自动反映改名与新列，
  不新增视图代码。
- 新增 `crates/dayudb/tests/m5a.rs` 覆盖上述语句的成功与错误路径。

**明确不做**（后续 change 处理）：

- 外键 `REFERENCES` 与引用完整性（`m5b-referential-integrity`）。
- 权限、RLS、生成列、分区、物化视图（M5 其余 change）。
- `ALTER COLUMN ... TYPE` 与主键增删（需要重排行 key，风险高于本轮收益）。
- `ALTER TABLE ... OWNER`、`SET SCHEMA`（尚无角色与 schema 概念）。

## Capabilities

### New Capabilities

- `schema-evolution`：表结构演进语义——`TRUNCATE` 与 `ALTER TABLE` 的行为、
  依赖对象处理、错误码与原子性保证。

### Modified Capabilities

- `sql-core`：`CREATE TABLE` 的错误码与列定义复用不变；本 change 只新增语句，
  不改变既有 DDL 语义。

## Impact

- 存储：`ALTER TABLE` 会重写受影响表的行编码与行 key（仅表改名时改 key）；
  revisioned 行编码本身不变，旧数据无需迁移。
- 事务：所有结构变更走同一个 `WriteTransaction`，失败整体回滚；执行期间对表加排他锁。
- 兼容性：psql `\d` 立即反映新结构；`pg_attribute.attnum` 按列顺序递增。
- 风险：列删除会丢失数据（不可逆）；错误码需与 PostgreSQL 对齐（`42703`、`23502`、
  `2BP01`、`42P07`），避免迁移脚本误判。
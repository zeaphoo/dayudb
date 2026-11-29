# Tasks

## 1. AST 与 Parser

- [x] 1.1 `Statement::Truncate { tables }` 与 `ALTER TABLE` 的 AST（`AlterTableAction` 枚举：`RenameTable` / `RenameColumn` / `AddColumn` / `DropColumn` / `SetDefault` / `SetNotNull` / `AddConstraint` / `DropConstraint`）；验证：`parse` 单测覆盖每种动作
- [x] 1.2 Parser 支持 `TRUNCATE [TABLE] a, b`、`ALTER TABLE t RENAME TO x`、`RENAME [COLUMN] a TO b`、`ADD [COLUMN] c type ...`、`DROP [COLUMN] c [CASCADE|RESTRICT]`、`ALTER [COLUMN] c SET DEFAULT x` / `DROP DEFAULT`、`SET NOT NULL` / `DROP NOT NULL`、`ADD CONSTRAINT n UNIQUE (...)` / `CHECK (...)`、`DROP CONSTRAINT n [IF EXISTS] [CASCADE|RESTRICT]`；验证：语法错误返回 `42601` 且带位置
- [x] 1.3 `is_schema_statement` 与 `EXPLAIN` 分支覆盖新语句；验证：`EXPLAIN ALTER TABLE ...` 返回计划行而不是 `0A000`

## 2. Catalog 覆盖写入

- [x] 2.1 `put_table` / `put_index` 覆盖写入，`delete_stats` 清理统计；验证：改名后 `get_table` 新名命中、旧名 `42P01`
- [x] 2.2 编码 round-trip 不回归：`put_table` 写入的 `Table` 与 `get_table` 读出完全相等；验证：单测断言 `Table` 全字段相等

## 3. TRUNCATE

- [x] 3.1 `TRUNCATE` 清空行与索引条目，保留表/索引定义，返回受影响行数；验证：清空后 `SELECT COUNT(*)` 为 0，索引仍可插入新行
- [x] 3.2 多表 `TRUNCATE a, b` 与不存在表 `42P01`；验证：错误路径留在事务内可回滚

## 4. 表与列改名

- [x] 4.1 `RENAME TO`：重写行 key、更新索引定义的 `table`、删除旧统计；验证：改名后按新表名查询旧数据、索引查询仍命中
- [x] 4.2 `RENAME COLUMN`：更新列名、主键、唯一约束、索引列与 `CHECK`/`DEFAULT` 文本；验证：改名后 `CHECK` 仍生效、索引查询命中
- [x] 4.3 改名冲突：目标表名已存在返回 `42P07`；目标列名已存在返回 `42701`；验证：冲突时原表不受影响

## 5. 列的增删

- [x] 5.1 `ADD COLUMN`：追加列并按 `DEFAULT` 回填已有行；`NOT NULL` 无默认值且表非空 → `23502`；`PRIMARY KEY`/`UNIQUE` → `0A000`；验证：旧数据读出新列默认值
- [x] 5.2 `DROP COLUMN`：重写行去掉该列；`RESTRICT` 下依赖索引/唯一约束/CHECK → `2BP01`；`CASCADE` 删除依赖对象；验证：删除后 `pg_attribute` 不再列出该列
- [x] 5.3 边界：删除主键列 → `2BP01`；删除不存在列 → `42703`；保留「不可删唯一列」的防御性检查（当前 PK 必存在，SQL 层不可达）

## 6. 列属性与约束

- [x] 6.1 `SET DEFAULT` / `DROP DEFAULT` 只改 Catalog，不回填已有行；验证：新插入行取默认值、旧行保持原值
- [x] 6.2 `SET NOT NULL` 前校验无 NULL → 有 NULL 返回 `23502`；`DROP NOT NULL` 直接生效；验证：校验失败时约束未改变
- [x] 6.3 `ADD CONSTRAINT ... UNIQUE` 对已有数据判重（冲突 `23505`）、`CHECK` 逐行求值（违规 `23514`）；`DROP CONSTRAINT` 删除约束，`IF EXISTS` 幂等；验证：三种路径
- [x] 6.4 主键相关操作（`DROP CONSTRAINT t_pkey`、`ADD CONSTRAINT ... PRIMARY KEY`）返回 `0A000` 并说明原因；验证：错误消息可读

## 7. 质量与文档

- [x] 7.1 新增 `crates/dayudb/tests/m5a.rs`，覆盖上述成功与错误路径；验证：`cargo test -p dayudb --test m5a`
- [x] 7.2 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 7.3 更新 `README.md` 与 `docs/compatibility.md` 的 DDL 支持矩阵与已知差异（视图 SQL 不随改名重写）
- [x] 7.4 `openspec validate 2026-11-28-m5a-ddl-evolution --strict` 通过
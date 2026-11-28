# Proposal: m5b-referential-integrity

## Why

M5 的验收标准是「复杂业务 schema 可迁移」。真实业务 schema 里表之间必然有引用关系，
没有外键就只能靠应用层保证一致性——约束丢失、`ON DELETE` 语义缺失、`pg_constraint`
里查不到 `contype='f'` 的行，ORM 与迁移工具会直接报错或静默降级。

M5a 已把「在已有表上追加约束」的基础设施（`ALTER TABLE ADD/DROP CONSTRAINT`、
依赖检测、结构变更的元数据重写）打通，外键可以在此基础上实现，不必再改存储格式。

## What Changes

- 新增外键定义与元数据：`Table` 增加 `foreign_keys`，磁盘编码版本从 3 升到 4
  （旧版本仍可解码，无需数据迁移）。
- 语法：
  - `CREATE TABLE ... col type REFERENCES t [(col)] [ON DELETE ...] [ON UPDATE ...]`
  - `CREATE TABLE ... FOREIGN KEY (cols) REFERENCES t (cols) [ON DELETE ...] [ON UPDATE ...]`
  - `ALTER TABLE ... ADD CONSTRAINT name FOREIGN KEY (cols) REFERENCES t (cols) [...]`
  - `DROP TABLE ... CASCADE`（`DROP TABLE` 新增 `CASCADE` 选项）
- 引用动作：`NO ACTION`（默认）、`RESTRICT`、`CASCADE`、`SET NULL`、`SET DEFAULT`，
  作用于 `DELETE` 与 `UPDATE` 父表。
- 完整性检查：子表 `INSERT`/`UPDATE` 必须命中父行（`23503`）；父表 `DELETE`/`UPDATE`
  按引用动作处理（`23503`、级联删改、置空、置默认）。
- DDL 约束：被引用列必须是主键或唯一约束；父表被外键引用时 `DROP TABLE` 返回 `2BP01`
  （`CASCADE` 可强制）、`TRUNCATE` 返回 `0A000`；删除被外键使用的列返回 `2BP01`；
  表/列改名同步更新外键引用。
- `pg_constraint` 补齐 `contype='f'` 行（`confrelid`/`confkey`/`confupdtype`/`confdeltype`），
  `information_schema.table_constraints`、`key_column_usage`、`referential_constraints`
  返回真实外键信息。
- 新增 `crates/dayudb/tests/m5b.rs` 覆盖上述行为。

**明确不做**：

- `DEFERRABLE` / `INITIALLY DEFERRED`（需要语句级延迟检查队列，M5 后续）。
- `MATCH FULL` / `MATCH PARTIAL`：仅实现 `MATCH SIMPLE`（任一分量为 NULL 即跳过检查）。
- 循环级联的环检测：用深度上限拒绝过深级联，不做图分析。
- 子表外键列的隐式反向索引：父表删改时扫描子表，性能优化留到 M7。

## Capabilities

### New Capabilities

- `referential-integrity`：外键定义、引用动作、DML 检查、DDL 依赖规则与元数据投影。

## Impact

- 磁盘格式：`Table` 编码版本 3 → 4，新增外键段；旧版本解码路径保留。
- 性能：父表 `DELETE`/`UPDATE` 需要扫描引用它的子表（无反向索引），单机小表可接受。
- 兼容性：`pg_constraint` 从「只有 p/u/c」扩展到含 `f`，psql `\d` 会显示
  `FOREIGN KEY ... REFERENCES ...`，JDBC `getImportedKeys` 可工作。
- 风险：级联删除会连锁修改多张表，必须在同一事务内完成；深度上限用于防止环导致栈溢出。
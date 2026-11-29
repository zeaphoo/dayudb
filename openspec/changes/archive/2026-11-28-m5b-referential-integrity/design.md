# Design: m5b-referential-integrity

## Context

M5a 之后 DDL 已经能原地修改表结构，但没有跨表引用。当前相关代码：

- `crates/dayudb-catalog/src/lib.rs`：`Table`（列、主键、唯一约束、CHECK）、
  `encode_table`/`decode_table`（版本 3），`list_tables` 供全库扫描。
- `crates/dayudb-sql/src/exec.rs`：`insert` / `update` / `delete` 逐行处理并维护索引；
  `drop_table`、`drop_column`、`rename_table`、`rename_column`、`truncate` 已实现依赖检测骨架。
- `crates/dayudb-sql/src/catalog_views.rs`：`virtual_constraints` 把主键/唯一/检查投影为
  `pg_constraint` 行与 `information_schema` 行。

行数据按列序号编码，父表查找可以用「编码后的主键 key」直接命中，也可以用扫描。

## Goals / Non-Goals

**Goals:**

- 外键在 DML 上真正生效：子表写入必须命中父行，父表删改按动作传播。
- 外键定义可查询（`pg_constraint`/`information_schema`），psql `\d` 能显示。
- DDL 不会静默破坏引用关系：`DROP TABLE`/`DROP COLUMN`/`TRUNCATE` 按 `2BP01`/`0A000` 拒绝。
- 旧版本数据目录可直接打开（编码版本兼容）。

**Non-Goals:**

- 延迟约束（`DEFERRABLE`）、`MATCH FULL/PARTIAL`、外键列自动索引、环形级联的图分析。
- 跨 schema/数据库引用（当前只有 `main`）。

## Decisions

### D1. 外键存进 `Table`，编码版本 3 → 4

`Table` 增加 `foreign_keys: Vec<ForeignKey>`；`encode_table` 写版本 4，在末尾追加外键段：

```
u16 fk_count
  str name
  u16 columns_count, str...          子表列
  str referenced_table
  u16 ref_columns_count, str...      父表列
  u8 on_delete, u8 on_update         动作 tag：a/r/c/n/d
```

`decode_table` 用 `max_version = 4`，`version >= 4` 才读外键段。旧数据（v3）读出来
`foreign_keys` 为空，行为不变。

### D2. 引用动作的 tag 与语义

| 动作 | tag | `DELETE` 父行 | `UPDATE` 父行被引用列 |
| --- | --- | --- | --- |
| `NO ACTION` | `a` | 有子行则 `23503` | 有子行则 `23503` |
| `RESTRICT` | `r` | 同 `NO ACTION`（不延迟） | 同左 |
| `CASCADE` | `c` | 删除子行 | 用新值更新子行 |
| `SET NULL` | `n` | 子外键列置 NULL（若子列为 `NOT NULL` 则 `23502`） | 同左 |
| `SET DEFAULT` | `d` | 子外键列置默认值（无默认则 NULL） | 同左 |

`NO ACTION` 与 `RESTRICT` 在当前实现里等价（没有语句级延迟），文档写明差异仅为语义预留。

### D3. 父行查找：主键快路径 + 扫描回退

`parent_exists`：

- 若 `referenced_columns` 与父表主键完全一致（顺序无关），用 `row_key(parent, 值)` 直接
  `tx.get`，O(1)；
- 否则扫描父表逐行比较编码后的键部分。

父表侧找子行只能扫描子表（没有反向索引），在 `list_tables` 上遍历所有含外键的表，
按 `referenced_table` 过滤。规模上限由 M5 的定位承担，M7 再考虑反向索引。

### D4. 级联用深度上限防环

`enforce_children` 递归处理「子行也是别人的父行」的情形（连锁级联）。深度超过 16 返回
`0A000`（`foreign key cascade depth exceeded`），避免自引用环把栈打穿；不做环的图分析。

### D5. 外键合法性在 DDL 时校验

`ADD CONSTRAINT`/`CREATE TABLE` 创建外键时校验：

- 子表列存在、数量与父表列一致；
- 父表存在，父表列存在；`references t` 不写列时取父表主键；
- 对应列类型必须完全相同（否则 `42804`）；
- 父表列必须是主键或某个唯一约束的完整列组（否则 `42830`
  `there is no unique constraint matching given keys for referenced table`）；
- `SET NULL` 不在 DDL 期拒绝 `NOT NULL` 列（与 PostgreSQL 一致），运行期置空失败返回 `23502`；
  `SET DEFAULT` 的默认值同样在运行期求值，默认值行不存在时返回 `23503`。

### D6. DDL 依赖规则

| 操作 | 行为 |
| --- | --- |
| `DROP TABLE` 被其他表引用 | `2BP01`；`CASCADE` 删除引用方的外键定义 |
| `DROP TABLE` 引用其他表 | 直接删除，自己的外键随表消失 |
| `TRUNCATE` 被其他表引用 | `0A000`（与 PostgreSQL 一致，`CASCADE` 未实现） |
| `DROP COLUMN` 被自己或其他表外键使用 | `2BP01`；`CASCADE` 删除对应外键（跨表的也删） |
| `RENAME COLUMN` | 更新本表外键的子列名、其他表外键中的父列名 |
| `RENAME TABLE` | 更新其他表外键的 `referenced_table` 与本表自引用 |

### D7. 元数据投影

`VirtualConstraint` 增加 `referenced_table`/`referenced_columns`/`on_delete`/`on_update`，
`pg_constraint` 为 `f` 类约束填 `confrelid`、`confkey`、`confupdtype`、`confdeltype`；
`information_schema.referential_constraints` 由空集改为真实行；
`table_constraints` 与 `key_column_usage` 复用同一投影。

## Risks / Trade-offs

- [父表删改全表扫描] → 单机、M5 目标规模可接受；M7 引入子表外键列索引或反向指针。
- [级联顺序与 PostgreSQL 不完全一致] → 逐行处理而非语句末统一检查；`NO ACTION` 与
  `RESTRICT` 行为等价，文档记录。
- [编码版本提升] → 只增不改，v3 数据可读；跨版本写回后旧二进制无法读新目录（预期）。
- [环级联被深度上限拒绝] → 宁可报 `0A000` 也不做不确定的图分析。
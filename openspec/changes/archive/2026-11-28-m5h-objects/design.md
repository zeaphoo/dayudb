# Design: m5h-objects

## Goals / Non-Goals

**Goals:**

- 生成列在 `INSERT`/`UPDATE` 后始终与表达式一致，且不能被显式写入。
- 物化视图数据可持久化、可刷新、可删除，读取语义与普通表一致。
- 老数据目录可直接打开（编码只追加）。

**Non-Goals:**

- 分区、`JSONB`、新类型、增量刷新、并发刷新。

## Decisions

### D1. 生成列存在 `Column.generated`

`Table` 编码版本 6 → 7，在表尾追加「生成列段」：`u16 count + (u16 column_index, str expr)*`。
写入路径在 `coerce` 之后统一求值生成列；显式指定生成列为目标时返回 `428C9`
（`INSERT` 目标列、`UPDATE` 赋值列两处检查）。

### D2. 物化视图是独立对象，不伪装成表

现有的表存储要求主键，而物化视图的查询结果通常没有主键。因此物化视图不复用表：
元数据存 `!cat/mv/{name}`（名字 + 定义 SQL + 列），行存 `/mv/{name}/r/{序号}`。
`load_relation` 在表查找之前先查物化视图，用 `decode_row_columns`（从 `decode_stored_row`
抽出）解码。这样既不破坏表/索引/权限路径，也不需要给存储层引入「无主键表」。

### D3. 刷新 = 重算 + 整体替换

`REFRESH` 执行定义查询，删除旧的 `mv/{name}/r/*`，写回新行，并更新元数据里的列信息
（查询输出可能因 DDL 变化）。刷新在同一事务内完成，失败则回滚。

### D4. 元数据投影

`pg_class` 为物化视图输出 `relkind = 'm'`；新增 `pg_matviews(schemaname, matviewname,
matviewowner, ispopulated, definition)`。`pg_matviews.definition` 直接给出定义 SQL。

## Risks / Trade-offs

- [物化视图没有权限模型] → 当前所有会话可读（与虚拟 Catalog 视图一致），后续接入表级权限。
- [刷新是 O(n) 全量重算] → 与 PostgreSQL 的 `REFRESH`（非并发）一致。
- [生成列表达式每次写入都解析] → 与函数体一致，M7 可缓存计划。

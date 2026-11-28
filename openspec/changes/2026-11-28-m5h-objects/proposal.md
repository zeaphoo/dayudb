# Proposal: m5h-objects

## Why

M5 还差「生成列」与「物化视图」两块。生成列是业务里最常见的派生字段（金额 = 单价 × 数量），
没有它只能靠触发器或应用层维护；物化视图则是报表类场景的标配。
两者都不需要改存储引擎，可以在现有 Catalog + 行编码之上实现。

## What Changes

- 生成列：`CREATE TABLE ... col type GENERATED ALWAYS AS (expr) STORED`；
  写入时由系统计算，显式写入返回 `428C9`；`INSERT`/`UPDATE` 都会重算；可引用其它列（含 NULL）。
- 物化视图：`CREATE MATERIALIZED VIEW [IF NOT EXISTS] name [(cols)] AS SELECT ...`、
  `REFRESH MATERIALIZED VIEW name`、`DROP MATERIALIZED VIEW [IF EXISTS] name`。
  数据物化在 `!cat/mv/{name}` 元数据 + `/ns/main/db/main/mv/{name}/r/{seq}` 行前缀下；
  读取走独立分支，不参与表的行/索引/权限体系（当前按超级用户/所有人可读）。
- 元数据：`pg_class.relkind = 'm'`、新增 `pg_matviews` 视图。
- 新增 `crates/dayudb/tests/m5h.rs`。

**明确不做**：分区表、`JSONB` 运算符与路径索引、`UUID`/`ARRAY`/`ENUM`/`DOMAIN`（后续 change）；
`REFRESH ... CONCURRENTLY`、物化视图索引与增量刷新、生成列上的索引（自动可用但未专门测试）。

## Capabilities

### New Capabilities

- `objects`：生成列与物化视图的语义与元数据投影。

## Impact

- 磁盘格式：`Table` 编码版本 6 → 7（追加生成列段）；新增 `!cat/mv/` 元数据类型。
- 执行：`INSERT`/`UPDATE` 增加生成列计算与写入校验；`load_relation` 新增物化视图分支。
- 兼容性：psql `\d` 能看到物化视图；`pg_matviews` 可查询。

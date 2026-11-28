# Design: m6-backup-and-monitoring

## Context

- 存储层没有 checkpoint API，物理拷贝必须让实例静默。
- 现有前端口径已经能表达 schema 的全部内容（`CREATE TABLE`、`ALTER TABLE ... ADD CONSTRAINT`、
  `CREATE POLICY`、`GRANT` 等），因此「导出 SQL + 用同一套 SQL 还原」是成本最低且可验证的路径。
- `Session` 没有对外身份，但已有 pid 概念可用作活动登记表主键。

## Goals / Non-Goals

**Goals:**

- 逻辑备份覆盖 schema 的全部要素，恢复后行为（约束、RLS、权限、索引、序列、视图）一致。
- 备份在线执行且一致性可解释（单个读事务）。
- 恢复原子：失败不留下半套数据。
- `pg_stat_activity` 能反映连接与当前查询。

**Non-Goals:**

- 物理备份/PITR/增量备份、在线 DDL、审计日志。

## Decisions

### D1. 导出顺序：角色 → 序列 → 表 → 数据 → 索引 → 外键 → 序列值 → 视图 → 授权

- 角色必须最先，否则后面的 `OWNER TO` / `GRANT` 找不到角色。
- 数据在索引之前，避免每行插入都维护索引（当前实现无论如何都会维护，但顺序仍更自然）。
- 外键在数据之后：避免表之间的插入顺序依赖，且大表导入不受外键检查拖慢。
- 序列 `setval` 在主事务提交后执行：序列操作走独立写事务，事务内看不到未提交的 DDL。
- 视图最后建：视图 SQL 可能引用任意表/视图。

### D2. 一致性来自读事务

`dump` 用 `database.engine.begin_read()` 取一次快照来读 Catalog，再用同一引擎上的会话查询数据。
Fjall 的读快照保证两种情况都看到同一版本；期间的写入不会进入备份。

### D3. 恢复用一个事务包裹

`restore` 先 `BEGIN`，逐条执行，最后 `COMMIT`；任一条失败则 `ROLLBACK` 并返回原始 SQLSTATE 与语句文本。
脚本里的 `BEGIN`/`COMMIT` 会被忽略（由恢复器自己控制事务边界）。

### D4. `pg_stat_activity` 用进程内登记表

`dayudb-sql::activity` 维护 `pid → {user, state, query, backend_start}`：
`Session::new` 登记、`Drop` 注销、`execute` 期间标记 `active` 并记录 SQL 文本。
监视视图只读快照，重启后清空——与 PostgreSQL 的统计视图语义一致。

### D5. `n_live_tup` 用实时扫描

`pg_stat_user_tables.n_live_tup` 目前按行前缀扫描计数（O(n)）。没有后台统计收集器，
实时值比陈旧的估算更符合预期；大表上建议以后加维护计数（记录在 M7 的性能工作里）。

## Risks / Trade-offs

- [备份期间大表全量扫描] → 在线可接受；后续可加分区导出。
- [恢复脚本里的 `setval` 与事务顺序] → 已显式延后到提交后，并在文档中说明。
- [统计视图在测试并行时互相可见] → 测试按 `pid` 过滤，不依赖全局计数。
- [逻辑备份不包含 Fjall 内部状态] → 需要物理一致性时走后续的物理备份 change。

# Design: 无主键表（隐藏 rowid）

## 1. 现状（代码事实）

- `create_table` 在 `primary_key.is_empty()` 时直接返回 `0A000`。
- 行 key 由 `row_key(table, values)` 生成：按 `primary_key_indices()` 取列值，
  `encode_key([...])` 后拼到 `catalog::row_prefix(table)`。
- `extract_pk(table, key)` 只是剥掉表前缀，返回“行键后缀”（当前=主键编码）。
- 索引项 `index_entry_key(index, encoded_values, pk)` 的 `pk` 片段就是 `extract_pk` 的结果。
- 点查 `point_lookup_key` 依赖主键列的等值条件；无主键时返回 `None`（本来就会退化为扫描）。
- CDC 记录的是最终 key（含主键编码），物理快照保存原始 KV；逻辑 dump 按表行导出。
- `Table` 元数据编码已支持空 `primary_key`，旧版本只是禁止创建。

## 2. 方案选择

| 方案 | 结论 |
| --- | --- |
| 隐藏 rowid（本方案） | ✅ 与 LSM/Fjall 的 key-value 模型最贴合；无需页/槽位概念 |
| PG `ctid`（block,offset） | ❌ Fjall 没有堆页；实现等于自建页管理器 |
| 自动生成 UUID 主键 | ❌ 宽、随机写放大、与现有整数 key 编码不一致 |
| 全局单调 rowid | ❌ 单点热点；改为**每表**计数器 |
| 行值里塞隐藏列 | ❌ 改变行编码/列数，`SELECT *`、备份都要特殊处理 |

## 3. 行键布局与分配

```
row_prefix(table) = /ns/main/db/main/tb/<table>/
row_key           = row_prefix + encode_key([KeyPart::Int(rowid)])
```

- `rowid` 为表内单调递增 `i64`（从 1 开始），仅存在于 key 中，不属于列。
- 有主键表：`row_key = row_prefix + encode_key(pk parts)`（现状不变）。
- 索引项 key 的 `pk` 片段统一为“行键后缀”（rowid 或主键编码），
  因此 `extract_pk` 重命名为 `extract_row_suffix` 即可复用。
- 元数据 key：`!cat/rid/<table>` → 8 字节大端计数器（已分配的最大值）。
  - 插入时在**同一写事务**内读计数器、+1、写回；
  - 写事务开始前对目标表加**排他表锁**（与“跨行唯一约束”路径一致），
    避免两个事务读同一旧值导致 Fjall `Conflict`；
  - 备选：复用隐藏序列 + 全局序列锁；但会多一次事务，先不选。

## 4. 各路径的改造

### 4.1 建表
- 允许 `primary_key` 为空；不再创建 pkey 索引（本来也没有）。
- 初始化 `!cat/rid/<table> = 0`（不预分配）。
- 分区表（`PARTITION BY` / `PARTITION OF`）无主键 → `0A000`（阶段 1 限制）。

### 4.2 INSERT
- 无主键：分配 rowid → `row_key`；跳过“主键冲突”分支；`ON CONFLICT`
  只按唯一索引/唯一约束匹配（与现有 `find_unique_conflict` 一致，但它会先查
  `unique_column_groups` 和 `tx.get(row_key)`，需跳过 pkey 部分）。
- 索引维护：`write_index_entries` 的 `pk` 用 rowid 后缀。
- `RETURNING` 不返回 rowid；`INSERT ... DEFAULT VALUES` 正常。

### 4.3 UPDATE / DELETE
- 无主键：行键不变，删除现有 `new_key != key` 的主键变更逻辑；
  索引维护用旧/新行值与同一 rowid。
- `UPDATE` 的 `WHERE` 没有点查（`point_lookup_key` 返回 `None`），走扫描；
  后续可选 `ctid = '...'` 点查。

### 4.4 TRUNCATE / DROP
- `TRUNCATE`：删除行后把计数器重置为 0（无外部引用，安全）。
- `DROP TABLE`：删除 `!cat/rid/<table>`。
- `ALTER TABLE ... ALTER COLUMN TYPE`：无主键时不再拒绝；重建索引时用 rowid 后缀。

### 4.5 索引、约束、外键
- 二级索引/唯一索引/部分索引全部以 rowid 为后缀，无需结构变化。
- 外键：目标表仍必须有唯一约束（PK 或 UNIQUE）；无主键表可作为**引用方**。
- `MERGE`：目标必须能唯一匹配；无主键表若无唯一约束 → `0A000`（PG 同理）。

### 4.6 CDC / 备份 / 恢复
- 变更日志记录最终 key（含 rowid）；同库 replay 原样可用。
- 物理快照保存原始 KV（rowid 与计数器都在），恢复后一致。
- 逻辑 dump：按表行导出，恢复时重新分配 rowid；索引/外键按值重建。
- `max_txn_age`/审计/RLS/触发器不感知 rowid。

### 4.7 目录与协议
- `SELECT *`、`t.*`、`RETURNING *` 列集合不变（rowid 不是列）。
- `pg_index` 无 pkey 条目；`information_schema` 正常。
- 不提供 `ctid`/`tableoid`；文档标注“无物理 ctid”。

## 5. 并发与崩溃

- 同一张无主键表的并发 INSERT：表级排他锁串行化，计数器单调；
- 与有主键表并发：互不影响；
- 崩溃：计数器与行在同一事务，rollback 后计数器回退；已提交的 rowid 不复用；
- 长事务/锁等待沿用现有 `max_txn_age`/`55P03`。

## 6. 兼容性与迁移

- **无需元数据版本升级**：`primary_key` 为空即可判定 rowid 表；
  旧库不可能存在空主键表（旧版本禁止创建）。
- 新代码读取旧表：主键路径完全不变。
- 从 PG 迁移：无主键表可直接建；`pg_dump` 逻辑导入本就按行插入。
- 限制：分区表、`MERGE` 无唯一约束、`ctid` 查询暂不支持（明确报错）。

## 7. 测试矩阵

| 类别 | 用例 |
| --- | --- |
| DDL | 建无主键表；`DROP`；`TRUNCATE` 后 rowid 从 1 重新开始 |
| DML | 插入/更新/删除；`SELECT *` 列数；`RETURNING *` |
| 索引 | 二级索引、唯一索引、部分索引；`ON CONFLICT` |
| 约束 | 外键（无主键表作为子表）；`UNIQUE` |
| 辅助 | `COPY` 文件、触发器、RLS、视图、`ALTER COLUMN TYPE` |
| 备份 | 逻辑 dump/restore、物理快照、CDC replay |
| 并发 | 多连接插入计数正确、无重复 rowid；崩溃后重开一致 |
| 目录 | `pg_index` 无 pkey；`information_schema` 行数 |
| 回归 | 上游 `test_setup` 不再卡在 `CHAR_TBL` |

## 8. 实施顺序与估时

1. **M** 计数器 + 建表/插入（最小可用：建表、插入、查询）；
2. **M** 更新/删除/截断/删表 + 索引维护；
3. **S** `COPY`、触发器、RLS、`ALTER TYPE` 回归；
4. **M** 备份/CDC/物理快照测试与修复；
5. **S** 并发/崩溃测试、文档、删除 `0A000`、归档。

风险最高的是第 2 步（所有行键假设的审计）与第 4 步（CDC/恢复）。

## 9. 验收（实施时转成 spec delta）

- 无主键表可建、可增删改查；`SELECT *` 不暴露 rowid；
- 唯一索引/部分索引/外键/触发器/RLS/`COPY` 正常；
- 逻辑 dump/restore 与物理快照恢复后行集合一致；
- 并发插入无重复 rowid、无 `40001`（表级锁串行化）；
- `TRUNCATE` 重置 rowid；`DROP` 清理计数器；
- 分区表无主键、`MERGE` 无唯一约束、`ctid` 查询返回明确错误。

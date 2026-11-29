# Design: m5e-dml-extensions

## Context

`insert` / `update` / `delete`（`crates/dayudb-sql/src/exec.rs`）逐行处理并维护索引，返回
`QueryResult { affected }`，没有结果列。冲突目前直接报 `23505`。行过滤/校验的复用点是
`update_child_row`（含 NOT NULL、CHECK、唯一性、外键、索引与行级安全传播）。

## Goals / Non-Goals

**Goals:**

- `RETURNING` 在三种 DML 上都可返回表达式、别名与 `*`。
- `ON CONFLICT` 支持主键/唯一约束/唯一索引冲突，`DO NOTHING` 与 `DO UPDATE`。
- `DO UPDATE` 与普通 `UPDATE` 共享校验路径，不产生「绕过约束」的入口。

**Non-Goals:**

- `MERGE`、按约束名指定冲突目标、`RETURNING OLD/NEW`。

## Decisions

### D1. `RETURNING` 是「行投影」，不是新的算子

`push_returning` 用表列元数据构造 `Env`，对每个受影响行求值表达式，累加到
`result_columns` / `result_rows`。列名规则与 `SELECT` 一致：别名 > 列名 > `?column?`；
类型用现有的 `static_type` 推断。DML 无 `RETURNING` 时返回空列/空行，保持旧契约。

### D2. 冲突判定按「主键 → 唯一约束 → 唯一索引」顺序

`find_unique_conflict` 返回第一处冲突的 `(row_key, 已有行)`：

- 主键冲突由调用方先判断（可以直接 `get` 命中）；
- 唯一约束按列值比较（NULL 值不判重，与索引语义一致）；
- 唯一索引复用 `first_index_entry` 的编码键查找。

### D3. `DO UPDATE` 的环境包含目标行与 `excluded`

`excluded` 用 `ColumnMeta.qualifier` 表示，因此不需要改求值器：

```text
columns = [ {qualifier: Some(table), name: "score"}, ..., {qualifier: Some("excluded"), name: "score"} ]
row     = [ 已有行..., 新行... ]
```

于是 `score`、`t.score`、`excluded.score` 三种写法都能解析；`WHERE` 过滤器用同一个环境。

### D4. 更新已有行复用 `update_child_row`

`update_child_row` 已经是「写一行的完整正确路径」：校验行、外键、唯一约束/索引、
必要时改行 key、维护索引、向外传播级联。`DO UPDATE` 直接调用它，避免出现第二套写路径。

### D5. 原子性

`DO UPDATE` 中任一步失败（CHECK、唯一、外键、RLS）都会让整条语句在事务内回滚，
与普通 `INSERT`/`UPDATE` 一致；测试覆盖「语句失败后原行不变」。

## Risks / Trade-offs

- [`DO NOTHING` 掩盖了本应暴露的冲突] → 与 PostgreSQL 一致，显式写法由用户选择。
- [唯一冲突扫描是 O(n)] → 已有唯一约束检查与 `CREATE UNIQUE INDEX` 也是同样的扫描；
  M7 的性能工作再优化。
- [冲突目标列在 `ON CONFLICT (cols)` 中未校验] → 仅作为提示，实际按真实约束判定；
  文档说明。

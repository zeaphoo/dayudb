# Design: m2-relational-queries

## Context

见 `proposal.md`。M1 的执行器是单表火山模型：`SeqScan/IndexScan → Filter → Project → Sort → Limit`，
事务与锁管理器已就绪。M2 要引入多表与嵌套查询，必须先把「作用域、计划、算子」三者分开，
否则 join 条件、相关子查询和聚合会把 `exec.rs` 变成不可维护的单体。

约束：

1. 没有统计信息与代价模型（M3），计划选择只能基于规则。
2. 哈希表必须可被 join / aggregate / distinct / set op 复用。
3. 子查询与外层共享事务快照与锁，不能另开事务。

## Goals / Non-Goals

**Goals:**

- 把执行器拆成 `binder`（名字解析）、`planner`（逻辑→物理）、`operators`（算子）三部分。
- 所有算子基于同一 `Row` 流接口，支持 `EXPLAIN` 打印计划树。
- 相关子查询用参数化重执行实现，语义正确优先于性能。
- TPC-H 22 条查询中至少 10 条能正确执行。

**Non-Goals:**

- 不做代价模型、统计信息、join 重排（M3）。
- 不做窗口函数、CTE、`LATERAL`（M3/M5）。
- 不做聚合/哈希连接落盘（M5）。
- 不做并行执行（M7）。
- 不做视图依赖追踪与 `CASCADE`。

## Decisions

### D1. 执行器分层

```
parser → AST → binder（作用域/列解析/类型检查）→ LogicalPlan
      → planner（规则化物理选择）→ PhysicalPlan → operators（Row 流）→ 结果
```

- `binder` 产出带列引用的计划，后续不再出现字符串列名（除输出别名）。
- `PhysicalPlan` 是枚举，算子持有子计划；`EXPLAIN` 直接遍历它。
- 保留 M1 的 `BufferedTxn` 作为唯一数据源，算子只读 `ReadTransaction`，写入仍走原 DML 路径。

### D2. FROM 树与作用域

- `FROM` 解析为 `TableRef | Derived | Join` 树；逗号连接等价于 `CROSS JOIN`。
- 每个 `TableRef` 有可选别名；无别名时用表名。
- 作用域是链表：当前查询块 + 外层相关作用域；未限定列先在当前块找，找不到再逐层向外。
- 重名 MUST 报 `42702`；限定名未知报 `42P01`/`42703`。
- `USING` 合并同名列，输出顺序为：合并列在前，其余列按左表、右表顺序。

### D3. 连接执行

- 等值连接（`ON a.x = b.y` 且两侧分属不同输入）→ `HashJoin`：右侧建哈希表，左侧探测。
- 非等值/无条件 → `NestedLoopJoin`。
- 外连接：哈希表记录匹配标记；`LEFT` 输出未匹配左行 + NULL 右列；`RIGHT` 对称；
  `FULL` 在左连接结果后补未匹配右行。`NULL` 不参与等值匹配。
- `USING` 在计划层转换为等值条件 + 输出列合并（`COALESCE` 语义）。
- 没有统计信息，`HashJoin` 固定右侧为构建侧；join 顺序保持 FROM 顺序，不重排。

### D4. 聚合与 DISTINCT

- `HashAggregate`：分组键为 `Vec<Value>`，NULL 作为独立键。
- 聚合状态：`COUNT`、`SUM`（`BIGINT → NUMERIC`，`NUMERIC/DOUBLE` 保持）、`AVG`（`NUMERIC` 或 `DOUBLE`）、
  `MIN/MAX`（按 `Value::compare`）。
- 无 `GROUP BY` 时使用单组状态，空输入也输出一行。
- `HAVING` 在聚合后过滤。
- `DISTINCT` 用哈希集合去重，`NULL` 视为相等；`DISTINCT` 在投影后、排序前执行。

### D5. 子查询

- **非相关子查询**：首次求值后缓存结果（`Vec<Value>` 或标量），同一查询内复用。
- **相关子查询**：把外层列绑定为参数，对内层计划逐行重执行；`EXISTS` 可短路。
- **标量子查询**：0 行 → NULL；>1 行 → `21000`；列数 ≠ 1 在绑定期报 `42601`。
- **IN/NOT IN**：构建哈希集合，含 NULL 时按三值逻辑返回 UNKNOWN。
- **派生表**：物化为临时行集合，再作为扫描输入；M2 不支持下推与合并。

### D6. 集合运算

- 两个分支列数必须相同（否则 `42601`），类型按 `BIGINT < NUMERIC < DOUBLE < TEXT` 规则统一。
- `UNION`：哈希去重；`UNION ALL`：直接拼接。
- `INTERSECT` / `EXCEPT`：按多重集计数实现 `ALL`，非 `ALL` 输出计数 > 0 的值。
- 集合运算结果再套 `ORDER BY` / `LIMIT` / `OFFSET`。

### D7. 视图

- Catalog 保存视图名、列别名、定义 SQL（原文）与创建时的依赖表名（仅用于诊断）。
- 绑定时重新解析定义 SQL，包装成派生表；列别名按位置覆盖。
- 视图定义在查询时展开，因此基表结构变化会在下次查询时报错。
- 递归检测：展开栈中出现同名视图 → `42P17`。
- `DROP TABLE` 不检查视图依赖；查询失效视图返回 `42P01`。

### D8. 序列

- Catalog 新增 `/!seq/{name}`，值为 `start/current/increment/min/max/cycle/called`。
- `nextval` 流程：锁序列键 → 读取状态 → 计算下一个值 → **独立写事务提交** → 返回值。
  使用 `LockManager` 保证进程内原子性；序列值不受外层事务影响。
- `currval` 存在 Session 本地 map 中；`setval` 更新 Catalog 并标记 `called = true`。
- 边界：无 `CYCLE` 到达 min/max → `55000`；有 `CYCLE` 回到另一端。
- 序列值不做缓存（M2），每次 `nextval` 一次锁 + 一次提交。

### D9. 列默认值

- `Column.default: Option<String>`（SQL 表达式文本）存入 Catalog v3。
- `INSERT` 省略列时解析并求值默认表达式；`DEFAULT` 关键字也走同一路径。
- 显式 NULL 不替换默认值。
- 默认表达式可调用 `nextval`，逐行求值；其他函数调用在 M2 仍返回 `0A000`。

### D10. Catalog v3

表元数据 version=3，在 v2 后追加：

```
u16 default_count
  每条: u16 column_index | u16 expr_len | expr
```

视图元数据 `VIEW_TYPE=4`：name、列别名、定义 SQL、依赖表名列表。
序列元数据 `SEQUENCE_TYPE=5`：name 与状态字段。
解码保留 v1/v2 分支；未知版本返回 `XX000`。

### D11. EXPLAIN

计划树节点：`HashJoin` / `NestedLoopJoin` / `HashAggregate` / `Distinct` / `SetOp` /
`Subquery` / `Values` / `Project` / `Filter` / `Sort` / `Limit` / `SeqScan` / `IndexScan`。
输出缩进树，join 标注 `on` 条件列，聚合标注分组列；不输出估算行数（M3 才有）。

## Risks / Trade-offs

- [哈希连接/聚合占用内存无上限] → M2 明确限制；超过 `work_mem` 暂不落盘，文档标注风险，M5 补 spill。
- [相关子查询 O(n²)] → 语义优先；M3 引入去相关与索引。
- [规则化 join 顺序可能很差] → 明确「不重排」，M3 用统计信息与 DP 解决。
- [序列每次 nextval 一次提交] → 吞吐受限；M2 先保证正确，M5 评估缓存与批量预取。
- [视图展开不做依赖检查] → 失效视图报 `42P01`，M6 在线 DDL 时再引入依赖图。
- [集合运算类型统一规则简单] → 文档化，M3 与类型系统一起细化。

## Migration Plan

Catalog v2 → v3 追加字段，无需重写：旧表默认值为空、无视图/序列。v1/v2 解码分支保留。
回滚到 M1 不承诺（v3 新元数据不可读）。

## Open Questions

- `SUM(BIGINT)` 是否固定返回 `NUMERIC(38,0)`，还是按 `SUM` 实际位数扩展。
- 序列是否需要在 M2 提供 `CACHE n`（当前每次提交，先不做）。
- 派生表是否在 M2 就做投影/谓词下推（倾向不做，M3 统一处理）。

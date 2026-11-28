# Design: m5k-partitions

## Decisions

### D1. 分区元数据独立于 `Table`

新增两个 Catalog 对象，避免再动 `Table` 编码：
- `!cat/pk/{parent}` → `PartitionKey { table, column, kind }`
- `!cat/pt/{child}` → `PartitionChild { child, parent, kind, from, to, values }`

子表本身仍是一张普通 `Table`（同样有列/主键/CHECK），因此 DML、索引、RLS、触发器全部复用。

### D2. 路由在行值算完之后做

`insert` 先按原有逻辑算出完整的一行值（默认值、生成列、类型转换），再判断表是否有分区键：
有则按分区键选子表，把整行包成 `Expr::Literal` 列表递归调用 `insert(子表)`。
这样路由不需要理解表达式，也不会重复实现约束校验。

没有匹配分区时返回 `23514`（与 PostgreSQL 的「no partition of relation ... found for row」一致）。

### D3. 子表带边界 CHECK

`CREATE TABLE ... PARTITION OF` 会在子表上追加一条 CHECK：
- RANGE：`col >= (from) AND col < (to)`
- LIST：`col IN (v1, v2, ...)`

因此**直接**写子表也会被边界拦住（测试覆盖）。边界值按 SQL 字面量文本存进 Catalog，
路由时用现有表达式求值得到 `Value` 再比较。

### D4. 读取合并、TRUNCATE/DROP 连带

- `load_relation` 发现父表有分区键 → 依次扫描子表并合并行（跳过父表自身的前缀）。
- `TRUNCATE` 先把父表展开成「父 + 子」再去重清空。
- `DROP TABLE` 父表若有子分区：默认 `2BP01`，`CASCADE` 递归删除子表。
  删除任意表时都会清理 `!cat/pk` / `!cat/pt` 条目。

### D5. 备份顺序

父表 → 子表（`PARTITION OF`）→ 数据（只导出父表）→ 索引 → 外键 → 视图 → 授权。
数据只从父表导出，避免「父表 SELECT 已包含子表行」导致的重复插入。

## Risks / Trade-offs

- [无分区裁剪] → 父表查询扫描所有子分区；记录为后续优化（需要在谓词层拿到边界）。
- [父表唯一约束不是全局的] → 各子表独立成立，与 PostgreSQL 相同限制。
- [边界值以文本存储并每次求值] → 插入时每个分区多一次表达式求值；分区数少时可接受。

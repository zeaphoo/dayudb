# Design: m5a-ddl-evolution

## Context

当前 DDL 只有创建与删除：`create_table` / `drop_table` / `create_index` / `drop_index`
（`crates/dayudb-sql/src/exec.rs`），Catalog 只提供 `create_table` / `drop_table` 与
`create_index` / `drop_index`（`crates/dayudb-catalog/src/lib.rs`），没有「原地修改」入口。

行的磁盘形态与 schema 强耦合：

- 行 key = `/ns/main/db/main/tb/{table}/id/{encoded_pk}`，表名是 key 的一部分。
- 行 value = revisioned(ROW_TYPE, 1) + 行编码，cell 数量必须等于 `table.columns.len()`
  （`decode_stored_row` 会校验，不匹配返回 `XX000`）。
- 索引条目 key = `/ns/main/db/main/ix/{index}/v/{encoded_values}{pk}`，索引名是 key 前缀，
  索引定义里保存 `table` 与列名。
- 统计信息按表名存于 `!cat/st/{table}`，其 `columns` 数组长度与列顺序绑定。

因此任何改变列集合或表名的语句都必须同时改 Catalog 与物理 key，且必须在同一事务里完成。

## Goals / Non-Goals

**Goals:**

- `TRUNCATE`、`ALTER TABLE` 的常用子集可在单事务内原子完成，失败不留半成品。
- 结构变更后已有数据立即可读，行编码保持向后兼容（不新增版本）。
- 错误码与 PostgreSQL 对齐，迁移脚本可据此判断（`42703` / `23502` / `2BP01` / `42P07` / `42601`）。
- `ALTER TABLE` 与并发写入互斥：持表排他锁，避免边改结构边写行。

**Non-Goals:**

- 不做 `ALTER COLUMN ... TYPE`、主键增删、schema/owner 变更（见 proposal）。
- 不做 `CHECK`/`DEFAULT` 表达式的语义重写（只做标识符文本级重写）。
- 不引入 DDL 变更日志；M6 的在线 DDL 需要另行设计。

## Decisions

### D1. Catalog 增加覆盖写入，而不是「删了再建」

新增 `put_table(&Table)`、`put_index(&Index)`：直接覆盖 `!cat/tb/{name}` / `!cat/ix/{name}`。
表改名时先 `put_table` 新名、再 `drop_table` 旧名（同一事务内），避免中间态被其他语句看到。
`create_table` 仍保留存在性检查，语义不变。

### D2. 行重写统一走「解码 → 改列 → 重编码」

`add_column` / `drop_column` 用旧 schema 解码每一行、按新 schema 生成新 `Vec<Value>`，再
`encode_stored_row` 写回。行 key 不变（主键列不允许被删除/移动），因此无需重算 key。
`rename_table` 只改 key 前缀：扫描旧前缀，逐个 `set(新key, 原值)` 后 `delete(旧key)`。

### D3. 依赖对象的处理规则

| 依赖 | `RESTRICT`（默认） | `CASCADE` |
| --- | --- | --- |
| 索引列 | `2BP01` | 删除该索引及其条目 |
| 唯一约束 | `2BP01` | 删除约束 |
| `CHECK` 表达式引用 | `2BP01` | 删除该 `CHECK` |
| 主键列 | `2BP01`（不支持删主键） | 同样拒绝，返回 `2BP01` |

引用检测在 SQL 层完成：`CHECK`/`DEFAULT` 表达式用 lexer 扫描标识符，避免正则误判字符串字面量。

### D4. 列改名使用 token 级文本重写

`CHECK`/`DEFAULT` 保存的是 SQL 文本。改名时用 `lexer::lex` 得到 token 与字节偏移，
只替换 `Word`/`QuotedIdent` 且小写匹配旧列名的 span，其余字节原样保留。这样既不改动
存储格式，也不会破坏字符串字面量与注释。

### D5. `ADD COLUMN` 的约束限制

- `NOT NULL` 且无 `DEFAULT` 且表非空 → `23502`（PostgreSQL 同样拒绝）。
- `PRIMARY KEY` / `UNIQUE` 在 `ADD COLUMN` 中 → `0A000`，提示先用 `ADD COLUMN` 回填
  再 `ADD CONSTRAINT`。理由：一次回填会让所有行取同一默认值，唯一性检查必然失败，
  报错信息会误导用户。
- 新列追加在末尾，`attnum` 递增；不移动已有列顺序（PostgreSQL 行为一致）。

### D6. 统计信息随结构变更失效

`ALTER TABLE` 成功后删除该表的 `!cat/st/{table}` 条目（表改名时先删旧名、再删新名）。
理由：统计信息的列数组与列顺序绑定，保留会让 `EXPLAIN` 输出错误估算而不报错。
删除后优化器回退到默认选择率，下一次 `ANALYZE` 恢复。

### D7. `TRUNCATE` 语义

`TRUNCATE [TABLE] t1, t2` 删除行与索引条目，保留表定义、索引定义与统计信息
（PostgreSQL 中 `TRUNCATE` 会重置统计信息，但我们没有 `pg_class.reltuples` 缓存，
保留统计反而更接近「行数已知为 0」的期望，故在 `ANALYZE` 之前保留）。
不做 `RESTART IDENTITY` / `CASCADE` 关键字：序列与外键在 M5b 才有依赖关系。

## Risks / Trade-offs

- [大表重写耗时且占内存] → 当前逐行处理，`ALTER TABLE` 期间持排他锁；后续可在 M6 在线 DDL
  中改为分片重写。测试用千行级数据，不承诺百万行性能。
- [列改名漏改引用] → 只重写 `CHECK`/`DEFAULT` 与 Catalog 内的约束/索引列名；视图 SQL 文本、
  已缓存的 prepared statement 不重写。文档记录该差异，`docs/compatibility.md` 同步更新。
- [表改名后旧行 key 残留] → 改写顺序为「写新 key → 删旧 key」，同一事务提交；若中断，
  事务回滚，不会留下半套数据。
- [`DROP COLUMN` 不可逆] → 与 PostgreSQL 一致；`RESTRICT` 默认可拦下大部分误操作。
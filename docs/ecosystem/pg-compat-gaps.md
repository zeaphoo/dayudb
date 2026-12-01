# PostgreSQL 兼容性缺口与收敛计划

> 目标不是把 231 个 PG 回归文件全部跑绿，而是把「线协议 + 自有内核」的产品兼容边界
> 固定下来：真实客户端/ORM/psql 会用的能力必须实现或明确报错；只属于 PG 回归语料的
> 内部特性冻结，不再按单条报错临时加功能。

## 1. 当前基线（最近一次各文件结果拼合）

| 指标 | 数值 |
| --- | --- |
| 有结果的文件 | 166 / 231 |
| 整文件通过 | **4**：`comments`、`infinite_recurse`、`dbsize`、`boolean` |
| fail | 139 |
| timeout | 23 |
| 未跑 | 65 |

`test_setup` 当前只卡在两处：

1. `point` 等几何类型（冻结）；
2. `CREATE TABLE ... INHERITS`（明确 `0A000`，冻结）。

因此**全量 PG 回归永远不可能全绿**，它只能作为“错误类统计 + 回归哨兵”，不能作为产品门禁。
产品门禁仍是 `scripts/ci`、`tests/compat/` 的真实客户端脚本，以及 ORM 迁移演练。

## 2. 错误类分布（最近结果聚合，按出现次数）

| 次数 | 错误类 | 真实根因 | 归类 |
| --- | --- | --- | --- |
| 1873 | `relation "..." does not exist` | `test_setup` 在几何/继承处中断后的级联 | 级联 |
| 821 | `only a single SQL statement is supported` | `CREATE TYPE/SCHEMA/...`、未支持语法 | 语法 |
| 481 | `expected ')'` | `CREATE TABLE (LIKE/INHERITS)`、复合类型、复杂列定义 | DDL |
| 389 | `expected TABLE after ALTER` | `ALTER SCHEMA/VIEW/FUNCTION/TYPE/...` | DDL |
| 317 | `expected TABLE, INDEX, VIEW or SEQUENCE after CREATE` | `CREATE SCHEMA/GROUP/DATABASE/TYPE/AGGREGATE/...` | DDL |
| 278/231/98/80 | `unexpected character @ & | :` | jsonpath/数组/范围/自定义运算符 | 运算符 |
| 272 | `unrecognized configuration parameter` | GUC 白名单 | 会话 |
| 256 | `expected an expression` | `VALUES`/`CASE`/`DEFAULT` 等语法 | 语法 |
| 220 | `expected TABLE, INDEX, VIEW or SEQUENCE` | DDL 变体 | DDL |
| 183 | `expected a SQL statement` | `COMMENT`/`REASSIGN`/`DROP OWNED` 等 | DDL |
| 174 | `parameter "#" is not supported` | 规划器/并行 GUC | 会话 |
| 156 | `expected identifier` | 非保留关键字作标识符 | 语法 |
| 110/76 | `to_timestamp`/`to_char` 不存在 | 日期格式化面 | 函数 |
| 107 | `type "#" does not exist` | `money`/`tid`/`tsvector`/几何/内部类型 | 类型 |
| 90 | `pg_get_viewdef` 不存在 | catalog 反查 | Catalog |
| 76 | `schema "#" does not exist` | 多 schema 未实现 | Schema |
| 68 | `cannot compare BIGINT and TEXT` | `CREATE TABLE LIKE`/类型推断 | 类型 |
| 45 | `EXPLAIN VERBOSE` | 计划输出 | 协议/诊断 |
| 45 | `regexp_matches` 不存在 | 正则函数 | 函数 |
| 44 | `ctid` 不存在 | 无 ctid（设计决定） | 冻结 |

注意：前三类大量是 `test_setup` 失败后的**级联**，不应单独计为独立缺口。

## 3. 缺口清单与决策

### A. 产品兼容（要做）

| ID | 缺口 | 影响 | 复杂度 | 决策 / 验收 |
| --- | --- | --- | --- | --- |
| A1 | 多 schema：`CREATE/ALTER/DROP SCHEMA`、schema 限定对象、`search_path` | ORM、psql `\dn`、迁移脚本 | L | **已完成**：规范名、`$user`/空路径、`ALTER SCHEMA RENAME`、非空 `SET SCHEMA`、动态 catalog |
| A2 | DDL 迁移：`ALTER TABLE ADD/DROP CONSTRAINT`、`ADD PRIMARY KEY`、`SET SCHEMA`、`CREATE TABLE LIKE` | Flyway/Liquibase/Django | L | **已完成（当前范围）**：ADD/DROP PK、SET SCHEMA、IF [NOT] EXISTS、RENAME/VALIDATE、ALTER TYPE USING、ADD COLUMN PK/UNIQUE、LIKE INCLUDING ALL、NOT VALID、ATTACH/DETACH PARTITION；DEFERRABLE 明确 `0A000` |
| A3 | Catalog/introspection：`pg_get_viewdef`、`pg_index*_has_property`、`has_*_privilege`、`current_setting`、`pg_get_function_*` | psql `\d`、ORM 反射 | M | **大部分完成**：viewdef/索引属性/current_setting/has_table_privilege；`pg_get_function_*` 待补 |
| A4 | 日期时间/格式化：DateStyle、`to_timestamp`、数字 `to_char`、`to_date` 更多掩码 | 报表、ORM 默认值 | L | **已完成（当前范围）**：DateStyle、数字/日期 `to_char`、常用 `to_date`/`to_timestamp` 掩码 |
| A5 | 字符串/正则：`regexp_matches/replace/split_part`、`initcap`、`translate` | 应用查询 | M | **已完成**（当前函数集） |
| A6 | 类型面：`money`、`tid`、复合/范围类型、`tsvector/tsquery` | 少数业务/全文检索 | L | 只实现 `money`/范围（若客户需要）；全文/`tid` 冻结 |
| A7 | 窗口函数、递归 CTE、ARRAY 列、jsonpath | 分析型 SQL | XL | **冻结**（路线图已明确），只保证显式 `0A000` |
| A8 | 协议/诊断：`EXPLAIN (VERBOSE)`、portal/pipeline 边界、`SET` 规划器 GUC | 客户端工具 | M | **大部分完成**：规划器/并行/成本 GUC 接受并 `SHOW`；EXPLAIN 增加 Filter/Sort Key/Group Key/Join Cond/Limit 信息 |

### B. PG 回归专用（冻结，不再按条补）

| ID | 内容 | 处理 |
| --- | --- | --- |
| B1 | 几何类型 `point/path/box/...`、`ctid/cmin`、`tid` | 明确不支持；`ctid` 保持列不存在 |
| B2 | 表继承 `INHERITS`、`CREATE TABLE (LIKE)` 的部分选项 | `INHERITS` 明确 `0A000`；`LIKE` 只在 A2 做基础列复制 |
| B3 | 全文检索 `tsvector/tsquery`、`money` 之外的内部类型 | `0A000` |
| B4 | `CREATE RULE`、publication/subscription、tablespace/access method、C 函数 | 保持不支持 |
| B5 | `FETCH ... WITH TIES`、表达式 `LIMIT/OFFSET`、`EXPLAIN` 细节 | 表达式 LIMIT 在 A2/A8 视需求；`WITH TIES` 冻结 |
| B6 | 规划器/并行 GUC（`enable_*`、`parallel_*`、`vacuum_cost_*`） | 接受并 `SHOW`，不承诺计划效果；文档标注 |

### C. 回归 harness 差异（不是产品缺口）

- `PGDATESTYLE`/`PGTZ` 被 `scripts/pg-report-psql` 清掉；`to_date` 等输出与 expected 的
  DateStyle 不一致属于 harness 差异，需随 A4 一起处理或明确忽略。
- `test_setup` 的几何/继承阻塞导致大量级联 `relation does not exist`，不逐条修。
- 函数重载（`fipshash(bytea)`/`fipshash(text)`）未实现；属于明确不支持。

## 4. 分步执行计划（每步一个独立 change）

### Step 1：A3 Catalog 反查最小集（低风险，先做）

- [x] `pg_get_viewdef(view)`：返回视图 SQL；
- [x] `pg_index_column_has_property(index, col, prop)` / `pg_index_has_property`；
- [ ] `current_setting(name[, missing_ok])`（需要把会话设置传入 `ExecContext`，留 A3.2）；
- 验收：psql `\d`/`\dv` 与 ORM 反射查询不报函数不存在；新增 `tests/catalog_introspection.rs`。

### Step 2：A1 Schema（结构性）

- catalog schema 对象、`CREATE/ALTER/DROP SCHEMA`、`schema.table` 解析、`search_path`；
- 验收：两个 schema 可建同名表；`public`/`main` 归一；未知 schema `3F000`。

### Step 3：A2 DDL 迁移

- `ALTER TABLE ADD/DROP CONSTRAINT`、`CREATE TABLE LIKE`；
- `ADD PRIMARY KEY` 单独设计行键重写；
- 验收：Flyway/Liquibase 常用迁移脚本可执行；失败必须明确错误码。

### Step 4：A4 日期时间/格式化

- DateStyle 输出、`to_timestamp`、数字 `to_char`；
- 验收：`to_date`/`to_char` 在 `ISO`/`Postgres`/`SQL` 下输出与 PG 一致；`text` 回归通过。

### Step 5：A5 字符串/正则 + A8 诊断

- `regexp_*`、`split_part`、`initcap`、`translate`；`EXPLAIN VERBOSE` 近似输出；
- 验收：`strings`/`psql` 相关错误类清零到已冻结项。

### Step 6：收敛

- 更新 `docs/compatibility.md`、`docs/sql-surface.md`；
- 冻结 B 类，不再新增功能；
- 用 `tests/compat/`（psql/JDBC/asyncpg/psycopg/SQLAlchemy）作为产品门禁，PG 回归仅报告。

## 5. 停止规则（防止没完没了）

1. 新报错先归入 A/B/C；B/C 不再开 change。
2. A 类每项必须有真实客户端/ORM 场景或 psql 调用证据。
3. 每项完成即更新本表状态，不再“顺手”扩功能。
4. 全量 PG 回归只作为哨兵，不设“全绿”目标；产品门禁是 `scripts/ci` + 客户端脚本。

# PostgreSQL 兼容性契约

dayudb **不是** PostgreSQL 的替代实现：存储、事务、执行器与 PG 完全不同。
我们只保证一件事：**PostgreSQL v3 线协议可连，且下列行为与 PostgreSQL 一致**。
本文件是兼容性的定义；不在本文件里的行为不做承诺。

状态标记：✅ 已实现并有测试 · ◐ 部分实现 · ❌ 未实现（**必须报错**） · ⚠️ 会返回错误结果（缺陷）

## 0. 一句话边界

| 兼容 | 不兼容，也不打算兼容 |
| --- | --- |
| 线协议（Startup/SSL/Cancel/Simple/Extended/COPY/Notify） | 存储格式、页结构、`xmin/xmax`、VACUUM |
| 客户端握手、认证（trust/SCRAM-SHA-256）、TLS | PostgreSQL 扩展（`CREATE EXTENSION`）、FDW |
| 错误结构与 SQLSTATE | 复制、逻辑复制、两阶段提交 |
| 受控的 `pg_catalog` / `information_schema` 只读子集 | 可写的系统目录、`pg_upgrade` |
| 已文档化的 SQL/类型子集（见 `sql-surface.md`、`type-mapping.md`） | 全部 PostgreSQL 函数与类型 |
| `COPY` 文本格式、游标、预处理语句、`LISTEN/NOTIFY` | `pg_dump`/`pg_basebackup`/`pgbench` 完整语义 |
| 单机、单进程、单数据库（`main`） | 多数据库、表空间、`SERIALIZABLE` |

## 1. 五层契约

| 层 | 内容 | 承诺 | 验收方式 |
| --- | --- | --- | --- |
| **L1 线协议** | 报文格式、认证、TLS、消息序列 | 必须 | `crates/dayudb-server/tests/protocol.rs` + 真实客户端 |
| **L2 会话与事务语义** | 隐式事务块、`ReadyForQuery`、错误恢复、portal 生命周期、取消 | 必须 | `psql -f`、JDBC batch、驱动脚本 |
| **L3 目录与元数据** | `pg_catalog`/`information_schema` 子集、`RowDescription` 字段信息、`ParameterDescription` | 必须（子集） | ORM 元数据调用 |
| **L4 SQL 与类型** | 语句、表达式、函数、类型、隐式转换 | 必须（子集，逐条列明） | sqllogictest + 实测清单 |
| **L5 工具与生态** | `pg_dump`/`pg_restore`/`pgbench`/扩展/复制 | **不承诺** | 文档声明 + 明确报错 |

**L5 不是"还没做"**。这是架构差异导致的结论：没有 `ARRAY`、没有真系统目录、没有 WAL 归档，
就不可能支持 `pg_dump` 与 `pg_basebackup`。替代方案见第 7 节。

## 2. 客户端分级

矩阵由 `./scripts/compat` 生成，并接入 `scripts/ci`（`--fast` 子集）。**没有进矩阵的能力不算已验证。**

| 级别 | 客户端 | 要求 | 当前状态 |
| --- | --- | --- | --- |
| **A（发版门禁）** | `psql` | 连接、DDL/DML、事务、`RETURNING`、`\d`、多语句整串原子性 | ✅ `scripts/compat` |
| | `psycopg2` / `psycopg3` | 参数化、事务、回滚、错误后恢复 | ✅ `scripts/compat` |
| | PostgreSQL JDBC | 连接、`Statement`、`PreparedStatement`、事务 | ✅ `scripts/compat --online` |
| | SQLAlchemy | 连接、DML、`get_table_names`/`get_columns`/`get_pk_constraint`/`get_indexes` | ✅ `scripts/compat` |
| **B（尽力）** | `asyncpg` | 二进制参数、`transaction()`、`Describe` 推断 | ✅ `scripts/compat` |
| | node-postgres | 参数化查询、行解码、正常关闭 | ✅ `scripts/compat --online` |
| | Npgsql / dotnet | 二进制参数、连接池 | ❌ 未接入 |
| | DBeaver / DataGrip | 元数据树、结果集 | ❌ 未系统验证 |
| | `pgbench -i` / 简单模式 | 初始化脚本与简单事务 | ❌ 初始化脚本含 `\set`/函数依赖 |
| **C（明确不做）** | `pg_dump` / `pg_restore` / `pg_basebackup` | — | ❌ 见第 7 节 |
| | 复制 / 逻辑复制 / 扩展 / FDW | — | ❌ 架构不提供 |

SQLAlchemy 的 `get_pk_constraint` 依赖 `unnest`/`generate_subscripts`，属于 SQL 面缺口，
不在当前矩阵承诺内（见 `docs/sql-surface.md` 第 3 节）。

## 3. L1：已实现的协议能力

- 版本：v3（196608）；`SSLRequest` → `N` 或 TLS 升级；`CancelRequest` → `BackendKeyData` 注册表。
- 认证：trust；SCRAM-SHA-256（RFC 7677 测试向量在 `dayudb-server/src/lib.rs` 单测）；
  单用户模式（`--user`/`--password`），见第 8 节。
- 简单查询：`RowDescription`/`DataRow`/`CommandComplete`/空查询 `EmptyQueryResponse`。
- 扩展查询：`Parse`/`Bind`/`Describe`/`Execute`/`Sync`/`Close`/`Flush`，
  `ParseComplete`/`BindComplete`/`CloseComplete`/`ParameterDescription`/`RowDescription`/`NoData`、
  `PortalSuspended` + `max_rows` 分批、错误后忽略到 `Sync`。
- `COPY`：`CopyInResponse`/`CopyData`/`CopyDone`/`CopyFail`、`CopyOutResponse`（文本格式）。
- `NotificationResponse`（异步）、`ReadyForQuery` 状态 `I`/`T`/`E`。
- 结果格式：文本 + 常用二进制（见 `type-mapping.md`）。
- 启动参数：`user`、`application_name` 等；`server_version = 16.0`（见 8.4 的风险）。

## 4. L2：会话与事务语义

### 4.1 已完成（2026-11-29）

- **隐式事务块**：Simple Query 的整串、Extended Query 的一个 `Parse`→`Sync` 周期，
  各自是一个事务单元。成功统一提交，任一步失败统一回滚。
  串内出现 `BEGIN` 时把隐式事务**升级为显式**，`COMMIT`/`ROLLBACK` 之后的语句重新进入
  新的隐式事务。
- **显式事务内任何语句失败都进入 aborted（`E`）**，除事务控制语句外后续语句返回 `25P02`，
  直到 `ROLLBACK`。
- 隐式事务对客户端不可见：`ReadyForQuery` 仍报 `I`。
- **`Describe` 不执行语句**：只从 Catalog 推断列；`SELECT`、`VIEW`、派生表、`USING` 连接、
  聚合、`UNION` 均可用；带 `RETURNING` 的 DML 返回真实列而不是 `NoData`。
- **参数类型推断**：`Parse` 里客户端给 `oid = 0` 时，按比较、赋值、`CAST`、`IN` 列表推断，
  `ParameterDescription` 返回真实 OID（例如 `WHERE id = $1` → `20`）；`Bind` 按该 OID 解析。
- **portal 生命周期**：事务结束时销毁 portal，之后 `Execute` 返回 `26000`；语句保留到 `DEALLOCATE`。
- **`RowDescription` 只在 `Describe` 时发送**，`Execute` 不重复发送（asyncpg 严格要求）。
- **连接关闭**：收到 `Terminate` 后关闭 socket，客户端能观察到 EOF；取消注册表在连接结束时释放
  socket，不再泄漏 FD。
- **流式扫描**：单表简单查询逐行读取，`LIMIT` 命中即停；portal 分批用 keyset 增量读取。
- **类型保真**：`SMALLINT`/`INTEGER`/`REAL`/`VARCHAR(n)`/`CHAR(n)`/`NUMERIC(p,s)`/
  `TIMESTAMP(p)` 的声明类型与 typmod 存入 Catalog；`pg_attribute`、`format_type`、
  `information_schema.columns` 与 `psql \d` 按声明类型输出。存储仍是规范类型。
- **`JSONB` 二进制**：结果带 PG 的版本字节 `1`，支持二进制参数输入。
- **KV 级物理快照**：`BACKUP SNAPSHOT TO 'file'`（超级用户）、`--physical-restore`、
  `--export-changes`/`--replay-changes` 支持 PITR。
- **数组与 SRF**：`unnest`/`generate_subscripts` 在 SELECT 列表展开、`array_agg`（含 `ORDER BY`）、
  `bool_and`/`bool_or`、`= ANY(array)`/`<> ALL(array)`、`pg_opclass`；
  SQLAlchemy 的 `get_pk_constraint`/`get_indexes` 可用（见 `tests/compat`）。
- 回归：`crates/dayudb/tests/implicit_txn.rs`、`describe.rs`、`params.rs`；
  `crates/dayudb-server/tests/protocol.rs`（`simple_query_batch_*`、
  `begin_and_commit_inside_simple_batch`、`extended_query_cycle_rolls_back_on_error`、
  `describe_does_not_execute_and_supports_returning`、`parameter_types_are_inferred`、
  `portal_is_dropped_when_transaction_ends`）；客户端矩阵见 `tests/compat/`。

### 4.2 仍存在的缺口

#### 4.2.1 portal 只对简单查询流式

单表、无聚合/分组/`DISTINCT`/`ORDER BY`/`LIMIT`/`OFFSET` 的查询用 keyset 分批，
`Execute max_rows=N` 每次只读 N 行。其余查询（`ORDER BY`、聚合、连接、集合运算）仍在
第一次 `Execute` 物化整个结果集再切片，`max_rows=1` 时内存仍与结果集大小相关。

#### 4.2.2 其它

- `Describe` 的语义分析不完整：结果列的列引用会被校验，但 `WHERE`/`GROUP BY`/`HAVING`
  里的错误列只在 `Execute` 时报错（PG 在 Parse 阶段报）。
- `::int[]`/`::text[]` 等数组 CAST 现在保留数组文本表示（`'{}'::int[]` → `{}`），
  可用于 `VARIADIC` 与 `unnest`，但数组仍不能作为列类型存储。
- 参数类型推断只覆盖比较、赋值、`CAST`、`IN` 列表；推断不出的参数（例如仅出现在函数参数里）
  回落为 `text`，此时 `Bind` 仍走文本启发式。
- `RowDescription` 按声明类型上报 OID/typlen/typmod（`int4`→23、`VARCHAR(n)`→1043+n+4、
  `NUMERIC(p,s)`→1700），与 `pg_attribute`/`format_type` 同源；二进制格式与 OID 对齐。
  没有声明类型的表达式仍按规范类型上报（`SELECT 1` 报 `int8`/20，PG 报 `int4`/23）。
- 声明类型会执行约束（见 8.7）；`CHAR(n)` 不补空格是已知偏离。

| 项 | 现状 | PostgreSQL |
| --- | --- | --- |
| `LISTEN/NOTIFY` 投递时机 | 与 PG 一致：提交时投递、回滚丢弃 | 无差异 |
| 取消请求 | 关闭连接 | `CancelRequest` + 算子级中断点 |
| `RowDescription` 的 table OID / attnum | 恒为 `0` | 真实 OID 与列号 |
| 未知类型（`unknown`，OID 705） | 用 `text` 代替 | 独立类型 |

### 4.3 schema 限定符与 search_path

- 规范名：`public.t`、`main.t`、裸 `t`（`public` 在路径中时）指向同一对象。
  `public`/`main` 在存储中映射为裸名；其他 schema 使用 `schema.t`。
- 默认 `search_path` 为 `"$user", public`；`$user` 展开为当前用户，对应 schema
  不存在时跳过。`main` 仅作为兼容别名，不再作为默认。
- 未限定读按 `search_path` 顺序查找；路径中不存在的 schema 被忽略。
  未限定写在第一个存在的 schema 中创建；没有可用 schema 时报
  `3F000 no schema has been selected to create in`。
- `SET search_path` 接受不存在的 schema 与空路径；`SET search_path = ''` 后未限定读
  报 `42P01`，写报 `3F000`。`current_schema()` 返回第一个存在的 schema，没有则 NULL。
- 显式 `schema.t` 不受 `search_path` 影响；未知 schema 报 `3F000`。
  `pg_catalog.*`/`information_schema.*` 只读。
- 已支持对象（表/视图/物化视图/序列/索引/类型/函数）共用同一套限定名与
  `search_path` 解析。
- 三段名（`db.schema.table`）返回 `42601`；单库，没有跨库限定。
- `CREATE SCHEMA [IF NOT EXISTS] name [AUTHORIZATION role]` 与
  `CREATE SCHEMA AUTHORIZATION role`（schema 名 = role）均支持；普通角色可创建
  自己的 schema，为其他角色创建 schema 需要超级用户。
- `ALTER SCHEMA ... RENAME TO ...` 会迁移表行/索引/rowid 计数器/统计/注释/授权/
  触发器/外键/分区关系/视图/物化视图/序列/类型/函数，并重写视图 SQL 与默认值中的
  schema 限定名。大表按行搬移，持有表锁，耗时与行数成正比。
- `DROP SCHEMA [CASCADE]` 覆盖表、视图、物化视图、序列、类型、域、函数；
  `RESTRICT` 有依赖时报 `2BP01`。
- `pg_namespace`、`pg_class.relnamespace`、`pg_tables.schemaname` 等目录视图反映真实
  schema；`public` 的 OID 固定为 2200。

### 4.4 错误字段

`ErrorResponse` 发送 `S`/`V`/`C`/`M`，并在可用时发送 `D`（detail）、`H`（hint）、
`P`（1-based 字符位置，不是字节偏移）。

| 错误 | 字段 |
| --- | --- |
| `23505` 唯一/主键冲突 | `D: Key (col, ...)=(value, ...) already exists.` |
| `23503` 外键冲突 | `D: Key (...) is not present in table "parent".` / `is still referenced from table "child".` |
| `23502` 非空冲突 | `D: Failing row contains (...).` |
| `42804` 类型不匹配 | `H: You will need to rewrite or cast the expression.` |
| 词法/语法错误 | `P`：多字节语句下按字符计数 |

没有补充信息的错误不会发送空的 `D`/`H`。`S`/`V` 目前都是 `ERROR`。

## 5. L3：目录与元数据

提供只读 `pg_catalog` 视图（`catalog_views.rs` 按查询投影，**不是**真系统目录）：

`pg_class`、`pg_namespace`、`pg_am`、`pg_attribute`、`pg_attrdef`、`pg_type`、`pg_collation`、
`pg_index`、`pg_constraint`、`pg_policy`、`pg_policies`、`pg_matviews`、`pg_stat_activity`、
`pg_stat_user_tables`、`pg_roles`、`pg_statistic_ext`、`pg_inherits`、`pg_database`、`pg_proc`、
`pg_settings`、`pg_tablespace`、`pg_sequence`、`pg_description`、`pg_shdescription`、`pg_tables`、
`pg_publication*`（空集）、`pg_enum`。

`information_schema`：`tables`、`columns`、`schemata`、`views`、`sequences`、
`table_constraints`、`key_column_usage`、`referential_constraints`。

规则：

- 写这些视图返回错误（不是静默忽略）。
- 查询未列出的 `pg_*` 视图返回 `42P01`，**不会**假装存在空集。
- 高级对象（发布订阅、外部表）返回空集但可查询，避免客户端探测失败。
- 视图内容是**每次查询时从 Catalog 投影**，没有缓存；`pg_stat_*` 是进程内状态，重启清零。

## 6. L4：SQL 与类型

逐条清单见：

- `docs/sql-surface.md`：语句、表达式、函数，以及「不支持必须报错」的验收基线。
- `docs/type-mapping.md`：类型折叠、OID、二进制格式、隐式转换。

这两份文件由实测产生，改动 SQL 能力时**必须同步更新**，否则视为文档缺陷。

`COPY` 支持文本与 CSV 两种格式（文件形式与 `STDIN`/`STDOUT` 共用同一套编解码）：
`WITH (FORMAT csv, HEADER, DELIMITER ',', NULL '', QUOTE '"')` 与旧式 `CSV HEADER`；
CSV 支持引号内的分隔符/换行、`""` 转义、按需最小加引号；未加引号且等于 `NULL` 选项的
字段为 NULL。`FORMAT binary`、`ESCAPE` 与 `QUOTE` 不同、`FORCE_QUOTE`/`FORCE_NOT_NULL`/
`ENCODING`/`ON_ERROR` 明确 `0A000`。CSV 的 `STDIN` 路径先缓冲全部数据再解析（引号内换行
无法按行切分），文本路径仍是逐行插入。

服务端文件 `COPY ... FROM/TO '<path>'`（需超级用户）、`CREATE TABLESPACE` /
`TABLESPACE` 子句、`ALTER TABLE ... SET/RESET (...)`、`SET TABLESPACE`、`CLUSTER ON`
`TABLESPACE` 相关（`CREATE/DROP TABLESPACE`、建表/建索引的 `TABLESPACE` 子句、
`SET TABLESPACE`）与存储参数（`WITH (...)`, `ALTER TABLE SET/RESET (...)`、`CLUSTER ON`）
在 LSM 引擎下没有对应实现，统一返回 `0A000`（不再静默接受）；`CREATE TEMP TABLE` 建在会话私有 schema `pg_temp_<pid>`
（同名表跨会话互不冲突、其他会话按 `42P01` 处理、会话结束删除；`ON COMMIT DELETE ROWS/DROP`
与异常退出残留清理未实现）；
`GRANT/REVOKE ... ON SCHEMA` 在单 schema 下为空操作。

`FROM ... AS x(a,b)`、`IS [NOT] TRUE/FALSE/UNKNOWN`、`0b/0o/0x` 字面量、
`pg_input_is_valid()` 已支持；`VACUUM [ANALYZE]` 中 `ANALYZE` 会真跑统计，普通 `VACUUM` 为空操作（Fjall 无回收语义），
`VACUUM FULL`/`FREEZE` 与未知选项 `0A000`，
`CREATE TABLE ... INHERITS` 返回 `0A000`。

`type 'literal'` 字面量、`EXPLAIN (COSTS OFF/FORMAT TEXT/ANALYZE)`、`getdatabaseencoding()` 已支持；
`UNLOGGED TABLE` 按普通表处理（Fjall 统一持久化，无 unlogged 崩溃清空语义）。

极深嵌套（查询/函数 16 层、表达式 32 层、JSON 512 层）返回 `54001`，`BIGINT` 取负/interval 溢出
返回 `22003`/`22007`，不再 panic 或 abort 进程。

并发写：跨行唯一约束存在时写事务串行化（表级排他锁），外键写入对父行取共享锁，
序列分配全局串行；唯一/外键校验读**最新已提交**数据（不受 `REPEATABLE READ` 快照影响），
否则快照隔离下会写出重复唯一值与悬挂外键。无跨行唯一约束时仍保留行级并发（死锁检测不变）。
默认 `max_txn_age = 300s`。完整的 ACID 契约、隔离矩阵与不承诺项见 [`acid.md`](acid.md)。

`ALTER TABLE ... ALTER COLUMN ... TYPE [USING expr]` 已支持：用旧类型解码行、按 `USING`
表达式转换、重写行并重建索引；主键列类型变更会重写主键行键。生成列不重算、
统计信息不自动重建。

`SELECT ... FOR UPDATE [OF t] [NOWAIT|SKIP LOCKED]` 与 `LOCK TABLE ... IN <mode> MODE [NOWAIT]`
已支持；表锁的 8 种模式按 PostgreSQL 的冲突矩阵（AccessShare…AccessExclusive），
`NOWAIT` 冲突返回 `55P03`；行锁仍是共享/排他二值（`Share`/`AccessExclusive`）。
`TRUNCATE`/`ALTER TABLE` 内部取独占表锁，`INSERT`（有唯一约束时）与 `UPDATE`/`DELETE`
的串行化锁与 `LOCK TABLE` 走同一套矩阵。
`ORDER BY` 后的 `SKIP LOCKED` 会先取全量、跳过已锁行、再截断到 `LIMIT`。

`CREATE TABLE ... AS SELECT`（含 `(col1, col2, ...)` 列名列表）、文本字面量到数值列的隐式转换、
`VARCHAR(n)` 尾随空格截断、一元 `+` 已支持。

无主键表已支持：使用隐藏、表内单调的 rowid 作为行键，`SELECT *`/`t.*`/`RETURNING *`
不暴露；物理快照与 CDC 重放保留计数器，逻辑 dump/restore 重新分配且不覆盖已恢复行；
`ON CONFLICT`（唯一索引）与 `MERGE`（全表匹配）可用；触发器/视图正常。
无 `ctid`/`tableoid`。无主键分区表按子表维护 rowid 计数器；父表
`INSERT/SELECT/UPDATE/DELETE/COPY/TRUNCATE` 会路由/覆盖所有子表。
分区：`PARTITION BY RANGE/LIST/HASH`，子分区 `FOR VALUES FROM/IN/WITH (MODULUS, REMAINDER)` 或 `DEFAULT`。
`DEFAULT` 分区兜住没有其它子表命中的行；`HASH` 按 `hash(value) % MODULUS = REMAINDER` 路由
（哈希函数是内部实现，与 PG 不同）。`ATTACH` 校验 RANGE/LIST 边界与列定义；HASH/DEFAULT
子表**自身**不做边界校验（直接写子表不会拦下，父表路由始终正确）。

分区裁剪：单表父表查询的 `WHERE` 在分区键上给出 `=`/`IN`/`<`/`<=`/`>`/`>=`（`AND` 组合）
时跳过不可能命中的子表（RANGE 用 `[from, to)` 求交、LIST 用取值集合）；`OR`/`NOT`、非分区键
条件、无法求值的表达式一律不裁剪（保守优先）。`COPY`/`TRUNCATE` 仍覆盖全部子表；
`Session::scan_rows()` 可观测语句实际读取的行数。

分区父表的 `CREATE INDEX`、`MERGE`、`ON CONFLICT` 明确返回 `0A000`，
需在具体子表上操作。`ALTER TABLE ... ATTACH PARTITION` 校验列定义与边界（已有越界行
返回 `23514`），`DETACH PARTITION` 保留子表数据；`CONCURRENTLY`/`FINALIZE` 明确 `0A000`。

部分索引（`CREATE INDEX ... WHERE`）已支持：写入/唯一约束/查询规划都按谓词过滤，
`pg_index.indpred` 可查；索引元数据版本 2 向后兼容 v1。

`SELECT t.*` / `RETURNING t.*` 已支持（按别名或表名展开，未知限定符 `42P01`）。

`ORDER BY ... NULLS FIRST/LAST` 已支持，默认顺序与 PG 一致（`ASC` → NULLS LAST、`DESC` → NULLS FIRST）；
排序、聚合内排序、集合运算共用同一比较器。

> **行为变更（2026-12，BREAKING）**：此前 `ORDER BY` 的 NULL 位置与 PG 相反
> （`ASC` 把 NULL 排在最前）。依赖旧顺序的查询/测试需要显式写 `NULLS FIRST/LAST`
> 或调整断言；存储与索引格式不变。`CREATE INDEX ... NULLS FIRST/LAST` 返回 `0A000`
（索引不参与 `ORDER BY`，不假装支持）。

数组列已支持：`TEXT[]`、`INT[]`（int4）、`BIGINT[]`、`BOOLEAN[]`、`DOUBLE PRECISION[]`。
写入按元素类型转换与校验（`22P02`/`22003`），存储为 PG 数组文本字面量；`arr[i]` 下标、
`array_length`/`cardinality`/`array_append`/`array_prepend`/`array_cat`/`array_to_string`、
`unnest`、`= ANY`、`<> ALL` 可用；`RowDescription` 报数组 OID，二进制按 `array_send` 编解码。
多维数组、其他元素类型（`numeric[]` 等）、数组排序比较与 `ORDER BY` 明确 `0A000`。

`set_config(name, value, is_local)` 只接受**无执行效果**的参数（`jit*`/`enable_*`/`parallel_*`/
`vacuum_cost_*`/`constraint_exclusion`），其余 `0A000` 提示改用 `SET`——asyncpg 的类型自省
会写 `set_config('jit','off',false)`，为此提供。`SHOW TRANSACTION ISOLATION LEVEL` /
`SHOW TRANSACTION READ ONLY` 与只读参数 `transaction_isolation`/`transaction_read_only`
已支持（SQLAlchemy 连接初始化依赖）。

`ALTER TABLE ... DROP PRIMARY KEY`（简写）已支持，等价于 `DROP CONSTRAINT <table>_pkey`。

目录补全（客户端类型自省依赖）：`pg_range` 作为空集视图提供（没有 range 类型），
`pg_type` 增加数组类型行（`_int4`/`_text`/`_int8`/`_bool`/`_float8`，`typelem`/`typarray`
成对设置），`oid::regtype::text` 按 PG 的 `regtypeout` 输出类型名（`InvalidOid` → `-`）。
`Parse` 阶段的参数类型推断覆盖 CTE 定义、派生表与 `JOIN ... ON`，`$n::int4[]` 这类
数组参数按数组 OID 上报（驱动才会选数组编解码器）。

已知缺口：**asyncpg ≥ 0.30 的参数化查询**仍不可用。它的类型自省依赖
`WITH RECURSIVE` / `pg_range` / `pg_type` 数组行（以上已补齐）以及自省查询里
`$1::oid[]` 的 `oid[]` 类型；我们把 `oid[]` 映射为 `int4[]` 上报，asyncpg 会把它当成
「未知数组类型」再次触发自省，形成客户端侧递归（`RecursionError`）。绕行：
`asyncpg.connect(..., statement_cache_size=0)` 之外仍需禁用类型自省；
`scripts/compat` 的 asyncpg 用例不经过该路径，仍然通过。

枚举（`CREATE TYPE ... AS ENUM`）：写入校验成员（`22P02`），`ORDER BY` 与 `<`/`<=`/`>`/`>=`
按**枚举定义顺序**（`pg_enum.enumsortorder`）而不是字典序；`ALTER TYPE ... ADD VALUE
[IF NOT EXISTS] [BEFORE|AFTER 'label']` 与 `ALTER TYPE ... RENAME VALUE 'old' TO 'new'` 已支持
（重复标签 `42710`、锚点/旧标签不存在 `42704`）。`MIN/MAX` 也按定义顺序。`ALTER DOMAIN` 支持 `SET/DROP NOT NULL`、`SET/DROP DEFAULT`、
`ADD [CONSTRAINT] CHECK (...) [NOT VALID]`、`DROP CONSTRAINT [IF EXISTS]`、`VALIDATE CONSTRAINT`、
`RENAME TO`；域约束在写入时按**当前**域定义校验（不复制到列上），因此 `ADD/DROP CONSTRAINT`
对已存在的列立即生效。`ALTER DOMAIN ... OWNER TO`、`ALTER TYPE ... DROP VALUE` 未实现。
`RENAME VALUE` 不会改写已有行（PG 同），旧标签的行会变成非法值，需自行 `UPDATE`。
`CREATE TYPE`/`CREATE DOMAIN` 需要超级用户。

域（`CREATE DOMAIN`）：基类型 + `CHECK`（自动改写成列名并进入表约束列表）、`NOT NULL`、
`DEFAULT` 在写入时生效，目录投影（`\d`、`information_schema.columns.udt_name`）显示域类型名。

`LATERAL` 已支持（子查询与表函数）：右侧按左侧每行重建，`LEFT JOIN LATERAL ... ON true`
保留左侧行；`LATERAL` 后跟普通表名报 `42601`，非 LATERAL 的相关引用报 `42P01`。

`DISTINCT ON (expr, ...)` 已支持：每组保留 `ORDER BY` 后的第一行，`ON` 表达式必须是
`ORDER BY` 前缀（否则 `42P10`），支持位置序号与聚合。

窗口函数支持：`row_number`/`rank`/`dense_rank` 与聚合（`sum`/`avg`/`count`/`min`/`max`/
`array_agg`/`string_agg`/`bool_and`/`bool_or`），带 `PARTITION BY` / `ORDER BY` 与显式帧：
`ROWS`（物理行）、`RANGE`（按 ORDER BY 键值，v1 限单个数值键）、`GROUPS`（按 peer 组）的
`UNBOUNDED PRECEDING`/`n PRECEDING`/`CURRENT ROW`/`n FOLLOWING`/`UNBOUNDED FOLLOWING`。
默认帧为 `RANGE UNBOUNDED PRECEDING .. CURRENT ROW`（含 peers），无 `ORDER BY` 时为整分区。
非法帧组合 `42P20`/`22013`；不支持 `RANGE` 的 interval/date 偏移、`FILTER`、命名窗口与
「窗口套聚合」（`0A000`）；
`WHERE`/`GROUP BY`/`HAVING`/`RETURNING` 中出现窗口函数返回 `42P20`（PG 的
`window functions are not allowed in ...`）。

`BETWEEN`/`NOT BETWEEN`/`BETWEEN SYMMETRIC`、`ILIKE`/`NOT ILIKE`、`||` 已支持；
`||` 在一侧为 `TEXT` 时把另一侧转成文本（布尔输出 `true`/`false`），两侧皆非文本仍报 `42883`；
`||` 的优先级低于 `+`/`-`、高于比较（`'four: ' || 2 + 2` = `four: 4`）。
`concat_ws`、`quote_literal`、`format`（`%s/%I/%L/%%/%n$`）与 `to_date('YYYYMMDD')` 已支持；
`format`/`concat`/`concat_ws` 的 `VARIADIC array_expr` 参数已支持；`concat(VARIADIC NULL)`
返回 NULL，非数组的 `VARIADIC` 参数返回 `42804`；`format` 的语义错误不附带位置。`string_agg(value, delimiter)`
已支持（忽略 NULL，支持 `ORDER BY`）；`format` 支持位置参数、`-`/`0` 标志、宽度
（含 `*`）与精度（`%.3s`），NULL 宽度/精度按无宽度处理。聚合结果可以嵌套在
`format(...)` 等标量函数参数中（如 `format(string_agg('%s', ','), VARIADIC array_agg(v))`）。
`CREATE TABLE ... (LIKE source)` 复制列定义与 NOT NULL；支持 `INCLUDING DEFAULTS`、
`CONSTRAINTS`（CHECK）、`INDEXES`（索引/主键/唯一约束）、`IDENTITY`、`GENERATED`、
`COMMENTS` 与 `ALL`；`STATISTICS`/`STORAGE` 没有可复制内容。
`ALTER TABLE ... ADD PRIMARY KEY` 支持非空表：校验 NULL/重复后重写行键、重建全部索引；
`DROP CONSTRAINT <pkey>` 重新分配 rowid，若有外键依赖需 `CASCADE`；`SET SCHEMA` 支持非空表。
`ADD COLUMN ... PRIMARY KEY/UNIQUE` 会回填后加约束；`ADD/DROP COLUMN IF [NOT] EXISTS`、
`RENAME CONSTRAINT` 已支持。
`CHECK`/`FOREIGN KEY` 支持 `NOT VALID`：已有行跳过校验，新写入仍检查；
`ALTER TABLE ... VALIDATE CONSTRAINT` 校验已有行并把 `pg_constraint.convalidated` 置 true。
`DEFERRABLE`/`INITIALLY DEFERRED` 尚未实现，明确 `0A000`；`NOT DEFERRABLE INITIALLY IMMEDIATE`
可接受。
`to_timestamp` 支持数值秒与 `YYYYMMDD`/`YYYY-MM-DD[ HH24:MI:SS]`。
`DateStyle` 支持 `ISO`/`Postgres`/`SQL`/`German`（MDY/DMY/YMD，可只设置顺序），日期输出随会话切换；
时区仍固定 UTC。`EXPLAIN (VERBOSE)` 接受并输出基础 `Output` 行（非完整 PG 计划）。
`LIMIT ALL`、`OFFSET ... LIMIT ...` 顺序、`FETCH FIRST n ROWS ONLY` 已支持；
`FETCH FIRST ... WITH TIES` 明确 `0A000`；`LIMIT (expression)` 仍未支持。
`split_part`、`initcap`、`translate`、`regexp_replace`、`regexp_matches`（SRF）已支持；
`regexp_matches` 支持 `g`/`i` 标志。`right(text, n)` 的负数语义与 PG 一致（`right('abcdef', -2)` → `cdef`）。
求值期错误可携带字节位置（服务端转为 `LINE/caret`）；`length(42)`/`3 || 4.0`
使用 PG 风格的 `42883` 消息与 HINT。带类型前缀的字面量（`bool 'test'`）错误位置
指向字符串字面量；显式 CAST 的输出列名使用声明类型（`0::boolean` → 列名 `bool`）。
`to_char(date/time/timestamp, pattern)` 支持常用日期时间模式（`YYYY/YY/MM/Mon/Month/DD/`
`Dy/Day/HH24/HH12/MI/SS/MS/US/AM/PM/Q/TZ`）；数字模式支持 `9`/`0`/`,`/`.`/`FM`/`S`/`MI`/
`PL`/`PR` 的常用组合（补位、前导零、千分位、四舍五入）。
`to_date`/`to_timestamp` 支持 `YYYYMMDD`、`YYYY-MM-DD`、`YYYY/MM/DD`、`DD-Mon-YYYY`、
`Mon DD, YYYY`、`MM/DD/YYYY` 与 `HH24:MI[:SS]` 时间后缀。
`GRANT/REVOKE ... MAINTAIN` 接受但不持久化。`generate_series` 已作为表达式与 `FROM` 表函数支持
（整数、可选步长；上限 100 万行）；`FROM unnest(array)` 可用；嵌套 SRF 参数只在投影中展开。
`num_nulls`/`num_nonnulls`、`pg_size_bytes`、`pg_size_pretty` 已支持；大小函数按 PG 的
10×1024 单位边界与半数舍入输出，非法单位带 DETAIL/HINT，超出 `bigint` 返回 `22003`；
`pg_get_viewdef`、`pg_index_has_property`、`pg_index_column_has_property` 可按名字/oid
反查视图 SQL 与索引属性；`current_setting` 读取会话参数快照，`has_*_privilege` 覆盖表权限
（schema/database/function 为近似判定）`pg_input_error_info(text, type)` 作为表函数返回 `message/detail/hint/sql_error_code`，
输入合法时返回 0 行。
超出 `i64` 的整数字面量按 `NUMERIC` 解析，`'-9223372036854775808'::bigint` 可正常转换。
布尔文本输入接受 `true/t/tr/tru`、`false/f/fa/fal/fals`、`yes/y/ye`、`no/n`、`on`、
`of/off`、`1/0`，忽略大小写与首尾空格；`boolean::text` 输出 `true`/`false`。
`DELETE FROM t AS alias` 可用，指定别名后引用原表名报 `42P01`。
`LIKE ... ESCAPE` 返回 `0A000`。

非递归 CTE（`WITH ... AS`）同样已支持：改写成派生表，**每次引用重新执行**（PG12+ 内联语义），
`AS MATERIALIZED` 返回 `0A000`。

`WITH RECURSIVE` 已支持：递归 CTE 先物化，再以「非递归项 → 反复求值递归项」的不动点方式展开，
CTE 名在递归项里绑定到**上一轮增量**（PG 语义）；`UNION` 跨迭代去重、`UNION ALL` 不去重。
上限 1000 轮 / 100 万行，超限 `54001`。限制：递归体必须是 `UNION [ALL]` 链
（`INTERSECT`/`EXCEPT`、混用 `UNION`/`UNION ALL` 均 `0A000`），递归项只能引用 CTE 一次
（多次 `0A000`），CTE 体上不允许 `LIMIT/OFFSET`（`0A000`），`ORDER BY` 在迭代结束后排序。
重新定义同名 CTE 的内层 `WITH` 不视为自引用。

`INSERT ... SELECT` 自 2026-12 起支持：源查询在写入前物化（自引用不会膨胀），
列数不匹配 `42601`，`ON CONFLICT`/`RETURNING`/identity 规则与 `VALUES` 一致。

## 7. L5：明确不做，以及替代方案

| 不做 | 原因 | 替代 |
| --- | --- | --- |
| `pg_dump` / `pg_restore` | 需要真系统目录、`ARRAY`、`pg_get_*` 完整语义 | `dayudb <dir> --backup dump.sql` / `--restore` |
| `pg_basebackup` / WAL 归档 | Fjall 无 checkpoint API、无 WAL 流 | KV 级物理快照 + 变更重放（`BACKUP SNAPSHOT TO`，非 `pg_basebackup` 兼容） |
| 逻辑复制 / 物理复制 | 单机架构，不做分布式 | 变更日志（CDC）可对接外部同步 |
| `CREATE EXTENSION` | 无扩展 ABI | 内置函数按需补充 |
| `SERIALIZABLE` / SSI | 未实现 | `REPEATABLE READ` + 行锁；并发冲突返回 `40001` |
| 两阶段提交 / XA / 跨节点事务 | 单库单进程，无全局事务管理器 | 多实例 + 外部协调（见 `acid.md` 第 7 节） |
| `DEFERRABLE` / `INITIALLY DEFERRED` 约束 | 约束即时校验 | `NOT VALID` + `VALIDATE CONSTRAINT`（迁移期） |
| 导出快照 / `SET TRANSACTION SNAPSHOT` | 快照不可跨会话传递 | 单读快照的在线备份（`--backup`） |
| VACUUM / `shared_buffers` / `pg_stat_statements` | 存储与执行模型不同 | 无对应物；`ANALYZE` 仅更新统计信息 |
| 多数据库 / 表空间 | 单库 `main` | 多实例（多数据目录） |

## 8. 其它已知限制

### 8.1 认证

- **多用户登录**：`CREATE ROLE ... LOGIN PASSWORD 'x'` 保存 SCRAM-SHA-256 校验子
  （`pg_authid.rolpassword`，`SCRAM-SHA-256$4096:<salt>$<stored>:<server>`），
  客户端用标准 SCRAM 认证；`NOLOGIN` 角色连接返回 `28000`，口令错误 `28P01`。
  未设置口令的角色在 trust 模式（服务端未给 `--password`）下放行，否则 `28P01`。
  目录里不存在的角色：trust 模式按引导用户放行（兼容旧行为），SCAM 模式拒绝。
- `--user`/`--password` 仍作为**引导超级用户**的单用户路径保留。
- `SET ROLE <role>` / `SET ROLE NONE` / `RESET ROLE` 切换 `current_user`（`session_user` 不变）；
  `SET SESSION AUTHORIZATION` 同时改变二者。
- schema 级权限持久化：`GRANT/REVOKE USAGE|CREATE ON SCHEMA`（`ALL` = 两者）。
  `CREATE TYPE/DOMAIN` 要求调用者对该 schema 有 `CREATE`（超级用户或 schema owner 直接放行）。
  `ON ALL TABLES IN SCHEMA` 展开成表级授权；`ON DATABASE` 是空操作（单库）。
  `WITH GRANT OPTION`、`INHERIT`/`REPLICATION`/`BYPASSRLS` 未持久化。
- `pg_authid`/`pg_shadow` 投影真实角色与校验子；视图没有会话身份，`passwd` 对所有会话可见
  （文档标注，单机可信部署假设）。
- `current_user`/`session_user`/`user`/`current_role`/`current_schema`/`current_database`
  可省略括号；`shobj_description`/`obj_description`/`col_description` 返回 NULL（无注释存储）。
- `CREATE/DROP GROUP` 等价于 `CREATE ROLE`（无 LOGIN）；`GRANT ... TO GROUP`/`REVOKE ... FROM GROUP`
  按角色处理。
- `CREATE/ALTER/DROP SCHEMA` 与 `schema.table` 限定对象已支持；未限定名按
  `search_path` 解析，`ALTER SCHEMA ... RENAME` 会迁移数据与依赖对象。
- `COMMENT ON ROLE/TABLE/COLUMN/...` 会持久化注释，`shobj_description`/`obj_description`/
  `col_description` 可读取；空串等同删除。
- `CREATE/DROP DATABASE` 在单库模式下只做权限检查后空操作；`GRANT ... ON DATABASE/SCHEMA`
  接受但不持久化。
- `CREATE/ALTER ROLE` 持久化 `SUPERUSER`、`LOGIN`、`CREATEROLE`、`CREATEDB`；
  `SET SESSION AUTHORIZATION role|DEFAULT` 切换当前会话用户，未知角色返回 `42704`。
- SCRAM 的凭据来自命令行，不落盘。

### 8.2 单数据库

启动包里的 `database` 参数被忽略，始终是 `main`；`pg_database` 只有一行。
`psql -d other` 不会报错，但仍然是同一库。

### 8.3 复制与通知

`LISTEN`/`UNLISTEN`/`NOTIFY` 与 PG 语义一致：**在事务提交时生效**，回滚（含 aborted 事务与
`ROLLBACK TO SAVEPOINT`）丢弃；同一事务内相同 `(channel, payload)` 只投递一次；频道名小写化；
嵌入式 API 用 `Session::take_notifications()` 取已提交通知。仍是进程内内存实现：重启后订阅
与未投递通知丢失，不支持跨节点。通知状态由 `Session` 维护，协议层在每个提交点
（Simple Query 批次末尾 / Extended Query `Sync`）同步订阅并投递。


### 8.4 版本号伪装

`server_version` 报 `16.0`，`version()` 报 `PostgreSQL 16.0 (dayudb 0.1.0)`。
这是为了让客户端/驱动走 PG16 的协议路径；**代价**是某些工具会启用我们没实现的 PG16 特性。
遇到这类报错，看 `version()` 里的 `dayudb` 后缀。

### 8.5 并发与资源

线程-连接模型，无连接池、无并发上限。`statement_timeout` 已有行扫描与连接循环检查点，
但**没有算子级中断**（大排序/哈希聚合内部不可打断）；检查粒度是行，不是毫秒级精确。
简单查询可用 `LIMIT` 提前终止；排序/聚合/连接仍全量物化，内存占用与中间结果大小线性相关。

### 8.6 会话参数（`SET`/`SHOW`/`RESET`）

`SET` 只接受白名单参数，未实现的参数不再“成功但无效果”：

| 类别 | 参数 | 行为 |
| --- | --- | --- |
| 实现 | `synchronous_commit` | `off` 提交不 fsync（可能丢失最近提交）；`on`/`local`/`remote_*` 同步 |
| 实现 | `statement_timeout` | 毫秒或 `Nms`/`Ns`；`0` 关闭；超时 `57014`，事务内进入 aborted |
| 存储 | `application_name`、`client_encoding`（仅 UTF8）、`DateStyle`（ISO/Postgres/SQL/German）、`TimeZone`（仅 UTC）、`extra_float_digits`、`standard_conforming_strings`（仅 on）、`search_path`、`default_transaction_isolation`（仅 `read committed`） | 接受并 `SHOW` 回显 |
| 只读 | `server_version`、`server_version_num`、`server_encoding`、`integer_datetimes`、`IntervalStyle`、`is_superuser`、`max_identifier_length`、`session_authorization` | `SET` 返回 `55P02` |
| 接受但无计划效果 | `enable_*`、`parallel_*`、`vacuum_cost_*`、`jit*`、`constraint_exclusion` | 校验值并 `SHOW`；不改变实际计划 |
| 不支持 | `work_mem`、`shared_buffers`、`lock_timeout` 等 | `0A000` |
| 未知 | 其他名字 | `42704` |

- `SET LOCAL` 只在当前事务内生效；协议下每条查询批次都有隐式事务，因此不会泄漏到下一批次。
- 事务回滚会撤销事务内的 `SET`。
- 已知偏离：`SET LOCAL` 在**没有**活跃事务时返回 `25P01`（PG 只发 WARNING）；
  `extra_float_digits` 被接受但不改变输出（Rust 浮点输出已是最短往返表示）。

### 8.7 声明类型约束（BREAKING）

2026-12 起，写入按列的声明类型校验：`VARCHAR(n)`/`CHAR(n)` 超长 `22001`，
`SMALLINT`/`INTEGER` 越界 `22003`，`REAL` 溢出 `22003`，`NUMERIC(p,s)` 舍入/溢出 `22003`。
显式 `CAST` 与 PG 一致：转字符串类型截断，转数值类型做范围检查。

迁移影响与步骤：

1. 旧版本写出的越界数据仍可读取、可备份；不会在启动或 `SELECT` 时失败。
2. 上生产前用 SQL 找出越界行，例如
   `SELECT id, length(v) FROM t WHERE v IS NOT NULL AND length(v) > 5`。
3. 依赖静默截断的写入改为显式 `CAST(... AS VARCHAR(n))`。
4. 旧 schema 中的 `CHAR(n)` 值可能带尾随空格；新版本写入会去掉，读取保持原样。

已知偏离：`CHAR(n)` 不补空格，比较按文本语义（PG 补齐并忽略尾随空格）。

### 8.8 静默无操作矩阵

每个“能被解析但无效果”的入口都必须是**报错**或**已实现**，并由
`crates/dayudb/tests/silent_noop.rs` 与 `scripts/check-silent` 守护。

| 入口 | 状态 |
| --- | --- |
| `SET` 未知/未实现/只读参数、`SET LOCAL` 事务外 | 报错（`42704`/`0A000`/`55P02`/`25P01`） |
| schema 限定符 `other.t`、目录 schema 写入 | 报错（`3F000`/`42501`） |
| `synchronous_commit`、`statement_timeout` | 已实现 |
| `search_path`、`application_name` 等白名单参数 | 已存储并可 `SHOW` |
| `REFRESH ... CONCURRENTLY`、`DECLARE ... BINARY CURSOR`、非默认 `COLLATE`、`ANALYZE VERBOSE`、`CREATE SEQUENCE ... AS <type>`、`PREPARE (types)` | 报错（`0A000`） |
| `FILTER`、命名窗口、窗口套聚合、`RANGE` 的 interval/date 偏移 | 报错（`0A000`） |
| `COPY ... FORMAT binary`、`FORCE_QUOTE`/`FORCE_NOT_NULL`/`ENCODING`/`ON_ERROR` | 报错（`0A000`） |
| 多维数组、`numeric[]` 等未支持元素类型、数组 `@>`/`<@`/`&&`、切片 | 报错（`0A000`） |
| 递归 CTE 的 `INTERSECT`/`EXCEPT`、混用 `UNION`/`UNION ALL`、多次自引用、`LIMIT` | 报错（`0A000`） |
| 递归 CTE 超过 1000 轮或 100 万行 | 报错（`54001`） |
| 数组排序比较（`<`/`<=`/`>`/`>=`）与 `ORDER BY 数组列` | 报错（`0A000`） |
| `CREATE INDEX ... NULLS FIRST/LAST` | 报错（`0A000`） |
| 启动包 `options`、`replication`、非 UTF8 `client_encoding` | 握手报错（`0A000`） |
| `TRUNCATE ... RESTART IDENTITY`、`SET TRANSACTION READ ONLY`、`CREATE TABLE ... INHERITS` | 报错（`42601`/`0A000`） |
| `INT[]` 列类型 | 报错（`0A000`）；表达式下标/字段访问保留解析（psql `\d` 依赖） |
| `DROP FUNCTION f(types)` 的签名列表 | 接受（无函数重载，名字唯一） |
| 函数体 | `AS '...'` 与 SQL 标准 `RETURN expression` 都支持；`PARALLEL`/`LEAKPROOF` 等选项被接受但无执行语义 |
| 函数重载 | 不支持；同名函数返回 `42723`，不会静默覆盖 |

维护规则：新增语法选项时，实现或报错 → 加矩阵测试 → 更新本表；解析器里被丢弃的
`eat_word` 会被 `scripts/check-silent` 拦截（`// silent-ok:` 可豁免）。

### 8.9 自增列

- `SMALLSERIAL`/`SERIAL`/`BIGSERIAL` 与 `GENERATED ... AS IDENTITY` 均已支持；
  序列名为 `<table>_<column>_seq`，随 `DROP TABLE`/`DROP COLUMN` 删除。
- `pg_get_serial_sequence('t','id')` 返回 `main.t_id_seq`（PG 返回 `public.t_id_seq`）。
- identity 仅支持 `START WITH`/`INCREMENT BY`；`MINVALUE`/`MAXVALUE`/`CYCLE`/`CACHE` 返回 `0A000`。
- `ALTER TABLE ... ALTER COLUMN ... ADD GENERATED` 未实现。
- `information_schema.columns.is_identity/identity_generation` 与
  `pg_attribute.attidentity` 已按声明类型投影。

### 8.10 事务与 ACID 的已知偏离

完整契约、隔离矩阵与不承诺清单见 [`acid.md`](acid.md)。与 PG 行为不同的点：

- **`READ COMMITTED` 下的并发更新可能返回 `40001`**：PG 等待行锁后重读最新行再应用表达式，
  dayudb 发现行已变化就返回可重试错误（不丢失更新，但错误率不同）。
- **提交失败的结果歧义**：LSM 下 persist 报错时数据可能已生效；`COMMIT` 报错应按“未知”处理。
- **aborted 事务里的 `COMMIT`** 返回 `25P02` 错误（PG 返回 `ROLLBACK` 命令标签，无错误）；
  事务一定回滚。
- **`ROLLBACK TO SAVEPOINT` 会清除 aborted 状态**（与 PG 一致）；锁不释放。
- 锁等待固定 5 秒后 `55P03`，没有 `lock_timeout` 语义。

## 9. 复现与验证

```bash
# 协议 + 语义单测
cargo test -p dayudb-server

# 客户端矩阵（第 2 节的依据）
./scripts/compat                 # 本机已安装的客户端
./scripts/compat --fast          # 只跑 psql（CI 使用）
./scripts/compat --full --online # 额外拉取 JDBC 驱动与 node-postgres
./scripts/compat --require psql  # 缺 psql 或失败时退出非零

# pg_regress 适配子集（参考，不作为门禁）
./scripts/pg-regress

# 逻辑备份往返
dayudb ./data --backup dump.sql && dayudb ./data2 --restore dump.sql
```

## 10. 新增兼容性条目的规则

1. 先在本文件或 `sql-surface.md` / `type-mapping.md` 增加一行，写明 Postgres 参照行为。
2. 加测试（协议层用 `tests/protocol.rs`，语义层用 sqllogictest）。
3. 若实现与原文档冲突，**改文档与改代码在同一个提交里**。
4. 不允许「静默降级」：不支持就报 `0A000` / `42601` / `42883`，不能返回近似结果。

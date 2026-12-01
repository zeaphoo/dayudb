# A1 多 schema 收敛计划

本文把 A1 从“补报错”拆成可独立提交、可回滚的结构性工作包。
A1 的目标不是实现 PostgreSQL 的全部 namespace 语义，而是让
未限定名、`search_path`、schema 限定 DDL、`ALTER SCHEMA RENAME` 在
真实客户端/ORM 路径上可预测地工作。

## 1. 目标与退出条件

### 目标

1. `public.t`、`main.t`、未限定 `t`（`public` 在 `search_path` 中时）指向同一对象。
2. `search_path` 按顺序解析；`$user` 展开；路径中不存在的 schema 被忽略而不是报错。
3. 未限定写操作落到 `search_path` 中第一个存在的 schema；没有可用 schema 时报 `3F000`。
4. `current_schema()` 返回第一个存在的 schema，没有则 `NULL`。
5. 表/视图/物化视图/序列/索引/类型等对象的限定名与未限定名行为一致。
6. `ALTER SCHEMA ... RENAME TO ...` 对空表、非空表、视图、序列、注释、索引、分区表可用，
   且重启后保持一致。
7. `pg_namespace`/`pg_class.relnamespace` 等 catalog 视图反映真实 schema。

### 非目标（本阶段不做）

- 多数据库、跨库名 `db.schema.table`（继续 `42601`）。
- `pg_catalog`/`information_schema` 写入。
- 临时 schema（`pg_temp`）。
- schema 级 ACL 持久化（保持当前“接受但不持久化”）。
- `CREATE SCHEMA ... CREATE TABLE ...` 内嵌元素。
- 函数/操作符/类型通过 `search_path` 的完整解析（只覆盖本项目已支持的对象）。

### 退出条件

- `tests/schema_path.rs`、`tests/schema_ddl.rs`、`tests/schema_rename.rs` 全绿。
- `tests/schema_qualifier.rs` 的旧断言按新语义更新，不再保留“`public.` 与裸名是两套对象”的行为。
- `scripts/ci` 全绿。
- psql 手工验证：`\dn`、`\dt`、`\d schema.t`、`SET search_path`、`ALTER SCHEMA ... RENAME`。
- `docs/compatibility.md` 4.3 与 `docs/sql-surface.md` Schema 行更新。
- `pg-report` 单文件复测：`create_schema`、`schema`、`guc`、`dependency`（不要求整文件通过）。

## 2. 当前状态与问题

### 已存在

- `catalog::Schema` 存于 `!cat/sc/<name>`；`public`/`main` 由 `get_schema` 内建返回。
- `CREATE/ALTER/DROP SCHEMA`、schema 限定名、`DROP SCHEMA CASCADE` 已有最小实现。
- `resolve_relation_read`/`resolve_relation_write` 已接入 `load_table`、`load_relation`、
  `CREATE TABLE`/CTAS/`CREATE VIEW`。
- `tests/schema_qualifier.rs` 覆盖 `public`/`main` 别名与未知 schema。

### 核心不一致

1. **存储上没有规范化**：裸名 `t` 和 `public.t` 是两套元数据/行键；
   `main.t` 又是第三套。`get_schema("public")` 内建，但对象键不做别名。
2. **读解析先查裸名，再查路径**：即使 `public` 不在 `search_path`，裸名仍可见；
   且 `public.t` 不会被未限定 `t` 找到。
3. **写解析只看路径第一项**：第一项不存在时仍拼出 `其他名`，而不是继续找下一个存在的 schema。
4. **`SET search_path` 在 SET 时校验 schema 存在**：PostgreSQL 允许设置不存在的 schema。
5. **默认值 `main`**：PostgreSQL 默认是 `"$user", public`；`$user` 未展开。
6. **对象覆盖不完整**：序列、索引、ENUM/DOMAIN、物化视图、`DROP`/`ALTER` 多数仍用原始名。
7. **没有 schema rename**：`ALTER SCHEMA ... RENAME` 仍 `0A000`。
8. **`ALTER TABLE ... SET SCHEMA` 只支持空表**；`rename_table` 只搬了行，未搬 rowid 计数器、
   注释、trigger/grant 键，也未改索引名。
9. **catalog 视图写死 `main`**：`pg_namespace` 只有三条固定行，`pg_class.relnamespace`
   全部是 `MAIN_NAMESPACE`，`pg_tables.schemaname` 全部 `main`。

## 3. 设计决策

### D1：规范名

- `public.x`、`main.x` 规范化为裸名 `x`。
- 其他 schema 保留 `schema.x`。
- 裸名在语义上属于 `public`；`main` 仅作为兼容别名，不再作为默认路径。
- 读取旧数据时保留兼容：`public.x`/`main.x` 若已存在，读解析可作为候选；
  但新写入一律写规范名，避免继续产生三套键。

### D2：`search_path`

- 默认值改为 `"$user", public`（`SHOW` 显示该字符串）。
- `$user` 在使用时展开为当前用户；对应 schema 不存在则跳过。
- `SET search_path` 只校验语法（标识符、`$user`、引号），不校验存在性。
- 空路径 `SET search_path = ''` 合法；之后未限定读 `42P01`，未限定写
  `3F000 no schema has been selected to create in`。
- 路径中 `public`/`main` 映射到裸名；其他映射为 `schema.name`。
- 显式限定名不受 `search_path` 影响；`public.x` 仍映射裸名。

### D3：解析顺序

读：

1. 显式限定：规范名后查对应对象；不存在报 `3F000` 或 `42P01`（按对象类型）。
2. 未限定：按 `search_path` 顺序，对每一项查表/视图/物化视图/序列等；
   第一个命中的对象胜出。`pg_catalog` 只对系统 catalog 视图隐式优先，不参与用户表查找。

写/DDL：

1. 显式限定：规范名，`ensure_schema` 校验。
2. 未限定：取 `search_path` 中第一个存在的 schema；没有则 `3F000`。
   `public`/`main` 映射裸名。

### D4：索引/序列/类型名

- 未限定 `CREATE INDEX i ON t`：索引名跟随表的 schema（`t` 在 `sp` 则存 `sp.i`）。
- 未限定 `CREATE SEQUENCE s`：跟随写解析，落到第一个存在的 schema。
- `CREATE TYPE`/`DOMAIN` 同理。
- `nextval('s')`/`regclass` 解析暂按关系名规则；若当前代码只支持文本序列名，则本阶段
  只保证 DDL 与显式限定路径，未限定 `nextval` 在 A1.2 一起补。

### D5：catalog OID

- 给 `Schema` 增加确定性 `schema_oid(name)`（与现有 `table_oid` 一致的哈希方案），
  不落盘，避免元数据版本升级。
- `pg_namespace` 从 `list_schemas` 生成；`public`/`main` 的 OID 固定。
- `pg_class.relnamespace`、`pg_tables.schemaname` 等按规范名拆分 schema/base。

### D6：`ALTER SCHEMA RENAME`

- 在单个 `WriteTransaction` 内完成；失败整体回滚。
- 复用/重构 `rename_table` 为 `move_relation(old, new)`：
  - 表元数据、行键、索引元数据与索引数据、rowid 计数器、统计、注释、grant、trigger；
  - 外键引用、分区父子关系；
  - 视图/物化视图元数据与物化行。
- 序列：`!seq/<name>` 键改名。
- 视图 SQL：用 lexer/token 级重写 `old.` 前缀和 `"old".`，不碰字符串/注释；
  所有引用旧 schema 的视图都要重写，不只旧 schema 内的视图。
- 列默认值/CHECK 表达式中的限定名做同样的 token 级重写。
- 行数据迁移是 O(rows)；`ALTER SCHEMA RENAME` 会持有表锁，文档标注大表风险与超时行为。

## 4. 工作包与步骤

### A1.1 `search_path` 契约（M，先做）

**目标**：先把“名字怎么解析”定死，后面对象改造都调用同一套函数。

步骤：

1. `settings.rs`：
   - 默认 `search_path` 改 `"$user", public`；
   - `normalize_search_path` 接受 `$user`、空串；保留标识符校验；不再拒绝未知 schema。
2. `lib.rs`：
   - 删除 `SET search_path` 时对 schema 存在性的 `3F000` 校验；
   - 每语句把原始值同步给 exec（保留 `$user`，不要提前展开）。
3. `exec.rs`：
   - 新增 `effective_search_path(tx, user) -> Vec<PathEntry>`；
   - 新增 `canonical_relation_name(name)`（`public`/`main` → 裸名）；
   - 重写 `resolve_relation_read`：按路径顺序，不再无条件先查裸名；显式名规范化；
   - 重写 `resolve_relation_write`：按路径找第一个存在的 schema；无则 `3F000`；
   - `current_schema` 返回第一个存在项；可选 `current_schemas(bool)` 返回数组文本。
4. 旧数据兼容：读候选允许 `public.x`/`main.x` 回退（按路径命中时），但写只写规范名。
5. 测试 `tests/schema_path.rs`：
   - `SET search_path = other` 成功，`SHOW` 回显 `other`；
   - `s1,s2` 同名表取 `s1`；删除 `s1` 后取 `s2`；
   - `$user` 展开；
   - 空路径读 `42P01`、写 `3F000`；
   - `public` 不在路径时裸名不可见；
   - `public.t` 与 `t` 同一对象；
   - `current_schema()` 与 `current_schemas(false)`。
6. 更新 `tests/settings.rs` 中 `SET search_path='other'` 的旧断言。

**错误码**：`3F000` 未知 schema/无写目标；`42P01` 未限定读不到；`22023` 非法标识符；
`42601` 三段名。

**DoD**：新测试全绿；`schema_qualifier.rs` 旧别名测试仍绿或按新语义更新；
`SHOW search_path` 默认值正确；`scripts/ci` 绿。

### A1.2 对象名规范化（M）

**目标**：所有已支持对象共用同一套规范名/解析。

步骤：

1. 抽出 `resolve_object_read(tx, kind, name)` / `resolve_object_write`，
   覆盖 table/view/materialized view/sequence/index/type/domain/function。
2. 写入路径接入：
   - `CREATE SEQUENCE`、`CREATE INDEX`、`CREATE MATERIALIZED VIEW`、
     `CREATE TYPE`/`DOMAIN`；
   - `DROP`/`ALTER`/`COMMENT`/`GRANT`/`TRIGGER`/`POLICY` 的目标名；
   - `CREATE TABLE ... (LIKE source)`、分区 `PARTITION OF`、外键引用表。
3. 索引名跟随表 schema；序列默认名跟随表规范名。
4. `CREATE TABLE public.t` 与 `CREATE TABLE t` 产生同一个键；重复创建报 `42P07`。
5. 显式 `pg_catalog`/`information_schema` 写入仍 `42501`。
6. 测试 `tests/schema_ddl.rs`：
   - `public.t`/`t`/`main.t` 同一对象；
   - `CREATE SEQUENCE public.s` 后 `nextval('s')`（若支持）与 `DROP SEQUENCE s`；
   - `CREATE INDEX public.i ON public.t` 后 `DROP INDEX i`；
   - `CREATE TYPE public.mood` 后列类型 `mood`/`public.mood`；
   - `CREATE MATERIALIZED VIEW` + `REFRESH` + `DROP` 未限定名；
   - schema 内 serial 序列名。
7. 更新 `docs/sql-surface.md` 对象行。

**DoD**：限定/未限定路径读写一致；重启后仍一致；`ci` 绿。

### A1.3 Catalog 反映 schema（M，可与 A1.2 并行）

**目标**：psql/ORM 能看到真实 schema，而不是固定 `main`。

步骤：

1. `catalog_views.rs` 增加 `schema_of(name) -> (&str, &str)`、`schema_oid(name)`。
2. `pg_namespace` 从 `catalog::list_schemas` 生成，`public`/`main` OID 固定，其他哈希。
3. `pg_class.relnamespace`/`relname` 按规范名拆分；`pg_tables`/`pg_views`/
   `pg_matviews`/`pg_indexes`/`pg_policies` 的 `schemaname` 用真实值。
4. `pg_class` 的 `relname` 只返回 base name，不再是 `schema.table`。
5. `information_schema.tables/columns` 的 `table_schema` 同步。
6. 测试 `tests/schema_catalog.rs`：
   - `CREATE SCHEMA s; CREATE TABLE s.t...` 后 `pg_namespace` 有 `s`；
   - `pg_class` 中 `relnamespace` 指向 `s` 的 OID，`relname='t'`；
   - `pg_tables.schemaname='s'`；
   - psql `\dn`/`\dt` 手工验证（不纳入自动测试）。
7. 更新 `docs/compatibility.md` catalog 章节。

**DoD**：固定 `main` 行消失；`pg_namespace` 可列出动态 schema；`ci` 绿。

### A1.4 `ALTER SCHEMA ... RENAME`（L，核心）

**目标**：可对真实数据 rename，而不只是改名元数据。

步骤：

1. AST：`Statement::AlterSchema { name, owner, rename: Option<String> }` 或新增
   `RenameSchema { name, new_name }`。
2. Parser：`ALTER SCHEMA a RENAME TO b`；`RENAME TO` 与 `OWNER TO` 分支。
3. 校验：
   - 旧 schema 存在且非 `public`/`main`：`3F000`/`2BP01`；
   - 调用者 owner/superuser：`42501`；
   - 新名合法且不存在：`42601`/`42P07`；
   - `new_name` 不能是 `pg_catalog`/`information_schema`。
4. 抽取 `move_relation(tx, old, new)`：
   - 行键批量搬移（沿用 `rename_table` 的 scan/set/delete，先收集键）；
   - 索引：元数据 `table`、索引名（跟随 relation）、索引数据前缀；
   - rowid 计数器、表统计、注释、grant、trigger；
   - 外键入边/出边、分区父子。
5. 视图/物化视图：
   - 元数据名与物化行前缀；
   - 视图 SQL 的 token 级 schema 前缀重写；扫描所有视图。
6. 序列：`!seq/<old>.*` → `!seq/<new>.*`；更新 `Column.sequence` 引用。
7. 默认值/CHECK 表达式重写；`search_path` 本身保持不变。
8. 事务边界：所有键搬移在现有写事务内；失败回滚；大表加锁提示。
9. 测试 `tests/schema_rename.rs`：
   - 空 schema rename；
   - 有表/数据/主键/唯一索引/二级索引；
   - 无主键表 rowid 计数器保持；
   - 视图/物化视图（含跨 schema 引用）；
   - 序列与 serial 默认值；
   - 注释、trigger/policy/grant；
   - 外键、分区父子；
   - 旧名不存在 `3F000`、新名冲突 `42P07`、非 owner `42501`、系统 schema `2BP01`；
   - rename 后重启再读。
10. 文档：`docs/storage-format.md` 增加 rename 键迁移说明；`docs/compatibility.md` 去掉
    “schema rename 仍 0A000”。

**DoD**：上述测试全绿；rename 后 `SELECT`/`INSERT`/索引扫描/外键/视图都正常；
`scripts/ci` 绿；单文件 pg-report `create_schema`/`dependency` 无新增 A 类错误。

### A1.5 非空表 `SET SCHEMA`（M，A2 重叠）

**目标**：复用 A1.4 的 `move_relation`，把 `ALTER TABLE ... SET SCHEMA` 从空表扩展到真实表。

步骤：

1. 删除 `set_table_schema` 的非空检查。
2. 调 `move_relation(old, new)`；校验新 schema 存在、目标名不冲突。
3. 索引名跟随新 schema；rowid/注释/trigger/grant 一并搬。
4. 测试 `tests/schema_ddl.rs`：非空表、索引、rowid、注释、外键。
5. 更新 `docs/sql-surface.md` 的 `ALTER TABLE` 行。

**DoD**：非空表搬移后数据/索引/rowid 正确；`ci` 绿。

### A1.6 权限、DROP 与清理（S）

步骤：

1. `CREATE SCHEMA AUTHORIZATION role`（无显式 schema 名）：schema 名 = role。
2. `CREATE SCHEMA` 权限从 `CREATEDB` 改为数据库 `CREATE` 权限（单库下按现有
   `can_create_db` 近似，保持文档说明）。
3. `DROP SCHEMA CASCADE` 补物化视图、ENUM/DOMAIN、函数、trigger/policy 依赖；
   `RESTRICT` 报 `2BP01`。
4. 清理 `create_table_as` 重复的 `ensure_schema`。
5. `DROP SCHEMA` 系统 schema 仍 `2BP01`；不存在 `3F000`。
6. 测试负例与 `DROP ... CASCADE`。
7. 更新 `docs/compatibility.md` 4.3、`docs/sql-surface.md`。

**DoD**：无遗留 `0A000` schema rename；`DROP SCHEMA` 行为与文档一致；`ci` 绿。

## 5. 实施顺序与提交

推荐顺序：

```text
A1.1 search_path 契约
  └─ A1.2 对象名规范化
       ├─ A1.3 catalog 反映 schema（可并行）
       └─ A1.4 ALTER SCHEMA RENAME
            └─ A1.5 非空 SET SCHEMA
                 └─ A1.6 权限/DROP/清理
```

每个工作包独立 openspec change，例如：

- `2026-12-03-a1-search-path`
- `2026-12-03-a1-object-names`
- `2026-12-03-a1-schema-catalog`
- `2026-12-03-a1-schema-rename`
- `2026-12-03-a1-set-schema-data`
- `2026-12-03-a1-schema-cleanup`

每个 change 的节奏：

1. 先写失败测试（红）。
2. 实现最小闭环。
3. `cargo check -p dayudb-sql` + 对应 integration test。
4. `./scripts/ci`。
5. 单文件 `PG_REPORT_ROOT=target/pg-report-<name> ./scripts/pg-report create_schema`（或相关文件）。
6. `openspec archive <change> -y`；`openspec validate --specs --strict`。
7. 更新 `docs/ecosystem/pg-regress-report.md`；commit + `git push origin main`。

## 6. 测试矩阵

| 场景 | 断言 |
| --- | --- |
| `public.t` / `t` / `main.t` | 同一对象；重复建 `42P07` |
| `s1,s2` 同名表 | 命中 `s1`；删 `s1` 后命中 `s2` |
| `search_path` 含不存在 schema | SET 成功，解析跳过 |
| `$user` | 当前用户 schema 存在时优先 |
| 空路径 | 读 `42P01`；写 `3F000` |
| 显式 `s.t` | 不受路径影响；未知 schema `3F000` |
| `public` 不在路径 | 裸名 `42P01` |
| `current_schema` | 第一个存在项；无则 NULL |
| `CREATE INDEX i ON sp.t` | 索引在 `sp`；`DROP INDEX sp.i` |
| `CREATE SEQUENCE s` | 落到写 schema；serial 默认值正确 |
| `CREATE TYPE mood` | 列类型解析与 drop 一致 |
| `ALTER SCHEMA a RENAME b` | 表/数据/索引/rowid/注释/视图/序列/外键/分区全迁移 |
| rename 冲突/权限 | `42P07`/`42501`/`2BP01` |
| 重启 | rename 与解析结果不变 |
| catalog | `pg_namespace`/`pg_class.relnamespace`/`pg_tables.schemaname` 正确 |

## 7. 风险与缓解

1. **旧数据同时存在 `t` 与 `public.t`**：读时按路径候选回退，写只写规范名；
   文档标注旧库可能保留重复对象，后续可提供检查工具，不做自动合并。
2. **`SET search_path` 不再报未知 schema**：这是 PG 行为；更新旧测试与 changelog。
3. **rename 大表 O(rows)**：单事务搬键，内存收集键列表；文档标注锁与超时风险；
   后续可做存储层 rename 原语，但不在 A1 范围。
4. **视图 SQL 文本重写误伤**：只用 lexer token，不碰字符串/注释；测试包含
   字符串里出现 `old.` 的用例。
5. **catalog OID 冲突**：沿用现有确定性哈希并测试几个固定名；冲突时文档说明为已知限制。
6. **`main` 兼容别名**：保留读兼容，不再作为默认；`SHOW search_path` 改为 PG 默认。
7. **rename 期间并发**：持有表锁；与现有 `ALTER TABLE` 一致；文档说明。

## 8. 第一刀

先做 **A1.1**，因为它决定后续所有对象解析的语义；在 A1.1 未定型前做 rename 会返工。
A1.1 的第一个提交应包含：

- `tests/schema_path.rs`（新文件，覆盖 7 个解析场景）；
- `settings.rs`/`lib.rs`/`exec.rs` 的路径解析改造；
- `docs/compatibility.md` 4.3 更新；
- openspec change `2026-12-03-a1-search-path`。

A1.1 通过后再开 A1.2；A1.3 可与 A1.2 并行；A1.4 rename 必须等 A1.1/A1.2 稳定后开始。

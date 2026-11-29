# Design: m5c-roles-and-privileges

## Context

现状（M5b 结束）：

- `Session` 没有身份概念，`ExecContext` 只有 engine/序列锁/视图栈。
- `pg_roles` 返回硬编码的一行 `dayudb`（`catalog_views.rs`），`pg_get_userbyid` 恒返回 `"dayudb"`，
  `pg_class.relowner` 恒为 `OWNER_OID`。
- `Table` 元数据没有属主；所有 DDL/DML 都无权限检查。
- 服务端启动包里已带 `user` 参数（用于 SCRAM），但没有传给会话。

## Goals / Non-Goals

**Goals:**

- 每个会话有确定的用户名，权限判定基于它。
- 表级 `GRANT/REVOKE` 生效，越权返回 `42501`（`insufficient_privilege`）。
- 属主与超级用户不受限；属主可转授（`OWNER TO`）。
- 元数据（`pg_roles`、`relowner`、`table_privileges`）反映真实状态。
- 存量数据与既有测试不需要改动即可运行（默认超级用户）。

**Non-Goals:**

- 列级权限、`WITH GRANT OPTION`、角色继承、`SET ROLE`、RLS、schema/数据库级权限。

## Decisions

### D1. 角色与授权独立存于 Catalog

```
/ns/main/db/main/!cat/rl/{name}          Role（name, superuser, login）
/ns/main/db/main/!cat/gr/{table}/{grantee}   Grant（privileges 位集, grant_option）
```

角色与表解耦，`DROP TABLE` 时顺手清理该表的授权条目。

`dayudb` 是**隐式**超级用户：不写入 Catalog、不可 `DROP ROLE`，由 `is_superuser` 直接判定。
这样 `Database::open` 不需要引导写入，`kill -9` 后的空目录也可直接使用。

### D2. `Table.owner` 与编码版本 5

`encode_table` 在末尾追加 `owner` 字符串，版本 4 → 5；`decode_table` 对 `version < 5`
回退为 `"dayudb"`。属主只影响权限判定，不影响行编码。

### D3. 权限判定集中在一个入口

```rust
enum Privilege { Select, Insert, Update, Delete, Truncate, References, Trigger }
fn require_privilege(tx, ctx, table_name, privilege) -> Result<()>
fn require_owner(tx, ctx, table_name) -> Result<()>
```

- 超级用户（`dayudb` 或 `roles.rolsuper`）直接放行。
- 属主对表拥有全部权限（含 DDL）。
- 其余用户查 `!cat/gr/{table}/{user}` 的位集。
- 授权检查**按语句粒度**在入口调用一次，避免在扫描/级联路径里反复查元数据。

检查点：

| 语句 | 检查 |
| --- | --- |
| `SELECT`（含子查询、join、视图展开后的基表） | `SELECT` |
| `INSERT` / `UPDATE` / `DELETE` / `TRUNCATE` | 同名权限 |
| `ALTER TABLE` / `DROP TABLE` / `CREATE INDEX` / `DROP INDEX` / `GRANT` / `REVOKE` | 属主 |
| `CREATE TABLE` / `CREATE VIEW` / `CREATE SEQUENCE` | 无（无 schema 概念），新建对象属主 = 当前用户 |
| 创建外键 | 父表 `REFERENCES` |

视图按 PostgreSQL 语义应当以视图属主身份访问基表；当前实现按调用者检查基表，
**更严格但不会越权**，在 `docs/compatibility.md` 记录。

### D4. 授权粒度只到表

`GRANT SELECT (col)`、`WITH GRANT OPTION`、`REVOKE GRANT OPTION FOR` 一律返回 `0A000`，
并在消息里说明「列级权限尚未支持」。理由：列级权限要求执行器做列裁剪与列级校验，
与当前的「语句级一次检查」冲突，硬做会产生难以解释的半成品。

### D5. 服务端把认证用户传给会话

`startup_handshake` 已经解析出 `user`，改为把用户名一路传到 `serve_connection_io`，
调用 `session.set_user(user)`。trust 模式下用户名即启动包中的 `user`，
未提供时退回配置里的 `--user`。

### D6. `DROP ROLE` 与 `DROP TABLE` 的清理

- `DROP ROLE`：超级用户可执行；若角色拥有任何表，返回 `2BP01`；否则删除角色与它的授权条目。
- `DROP TABLE`：删除该表的所有授权条目（`/!cat/gr/{table}/` 前缀扫描）。

## Risks / Trade-offs

- [漏检越权] → 语句入口集中检查 + 每个 DML/DDL 一条 `42501` 测试。
- [误拒存量脚本] → 默认用户仍是超级用户；属主判定对存量表回退 `dayudb`。
- [视图语义偏严] → 文档记录：无基表权限时即便有视图权限也会被拒。
- [编码版本再 +1] → 只追加字段，v4 数据可读；与 M5b 的 v4 共存判断。
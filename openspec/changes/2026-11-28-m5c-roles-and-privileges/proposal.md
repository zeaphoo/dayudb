# Proposal: m5c-roles-and-privileges

## Why

当前所有连接都以同一个隐式超级用户 `dayudb` 运行：没有角色、没有 `GRANT/REVOKE`、
`pg_roles` 只有一行硬编码，`pg_class.relowner` 永远是同一个 OID。这带来两个问题：

1. **多租户/多角色场景不可用**：无法限制某个连接只能读某些表。
2. **元数据不真实**：ORM 与迁移工具会查询 `pg_roles`、`information_schema.table_privileges`、
   `pg_class.relowner`，拿到的是假数据。

M5 要求「权限与 RLS 测试通过」。权限体系是 RLS 的前置（RLS 策略按角色生效），
所以先做角色与对象权限，RLS 放到下一个 change。

## What Changes

- 角色：`CREATE ROLE name [SUPERUSER|NOSUPERUSER] [LOGIN|NOLOGIN]`、`DROP ROLE name [IF EXISTS]`；
  `dayudb` 是内置的引导超级用户（不可删除）。
- 会话身份：`Session::set_user`，服务端用启动包里的 `user` 参数，嵌入式默认 `dayudb`；
  新增 `current_user()` / `session_user()`。
- 对象属主：`Table` 增加 `owner`（编码版本 4 → 5，旧目录按 `dayudb` 解读）；
  新增 `ALTER TABLE ... OWNER TO role`。
- 权限：`GRANT {SELECT|INSERT|UPDATE|DELETE|TRUNCATE|REFERENCES|TRIGGER|ALL} ON table[, ...]
  TO role[, ...]`、`REVOKE ... FROM role[, ...]`，表级授权。
- 检查：`SELECT`/`INSERT`/`UPDATE`/`DELETE`/`TRUNCATE` 按权限放行，违反返回 `42501`；
  DDL（`ALTER TABLE`/`DROP TABLE`/`CREATE INDEX`/`DROP INDEX`/`GRANT`/`REVOKE`）要求属主或超级用户；
  创建外键要求父表的 `REFERENCES` 权限；属主与超级用户隐含全部权限。
- 元数据：`pg_roles` 返回真实角色；`pg_class.relowner`、`pg_tables.tableowner`、
  `pg_get_userbyid` 返回真实属主；`information_schema.table_privileges` 返回真实授权。
- 新增 `crates/dayudb/tests/m5c.rs`。

**明确不做**（后续 change）：

- 列级权限（`GRANT SELECT (col)`）与 `WITH GRANT OPTION`：返回 `0A000` 并说明原因。
- 行级安全（RLS）与 `CREATE POLICY`：`m5d`。
- `CREATE USER`/`CREATE GROUP` 别名、角色继承链（`IN ROLE`）、`SET ROLE`。
- schema 级权限（当前只有 `main` schema）、数据库级权限。

## Capabilities

### New Capabilities

- `roles-and-privileges`：角色、对象属主、表级授权、权限检查与元数据投影。

## Impact

- 磁盘格式：`Table` 编码版本 4 → 5（新增 owner 段，只追加）。
- 兼容性：存量表属主按 `dayudb` 解读，行为不变；新连接默认仍是超级用户 `dayudb`。
- 安全：服务端 TLS/SCRAM 已认证用户名现在会真正决定权限，而不再只是显示属性。
- 风险：权限检查点若遗漏会造成越权或误拒；用「每个语句入口都调用一次检查」+ 表驱动测试兜底。
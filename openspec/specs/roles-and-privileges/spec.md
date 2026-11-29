# roles-and-privileges Specification

## Purpose
定义角色与对象属主模型、表级 GRANT/REVOKE、超级用户与属主例外，以及权限拒绝时返回的错误语义。

## Requirements

### Requirement: 角色

服务器 SHALL 支持 `CREATE ROLE name [SUPERUSER | NOSUPERUSER] [LOGIN | NOLOGIN]`
与 `DROP ROLE name [IF EXISTS]`；角色名 MUST 在 Catalog 中唯一，重复创建 MUST 返回 `42710`。
`dayudb` MUST 作为内置超级用户始终存在且不可删除。删除仍拥有对象的角色 MUST 返回 `2BP01`。

#### Scenario: 创建与删除角色

- **WHEN** 执行 `CREATE ROLE alice LOGIN` 后查询 `pg_roles`
- **THEN** 返回包含 `alice` 的行，`rolcanlogin` 为真

#### Scenario: 删除仍拥有表的角色

- **WHEN** 角色 `alice` 拥有表，执行 `DROP ROLE alice`
- **THEN** 返回 SQLSTATE `2BP01`

### Requirement: 对象属主

每张表 MUST 有属主，`CREATE TABLE` 时属主 MUST 为当前会话用户；存量表（编码版本早于 5）
MUST 视为属主 `dayudb`。`ALTER TABLE name OWNER TO role` MUST 转移属主，角色不存在时返回 `42704`。
属主 MUST 隐含该表的全部权限。

#### Scenario: 属主隐含权限

- **WHEN** 用户 `alice` 创建表后未授予任何人权限
- **THEN** `alice` 对该表可执行 `SELECT`/`INSERT`/`UPDATE`/`DELETE`/`ALTER`/`DROP`

### Requirement: 授权与撤销

服务器 SHALL 支持 `GRANT {SELECT|INSERT|UPDATE|DELETE|TRUNCATE|REFERENCES|TRIGGER|ALL}
ON table [, ...] TO role [, ...]` 与 `REVOKE ... FROM role [, ...]`。
授权 MUST 幂等（重复授予不报错）；撤销后 MUST 立即失效。列级授权 `GRANT ... (column)`、
`WITH GRANT OPTION`、`REVOKE GRANT OPTION FOR` MUST 返回 `0A000`。
非属主且非超级用户执行 `GRANT`/`REVOKE` MUST 返回 `42501`。

#### Scenario: 授予查询权限

- **WHEN** 属主执行 `GRANT SELECT ON t TO alice`
- **THEN** 会话用户 `alice` 可 `SELECT`，但 `INSERT` 仍返回 `42501`

#### Scenario: 撤销权限

- **WHEN** 属主执行 `REVOKE SELECT ON t FROM alice`
- **THEN** `alice` 的 `SELECT` 立即返回 `42501`

### Requirement: 权限检查

服务器 MUST 在语句入口检查权限：`SELECT`/`INSERT`/`UPDATE`/`DELETE`/`TRUNCATE` 需要同名权限，
`ALTER TABLE`/`DROP TABLE`/`CREATE INDEX`/`DROP INDEX` 需要属主，创建外键需要父表 `REFERENCES`。
超级用户 MUST 绕过所有检查。检查失败 MUST 返回 SQLSTATE `42501`，且 MUST NOT 修改任何数据。

#### Scenario: 越权写入被拒绝

- **WHEN** 只有 `SELECT` 权限的用户执行 `INSERT INTO t VALUES (...)`
- **THEN** 返回 SQLSTATE `42501`，表中数据不变

#### Scenario: 外键需要父表 REFERENCES

- **WHEN** 无父表 `REFERENCES` 权限的用户创建引用该表的外键
- **THEN** 返回 SQLSTATE `42501`；授权后同一语句成功

### Requirement: 身份与元数据

会话 MUST 有确定的当前用户：服务端 MUST 使用启动包中的 `user` 参数，嵌入式 MUST 默认为 `dayudb`。
`current_user()` 与 `session_user()` MUST 返回该用户名。`pg_roles` MUST 返回全部角色，
`pg_class.relowner`、`pg_tables.tableowner` 与 `pg_get_userbyid` MUST 返回真实属主，
`information_schema.table_privileges` MUST 返回真实授权行。

#### Scenario: 查询角色与属主

- **WHEN** 用户 `alice` 创建表 `t` 后查询 `pg_tables`
- **THEN** `t` 的 `tableowner` 为 `alice`，`pg_get_userbyid` 返回 `alice`

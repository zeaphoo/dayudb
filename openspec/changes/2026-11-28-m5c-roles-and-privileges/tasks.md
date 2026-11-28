# Tasks

## 1. Catalog：角色、授权、属主

- [x] 1.1 `Role` / `Privilege` / `Grant` 类型与 `!cat/rl/`、`!cat/gr/` key 布局；验证：编码 round-trip 单测
- [x] 1.2 `create_role` / `drop_role` / `get_role` / `list_roles`、`put_grant` / `get_grant` / `list_grants` / `delete_grant`；验证：单测覆盖「无授权返回空集」
- [x] 1.3 `Table.owner` 与编码版本 4 → 5（旧版本回退 `dayudb`）；验证：v4 样本解码得到默认属主
- [x] 1.4 `DROP TABLE` 清理该表授权条目；验证：重建同名表后旧授权不生效

## 2. 会话身份

- [x] 2.1 `ExecContext.user`、`Session::set_user` / `user()`、`Database::connect_as`；验证：嵌入式 API 指定用户后 `current_user()` 返回该用户
- [x] 2.2 服务端把启动包 `user` 传给会话（trust 与 SCRAM 两条路径）；验证：协议测试断言 `current_user`
- [x] 2.3 `current_user()` / `session_user()` 函数；验证：单测与 psql 冒烟

## 3. 语法

- [x] 3.1 `CREATE ROLE name [SUPERUSER|NOSUPERUSER] [LOGIN|NOLOGIN]`、`DROP ROLE name [IF EXISTS]`；验证：AST/解析单测
- [x] 3.2 `GRANT {SELECT|INSERT|UPDATE|DELETE|TRUNCATE|REFERENCES|TRIGGER|ALL} ON t[, ...] TO r[, ...]`；验证：解析与执行
- [x] 3.3 `REVOKE ... FROM r[, ...]`；验证：撤销后权限立即失效
- [x] 3.4 `ALTER TABLE t OWNER TO r`；验证：属主转移后可执行 DDL
- [x] 3.5 列级 `GRANT SELECT (col)`、`WITH GRANT OPTION` 返回 `0A000`；验证：错误码断言

## 4. 权限检查

- [x] 4.1 `require_privilege` / `require_owner`（超级用户、属主、位集三条分支）；验证：单测
- [x] 4.2 `SELECT` / `INSERT` / `UPDATE` / `DELETE` / `TRUNCATE` 越权返回 `42501`；验证：五种语句各一例
- [x] 4.3 DDL 要求属主：非属主 `ALTER TABLE` / `DROP TABLE` / `CREATE INDEX` / `GRANT` 返回 `42501`；验证：四条语句各一例
- [x] 4.4 创建外键要求父表 `REFERENCES`；验证：无权限返回 `42501`，授予后成功
- [x] 4.5 属主隐含全部权限、超级用户绕过检查；验证：属主无需显式授权即可读写

## 5. 元数据

- [x] 5.1 `pg_roles` 返回真实角色（含隐式 `dayudb`）；验证：查询角色列表
- [x] 5.2 `pg_class.relowner` / `pg_tables.tableowner` / `pg_get_userbyid` 返回真实属主；验证：三条查询
- [x] 5.3 `information_schema.table_privileges` 返回真实授权行；验证：查询授权
- [x] 5.4 psql `\du` 可用；验证：手工 psql 验收

## 6. 质量与文档

- [x] 6.1 新增 `crates/dayudb/tests/m5c.rs`；验证：`cargo test -p dayudb --test m5c`
- [x] 6.2 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 6.3 更新 `README.md` 与 `docs/compatibility.md`：权限矩阵、视图按调用者检查的差异、未支持项
- [x] 6.4 `openspec validate 2026-11-28-m5c-roles-and-privileges --strict` 通过
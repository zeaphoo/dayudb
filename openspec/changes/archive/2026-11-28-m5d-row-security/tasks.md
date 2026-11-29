# Tasks

## 1. Catalog：策略与开关

- [x] 1.1 `Policy` / `PolicyCommand` 类型与 `Table` 的 `row_security` / `force_row_security` / `policies` 字段；验证：全 crate 编译
- [x] 1.2 编码版本 5 → 6，旧版本读取默认关闭；验证：round-trip 单测 + v5 样本解码
- [x] 1.3 表删除时策略随表消失（随 `Table` 编码天然成立）；验证：`DROP TABLE` 后重建表无策略

## 2. 语法

- [x] 2.1 `ALTER TABLE t ENABLE|DISABLE ROW LEVEL SECURITY`、`FORCE|NO FORCE ROW LEVEL SECURITY`；验证：解析 + 执行
- [x] 2.2 `CREATE POLICY name ON t [AS PERMISSIVE|RESTRICTIVE] [FOR ...] [TO ...] [USING (...)] [WITH CHECK (...)]`；验证：四种命令与角色列表
- [x] 2.3 `DROP POLICY [IF EXISTS] name ON t`；验证：幂等与 `42704`

## 3. 生效语义

- [x] 3.1 判定函数：未启用/超级用户/属主 → 跳过；启用且非属主 → 应用策略；验证：三条分支
- [x] 3.2 `SELECT` 过滤：permissive OR、restrictive AND、无 permissive 则全拒；验证：三种组合
- [x] 3.3 `INSERT` 的 `WITH CHECK` 拒绝非法行（`42501`）；`UPDATE` 用 `USING` 选行 + `WITH CHECK` 校验；`DELETE` 用 `USING`；验证：三条 DML 路径
- [x] 3.4 `TO role` 限定与 `FOR ALL` 的组合；验证：多角色、`FOR ALL` + 具体命令共存
- [x] 3.5 `FORCE ROW LEVEL SECURITY` 让属主也受约束；验证：属主在 FORCE 下只能看到自己的行

## 4. 元数据

- [x] 4.1 `pg_policy` 返回真实策略（`polcmd`/`polpermissive`/`polroles`/`polqual`/`polwithcheck`）；验证：查询
- [x] 4.2 `pg_class.relrowsecurity` / `relforcerowsecurity` 反映开关；验证：查询
- [x] 4.3 新增 `pg_policies` 视图；验证：psql `\d` 与查询

## 5. 质量与文档

- [x] 5.1 新增 `crates/dayudb/tests/m5d.rs`；验证：`cargo test -p dayudb --test m5d`
- [x] 5.2 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 5.3 更新 `README.md` 与 `docs/compatibility.md`：RLS 语义、默认拒绝、例外路径
- [x] 5.4 `openspec validate 2026-11-28-m5d-row-security --strict` 通过
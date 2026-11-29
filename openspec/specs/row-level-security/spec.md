# row-level-security Specification

## Purpose
定义 RLS 开关、PERMISSIVE/RESTRICTIVE 策略组合、命令与角色范围，以及超级用户和属主在策略下的例外规则。

## Requirements

### Requirement: 行级安全开关

服务器 SHALL 支持 `ALTER TABLE t ENABLE ROW LEVEL SECURITY`、`DISABLE ROW LEVEL SECURITY`、
`FORCE ROW LEVEL SECURITY` 与 `NO FORCE ROW LEVEL SECURITY`。开关 MUST 持久化在表元数据中；
新表 MUST 默认关闭。开关状态 MUST 可通过 `pg_class.relrowsecurity` 与 `relforcerowsecurity` 查询。

#### Scenario: 启用后默认拒绝

- **WHEN** 属主对表启用 RLS 但未创建任何策略，非属主用户查询该表
- **THEN** 返回 0 行（不是报错）

#### Scenario: 属主绕过

- **WHEN** RLS 已启用但未 `FORCE`，属主查询该表
- **THEN** 属主看到全部行

### Requirement: 策略定义

服务器 SHALL 支持 `CREATE POLICY name ON t [AS PERMISSIVE | RESTRICTIVE]
[FOR ALL | SELECT | INSERT | UPDATE | DELETE] [TO role [, ...]]
[USING (expr)] [WITH CHECK (expr)]` 与 `DROP POLICY [IF EXISTS] name ON t`。
同一表内策略名 MUST 唯一（重复创建 `42710`）；删除不存在的策略 MUST 返回 `42704`（`IF EXISTS` 时幂等）。
策略名冲突、非法表达式 MUST 在创建时报错而不是在查询时才发现。

#### Scenario: 创建与删除策略

- **WHEN** `CREATE POLICY tenant_isolation ON t USING (tenant_id = current_user_id())` 后执行 `DROP POLICY tenant_isolation ON t`
- **THEN** 两次语句都成功，`pg_policy` 中先出现后消失

### Requirement: 策略生效语义

`PERMISSIVE` 策略之间 MUST 为 OR，`RESTRICTIVE` 之间 MUST 为 AND，两组之间 MUST 再取 AND；
没有任何 `PERMISSIVE` 策略时 MUST 拒绝全部行。`SELECT` 与 `DELETE` MUST 使用 `USING`，
`INSERT` MUST 使用 `WITH CHECK`，`UPDATE` MUST 用 `USING` 选行并用 `WITH CHECK` 校验新行。
`FOR ALL` 策略 MUST 参与全部四种命令。`TO` 为空的策略 MUST 对所有角色生效，否则仅对列出的角色生效。

#### Scenario: 租户隔离

- **WHEN** 表含 `tenant_id`，策略 `USING (tenant_id = 1)` 只授予 `alice`
- **THEN** `alice` 只看到 `tenant_id = 1` 的行，其他用户看到 0 行

#### Scenario: WITH CHECK 拦截写入

- **WHEN** 策略 `FOR INSERT WITH CHECK (tenant_id = 1)` 生效，用户插入 `tenant_id = 2`
- **THEN** 返回 SQLSTATE `42501`，表中数据不变

#### Scenario: RESTRICTIVE 收紧

- **WHEN** 一个 `PERMISSIVE` 策略放行 5 行，另一个 `RESTRICTIVE` 策略只允许其中 2 行
- **THEN** 查询只返回这 2 行

### Requirement: 例外与元数据

超级用户 MUST 始终绕过行级安全；属主 MUST 在未 `FORCE` 时绕过。外键级联等完整性维护路径
MUST NOT 受策略限制。`pg_policy` MUST 返回真实策略（`polname`、`polrelid`、`polcmd`、
`polpermissive`、`polroles`、`polqual`、`polwithcheck`），并 MUST 提供 `pg_policies` 兼容视图。

#### Scenario: 查询策略元数据

- **WHEN** 创建策略后查询 `pg_policy` 与 `pg_policies`
- **THEN** 能拿到策略名、命令类型、是否 permissive、角色列表与表达式文本

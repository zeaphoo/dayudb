# Spec Delta

## ADDED Requirements

### Requirement: INSERT ... SELECT

`INSERT INTO t [(columns)] SELECT ...` MUST 执行源查询并按位置写入目标列。
源查询 MUST 在写入开始前物化，自引用时 MUST NOT 读到本次插入的行。
列数与目标列数不一致 MUST 返回 `42601`；类型不匹配 MUST 返回 `42804`
（或声明类型约束的 `22001`/`22003`）。
`ON CONFLICT`、`RETURNING` 与 identity 列规则 MUST 与 `INSERT ... VALUES` 一致；
源查询 MUST 受 SELECT 权限与行级安全策略约束。

#### Scenario: 基本复制

- **WHEN** 执行 `INSERT INTO dst (id, name) SELECT id, name FROM src`
- **THEN** 目标表得到源表的全部行，列按位置映射

#### Scenario: 列数不匹配

- **WHEN** 执行 `INSERT INTO t (a, b) SELECT x FROM src`
- **THEN** 返回 SQLSTATE `42601`，不写入任何行

#### Scenario: 自引用

- **WHEN** 对已有 2 行的表执行 `INSERT INTO t SELECT id + 100, name FROM t`
- **THEN** 只插入 2 行（源在写入前物化），不会递归膨胀

#### Scenario: identity 规则

- **WHEN** 向 `GENERATED ALWAYS AS IDENTITY` 列显式 SELECT 值写入
- **THEN** 返回 SQLSTATE `428C9`，除非使用 `OVERRIDING SYSTEM VALUE`

#### Scenario: 与 ON CONFLICT 组合

- **WHEN** 执行 `INSERT INTO t SELECT ... ON CONFLICT (id) DO NOTHING`
- **THEN** 冲突行被跳过，其余行写入

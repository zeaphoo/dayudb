# schema-evolution Specification

## Purpose
定义 TRUNCATE、表/列改名、增删列、默认值与约束变更的原子性、数据回填，以及索引与外键引用的同步维护。

## Requirements

### Requirement: TRUNCATE

服务器 SHALL 支持 `TRUNCATE [TABLE] name [, ...]`；语句 MUST 删除表中所有行与它们的索引条目，
MUST 保留表定义、索引定义与约束，并 MUST 返回受影响的行数。表不存在时 MUST 返回 SQLSTATE `42P01`。

#### Scenario: 清空表并保留结构

- **WHEN** 对含 3 行数据的表 `t` 执行 `TRUNCATE TABLE t`
- **THEN** `SELECT COUNT(*) FROM t` 返回 0，`INSERT` 仍可成功，已有索引继续被维护

#### Scenario: 清空不存在的表

- **WHEN** 执行 `TRUNCATE TABLE missing`
- **THEN** 返回 SQLSTATE `42P01`，当前事务中其它更改不受影响

### Requirement: 表与列改名

服务器 SHALL 支持 `ALTER TABLE name RENAME TO new_name` 与 `ALTER TABLE name RENAME [COLUMN] old TO new`。
表改名 MUST 保留全部行数据与索引条目；列改名 MUST 同步更新主键、唯一约束、索引列定义与
`CHECK` / `DEFAULT` 表达式中的标识符引用。目标名称冲突时 MUST 返回 `42P07`（表）或 `42701`（列）。

#### Scenario: 表改名后数据仍可读

- **WHEN** 表 `a` 含数据且有索引，执行 `ALTER TABLE a RENAME TO b` 后查询 `b`
- **THEN** 返回原数据，按索引列查询仍命中，`SELECT * FROM a` 返回 `42P01`

#### Scenario: 列改名保持约束

- **WHEN** 表 `t (id BIGINT PRIMARY KEY, age BIGINT CHECK (age > 0))` 执行 `ALTER TABLE t RENAME COLUMN age TO years`
- **THEN** `INSERT INTO t (id, years) VALUES (1, 5)` 成功，`years = -1` 仍触发 `23514`

### Requirement: 列定义演进

服务器 SHALL 支持 `ALTER TABLE name ADD [COLUMN] col type [NOT NULL] [DEFAULT expr]` 与
`ALTER TABLE name DROP [COLUMN] col [CASCADE | RESTRICT]`。

`ADD COLUMN` MUST 用默认值为已有行回填；`NOT NULL` 无默认值且表非空时 MUST 返回 `23502`；
`ADD COLUMN` 携带 `PRIMARY KEY` / `UNIQUE` 时 MUST 返回 `0A000`。

`DROP COLUMN` 在列被索引、唯一约束、主键或 `CHECK` 引用时 MUST 返回 `2BP01`，除非指定 `CASCADE`；
`CASCADE` MUST 删除依赖的索引与约束。删除不存在的列 MUST 返回 `42703`；删除主键列 MUST 返回 `2BP01`。

#### Scenario: 追加列并回填

- **WHEN** 表 `t` 已有 2 行，执行 `ALTER TABLE t ADD COLUMN score BIGINT DEFAULT 0`
- **THEN** `SELECT score FROM t` 返回两行 0，`INSERT` 省略该列时同样为 0

#### Scenario: 删除被索引引用的列

- **WHEN** 表 `t` 上存在索引 `idx_t_age`，执行 `ALTER TABLE t DROP COLUMN age`
- **THEN** 返回 SQLSTATE `2BP01`；执行 `ALTER TABLE t DROP COLUMN age CASCADE` 成功且索引被删除

### Requirement: 列属性与约束变更

服务器 SHALL 支持 `ALTER TABLE name ALTER [COLUMN] col SET DEFAULT expr`、`DROP DEFAULT`、
`SET NOT NULL`、`DROP NOT NULL`，以及 `ADD CONSTRAINT name UNIQUE (cols)` / `CHECK (expr)`、
`DROP CONSTRAINT name [IF EXISTS] [CASCADE | RESTRICT]`。

`SET DEFAULT` / `DROP DEFAULT` MUST 只影响后续写入，MUST NOT 回填已有行。`SET NOT NULL`
在表中存在 NULL 时 MUST 返回 `23502` 且 MUST NOT 修改约束。`ADD CONSTRAINT ... UNIQUE` MUST
校验已有数据，冲突时返回 `23505`；`CHECK` 违规时返回 `23514`。

#### Scenario: 默认值只影响新行

- **WHEN** 表 `t` 有 1 行 `n = 1`，执行 `ALTER TABLE t ALTER COLUMN n SET DEFAULT 7` 后插入新行
- **THEN** 旧行 `n` 仍为 1，新行 `n` 为 7

#### Scenario: 加非空约束被拒绝

- **WHEN** 表 `t` 存在 `n IS NULL` 的行，执行 `ALTER TABLE t ALTER COLUMN n SET NOT NULL`
- **THEN** 返回 SQLSTATE `23502`，后续 `INSERT` 仍允许 NULL

#### Scenario: 追加唯一约束

- **WHEN** 表 `t` 已有重复值，执行 `ALTER TABLE t ADD CONSTRAINT t_u UNIQUE (n)`
- **THEN** 返回 SQLSTATE `23505`，约束未创建

### Requirement: 结构变更的原子性

`TRUNCATE` 与 `ALTER TABLE` MUST 在单个事务内完成，执行期间 MUST 对目标表持有排他锁；
任一步骤失败 MUST NOT 留下部分生效的结构或数据。

#### Scenario: 回滚结构变更

- **WHEN** 在事务中执行 `ALTER TABLE t ADD COLUMN c BIGINT DEFAULT 0` 后 `ROLLBACK`
- **THEN** 列 `c` 不存在，已有行数据与回滚前一致

# referential-integrity Specification

## Purpose
定义外键的 DDL、子表写入校验、父表删除/更新动作传播、级联链执行顺序，以及改名/删列时的依赖维护语义。

## Requirements

### Requirement: 外键定义

服务器 SHALL 支持列级 `REFERENCES table [(column)]`、表级 `FOREIGN KEY (columns) REFERENCES table (columns)`
以及 `ALTER TABLE ... ADD CONSTRAINT name FOREIGN KEY (...) REFERENCES ...`，并 SHALL 支持
`ON DELETE` / `ON UPDATE` 的 `NO ACTION`、`RESTRICT`、`CASCADE`、`SET NULL`、`SET DEFAULT`。

创建外键时 MUST 校验：子表列存在且数量一致；父表与父列存在（省略父列时取父表主键）；
对应列类型完全相同（否则 `42804`）；父列构成主键或完整唯一约束（否则 `42830`）；
`SET NULL` 在子列不可空时 MUST NOT 在建约束阶段拒绝，但运行期置空失败 MUST 返回 `23502`。

#### Scenario: 创建并查询外键

- **WHEN** `CREATE TABLE child (id BIGINT PRIMARY KEY, parent_id BIGINT REFERENCES parent(id))`
- **THEN** `pg_constraint` 中出现 `contype = 'f'` 的行，`confrelid` 指向 `parent`

#### Scenario: 引用非唯一列被拒绝

- **WHEN** 对没有唯一约束的列创建外键
- **THEN** 返回 SQLSTATE `42830`

### Requirement: 子表写入检查

子表 `INSERT` 与 `UPDATE` MUST 校验外键：外键列任一分量为 NULL 时 MUST 跳过检查（`MATCH SIMPLE`）；
否则父表中 MUST 存在匹配行，不存在时返回 SQLSTATE `23503`。

#### Scenario: 插入不存在的父键

- **WHEN** `child.parent_id = 99` 而 `parent` 中无 `id = 99`
- **THEN** 返回 SQLSTATE `23503`，子表数据不变

#### Scenario: 外键列为 NULL

- **WHEN** 插入 `parent_id = NULL` 的子行
- **THEN** 插入成功，不触发检查

### Requirement: 父表删除与更新

父表 `DELETE` 与 `UPDATE` 改动被引用列时 MUST 按引用动作处理子行：
`NO ACTION` / `RESTRICT` 在存在子行时返回 `23503`；`CASCADE` MUST 删除或同步更新子行；
`SET NULL` MUST 将子外键列置 NULL；`SET DEFAULT` MUST 置为列默认值（无默认时为 NULL）。
级联 MUST 在同一事务内完成，级联链超限时 MUST 返回 `0A000` 而不是栈溢出。

#### Scenario: 级联删除

- **WHEN** 外键为 `ON DELETE CASCADE`，删除父行
- **THEN** 所有引用该父行的子行被删除，索引条目同步清理

#### Scenario: 限制删除

- **WHEN** 外键为默认 `NO ACTION` 且存在子行，删除父行
- **THEN** 返回 SQLSTATE `23503`，父行与子行都保留

#### Scenario: 置空

- **WHEN** 外键为 `ON DELETE SET NULL`，删除父行
- **THEN** 子行保留且外键列变为 NULL

### Requirement: 外键的 DDL 依赖

父表被外键引用时，`DROP TABLE` MUST 返回 SQLSTATE `2BP01`，除非指定 `CASCADE`；`CASCADE` MUST 删除引用方的外键定义。被引用表的 `TRUNCATE` MUST 返回 `0A000`。
删除被外键使用的列 MUST 返回 `2BP01`，`CASCADE` 时 MUST 一并删除相关外键（含其他表中的）。
`RENAME TABLE` 与 `RENAME COLUMN` MUST 同步更新外键定义中的表名与列名。

#### Scenario: 删除被引用的表

- **WHEN** `parent` 被 `child` 的外键引用，执行 `DROP TABLE parent`
- **THEN** 返回 SQLSTATE `2BP01`；执行 `DROP TABLE parent CASCADE` 成功且 `child` 的外键被移除

#### Scenario: 改名保持引用

- **WHEN** 对父表或被引用的父列执行改名
- **THEN** 子表外键定义自动指向新名称，后续插入仍按新名称校验

### Requirement: 外键元数据

`pg_constraint` MUST 为外键输出 `contype = 'f'`，并填 `confrelid`、`confkey`、
`confupdtype`、`confdeltype`；`information_schema.table_constraints` MUST 输出 `FOREIGN KEY` 行，
`information_schema.key_column_usage` 与 `information_schema.referential_constraints`
MUST 返回真实外键信息而不是空集。

#### Scenario: JDBC 读取外键

- **WHEN** 客户端查询 `pg_constraint` 与 `information_schema.referential_constraints`
- **THEN** 能拿到子表列、父表、父列与删除/更新动作

# Spec Delta

## ADDED Requirements

### Requirement: 输出列位置序号

`GROUP BY` 与 `ORDER BY` 中的整数常量 MUST 按输出列位置解析（从 1 开始）；
位置超出输出列数 MUST 返回 `42P10`；`GROUP BY` 引用聚合表达式 MUST 返回 `42803`。

#### Scenario: GROUP BY 序号

- **WHEN** 表中有 `alice` 两行、`bob` 一行，执行 `SELECT name, count(*) FROM t GROUP BY 1`
- **THEN** 返回两组：`alice` 计数 `2`、`bob` 计数 `1`

#### Scenario: ORDER BY 序号

- **WHEN** 执行 `SELECT name, id FROM t ORDER BY 2 DESC`
- **THEN** 结果按第二列 `id` 降序排列

#### Scenario: 序号越界

- **WHEN** 执行 `SELECT id FROM t ORDER BY 2`
- **THEN** 返回 `42P10`

#### Scenario: GROUP BY 聚合表达式

- **WHEN** 执行 `SELECT count(*) FROM t GROUP BY count(*)`
- **THEN** 返回 `42803`

### Requirement: 未支持的 SQL 构造必须报错

尚未实现的 SQL 构造 MUST 返回错误：不支持的功能 `0A000`，无法解析的语法 `42601`，
未知函数 `42883`。服务器 MUST NOT 静默忽略子句或返回近似结果。

#### Scenario: 窗口函数

- **WHEN** 执行 `SELECT row_number() OVER (ORDER BY id) FROM t`
- **THEN** 返回 `0A000`，不返回恒为 `1` 的列

#### Scenario: 无 OVER 的窗口函数

- **WHEN** 执行 `SELECT row_number() FROM t`
- **THEN** 返回 `0A000`

#### Scenario: 未支持的语法

- **WHEN** 执行 `SELECT id FROM t ORDER BY id LIMIT ALL`
- **THEN** 返回 `42601`

### Requirement: 事务内错误与中止

显式事务内任一条非事务控制语句失败后，事务 MUST 进入 aborted 状态；后续语句 MUST 返回
`25P02`，只有 `ROLLBACK` 与 `ROLLBACK TO` 可以继续。隐式事务内的错误 MUST 由服务端整体回滚，
MUST NOT 让会话停留在 aborted。

#### Scenario: 显式事务内查询失败

- **WHEN** 执行 `BEGIN` 后执行 `SELECT * FROM missing`，再执行 `SELECT 1`
- **THEN** 第二条查询返回 `25P02`，直到 `ROLLBACK`

#### Scenario: 隐式事务失败不污染会话

- **WHEN** Simple Query 串内一条语句失败，随后客户端发送新的查询
- **THEN** 新查询正常执行，`ReadyForQuery` 为 `I`

### Requirement: 字面量按目标类型解析

字符串字面量（`'...'`）在赋值与比较位置 MUST 按另一侧的目标类型解析，覆盖
`DATE`、`TIME`、`TIMESTAMP`、`TIMESTAMPTZ`、`BOOLEAN`、`UUID`、`JSONB`；
无法解析时 MUST 返回 PostgreSQL 对应错误：日期时间为 `22007`，布尔为 `22P02`。

#### Scenario: 插入日期字面量

- **WHEN** 向 `DATE` 列执行 `INSERT INTO t (d) VALUES ('2020-01-01')`
- **THEN** 插入成功，`d` 为 `2020-01-01`

#### Scenario: 比较日期字面量

- **WHEN** 执行 `SELECT id FROM t WHERE d = '2020-01-01'`
- **THEN** 返回 `d` 等于该日期的行，不返回 `42804`

#### Scenario: 非法字面量

- **WHEN** 向 `DATE` 列插入 `'2020-13-01'`
- **THEN** 返回 `22007`

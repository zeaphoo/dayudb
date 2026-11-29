# functions-and-triggers Specification

## Purpose
定义 SQL 与 PL/pgSQL 子集用户函数的创建与调用，以及行级触发器的创建、执行时序、行修改能力与限制。

## Requirements

### Requirement: 用户定义函数

服务器 SHALL 支持 `CREATE [OR REPLACE] FUNCTION name([arg type, ...]) RETURNS type
LANGUAGE sql | plpgsql AS <body>` 与 `DROP FUNCTION [IF EXISTS] name`。
函数体 MUST 支持美元引号。`sql` 语言函数体 MUST 是一条 `SELECT`；创建时 MUST 校验语法，
不合法 MUST 返回 `42601`/`0A000`。函数名重复且未指定 `OR REPLACE` MUST 返回 `42723`。

#### Scenario: SQL 函数被调用

- **WHEN** 创建 `add_one(n BIGINT) RETURNS BIGINT AS $$ SELECT $1 + 1 $$` 后执行 `SELECT add_one(41)`
- **THEN** 返回 42

#### Scenario: 参数名可用

- **WHEN** 函数体写作 `SELECT n * 2` 而参数名为 `n`
- **THEN** 调用时 `n` 正确绑定到实参

### Requirement: PL/pgSQL 子集

`plpgsql` 语言函数 MUST 支持 `BEGIN ... END`、`RETURN expr;`、`IF/ELSIF/ELSE ... END IF;` 与 `NULL;`。
不支持的语句 MUST 在创建或执行时报 `0A000`。执行到末尾没有 `RETURN` MUST 返回 `42601`。

#### Scenario: 条件分支

- **WHEN** 函数体用 `IF/ELSIF/ELSE` 根据符号返回 1/-1/0
- **THEN** 正数、负数、零分别返回 1、-1、0

### Requirement: 行级触发器

服务器 SHALL 支持 `CREATE TRIGGER name {BEFORE|AFTER} {INSERT|UPDATE|DELETE [OR ...]}
ON table [FOR EACH ROW] [WHEN (expr)] EXECUTE FUNCTION fn()` 与 `DROP TRIGGER [IF EXISTS] name ON table`。
触发器函数 MUST 为 `RETURNS trigger` 且语言为 `plpgsql`，否则 `42809`。触发器名在同一表内唯一（`42710`）。
`WHEN` 条件 MUST 可引用 `NEW.*` / `OLD.*`。

#### Scenario: AFTER 触发器写审计

- **WHEN** 在 `AFTER INSERT` 触发器里插入审计行并引用 `NEW.note`
- **THEN** 每次插入都会产生对应审计行，且 `NEW.note` 取到的是新行的值

#### Scenario: BEFORE 触发器取消行

- **WHEN** `BEFORE INSERT` 触发器在 `NEW.id < 0` 时返回 `NULL`
- **THEN** 该行被跳过，同一语句中其它行正常插入

### Requirement: 触发器执行语义与限制

BEFORE 触发器 MUST 在约束检查前执行；返回 `NULL` MUST 取消该行，返回 `NEW` MUST 放行。
AFTER 触发器 MUST 在行写入（含索引维护）之后执行。触发器内 DML MUST 与触发它的语句处于同一事务。
递归触发超过深度上限 MUST 返回 `54001`。`DROP TABLE` MUST 清理该表的触发器。

#### Scenario: 递归保护

- **WHEN** 触发器在自身表上执行 INSERT 且形成递归
- **THEN** 超过 16 层后返回 SQLSTATE `54001`，事务可回滚

# Proposal: m5g-functions-triggers

## Why

M5 的「存储过程与触发器」是 PLAN 里明确列出的企业特性，也是「复杂业务 schema 可迁移」的最后一块硬骨头：
真实 schema 里大量逻辑写在函数与触发器里。此前 dayudb 只有一个固定内置函数表，用户无法定义自己的函数。

## What Changes

- `CREATE [OR REPLACE] FUNCTION name([args]) RETURNS type LANGUAGE sql|plpgsql AS <body>` 与 `DROP FUNCTION [IF EXISTS]`；
  函数体支持 `$$...$$` 美元引号（词法层新增）。
- `sql` 语言函数：函数体是 `SELECT` 查询；参数既能用 `$1..$n` 也能用参数名引用；可在 `SELECT`/`WHERE`/`UPDATE SET` 等处调用。
- `plpgsql` 语言函数（子集）：`BEGIN ... END`、`RETURN expr;`、`IF/ELSIF/ELSE ... END IF;`、`NULL;`；
  触发器函数里额外支持 `NEW.col` / `OLD.col` 与普通 `INSERT/UPDATE/DELETE/SELECT` 语句。
- `CREATE TRIGGER name {BEFORE|AFTER} {INSERT|UPDATE|DELETE [OR ...]} ON table
  [FOR EACH ROW] [WHEN (expr)] EXECUTE FUNCTION fn()` 与 `DROP TRIGGER ... ON table`。
- 触发器按行触发：BEFORE 返回 `NULL` 取消该行，返回 `NEW` 放行；AFTER 在写入后执行；
  `WHEN` 条件可引用 `NEW`/`OLD`；递归深度上限 16。
- 函数与触发器持久化在 Catalog（`!cat/fn/{name}`、`!cat/tg/{table}/{name}`），`DROP TABLE` 清理其触发器。
- 新增 `crates/dayudb/tests/m5g.rs`。

**明确不做**：`DECLARE` 变量、`LOOP`/`WHILE`、异常处理、`RAISE`、`SECURITY DEFINER`、`INSTEAD OF` 触发器、
`FOR EACH STATEMENT` 触发器、BEFORE 触发器改写行（只能放行或取消）、触发器调用非 `plpgsql` 函数。

## Capabilities

### New Capabilities

- `functions-and-triggers`：用户函数（SQL / PL/pgSQL 子集）与行级触发器的定义、调用与执行语义。

## Impact

- 词法：新增美元引号字符串。
- 执行：表达式求值新增「用户函数」分支；`INSERT`/`UPDATE`/`DELETE` 增加 BEFORE/AFTER 触发点；
  `static_type` 需要读取函数返回类型（新增只读事务参数）。
- 权限：创建函数需要超级用户；创建/删除触发器需要表属主。
- 风险：触发器内递归 DML 可能放大写入；用深度上限与「触发器只支持行级」收敛。

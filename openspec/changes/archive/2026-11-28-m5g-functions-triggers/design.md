# Design: m5g-functions-triggers

## Context

- 表达式求值入口是 `eval_function(name, args, env, ctx, params)`，内置函数用一个大 `match`，未命中直接报错。
- `static_type` 负责给结果列推断类型，但它只拿到列/参数，没有 Catalog 访问。
- `INSERT`/`UPDATE`/`DELETE` 已经逐行处理并维护索引/外键/RLS，是插入触发点的天然位置。

## Goals / Non-Goals

**Goals:**

- 用户函数可在常见位置调用，参数名与 `$n` 都能用。
- 触发器能「放行 / 取消 / 在 AFTER 里做副作用（写审计表等）」。
- 语法错误在 `CREATE FUNCTION` / `CREATE TRIGGER` 时就暴露。

**Non-Goals:**

- 完整 PL/pgSQL（变量、循环、异常、`RAISE`、`SECURITY DEFINER`）、语句级触发器、`INSTEAD OF`。

## Decisions

### D1. 函数体存文本，调用时解析

`Function { args, returns, returns_trigger, language, body }` 存于 `!cat/fn/{name}`。
调用时才解析函数体：好处是函数定义不依赖当时的 AST 版本；代价是每次调用都要解析一次
（M7 可加计划缓存）。建函数时做一次语法校验，避免「建成功、调用才炸」。

### D2. SQL 语言函数：outer 环境绑定参数名

函数体按普通查询执行，`params` 传参数值（`$1..$n` 生效），同时用一个只含参数列的 `Env`
作为 `outer` 传入，于是 `SELECT n * 2` 里的 `n` 也能解析。要求返回单列、最多一行。

### D3. PL/pgSQL 子集：先解析成语句树再求值

`PlParser` 把函数体解析为 `PlStmt::{Return, Sql, If, Null}`，再 `eval_pl_statements` 求值。
解析与求值分离让 `IF` 的分支跳过变得简单，也让「建函数即校验语法」可复用。

`NEW`/`OLD` 通过 `PlRuntime.env_columns` 以限定列（`qualifier = "new"/"old"`）暴露；
`RETURN NEW` / `RETURN OLD` 这种「整行」用法在求值前文本特判。

### D4. 触发器内 DML：文本替换 NEW/OLD 后走普通执行路径

触发点已经持有写事务，因此 `INSERT/UPDATE/DELETE` 直接调用 `execute_mutation`。
但普通执行路径的 `Env` 看不到 `NEW`/`OLD`，所以在执行前把 `NEW.x`/`OLD.x` 替换成字面量
（`sql_literal`）。这样不需要给「所有 DML 路径」都再挂一层环境，代价是触发器内的 DML 文本会被重写。

### D5. 触发点位置

| 语句 | BEFORE | AFTER |
| --- | --- | --- |
| `INSERT` | 求值 defaults 之后、约束检查之前；`RETURN NULL` 跳过该行 | 写行与索引之后 |
| `UPDATE` | 计算新行之后、约束检查之前；`RETURN NULL` 跳过该行 | 写行、级联传播之后 |
| `DELETE` | 删除之前；`RETURN NULL` 跳过该行 | 删除之后 |

`WHEN` 条件只暴露 `NEW.*` / `OLD.*`（不暴露裸列名，避免与表列歧义）。

### D6. 权限与清理

- `CREATE FUNCTION` 需要超级用户（当前没有 schema 级权限模型）。
- `CREATE/DROP TRIGGER` 需要表属主或超级用户。
- `DROP TABLE` 时清理该表全部触发器；`DROP FUNCTION` 不检查触发器依赖（文档记录）。

## Risks / Trade-offs

- [每次调用都解析函数体] → 先保证语义正确，性能留到 M7。
- [触发器内 DML 触发自身递归] → 深度上限 16，超过返回 `54001`。
- [NEW/OLD 文本替换对复杂表达式有边界] → 只替换 `new.`/`old.` 前缀的列引用，字符串字面量不受影响
  （按字符扫描，至少能避免明显误替换）；文档记录该实现方式。

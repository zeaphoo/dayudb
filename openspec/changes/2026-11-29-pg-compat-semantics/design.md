# Design: pg-compat-semantics

## 目标

把「PG 客户端能安全使用」的四件事做实：**不静默返回错结果**、**隐式事务块**、
**Describe 无副作用**、**参数类型推断**。范围内不做新特性。

## 非目标

窗口函数、CTE、`ARRAY`、`INSERT ... SELECT`、`BETWEEN`、`ILIKE`、流式执行器、
`SERIALIZABLE`。它们继续「不支持但必须报错」。

---

## D1 不静默：序号解析与窗口函数报错

### 问题

- `ORDER BY 2`：`order.expr` 是 `Expr::Literal(BigInt(2))`，落在「按表达式求值」分支，
  每行算出同一个常量，排序退化为无操作。
- `GROUP BY 1`：同样当常量，所有行进入同一个组。
- `OVER`：`parser::skip_window_clause` 把整个窗口子句吃掉；`eval_function` 对
  `row_number`/`rank`/`dense_rank` 返回 `BigInt(1)`。

### 方案

1. **ORDER BY 序号**：在 `execute_select` 填 `keys` 的两处，先判断
   `Expr::Literal(Value::BigInt(n))`：`1 <= n <= values.len()` 时取 `values[n-1]`；
   否则返回 `42P10`（`ORDER BY position <n> is not in select list`）。
2. **GROUP BY 序号**：在 `from` 构建完成后，把输出列展开成 `Vec<Expr>`：
   `SelectItem::Expr` 取自身；`SelectItem::Star` 展开为 `Expr::Column(<from 列名>)`。
   再把 `GROUP BY` 里的整数常量替换成对应位置的表达式；越界 `42P10`；
   替换后仍含聚合函数则 `42803`。后续分组与 `collect_aggregate_keys` 统一使用替换后的列表。
3. **窗口函数**：`skip_window_clause` 改为返回 `0A000`
   （`window functions are not supported`）；`eval_function` 中 `row_number`/`rank`/
   `dense_rank` 改为返回同样的错误，处理「无 `OVER` 也调用」的情况。

### 为什么不「先实现窗口函数」

窗口函数需要按分区/帧重新扫描，与当前全物化执行器耦合但语义独立，是一个完整特性。
在此之前，**报错**是唯一诚实的行为。

---

## D2 字面量按目标类型解析（unknown 语义）

### 问题

`Value::Text` 与 `DATE`/`BOOLEAN` 等没有隐式转换，`coerce`（赋值）与 `compare`（比较）
都会返回 `42804`。PostgreSQL 的做法是字符串字面量类型为 `unknown`，由上下文决定。

### 方案（窄实现，不动存储与 `Value`）

1. **赋值位置**：`coerce` 增加 `Text -> Date/Time/Timestamp/TimestampTz/Boolean`，
   复用 `value::parse_date` / `parse_time` / `parse_timestamp` 与布尔词法；失败 `22P02`。
2. **比较位置**：在 `eval` 处理比较类 `BinOp` 时，若一侧是
   `Expr::Literal(Value::Text)`，用 `static_type` 求另一侧类型；若是
   `Date`/`Time`/`Timestamp`/`TimestampTz`/`Boolean`/`UUID`/`Jsonb`，
   先 `cast` 字面量再比较。只对**字面量**生效，列的 `TEXT` 与日期列比较仍然报错。

### 已知偏差

PostgreSQL 的 `unknown` 会传播到函数参数与 `IN`/`BETWEEN`；本 change 只覆盖赋值与比较，
其余场景仍报 `42804`。这比「静默接受」安全，`docs/compatibility.md` 记录该边界。

---

## D3 隐式事务块

### 状态机

会话只有两种形态：**显式事务**（`BEGIN` 开启）与**自动提交**。隐式事务是第三种临时形态，
由服务端按「消息单元」建立：

```
Simple Query（整串）:
  开始: 若 status == I → 开启 implicit
  执行中:
    - 遇到 BEGIN：implicit 升级为 explicit（不重复开事务）
    - 遇到 COMMIT/ROLLBACK：结束 explicit，本串后续语句重新按 implicit 处理
    - 任一条失败：若有 implicit → 回滚；若在 explicit 内 → 置 aborted（现状）
  结束: 若 implicit 仍有效且未升级 → 提交
  然后发送 ReadyForQuery

Extended Query（Parse…Sync 周期）:
  开始: 收到本周期第一条 Parse 且 status == I → 开启 implicit
  执行中: 失败记入 extended_error，回滚 implicit
  结束: 收到 Sync → 提交 implicit（若仍有效），清空周期状态，发送 ReadyForQuery
```

关键点：

- **不能靠发送 `BEGIN` SQL 实现**：会污染 `pg_stat_activity`、与用户显式 `BEGIN` 冲突、
  且 `BEGIN` 已存在事务时按现状报 `25001`。
- `Session` 增加 `begin_implicit` / `commit_implicit` / `rollback_implicit`，
  内部复用 `BufferedTxn`；`execute_statement` 的自动提交分支改为「有活跃事务（显式或隐式）
  就复用」。
- 隐式事务不得改变 `transaction_status()` 的对外语义：隐式期间仍报 `I`（客户端看不到），
  只有显式事务才报 `T`/`E`。

### 风险

写入路径的事务边界变化最大。先补不变量测试（多条写入 + 中途失败 + 回滚 + 嵌套 `BEGIN`），
再改服务端循环。

---

## D4 Describe 不执行

`Session::describe` 改为只做静态推断：

- `SELECT`：`execute_select` 的**列推断部分**抽成 `plan_output_columns`，
  只用到 `from.columns` 与 `static_type`，不读行、不求值。
- `INSERT/UPDATE/DELETE ... RETURNING`：用表定义的列类型生成 `RowDescription`。
- 其他语句：`None` → `NoData`。

风险：`plan_output_columns` 需要与执行路径的列名/类型保持一致；抽函数时把两侧都改为调用它，
避免两套逻辑漂移。

## D5 参数类型推断

`Session::infer_parameter_types(sql) -> Vec<u32>`：解析 AST，遍历 `Expr::Param(i)`，
按出现位置结合上下文推断（比较/赋值另一侧的列类型、`CAST` 目标、函数签名已知参数），
冲突时取首个确定类型，无法确定时 `text`（`25`）。`Parse` 用其结果填充
`PreparedStatement::param_oids`，`ParameterDescription` 返回该列表。

## D6 portal 生命周期

服务端在事务结束（显式 `COMMIT`/`ROLLBACK`、隐式周期结束失败回滚）时清空 `portals`；
`Execute` 找不到 portal 时已返回 `26000`，无需新错误码。

---

## 测试

- `crates/dayudb/tests/sqllogictest.rs`：序号、窗口函数报错、字面量转换。
- `crates/dayudb-server/tests/protocol.rs`：隐式事务回滚、Describe 无副作用、参数 OID、
  portal 失效。
- `scripts/compat`：`psql -f` 半途失败的回归（R2 落地时接入 CI）。

## 回滚

D1/D2 是纯 SQL 层行为修正，可按语句回退。
D3 影响服务端事务边界，若出现问题，用 feature 开关回到「逐条自动提交」，
但该开关不进入正式发布。

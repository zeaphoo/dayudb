# Proposal: pg-compat-semantics

## Why

`docs/compatibility.md` 把兼容性定义成五层契约后，暴露出当前最大的问题不在功能多少，而在**语义**：

1. 有些 SQL 构造被解析后**静默丢弃**，返回错误结果（窗口函数恒为 1、`GROUP BY 1` 分组错误、
   `ORDER BY 2` 排序被忽略）。这比「不支持」严重得多——用户不会发现。
2. 协议层缺少 PostgreSQL 的**隐式事务块**：Simple Query 的多语句、Extended Query 的一个
   `Parse`→`Sync` 周期，都应当整体提交或整体回滚。现在逐条自动提交，迁移脚本会留下半成品库。
3. `Describe` 靠**执行一次查询**来推断列，既有副作用又慢，且 `RETURNING` 拿不到列元数据。
4. 参数类型不推断（`oid = 0` 一律当 `text`），二进制参数与 server-prepared 语句不可靠。

这四项直接决定「PG 客户端能不能安全地用」，优先级高于继续加企业特性。

## What Changes

- **BREAKING** 未支持的 SQL 构造必须报错：窗口函数（`OVER`）返回 `0A000`，不再返回
  恒为 1 的假结果；`row_number`/`rank`/`dense_rank` 无 `OVER` 时同样报错。
- `GROUP BY` / `ORDER BY` 的整数位置序号按输出列解析；越界返回 `42P10`。
  这是行为修正，同一个查询的结果会变化，因此标 **BREAKING**。
- 字符串字面量按目标类型解析（PostgreSQL 的 `unknown` 语义）：`DATE`/`TIME`/`TIMESTAMP`/
  `BOOLEAN` 的赋值与比较不再要求显式 `CAST`。
- Simple Query 的多语句在一个隐式事务中执行，任一条失败回滚整个查询串。
- Extended Query 的一个 `Parse`→`Sync` 周期是一个隐式事务。
- `Describe` 改为纯元数据推断，不执行语句；支持 `INSERT/UPDATE/DELETE ... RETURNING` 的列。
- `Parse` 在 `oid = 0` 时推断参数类型，`ParameterDescription` 返回推断结果。
- 事务结束时销毁该事务创建的 portal。

**明确不做**（本 change 范围外）：实现窗口函数、CTE、`ARRAY`、`INSERT ... SELECT`、
`BETWEEN`、`ILIKE`、`SERIALIZABLE`、流式执行器。它们仍是「不支持但必须报错」。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `pgwire-protocol`：简单查询与扩展查询的隐式事务语义、`Describe` 契约、参数类型推断、
  portal 生命周期。
- `sql-core`：输出列位置序号、未支持构造必须报错、字符串字面量按目标类型解析。

## Impact

- **服务端**：`dayudb-server/src/lib.rs` 的 Simple/Extended 查询循环需要按「查询串/周期」
  组织事务边界；`Session` 需要暴露隐式事务的开始/提交/回滚，而不是每条语句自动提交。
- **SQL 层**：`dayudb-sql/src/parser.rs`（`OVER` 报错、字面量类型）、`exec.rs`
  （序号解析、`Describe` 推断、参数 OID 推断辅助）、`lib.rs`（`Session::describe`）。
- **兼容性**：行为变化集中在 `docs/compatibility.md` 第 4 节与 `docs/sql-surface.md`
  第 4 节；两处必须在同一提交里更新。
- **测试**：新增或扩展 `crates/dayudb-server/tests/protocol.rs` 与
  `crates/dayudb/tests/sqllogictest.rs`；`psql -f` 半途失败的回归脚本。
- **风险**：隐式事务会改动写入路径的事务边界，是与 `BufferedTxn` 交互最紧的部分；
  需要先补事务不变量测试，再改服务端循环。

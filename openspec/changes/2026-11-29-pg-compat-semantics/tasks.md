# Tasks

## 1. 不静默：序号与窗口函数

- [x] 1.1 `execute_select` 的 `ORDER BY` 整数序号按输出列解析，越界返回 `42P10`
- [x] 1.2 `GROUP BY` 整数序号按输出列展开后解析；越界 `42P10`；引用聚合返回 `42803`
- [x] 1.3 窗口函数：`skip_window_clause` 与 `row_number`/`rank`/`dense_rank` 返回 `0A000`
- [x] 1.4 sqllogictest：`GROUP BY 1`、`ORDER BY 2 DESC`、越界、窗口函数报错

## 2. 字面量按目标类型解析

- [x] 2.1 `coerce` 支持 `Text -> DATE/TIME/TIMESTAMP/TIMESTAMPTZ/BOOLEAN`，失败 `22007`/`22P02`
- [x] 2.2 `eval` 的比较分支：字符串字面量与时间/布尔/`UUID`/`JSONB` 比较前先 `cast`
- [x] 2.3 测试：插入日期字面量、`WHERE d = '...'`、`IN` 列表与子查询、非法日期 `22007`

## 3. 隐式事务块

- [x] 3.1 事务不变量测试：多条写入 + 中途失败 + 显式 `BEGIN` 混用
- [x] 3.2 `Session` 增加 implicit 事务的 begin/commit/rollback；`transaction_status` 对外仍为 `I`
- [x] 3.3 Simple Query 整串一个隐式事务；遇到 `BEGIN` 升级为显式；失败整串回滚
- [x] 3.4 Extended Query 一个 `Parse`→`Sync` 周期一个隐式事务
- [x] 3.5 协议测试：`CREATE TABLE; INSERT; SELECT missing` 整串回滚；周期内失败回滚
- [x] 3.6 显式事务内任何语句失败进入 `E`（PG 一致性补充）

## 4. Describe 不执行

- [x] 4.1 抽出 `plan_query_columns` / `describe_statement`，与执行路径共用列定义
- [x] 4.2 `Session::describe` 改为纯推断；支持 `RETURNING` 的列
- [x] 4.3 测试：Describe 不推进序列；`INSERT ... RETURNING` 返回 `RowDescription`

## 5. 参数类型推断

- [x] 5.1 `Session::infer_parameter_types`：按比较/赋值/`CAST` 上下文推断
- [x] 5.2 `Parse` 用推断结果填充 `param_oids`；`Bind` 按 OID 解析
- [x] 5.3 测试：`WHERE id = $1` 的 `ParameterDescription` 为 `20`；二进制绑定可用

## 6. portal 生命周期

- [x] 6.1 事务结束时清空 `portals`
- [x] 6.2 测试：`COMMIT` 后 `Execute` 旧 portal 返回 `26000`

## 7. 收尾

- [x] 7.1 更新 `docs/compatibility.md` 第 4 节与 `docs/sql-surface.md` 第 4 节
- [x] 7.2 `cargo fmt` / `clippy -D warnings` / `cargo test --workspace` 通过
- [x] 7.3 `openspec validate 2026-11-29-pg-compat-semantics --strict` 通过

## 8. R2 客户端矩阵暴露的修正

- [x] 8.1 `Execute` 不再重复发送 `RowDescription`（asyncpg 严格要求）
- [x] 8.2 取消注册表在连接结束时释放 socket（原实现导致 FD 泄漏、客户端 close 超时）
- [x] 8.3 `scripts/compat`：psql / psycopg2 / asyncpg / SQLAlchemy / JDBC / node-postgres
- [x] 8.4 接入 `scripts/ci`（`--fast`）；`--online` 可拉取 JDBC 与 node 依赖

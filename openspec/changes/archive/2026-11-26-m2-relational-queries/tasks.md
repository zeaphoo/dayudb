# Tasks

## 1. 前端与绑定

- [x] 1.1 AST 扩展：`TableRef`（表/派生表/别名）、`Join` 树、`GroupBy`/`Having`、`Distinct`、子查询表达式、集合运算、`DEFAULT`、视图/序列 DDL；验证：解析快照测试覆盖每种语法与错误位置
- [x] 1.2 实现 binder：作用域链、限定名、别名、`USING` 合并、歧义 `42702`、未知对象 `42P01`/`42703`；验证：表驱动测试覆盖自连接、别名、相关引用
- [x] 1.3 表达式类型检查：连接条件必须是 BOOLEAN、聚合参数类型、集合运算列类型统一；验证：错误码 `42804`/`42601` 测试
- [x] 1.4 把 M1 的直接执行路径迁移到 LogicalPlan→PhysicalPlan；验证：M1 全部测试保持通过

## 2. 计划与算子框架

- [x] 2.1 定义 `PhysicalPlan` 枚举与 `EXPLAIN` 打印（缩进树、join 条件、分组列）；验证：每种节点快照测试
- [x] 2.2 定义统一 `RowStream` 算子接口与 `Row`/schema；验证：M1 查询在迁移后结果不变
- [x] 2.3 规则化物理选择：等值连接→`HashJoin`，非等值→`NestedLoopJoin`，聚合→`HashAggregate`；验证：`EXPLAIN` 断言
- [ ] 2.4 内存使用统计与上限检查（join/aggregate 哈希表）；验证：超限返回明确错误而不是 OOM

## 3. 连接

- [x] 3.1 `NestedLoopJoin` 实现（含 `CROSS` 与任意条件）；验证：结果与手写笛卡尔积一致
- [x] 3.2 `HashJoin` 实现（右构建、左探测、NULL 不匹配）；验证：等值/复合等值连接结果正确
- [x] 3.3 `INNER` / `LEFT` / `RIGHT` / `FULL` / `CROSS` 语义与 NULL 补齐；验证：每类连接的空匹配、全匹配、重复键用例
- [x] 3.4 `ON` / `USING` 与输出列合并；验证：`USING` 只输出一列、`SELECT *` 列顺序符合规范
- [x] 3.5 多表 FROM（≥3 表）与连接顺序保持 FROM 顺序；验证：三表查询结果与逐对连接一致
- [ ] 3.6 连接内表使用索引（等值条件命中前导列）；验证：`EXPLAIN` 显示 `IndexScan`，结果与 `SeqScan` 一致

## 4. 聚合、DISTINCT 与 HAVING

- [x] 4.1 `COUNT(*)`、`COUNT(expr)`、`SUM/AVG/MIN/MAX` 与 NULL 语义；验证：空表、全 NULL、混合值用例
- [x] 4.2 `GROUP BY` 多列与 NULL 分组；验证：NULL 归为一组，分组数正确
- [x] 4.3 `HAVING` 在聚合后过滤，可引用聚合与分组列；验证：单测与 sqllogictest
- [x] 4.4 `SELECT DISTINCT`（单列/多列/NULL 相等）；验证：去重后行序稳定（有 ORDER BY 时）
- [x] 4.5 聚合类型规则：`SUM(BIGINT)→NUMERIC`、`AVG` 精度、整数溢出避免；验证：边界值测试

## 5. 子查询与集合运算

- [x] 5.1 标量子查询：0 行→NULL、>1 行→`21000`、列数校验；验证：错误码与值测试
- [x] 5.2 `IN` / `NOT IN` 三值逻辑与哈希集合；验证：含 NULL 的场景
- [x] 5.3 `EXISTS` / `NOT EXISTS`，可短路；验证：相关与非相关用例
- [x] 5.4 相关子查询：外层列作为参数、逐行重执行；验证：`WHERE EXISTS (SELECT ... WHERE b.id = a.id)`
- [x] 5.5 派生表：物化、别名、列引用；验证：嵌套两层派生表
- [x] 5.6 集合运算：`UNION [ALL]`、`INTERSECT [ALL]`、`EXCEPT [ALL]` 与类型统一；验证：多重集语义与 `42804`/`42601`
- [x] 5.7 集合运算后 `ORDER BY` / `LIMIT`；验证：结果顺序与行数

## 6. 视图与序列

- [x] 6.1 Catalog v3：列默认值、视图、序列元数据与 v1/v2 解码；验证：版本兼容单测、未知版本 `XX000`
- [x] 6.2 `CREATE [OR REPLACE] VIEW` / `DROP VIEW`，列别名与递归检测 `42P17`；验证：视图查询与嵌套视图
- [x] 6.3 视图展开：解析定义、包装派生表、基表删除后 `42P01`；验证：依赖失效用例
- [x] 6.4 `CREATE/DROP SEQUENCE` 参数校验（`22023`）与持久化；验证：默认/负增量/边界参数
- [x] 6.5 `nextval`/`currval`/`setval`：会话本地 currval、边界与 cycle、`55000`；验证：单会话与多会话测试
- [x] 6.6 序列并发唯一：4 会话 × 100 次 `nextval` 无重复；验证：压测断言
- [x] 6.7 序列独立事务：外层回滚不回收、重启后继续；验证：事务与重启用例
- [x] 6.8 列 `DEFAULT`：省略列、显式 NULL、`DEFAULT nextval`、重启后生效；验证：每类场景测试
- [x] 6.9 `INSERT ... DEFAULT VALUES` 与 `DEFAULT` 关键字；验证：全部列走默认值

## 7. EXPLAIN 与验收

- [x] 7.1 `EXPLAIN` 输出 join/aggregate/distinct/setop/subquery 节点；验证：每类查询快照
- [ ] 7.2 TPC-H 子集：至少 10 条查询正确执行（结果对拍或手工核对）；验证：`tests/tpch` 固定数据集与期望结果
- [x] 7.3 M1 回归：M1 全部测试 + sqllogictest 双后端矩阵保持通过；验证：`scripts/ci`
- [x] 7.4 更新 `docs/sql-roadmap.md`、`docs/architecture.md`、`README.md`；验证：文档与实现一致
- [x] 7.5 `openspec validate m2-relational-queries --strict`；验证：零错误零警告

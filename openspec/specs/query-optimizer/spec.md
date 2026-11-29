# query-optimizer Specification

## Purpose
定义 M3 的优化器行为：统计信息如何采集与使用、选择率与代价如何估算、索引与连接顺序如何选择，
以及 `EXPLAIN` / `EXPLAIN ANALYZE` 与计划缓存的对外表现。

## Requirements

### Requirement: ANALYZE 采集统计信息

`ANALYZE [table]` SHALL 扫描目标表并记录表级行数、总字节与列级 `null_frac`、distinct、min/max、平均宽度；
无参数时 MUST 分析当前数据库的全部表；统计信息 MUST 持久化，重启后仍可用于计划估算；
对不存在的表 MUST 返回 `42P01`。

#### Scenario: 分析单表

- **WHEN** 对 100 行的表执行 `ANALYZE t`
- **THEN** 该表统计信息行数为 100，列统计可用于后续 `EXPLAIN`

#### Scenario: 分析全部表

- **WHEN** 数据库有 3 张表时执行 `ANALYZE`
- **THEN** 3 张表都产生统计信息

#### Scenario: 重启后保留

- **WHEN** `ANALYZE` 后重启进程
- **THEN** `EXPLAIN` 仍使用已持久化的统计信息

#### Scenario: 不存在的表

- **WHEN** 执行 `ANALYZE missing`
- **THEN** 返回 SQLSTATE `42P01`

### Requirement: 默认估算与选择率

统计信息缺失时 SHALL 使用默认值：行数 1000、distinct 100、null 比例 0、范围选择率 0.33；
等值选择率 MUST 为 `1 / max(distinct, 1)`，`IN` 列表 MUST 按元素数放大并截断到 1，
`AND`/`OR`/`NOT` MUST 按概率组合。

#### Scenario: 等值选择率

- **WHEN** 列 distinct 为 20，估算 `WHERE x = 1`
- **THEN** 选择率约为 0.05

#### Scenario: 范围选择率

- **WHEN** 列 min=0、max=100，估算 `WHERE x <= 50`
- **THEN** 选择率约为 0.5

#### Scenario: 无统计信息

- **WHEN** 未执行 `ANALYZE` 就执行 `EXPLAIN`
- **THEN** 使用默认估算，计划仍可生成，并标注 `no stats`

### Requirement: 代价模型与索引选择

计划器 SHALL 为顺序扫描与每个候选索引估算代价，并选择代价最低的访问路径；
代价 MUST 基于行数、页数、选择率与配置的代价常量；低选择性条件 MUST NOT 强制使用索引。

#### Scenario: 低选择性选择全表

- **WHEN** 表有 1000 行、条件匹配约 500 行，且存在索引
- **THEN** `EXPLAIN` 选择 `SeqScan` 而不是 `IndexScan`

#### Scenario: 高选择性选择索引

- **WHEN** 条件匹配约 1 行且存在前导列索引
- **THEN** `EXPLAIN` 选择 `IndexScan`

#### Scenario: 结果一致

- **WHEN** 同一查询分别走索引与全表扫描
- **THEN** 返回结果完全一致

### Requirement: 内连接顺序重排

对不含外连接的全内连接链，计划器 SHALL 按估算行数贪心选择连接顺序；
重排 MUST NOT 改变查询结果；含 `LEFT`/`RIGHT`/`FULL` 连接时 MUST 保持书写顺序。

#### Scenario: 小表优先

- **WHEN** 三张表行数分别为 1000、10、100 且全为内连接
- **THEN** `EXPLAIN` 的连接顺序以 10 行表优先，结果与按原顺序执行一致

#### Scenario: 外连接保持顺序

- **WHEN** 查询包含 `LEFT JOIN`
- **THEN** 计划保持用户书写的连接顺序

### Requirement: EXPLAIN 估算信息

`EXPLAIN` SHALL 为每个计划节点输出估算行数与代价；使用统计信息后 MUST 反映新的估算；
`EXPLAIN` MUST NOT 执行语句或修改数据。

#### Scenario: 估算可见

- **WHEN** 执行 `EXPLAIN SELECT ...`
- **THEN** 输出包含 `rows=` 与 `cost=`

#### Scenario: ANALYZE 前后差异

- **WHEN** 先 `EXPLAIN`，再 `ANALYZE`，再 `EXPLAIN` 同一查询
- **THEN** 第二次输出的估算基于新统计信息

#### Scenario: 不执行

- **WHEN** 执行 `EXPLAIN INSERT ...`
- **THEN** 表中不新增行

### Requirement: EXPLAIN ANALYZE

`EXPLAIN ANALYZE` SHALL 仅允许 `SELECT`；执行查询并返回实际行数与总耗时，
同时保留估算计划；用于非 `SELECT` MUST 返回 `0A000`；执行失败时 MUST 返回原始 SQL 错误。

#### Scenario: 实际行数与耗时

- **WHEN** 执行 `EXPLAIN ANALYZE SELECT * FROM t`
- **THEN** 输出包含 `actual rows=N` 与 `time=`

#### Scenario: 拒绝 DML

- **WHEN** 执行 `EXPLAIN ANALYZE INSERT INTO t VALUES (1)`
- **THEN** 返回 SQLSTATE `0A000`，且不插入数据

### Requirement: 计划缓存失效

会话 SHALL 缓存成功解析的语句与计划元数据；同一 SQL 再次执行 MUST 命中缓存；
执行 DDL 或 `ANALYZE` 后 MUST 清空缓存；语法错误 MUST NOT 进入缓存。

#### Scenario: 重复查询命中

- **WHEN** 同一 SQL 在会话中执行两次
- **THEN** 第二次复用解析/计划结果，返回结果相同

#### Scenario: DDL 后失效

- **WHEN** 缓存查询后执行 `CREATE INDEX`，再执行原查询
- **THEN** 使用新计划，不出现陈旧索引选择

#### Scenario: 语法错误不缓存

- **WHEN** 执行一条语法错误 SQL 后修正并再次执行
- **THEN** 修正后的 SQL 正常解析

### Requirement: 主键等值点查

当过滤条件由 `AND` 连接、且包含表全部主键列的等值条件（右侧为常量、参数或 `CAST(常量)`）时，
服务器 MUST 使用一次键查找读取行，而不是扫描整表；复合主键的书写顺序 MUST NOT 影响命中。
条件不匹配任何行时 MUST 返回空结果。权限检查与行级安全策略 MUST 仍然生效。

#### Scenario: 单列主键

- **WHEN** 表有 500 行，执行 `SELECT name FROM t WHERE id = 5`
- **THEN** 只读取该行，不扫描其余行

#### Scenario: 复合主键乱序

- **WHEN** 表主键为 `(a, b)`，执行 `SELECT v FROM c WHERE b = 3 AND a = 7`
- **THEN** 命中 `(7, 3)` 且不扫描整表

#### Scenario: DML 使用点查

- **WHEN** 执行 `UPDATE t SET name = 'x' WHERE id = 42` 或 `DELETE FROM t WHERE id = 42`
- **THEN** 只读写该行，其余行不受影响

#### Scenario: RLS 在索引路径同样生效

- **WHEN** 表启用行级安全且查询选择了 `IndexScan`
- **THEN** 策略过滤后的行才被返回，未通过策略的行不可见

### Requirement: 索引前缀裁剪

当查询过滤条件包含索引首列的等值条件（`col = 常量` 或绑定参数）时，
索引扫描 MUST 只读取该值前缀下的条目，MUST NOT 全量扫描索引。
结果 MUST 与全量扫描一致；未命中等值条件时 MAY 回退到全前缀扫描。

#### Scenario: 等值扫描

- **WHEN** 400 行表上建立 `k` 的索引并执行 `SELECT count(*) FROM t WHERE k = 250`
- **THEN** 返回 1，且读取的索引条目数远小于 400

#### Scenario: 非等值仍正确

- **WHEN** 执行 `SELECT count(*) FROM t WHERE k > 0`
- **THEN** 返回全部行，前提前缀裁剪不影响结果

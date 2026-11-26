# Tasks

## 1. 统计信息与 Catalog

- [x] 1.1 Catalog 增加 `TableStats`/`ColumnStats` 类型与 revisioned 编码（`STATS_TYPE=6`），key 为 `!cat/st/{table}`；验证：round-trip 单测，损坏数据返回 `58P01`
- [x] 1.2 实现 `ANALYZE [table]`：扫描行、精确 distinct、null 比例、min/max、avg_width、表级 bytes；验证：100 行/含 NULL/空表用例
- [x] 1.3 `ANALYZE` 持久化与重启后可读；验证：重启后 `EXPLAIN` 仍能读取统计
- [x] 1.4 无统计时的默认估算（rows=1000、distinct=100、range=0.33）；验证：未 ANALYZE 的 `EXPLAIN` 标注 `no stats`

## 2. 选择率与代价

- [x] 2.1 选择率估算：等值/IN/范围/AND/OR/NOT；验证：表驱动测试，与期望误差 < 0.01
- [x] 2.2 代价常量与公式：SeqScan/IndexScan/HashJoin/NestedLoop/HashAggregate；验证：单测断言单调性（行数增加代价增加）
- [x] 2.3 索引候选与代价比较，低选择性选择 `SeqScan`；验证：构造高低选择性两张表，`EXPLAIN` 断言路径
- [x] 2.4 无统计时回退 M2 规则；验证：未 ANALYZE 时行为与 M2 一致

## 3. 计划与执行

- [x] 3.1 抽出 `planner` 模块：输入 Select AST + 统计，输出访问路径/连接顺序；验证：`EXPLAIN` 与执行共用同一计划
- [x] 3.2 实现真实 `IndexScan` 执行（前缀/范围迭代 + 回表 + 残留过滤）；验证：结果与 `SeqScan` 一致
- [ ] 3.3 单表谓词下推与投影裁剪；验证：`EXPLAIN` 节点显示下推，结果不变
- [ ] 3.4 全内连接贪心重排（按估算行数升序），外连接保持顺序；验证：三表查询结果与 M2 顺序执行一致
- [x] 3.5 计划缓存：会话级 SQL→计划缓存，容量 64，DDL/ANALYZE 失效；验证：重复查询命中、DDL 后重新规划、语法错误不缓存

## 4. EXPLAIN 与 EXPLAIN ANALYZE

- [x] 4.1 `EXPLAIN` 节点附 `rows=`/`cost=`，无统计标注 `no stats`；验证：快照测试
- [x] 4.2 `EXPLAIN ANALYZE` 仅允许 SELECT：执行并输出 `actual rows=`/`time=`；DML 返回 `0A000`；验证：执行/non-SELECT/失败传播
- [x] 4.3 解析 `ANALYZE` / `EXPLAIN ANALYZE` / `EXPLAIN (FORMAT ...)`（后者 `0A000`）；验证：语法测试与错误码
- [x] 4.4 `EXPLAIN` 不执行、`EXPLAIN ANALYZE` 不修改数据（仅 SELECT）；验证：副作用测试

## 5. 测试、文档与验收

- [x] 5.1 sqllogictest：ANALYZE + EXPLAIN 估算 + EXPLAIN ANALYZE；验证：`cargo test --workspace`
- [ ] 5.2 优化前后结果等价：同一批查询在强制 SeqScan 与代价计划下结果一致；验证：固定数据集 50 组
- [ ] 5.3 三表连接重排结果等价；验证：100 组随机数据
- [x] 5.4 更新 `README.md`、`docs/architecture.md`、`docs/storage-format.md`（统计 key 与计划缓存）；验证：文档与实现一致
- [x] 5.5 `openspec validate m3-optimizer --strict`；验证：零错误零警告

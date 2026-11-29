# Spec Delta

## ADDED Requirements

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

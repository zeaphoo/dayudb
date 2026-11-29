# Spec Delta

## ADDED Requirements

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

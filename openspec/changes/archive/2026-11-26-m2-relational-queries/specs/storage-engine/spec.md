# Spec Delta

## ADDED Requirements

### Requirement: 序列与 Catalog v3

序列状态 MUST 存于 `/ns/{ns}/db/{db}/!seq/{name}`，包含当前值、是否已调用、起始值、增量、
最小值、最大值与是否循环；序列更新 MUST 在独立事务中提交，不受外层事务回滚影响。
表元数据版本 MUST 升至 v3 以容纳列默认值；v1/v2 元数据 MUST 继续可读，未知版本 MUST 返回明确错误。

#### Scenario: 序列键隔离

- **WHEN** 两个数据库（不同 namespace/database）存在同名序列
- **THEN** 各自的 `nextval` 互不影响

#### Scenario: v2 数据可读

- **WHEN** 用 M2 代码打开 M1（Catalog v2）数据文件
- **THEN** 表、约束与索引正常读取，旧列默认值为空

#### Scenario: 未知版本拒绝

- **WHEN** 表元数据版本高于当前支持的最大版本
- **THEN** 返回 `XX000`，不按当前结构强行解析

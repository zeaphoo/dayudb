# Spec Delta

## ADDED Requirements

### Requirement: GROUP 映射为 ROLE

`CREATE GROUP name` MUST 创建无 LOGIN 的角色；`DROP GROUP name` MUST 删除角色；
`GRANT/REVOKE ... TO/FROM GROUP name` MUST 按该角色处理。

#### Scenario: 创建组并授权

- **WHEN** 执行 `CREATE GROUP g`、`GRANT SELECT ON t TO GROUP g`、`DROP GROUP g`
- **THEN** 三条语句均成功

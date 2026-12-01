# Spec Delta

## ADDED Requirements

### Requirement: 注释键

对象注释 MUST 存放于 `!cat/cmt/<kind>:<name>`，UTF-8 文本；删除注释 MUST 删除该键。
旧数据无注释键 MUST 视为无注释。

#### Scenario: 注释读写

- **WHEN** 写入 `role:r` 注释后重新打开数据库
- **THEN** `get_comment` 仍返回相同文本

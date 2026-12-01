# Spec Delta

## ADDED Requirements

### Requirement: to_char 日期时间子集与 MAINTAIN

`to_char` MUST 支持 `YYYY`、`YY`、`MM`、`Mon`、`Month`、`DD`、`Dy`、`Day`、`HH24`、
`HH12`、`MI`、`SS`、`MS`、`US`、`AM`/`PM`、`Q`、`TZ` 等日期时间模式。
`GRANT/REVOKE ... MAINTAIN` MUST 被接受（暂不持久化）。
`ALTER ROLE` MUST 接受 CONNECTION LIMIT/VALID UNTIL/IN ROLE/ROLE/ADMIN；
`RESET SESSION AUTHORIZATION` MUST 恢复默认会话用户。

#### Scenario: 日期格式化

- **WHEN** 执行 `SELECT to_char(date '2014-12-15', 'Mon')`
- **THEN** 返回 `Dec`

#### Scenario: MAINTAIN

- **WHEN** 执行 `GRANT MAINTAIN ON t TO r`
- **THEN** 语句成功（不持久化）

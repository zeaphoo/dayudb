# Spec Delta

## ADDED Requirements

### Requirement: DateStyle 输出

`SET datestyle` MUST 接受 `ISO`/`Postgres`/`SQL`/`German` 与 `MDY`/`DMY`/`YMD`；
日期输出 MUST 按当前会话样式格式化；默认 `ISO, MDY`。

#### Scenario: SQL/Postgres/German

- **WHEN** 设置 `SQL, MDY`、`Postgres, DMY`、`German` 后查询 `date '2010-03-09'`
- **THEN** 分别输出 `03/09/2010`、`09-03-2010`、`09.03.2010`

# merge Specification

## Purpose
定义 MERGE INTO 的语法、匹配与未匹配分支、重复匹配错误、约束与权限检查，以及更新/插入复用既有校验路径的语义。

## Requirements

### Requirement: MERGE 语法

服务器 SHALL 支持 `MERGE INTO target [AS alias] USING source [AS alias] ON condition`
后跟一个或多个 `WHEN` 子句：`WHEN MATCHED THEN UPDATE SET col = expr [, ...]` 与
`WHEN NOT MATCHED THEN INSERT [(columns)] VALUES (expr [, ...])`。
`source` MUST 支持表名与派生表（子查询）。没有 `WHEN` 子句时 MUST 返回 `42601`。

#### Scenario: 同步两张表

- **WHEN** 目标表有 `id = 1, 2`，源表有 `id = 2, 3`，执行带两条 `WHEN` 的 `MERGE`
- **THEN** `id = 2` 被更新，`id = 3` 被插入，`id = 1` 不变

### Requirement: MERGE 匹配语义

`ON` 条件 MUST 同时引用目标别名与源别名。每个源行 MUST 最多匹配一个目标行，
匹配到多行时 MUST 返回 SQLSTATE `21000`。匹配成功且存在 `WHEN MATCHED` 时 MUST 更新，
否则 MUST 不修改；未匹配且存在 `WHEN NOT MATCHED` 时 MUST 插入。
更新 MUST 复用 `UPDATE` 的全部校验（`NOT NULL`、`CHECK`、唯一性、外键、行级安全），
插入 MUST 复用 `INSERT` 的校验与默认值。

#### Scenario: 约束违规阻止写入

- **WHEN** 目标表有 `CHECK (amount >= 0)`，源行给出负值
- **THEN** 返回 `23514`，目标表数据不变

### Requirement: MERGE 权限

`WHEN MATCHED` 分支 MUST 要求目标表的 `UPDATE` 权限，`WHEN NOT MATCHED` 分支 MUST 要求
`INSERT` 权限；缺少权限时 MUST 返回 `42501`。

#### Scenario: 只有查询权限时被拒绝

- **WHEN** 用户只有目标表的 `SELECT` 权限，执行带 `UPDATE` 或 `INSERT` 分支的 `MERGE`
- **THEN** 返回 SQLSTATE `42501`

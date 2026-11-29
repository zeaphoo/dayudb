# dml-extensions Specification

## Purpose
定义 INSERT/UPDATE/DELETE 的 RETURNING 输出，以及 INSERT ... ON CONFLICT DO NOTHING/DO UPDATE 的冲突判定、写入与权限语义。

## Requirements

### Requirement: RETURNING

`INSERT`、`UPDATE`、`DELETE` SHALL 支持 `RETURNING [* | expr [AS alias], ...]`。
返回列 MUST 包含名称与类型；`*` MUST 展开为表的全部列；无 `RETURNING` 时 MUST 返回空结果列。
`UPDATE` MUST 返回新行，`DELETE` MUST 返回被删除的行。

#### Scenario: 插入后返回主键

- **WHEN** 执行 `INSERT INTO t VALUES ('a') RETURNING id`
- **THEN** 返回一行一列，值为新行的 `id`

#### Scenario: 表达式与别名

- **WHEN** 执行 `UPDATE t SET score = score + 1 RETURNING score * 2 AS doubled`
- **THEN** 返回列名为 `doubled`，值为更新后分数的两倍

### Requirement: ON CONFLICT DO NOTHING

`INSERT ... ON CONFLICT [(columns)] DO NOTHING` MUST 在发生主键、唯一约束或唯一索引冲突时跳过该行，
MUST NOT 报错，MUST NOT 覆盖已有行；未冲突的行 MUST 正常插入。

#### Scenario: 重复插入被跳过

- **WHEN** 表中已有 `id = 1`，执行 `INSERT INTO t VALUES (1, 'x') ON CONFLICT DO NOTHING`
- **THEN** 语句成功且 `affected = 0`，原有行不变

### Requirement: ON CONFLICT DO UPDATE

`INSERT ... ON CONFLICT [(columns)] DO UPDATE SET col = expr [WHERE expr]` MUST 在冲突时更新已有行。
赋值表达式 MUST 支持引用目标表现有列（`t.col`）与新行（`excluded.col`）；
`WHERE` 不满足时 MUST 跳过该行。更新 MUST 走与 `UPDATE` 相同的校验：`NOT NULL`、`CHECK`、
唯一性、外键与行级安全；任一失败 MUST 让整条语句失败且已有行不变。

#### Scenario: upsert 覆盖

- **WHEN** 表中已有 `id = 1, score = 10`，执行
  `INSERT INTO t VALUES (1, 20) ON CONFLICT (id) DO UPDATE SET score = excluded.score`
- **THEN** `id = 1` 的 `score` 变为 20

#### Scenario: 校验失败不写入

- **WHEN** 目标行有 `CHECK (score > 0)`，`DO UPDATE` 的新值为负
- **THEN** 返回 `23514`，原行保持旧值

#### Scenario: 条件更新

- **WHEN** `DO UPDATE ... WHERE t.score < 100` 且原行 `score = 200`
- **THEN** 该行被跳过，`affected = 0`

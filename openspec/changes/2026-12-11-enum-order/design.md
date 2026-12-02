# Design: 枚举排序与 ALTER TYPE

## 顺序表

`ExecContext` 之外用一个 **thread-local 顺序表**（`HashMap<enum_name, Vec<label>>`），
由 `Session` 在需要时加载：

- 每个会话维护 `enum_orders_loaded: bool`；`execute_statement_inner` 开头若未加载，
  用只读快照 `catalog::list_enums` 填充（枚举数量很少，代价可忽略）；
- schema 语句（`cache.clear()` 的地方）与 `ALTER TYPE` 之后把标记置回未加载。

## 排序与比较

- `ORDER BY`：`execute_select` 计算排序键时，如果 `ORDER BY` 表达式是枚举列
  （`ColumnMeta.declared.name` 命中枚举表），把键值替换成 `BigInt(排名)`；
  NULL 保持原样交给比较器（NULLS FIRST/LAST 语义不变）。
- 比较：`eval` 的 `Binary` 分支在 `<`/`<=`/`>`/`>=` 前，若任一侧是枚举列，
  把两侧标签映射成排名再走 `eval_binary`；映射失败（非成员）退回原比较（写入侧已
  校验成员，正常不会发生）。
- `MIN`/`MAX` 聚合仍是文本比较（已知偏离，文档标注）。

## ALTER TYPE

- `ADD VALUE`：追加或按 `BEFORE/AFTER` 插入；重复标签 `42710`（`IF NOT EXISTS` 时静默），
  锚点不存在 `42704`。
- `RENAME VALUE`：旧标签必须存在（`42704`），新标签不得重复（`42710`）；
  已有行存的是标签文本，改名后旧标签的行会变成非法值（PG 同样需要 `UPDATE`；
  文档标注该迁移风险）。

## 不承诺

- `ALTER TYPE ... DROP VALUE`（PG 也没有）。
- `MIN/MAX`/索引键的枚举顺序。
- 枚举顺序变更后旧索引条目的重排（我们没有按枚举顺序建的索引键）。

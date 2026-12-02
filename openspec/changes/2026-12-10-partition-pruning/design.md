# Design: 分区裁剪

## 约束提取

`conjuncts(filter)` 拆 `AND`，逐条识别分区键列（忽略限定符，别名也算）上的常量比较：

| 形态 | 结果 |
| --- | --- |
| `k = v` | 等值集合加入 `v` |
| `k IN (v1, v2, ...)` | 等值集合加入全部 |
| `k > v` / `k >= v` | 收紧下界 |
| `k < v` / `k <= v` | 收紧上界 |
| `k <> v`、`k IS NULL` 等 | 忽略（不产生约束） |
| `OR`/`NOT` 且表达式里出现分区键 | 整体放弃裁剪 |

常量只认 `Literal`、`Param`、`CAST(literal)`；其余（列、函数、子查询）→ 放弃裁剪。

## 判定（`partition_child_may_match`）

- **RANGE**（子表 `[from, to)`）：
  - 等值 `v`：保留当且仅当 `from <= v` 且 `v < to`（缺省边界视为 ±∞）。
  - 下界 `low`：`to` 必须 `> low`（`to` 是开区间；`to == low` 不相交）。
  - 上界 `high`：`from` 必须 `< high`；`from == high` 时只有 `<=` 才保留。
- **LIST**：有等值集合时，保留「任一取值属于子表」的子表；只有区间约束时保留。
- 任何比较返回 `None`（类型不可比）→ 保留（保守）。

## 接线

- `ExecContext.partition_prune: Option<(String, Expr)>`：`execute_select` 在 `build_from`
  之前写入（仅当 `FROM` 是单表且存在 `WHERE`），构建完成后恢复原值（支持派生表嵌套）。
- `load_relation` 遇到分区父表时取用；`update`/`delete` 的父表分支直接用各自 `filter` 裁剪。
- `Session::scan_rows()` 暴露语句读取行数，测试据此断言「只扫了一个子表」。

## 不承诺

- 运行期裁剪（`PREPARE` 后参数变化时按参数裁剪——本实现按参数值裁剪，已覆盖）；
- LIST 分区的区间裁剪；`OR`/`NOT` 推导；分区表的索引/连接下推。

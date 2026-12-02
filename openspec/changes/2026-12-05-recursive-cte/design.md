# Design: 递归 CTE

## 语义

标准的不动点求值：

```
result  = eval(非递归项)                      -- 允许 0 行
working = result                              -- UNION 时先去重
loop:
    working = eval(递归项, cte := working)     -- CTE 名绑定到上一轮的增量
    UNION ALL: 追加 working
    UNION:    去掉已在 result 中的行与批内重复，再追加
    until working 为空
```

- **去重范围**：`UNION` 跨所有迭代去重（PG 行为），不只是批内。
- **类型**：以非递归项的输出列为准；递归项列数必须一致（不一致 `42601`）。与既有
  `UNION` 一样不做隐式类型统一。
- **列名**：优先 `cte (a, b)` 别名列表，否则用非递归项的输出标签；递归项里通过
  `cte.col` / `col` 引用。
- **上限**：1000 轮或 1,000,000 行（先到者）→ `54001`；避免无限递归把内存吃满。

## 绑定方式

非递归 CTE 保持现状（惰性：每次引用重新执行）。递归 CTE **先物化**：

- `ExecContext` 增加 `materialized_ctes: Vec<(String, Relation)>`；
- `cte_relation` 先查物化表，再查 AST 表；
- `execute_query_scoped` 在进入主查询体之前，对 `WITH RECURSIVE` 列表中**真的自引用**的
  CTE 求值并物化（不自引用的按普通 CTE 处理，PG 也允许）。
- `active_ctes` 仍然拦截非递归环（`42P01`）。

## 识别与限制

- 递归 CTE 的查询体必须是 `UNION [ALL]` 链；`INTERSECT`/`EXCEPT` → `0A000`。
- 恰好一个项引用 CTE 名（通常最后一项）；0 个（自引用检测失败）按普通 CTE；
  多于一个 → `0A000`。
- 递归项里的 CTE 引用按普通表读取（物化关系），因此聚合/窗口/子查询都能工作，
  但**每轮只能看到上一轮增量**（PG 同）。
- CTE 体上的 `ORDER BY`/`LIMIT`：`LIMIT` 不允许（`0A000`）；`ORDER BY` 在迭代结束后
  对物化结果排序（复用 `sort_relation` 的集合运算规则：只能引用输出列）。

## 不承诺

- `SEARCH`/`CYCLE` 子句、`MATERIALIZED` 提示、递归 `INTERSECT`/`EXCEPT`、
  多个递归项、`WITH RECURSIVE` 的 `Describe` 阶段列推断（描述走执行路径）。

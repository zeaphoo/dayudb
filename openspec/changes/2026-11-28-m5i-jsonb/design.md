# Design: m5i-jsonb

## Context

- `Value` 是 SQL 运行时值，编码靠 `encode_cell`（tag + payload），行/索引/key 都复用它。
- `ColumnType` 目前是 `Copy` 的纯标签枚举，新增类型只能是「无载荷」变体。
- 索引 key 编码走 `KeyPart`，要求「字节序 == 逻辑序」。

## Decisions

### D1. 引入极小 JSON 实现而不是引入 `serde_json`

`crates/dayudb-sql/src/json.rs` 实现解析、规范化输出、按路径取值与 `@>` 包含判断。
理由：只需要这几个操作；自己实现可以完全控制「规范化」规则（对象键排序、数字归一化），
不引入额外依赖，也便于与 `BigDecimal` 精度语义对齐。

### D2. 规范化文本作为唯一表示

`Value::Jsonb(Json)` 的编码就是规范化文本（tag 12）。这样：
- 相等/排序天然稳定（按文本比较）；
- 索引 key 直接用文本；
- 协议二进制格式直接发送文本。

数字用 `BigDecimal::normalized()` 输出，所以 `1.50` 与 `1.5` 是同一个值；
`-0` 归一化为 `0`。

### D3. `KeyPart::OwnedText`

JSONB 的排序 key 是运行期生成的字符串，无法借用；给 `KeyPart` 增加 `OwnedText(String)`
并把 `Copy` 去掉（`Clone` 足够）。编码规则与 `Text` 完全一致（`push_escaped`），保证顺序语义不变。

### D4. 运算符与函数

- `->`/`->>` 在解析器的 `parse_additive` 层处理（优先级高于比较、低于乘除）；
- `@>`/`?` 在 `parse_comparison` 层；
- 词法必须最长匹配：`->>` 先于 `->`，`->` 先于 `-`（否则 `a->b` 会被拆成 `a - > b`）。
- 路径函数用变参形式 `jsonb_extract_path(doc, 'meta', 'depth')`，避免依赖 `text[]` 字面量。

## Risks / Trade-offs

- [规范化文本比较 ≠ JSON 语义比较] → `1.0`/`1` 已归一化；`true`/`1` 仍然不同（PostgreSQL 也如此）。
- [`?` 与参数占位符] → 本项目参数用 `$n`，`?` 可作为运算符；若将来支持 `?` 占位符需重新设计。
- [无 GIN 索引] → 只能建普通 B-tree 索引（等值/范围），`@>`/`?` 走全表扫描；记录为后续工作。

# Design: 类型语义执行约束

## 1. 现状

- `catalog::Column` 已保存 `declared_type`（`varchar`/`bpchar`/`int2`/`int4`/`float4`…）与
  `type_modifier`（varchar/bpchar 为 `n+4`），但写入路径只调用
  `exec::coerce(value, column.ty, name)`，`column.ty` 是规范类型（`Text`/`BigInt`/`Double`），
  声明信息完全没参与。
- `Expr::Cast(Box<Expr>, ColumnType)` 只保留规范类型：`CAST(x AS VARCHAR(5))` 的长度在
  解析后丢失，`CAST(x AS NUMERIC(4,2))` 的精度也丢失。
- `docs/type-mapping.md` 明确写着“声明类型只影响元数据展示”。

## 2. 设计

### 2.1 写入

新增 `exec::coerce_column(value, &catalog::Column) -> Result<Value>`：

1. 先调用现有 `coerce(value, column.ty, name)` 做规范类型转换；
2. 再按 `declared_type`/`type_modifier` 做声明约束（`enforce_declared`）。

替换 `insert`/`update`/`merge`/`copy`/触发器路径中的 9 处 `coerce(...)` 调用。

规则：

| declared | modifier | 规则 |
| --- | --- | --- |
| `varchar` | `n+4` / `-1` | 字符数 > n → `22001`（`-1` 不限） |
| `bpchar` | `n+4`（默认 5） | 去尾随空格；字符数 > n → `22001` |
| `int2` | -1 | 不在 i16 范围 → `22003` |
| `int4` | -1 | 不在 i32 范围 → `22003` |
| `float4` | -1 | 转 f32 后非有限 → `22003`；存回 f64 |
| `numeric` | 由 `ColumnType::Numeric` 承载 | 沿用 `coerce_numeric` |

### 2.2 显式 CAST

`ast::Expr::Cast(Box<Expr>, CastType)`，`CastType { ty, declared, modifier }`；
parser 的两处（`::` 与 `CAST(... AS ...)`）改用 `parse_type_spec()`。

`exec::cast_typed(value, &CastType)`：

- 先 `cast(value, target.ty)`；
- `varchar`/`bpchar`：字符截断到 n（不报错）；
- `int2`/`int4`：范围检查（`22003`）；
- `float4`：溢出检查（`22003`）；
- `numeric(p,s)`：`coerce_numeric`（舍入 + 溢出）。

这与写入规则不同：**显式转换截断，隐式赋值报错**，与 PostgreSQL 一致。

### 2.3 CHAR(n) 偏离

完整 bpchar 语义需要“补齐 + 比较忽略尾随空格”，而比较路径（`IN`、`ANY`、`JOIN USING`）
不携带列 provenance，做全套要重构 `ColumnMeta`/`Value`。本次选择：

- 写入去掉尾随空格、超长报错；
- 不补齐、不忽略尾随空格比较；
- 在 `docs/compatibility.md` 与 `docs/type-mapping.md` 明确标注偏离。

这样常见用法（`code = 'A'`）行为正确，且不会产生“看起来补齐了但比较不对”的假象。

## 3. 错误码

| 场景 | SQLSTATE |
| --- | --- |
| 字符串超出声明长度（写入） | `22001` |
| 数值超出声明范围（写入/CAST） | `22003` |
| 无法转换的规范类型（既有） | `42804` |
| 文本无法解析为目标类型（既有） | `22P02` |

## 4. 迁移说明

- 先执行 `SELECT` 找出越界数据（例如 `length(c) > n`），修正后再启用新版本；
- 旧版本写出的越界数据仍可读、可备份；
- 依赖静默截断的写入需要显式 `CAST(... AS VARCHAR(n))`。

## 5. 测试

`crates/dayudb/tests/type_enforcement.rs`：

- `VARCHAR(n)` 边界（n、n+1）、多字节字符按字符计数；
- `CHAR(n)` 尾随空格与超长；
- `SMALLINT`/`INTEGER` 边界（`-32768`/`32767`/`32768`）；
- `REAL` 溢出；
- `NUMERIC(p,s)` 舍入与溢出；
- `CAST` 截断与越界；
- 旧数据（用 `ALTER` 前写入？）读取不报错：直接构造超长值需绕过约束，测试用 `NUMERIC`
  或直接构造 Catalog 不现实——改为断言“约束只发生在写入/转换”，用 `CAST` 覆盖。

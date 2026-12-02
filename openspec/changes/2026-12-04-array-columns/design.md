# Design: 数组列

## 表示

沿用既有运行期数组表示：**规范文本字面量**（`{a,b,"c d",NULL}`），不引入新的 `Value`
变体。理由：

1. `array[...]`、`array_agg`、`unnest`、`= ANY`、`parse_pg_array`、`array_literal`
   已经围绕文本表示工作，引入 `Value::Array` 会波及所有 `Value` 匹配点与存储编码。
2. 文本字面量就是 PG 的数组**文本输出格式**，`COPY`、`psql`、驱动文本模式直接可用。
3. 二进制线格式在协议层按元素类型编解码，不依赖内部表示。

代价：数组内部不能保留元素类型（`int4[]` 与 `int8[]` 同存 BigInt）。元素类型由
`ColumnType::Array(ArrayKind)` / 声明类型承载；赋值、下标、函数都按**声明类型**规范化。

## 类型与 OID

| 列类型 | `ArrayKind` | 声明名 | OID | 二进制元素 |
| --- | --- | --- | --- | --- |
| `TEXT[]` | Text | `text[]` | 1009 | text |
| `INT[]`/`INTEGER[]` | Int | `int4[]` | 1007 | int32 |
| `BIGINT[]` | BigInt | `int8[]` | 1016 | int64 |
| `BOOLEAN[]` | Boolean | `bool[]` | 1000 | int8(1/0) |
| `DOUBLE PRECISION[]` | Double | `float8[]` | 1022 | float64 |

存储标签：`ColumnType::tag()` 由 `14` 改为 `20..=24`（`14` 从未写入过）。

## 写入校验

`coerce(Value, Array(kind), column)`：

1. `NULL` → `NULL`；
2. `Value::Text` → 按 PG 数组字面量解析成原始 token（`{a,"b,c",NULL}`），
   逐个 `cast(Text(token), 元素规范类型)`（int4 做 `22003` 范围检查，bool 做 `22P02`），
   再用 `array_literal` 重新规范化；
3. 其他类型 → `42804`。

## 下标

`Expr::Index(base, index)`：**仅当 `base` 的静态类型是 `Array`** 时执行数组下标
（1-based，越界/`NULL` → `NULL`，元素按 `ArrayKind` 规范化）。其余情况保持历史宽松行为
（解析后返回原值），因为 psql 的 `\d` 依赖 `indkey[0]` 这类语法能被接受。

## 比较

`=` / `<>`：两侧都规范化为字面量后按文本比较（同一 `ArrayKind` 下等价于逐元素相等）。
`<` / `>` / `ORDER BY`：`0A000`（PG 是逐元素字典序，需要知道元素类型；不做半成品）。

## 线协议

`array_send` 布局：`ndim=1(int32) | hasnull(int32) | elemtype(oid uint32) |
dim(int32) | lbound=1(int32) | (len(int32)+payload)*`；NULL 元素 `len=-1`。
`array_recv` 对称解析，仅接受 `ndim<=1`。

## 不承诺

- 多维数组（`int[][]` → `0A000`）、切片 `arr[1:2]`、数组运算符 `@>`/`<@`/`&&`、
  其余数组函数；
- 数组列上的索引前缀/唯一约束（可建索引但不支持前缀裁剪语义）；
- `ORDER BY`/`<`/`>` 的数组排序。

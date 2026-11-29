# statistics Specification

## Purpose
定义 ANALYZE 的采样策略、列级统计（MCV、等深直方图、distinct/min/max）与选择率估算，以及统计编码兼容。

## Requirements

### Requirement: 采样统计

`ANALYZE` SHALL 以固定步长采样（样本上限 3000 行）计算列统计，MUST 记录
`null_frac`、`distinct`、`min`、`max`、`avg_width`、MCV 与等深直方图。
相同数据重复执行 MUST 得到相同的统计值。

#### Scenario: 大表采样

- **WHEN** 对 10 万行的表执行 `ANALYZE`
- **THEN** 统计基于不超过 3000 行的样本，且 `EXPLAIN` 的行数估算不为 0

### Requirement: MCV 与选择率

列统计 MUST 保存最多 10 个最常见值及其频率。等值谓词 `col = const` 的选择率 MUST 在命中 MCV 时
使用该值频率；未命中时 MUST 用剩余概率在非 MCV 的 distinct 值间均分。

#### Scenario: 倾斜分布

- **WHEN** 95% 的行 `bucket = 1`，执行 `EXPLAIN SELECT * FROM t WHERE bucket = 1`
- **THEN** 估算行数接近总行数的 95%，明显高于 `bucket = 42` 的估算

### Requirement: 等深直方图

列统计 MUST 保存等深直方图边界（最多 17 个）。范围谓词的选择率 MUST 优先用直方图定位桶，
没有直方图时 MUST 回退到基于 `min`/`max` 的线性插值。

#### Scenario: 半开区间

- **WHEN** 表含 1000 行连续整数，执行 `EXPLAIN SELECT * FROM t WHERE id < 500`
- **THEN** 估算行数落在 200–800 之间（接近 500）

### Requirement: 统计编码兼容

统计信息 MUST 使用 revisioned 编码，版本 1 → 2 只追加字段；旧版本统计 MUST 可被读取，
并按「无 MCV/直方图」回退到旧的估算逻辑。

#### Scenario: 旧统计可读

- **WHEN** 用旧版本写入的统计数据打开数据库并执行 `EXPLAIN`
- **THEN** 不报错，估算使用旧的均匀分布逻辑

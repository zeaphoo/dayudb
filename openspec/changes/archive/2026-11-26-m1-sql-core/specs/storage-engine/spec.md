# Spec Delta

## ADDED Requirements

### Requirement: 索引 Key 布局

每个二级索引 MUST 使用独立前缀 `/ns/{ns}/db/{db}/ix/{index}/v/{encoded_key}/{encoded_pk}`，
同一索引内的 key 字节序 MUST 与索引列的逻辑排序一致；`DESC` 列 MUST 使用可逆的取反编码，
使同一份索引可被反向迭代满足降序。

#### Scenario: 复合索引排序

- **WHEN** 索引定义为 `(a ASC, b DESC)`，行 `(1, 2)`、`(1, 3)`、`(2, 0)`
- **THEN** 索引迭代顺序为 `(1, 3)`、`(1, 2)`、`(2, 0)`

#### Scenario: 索引不串表

- **WHEN** 两张表存在同名索引列与相同值
- **THEN** 各自索引前缀扫描只返回本表条目

#### Scenario: 唯一索引编码

- **WHEN** 创建 `UNIQUE INDEX` 且多行索引列相同
- **THEN** 第二条写入返回 `23505`，索引中只保留一条

### Requirement: 新类型的有序编码

`NUMERIC`、日期时间与 `BYTEA` MUST 提供与逻辑顺序一致的 key 编码：
`NUMERIC` 按符号、调整后指数与有效数字编码，负数取反；日期时间按规范化后的整数（日/微秒）编码；
`BYTEA` 使用与 `TEXT` 相同的有符号转义；NULL 在所有类型中 MUST 排最前。

#### Scenario: NUMERIC 排序

- **WHEN** 对 `NUMERIC` 列的值 `-100`、`-1.5`、`0`、`2`、`10` 排序
- **THEN** 顺序与数值序一致，且与正负号无关

#### Scenario: 负时间戳排序

- **WHEN** 对 1970 年之前与之后的 `TIMESTAMP` 排序
- **THEN** 1970 年之前的值排在之前，且相互顺序与时间先后一致

#### Scenario: 旧数据兼容

- **WHEN** 用 M1 代码打开 M0 写入的数据文件
- **THEN** 原有表与行可正常读取，新类型与索引元数据不影响旧记录解码

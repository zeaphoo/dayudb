# storage-engine Specification

## Purpose
定义 dayudb 的持久化契约：数据如何编码、事务如何原子提交、崩溃后如何恢复，以及多个进程如何避免同时写同一数据目录。
这些行为是 SQL 层与运维工具共同依赖的底层保证。

## Requirements

### Requirement: 结构化 Key 与有序编码

所有用户数据、索引与 Catalog 记录 MUST 使用统一的结构化 key 前缀布局，且同一前缀下的 key 字节序 MUST 与逻辑值顺序一致，以支持前缀扫描与范围查询。

#### Scenario: 整数主键范围扫描

- **WHEN** 表中存在主键 `1`、`2`、`10` 并使用范围条件 `id >= 2` 扫描
- **THEN** 返回顺序为 `2`、`10`，且不会把 `10` 排在 `2` 之前

#### Scenario: 不同表的 key 不互相污染

- **WHEN** 表 `a` 与表 `b` 拥有相同主键值
- **THEN** 对表 `a` 的前缀扫描结果不包含表 `b` 的任何记录

#### Scenario: NULL 的排序位置

- **WHEN** 对包含 NULL 与非 NULL 值的列执行升序排序
- **THEN** NULL 排在所有非 NULL 值之前，且降序时排在最后

### Requirement: Revisioned Value 编码

落盘的每条 value MUST 以 `magic("DY") | type_tag | version(u16) | payload` 开头，解码 MUST 依据 version 分派；未知 version MUST 返回明确错误而不是按当前结构体强行解析。

#### Scenario: 旧版本数据可读

- **WHEN** 用当前二进制打开由上一版本写入、version 更低的数据文件
- **THEN** 记录可被正确解码并参与查询，不需要人工迁移

#### Scenario: 未来版本数据拒绝

- **WHEN** 数据文件中的 version 高于当前二进制支持的最大版本
- **THEN** 打开或读取返回错误，说明存在不兼容的磁盘格式，且不修改原文件

#### Scenario: 损坏的 value

- **WHEN** value 的 magic 或长度字段不合法
- **THEN** 返回数据损坏错误，包含 key 前缀与文件位置等可诊断信息

### Requirement: 事务原子性与读己之写

一个事务内的多次写入 MUST 原子提交或原子回滚；事务内的读取 MUST 能看到本事务尚未提交的写入；未提交的写入 MUST NOT 对其他会话可见。

#### Scenario: 提交后可见

- **WHEN** 事务插入一行并成功提交
- **THEN** 提交返回后，新会话的查询可以看到该行

#### Scenario: 回滚后不可见

- **WHEN** 事务插入一行后执行回滚
- **THEN** 任何会话都查询不到该行，且磁盘上不残留可见记录

#### Scenario: 读己之写

- **WHEN** 事务先插入一行，随后在同一事务内按主键查询
- **THEN** 查询返回该行，即使事务尚未提交

### Requirement: 崩溃恢复

在同步提交模式下，已成功返回的提交 MUST 在进程被 `kill -9`、机器掉电后仍可恢复；恢复过程 MUST NOT 让未提交事务变为可见，也 MUST NOT 返回损坏的行。

#### Scenario: 已提交数据在 kill -9 后恢复

- **WHEN** 客户端提交 100 行后进程被 `kill -9`，随后重新打开同一数据目录
- **THEN** 100 行全部可读，且表结构完整

#### Scenario: 未提交数据不恢复

- **WHEN** 事务写入若干行但尚未提交时进程被 `kill -9`
- **THEN** 重新打开后这些行不存在

#### Scenario: 重复恢复幂等

- **WHEN** 对同一数据目录连续重启多次
- **THEN** 每次得到相同的表与行集合，不产生重复记录或额外损坏

### Requirement: 数据目录独占锁

同一数据目录同一时间 MUST 只允许一个进程打开；第二个进程尝试打开时 MUST 立即失败并返回可识别的锁冲突错误。

#### Scenario: 第二个进程被拒绝

- **WHEN** 进程 A 已打开数据目录，进程 B 尝试打开同一目录
- **THEN** 进程 B 返回锁冲突错误并以非零码退出，A 的数据不受影响

#### Scenario: 关闭后可重新打开

- **WHEN** 进程 A 正常关闭数据库后，进程 B 打开同一目录
- **THEN** 打开成功，且能看到 A 已提交的全部数据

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

### Requirement: 序列与 Catalog v3

序列状态 MUST 存于 `/ns/{ns}/db/{db}/!seq/{name}`，包含当前值、是否已调用、起始值、增量、
最小值、最大值与是否循环；序列更新 MUST 在独立事务中提交，不受外层事务回滚影响。
表元数据版本 MUST 升至 v3 以容纳列默认值；v1/v2 元数据 MUST 继续可读，未知版本 MUST 返回明确错误。

#### Scenario: 序列键隔离

- **WHEN** 两个数据库（不同 namespace/database）存在同名序列
- **THEN** 各自的 `nextval` 互不影响

#### Scenario: v2 数据可读

- **WHEN** 用 M2 代码打开 M1（Catalog v2）数据文件
- **THEN** 表、约束与索引正常读取，旧列默认值为空

#### Scenario: 未知版本拒绝

- **WHEN** 表元数据版本高于当前支持的最大版本
- **THEN** 返回 `XX000`，不按当前结构强行解析

### Requirement: 崩溃后一致性

进程在事务提交后立即中止（模拟掉电）时，已提交数据 MUST 在重启后可读，
MUST NOT 出现部分行或损坏的元数据；重启后 MUST 能继续读写。
默认 `max_txn_age` MUST 为 300 秒，显式设为 `0`/`None` 时关闭。
并发写入 MUST 保持唯一约束：同一唯一键的并发插入 MUST 至多成功一个。
`SERIAL`/identity 序列在并发下 MUST 产生唯一且不重复的值。

#### Scenario: 提交后中止

- **WHEN** 子进程插入若干行后在第 N 次提交后 abort，父进程重新打开数据库
- **THEN** 表可读、行数在 0..=N 之间、每行内容完整，并可继续插入

#### Scenario: 唯一约束竞争

- **WHEN** 8 个连接同时插入相同唯一值
- **THEN** 恰好一个成功，其余返回 `23505`

#### Scenario: 序列并发

- **WHEN** 4 个连接各插入 25 行自增主键
- **THEN** 共 100 行且 `id` 互不相同

#### Scenario: 默认长事务上限

- **WHEN** 使用默认配置打开数据库
- **THEN** `max_txn_age` 为 300 秒

### Requirement: rowid 计数器的持久化

无主键表的 rowid 计数器 MUST 存储于 `!cat/rid/<table>`（i64 大端），
并与行写入在同一事务提交；事务回滚 MUST 回退计数器。
重新打开数据库后 MUST 继续递增，MUST NOT 复用已提交的 rowid。
计数器 MUST 包含在物理快照中；逻辑 dump/restore MAY 重新分配 rowid。

#### Scenario: 重启后继续递增

- **WHEN** 插入若干行后关闭并重新打开数据库，再插入
- **THEN** 新行的 rowid 大于此前所有 rowid，行数正确

#### Scenario: 回滚

- **WHEN** 插入事务回滚
- **THEN** 计数器回退，后续插入可使用被回滚的 rowid

### Requirement: rowid 计数器的快照与变更日志

rowid 计数器 MUST 位于表的行前缀之外（`!cat/rid/<table>`），以便物理快照与
变更日志按普通 KV 原样导出/重放。逻辑 dump MUST NOT 依赖计数器值；
restore 后 MUST 从 0 重新分配且不与已恢复行冲突。

#### Scenario: 快照/重放包含计数器

- **WHEN** 对无主键表做物理快照或导出变更并恢复
- **THEN** 计数器随之恢复，后续插入的 rowid 继续递增

#### Scenario: 逻辑恢复重新分配

- **WHEN** 对无主键表 dump 后 restore 到空库
- **THEN** 计数器从 0 开始，已恢复行仍可读且新插入不覆盖它们

### Requirement: 分区子表的 rowid 计数器

无主键分区表的父表 MUST NOT 拥有 rowid 计数器；每个无主键子表 MUST 各自拥有
`!cat/rid/<child>` 计数器。创建分区时 MUST 初始化计数器；`TRUNCATE` 父表 MUST
重置所有子表计数器；`DROP TABLE ... CASCADE` MUST 删除子表计数器。
物理快照、CDC 与逻辑 dump/restore MUST 与普通无主键表一致地保留或重新分配计数。

#### Scenario: 父表插入不消耗父表计数器

- **WHEN** 向无主键分区父表插入若干行
- **THEN** 父表没有 `!cat/rid/<parent>`，每个子表计数器独立递增

#### Scenario: TRUNCATE 与重建

- **WHEN** 插入后 `TRUNCATE` 父表并再次插入
- **THEN** 子表计数器从 0 重置，重开数据库后仍不重复使用已提交 rowid

### Requirement: 注释键

对象注释 MUST 存放于 `!cat/cmt/<kind>:<name>`，UTF-8 文本；删除注释 MUST 删除该键。
旧数据无注释键 MUST 视为无注释。

#### Scenario: 注释读写

- **WHEN** 写入 `role:r` 注释后重新打开数据库
- **THEN** `get_comment` 仍返回相同文本

### Requirement: Schema 元数据键

Schema 元数据 MUST 存放于 `!cat/sc/<name>`（name、owner）；`public`/`main` 为内建。
带 schema 的对象名 MUST 以 `schema.table` 形式参与 catalog key 和行前缀。

#### Scenario: Schema 持久化

- **WHEN** 创建 schema 后重新打开数据库
- **THEN** schema 仍存在且对象可访问

# cli-shell Specification

## Purpose
定义 `dayudb` 命令行工具的对外行为：如何打开数据目录、非交互执行 SQL、进入交互式 REPL，
以及输出与退出码约定，便于脚本与 CI 使用。

## Requirements

### Requirement: 非交互执行

`dayudb <path> -c "<SQL>"` SHALL 打开（或创建）数据目录、执行一条 SQL、打印结果并以退出码 0 结束；
SQL 或 IO 失败时 MUST 把错误写入 stderr 并以非零退出码结束。

#### Scenario: 成功执行查询

- **WHEN** 执行 `dayudb ./data -c "SELECT 1"`
- **THEN** 标准输出包含结果 `1`，退出码为 0

#### Scenario: SQL 错误

- **WHEN** 执行 `dayudb ./data -c "SELECT * FROM missing"`
- **THEN** stderr 包含 SQLSTATE 与错误信息，退出码非 0，且不打印半成品结果

#### Scenario: 数据目录不可打开

- **WHEN** 路径被另一进程占用
- **THEN** stderr 说明锁冲突，退出码非 0

### Requirement: 交互式 REPL

不带 `-c` 时 SHALL 进入 REPL，显示提示符、逐条执行 SQL、逐条打印结果或错误；
REPL MUST 支持 `\q` 退出与 `\?` 帮助；单条语句出错 MUST NOT 终止 REPL；
EOF（Ctrl-D）SHALL 正常退出并以 0 结束。

#### Scenario: 语句错误后继续

- **WHEN** 在 REPL 中依次输入错误 SQL 与 `SELECT 1`
- **THEN** 第一条打印错误，第二条仍正常执行并打印结果

#### Scenario: 退出命令

- **WHEN** 输入 `\q`
- **THEN** 进程以 0 退出，已提交事务保留

#### Scenario: EOF 退出

- **WHEN** 在空提示符下发送 Ctrl-D
- **THEN** 进程以 0 退出，不打印 panic

### Requirement: 结果输出格式

交互模式下结果 SHALL 以对齐的表格形式输出，包含列名与行数摘要；
非交互模式下 SHALL 输出稳定的机器可读格式（至少包含列名与值，字段以制表符分隔），
NULL MUST 以明确标记表示，不得与字符串 `"NULL"` 混淆。

#### Scenario: 表格输出

- **WHEN** 在 REPL 中执行返回两列的查询
- **THEN** 输出包含列名行、数据行与行数摘要

#### Scenario: NULL 标记

- **WHEN** 查询结果包含 NULL
- **THEN** 非交互输出以独立标记（如 `\N`）表示，字符串值 `"NULL"` 与之可区分

#### Scenario: 空结果集

- **WHEN** 查询没有匹配行
- **THEN** 输出仅包含列名（或明确的空结果提示），不报错

### Requirement: 命令行参数校验

CLI SHALL 拒绝未知参数、缺少数据目录、同时给出 `-c` 与不支持的组合；
参数错误 MUST 打印用法说明并以非零退出码结束，且 MUST NOT 创建或修改数据目录。

#### Scenario: 缺少路径

- **WHEN** 执行 `dayudb -c "SELECT 1"`
- **THEN** 打印用法说明，退出码非 0，当前目录不产生数据文件

#### Scenario: 未知参数

- **WHEN** 执行 `dayudb ./data --nope`
- **THEN** 打印用法说明，退出码非 0

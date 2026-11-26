# Tasks

## 1. Workspace 与依赖方向

- [x] 1.1 新建根 `Cargo.toml`，members 为 `crates/dayudb-{encoding,storage,storage-fjall,catalog,sql,cli}` 与 `crates/dayudb`；统一 edition 2021、license `MIT OR Apache-2.0`；在 `[workspace.dependencies]` 精确 pin `fjall = "=3.1.13"`；验证：`cargo metadata` 列出全部 crate，`cargo check --workspace` 通过
- [x] 1.2 添加 `.gitignore`（`target/`、`*.log`、测试数据目录）与 `rust-toolchain.toml`（stable）；验证：`git status` 不出现构建产物
- [x] 1.3 编写 `scripts/check-deps`：解析 `cargo metadata`，只允许 `cli → dayudb → sql → catalog → storage`、`storage-fjall → storage`、`sql/catalog/storage-fjall → encoding` 的边，出现未声明边即非零退出；验证：正常通过；手工加一条 `storage → fjall` 依赖后脚本失败并指出违规边

## 2. dayudb-encoding

- [x] 2.1 实现有序 key 编码：`i64`（符号位翻转）、`f64`（位模式全序）、`&str`（UTF-8 字节）、NULL 标记、长度前缀复合 key；验证：单测断言编码后的字节序与数值序一致（含负数、`-0.0`、`NaN` 约定），且 decode 可逆
- [x] 2.2 实现 key 前缀构造器：表、行、Catalog、索引前缀，以及 `next_prefix`（前缀上界）；验证：单测覆盖空表、超长主键、前缀不串表
- [x] 2.3 实现 revisioned 头：`magic("DY") | type_tag | version(u16) | payload`；编码/解码 API；未知 magic/version/长度返回 `Corruption`；验证：round-trip 单测；手工构造 v0 样本可被当前解码器读取；伪造高版本返回明确错误
- [x] 2.4 实现行编码：列 id 升序、长度前缀、NULL 位图；验证：单测覆盖全 NULL、超长 TEXT、宽行，且 decode 与 schema 不匹配时报错
- [x] 2.5 用 `proptest` 为 key 与行编码写属性测试；验证：`cargo test -p dayudb-encoding` 通过，随机样本 1000 次无 panic

## 3. dayudb-storage（trait 与内存实现）

- [x] 3.1 定义 `Engine` / `Transaction` trait：`get`、`set`、`delete`、`scan`、`scan_prefix`、`scan_reverse`、`commit`、`rollback`；错误类型包含 `Io`、`Corruption`、`LockConflict`、`Conflict`；验证：trait 文档示例可编译，错误可 `source()` 追溯到 IO
- [x] 3.2 实现 `MemoryEngine`（`BTreeMap` + 事务写缓冲 + 读己之写），仅用于测试；验证：单测覆盖提交可见、回滚、前缀/反向扫描顺序
- [x] 3.3 定义 `Durability` 配置（`Sync` / `Buffered`）与 `EngineOptions`；验证：单测断言默认值为 `Sync`，且配置可被适配器读取

## 4. dayudb-storage-fjall

- [x] 4.1 实现 `FjallEngine::open(path, options)`：创建/打开 `SingleWriterTxDatabase`，单 keyspace `data`；把 Fjall 的锁冲突映射为 `LockConflict`，IO 错误保留 `source`；验证：集成测试覆盖首次创建、重复打开、第二进程打开失败
- [x] 4.2 实现 `Transaction`：`get`/`set`/`delete` 委托 Fjall 写事务；`scan*` 基于 `prefix`/`range` 与双向迭代；`commit` 在 `Durability::Sync` 下调用 `persist(PersistMode::SyncAll)`；验证：单测覆盖读己之写、提交后新会话可见、回滚后不可见
- [x] 4.3 实现只读事务/快照路径，供 `SELECT` 使用；验证：写事务未提交时，读快照看不到其写入
- [x] 4.4 编写崩溃恢复测试：子进程写入并逐条确认提交，父进程 `kill -9` 后重新打开；验证：已确认的行 100% 可读，未提交行不存在；连续重启 3 次结果一致
- [x] 4.5 在 `docs/storage-format.md` 记录 key 布局、编码格式、Fjall 配置与 pin 策略；验证：文档中的格式与 2.x 单测样本一致

## 5. dayudb-catalog

- [x] 5.1 定义 `Table`、`Column`、`ColumnType`、`Constraint` 的元数据模型与 revisioned 编解码；验证：round-trip 单测，未知枚举值报 `Corruption` 而不是 panic
- [x] 5.2 实现 `create_table`、`drop_table`、`get_table`、`list_tables`：全部走调用方事务，key 使用 `!cat/` 前缀；验证：建表后同事务内可读，回滚后不可见
- [x] 5.3 实现重名/不存在错误映射（`42P07` / `42P01`）与列查找（`42703`）；验证：单测覆盖大小写折叠后的重名与缺失列

## 6. dayudb-sql

- [x] 6.1 实现 lexer：关键字、标识符（含双引号转义）、数字、字符串、运算符、注释、参数占位符 `$n`；每个 token 带字节偏移；验证：单测覆盖大小写、转义、非法字符，错误位置正确
- [x] 6.2 实现 AST 与递归下降 parser：`CREATE TABLE`、`DROP TABLE`、`INSERT`、`SELECT`（列清单/`*`/别名、`WHERE`、`ORDER BY`、`LIMIT`/`OFFSET`）、`UPDATE`、`DELETE`、`BEGIN`/`COMMIT`/`ROLLBACK`；验证：AST 快照测试；`SELECT FROM` 返回 `42601` 且带位置
- [x] 6.3 实现语义分析：标识符折叠、表/列解析、类型检查、`NOT NULL`/主键/唯一约束校验、`$n` 参数计数；验证：单测覆盖 `42P01`、`42703`、`42804`、参数数量错误
- [x] 6.4 实现物理计划与执行器：`SeqScan → Filter → Project → Sort → Limit`，以及 Insert/Update/Delete/DDL；`ORDER BY` 内存排序；验证：sqllogictest 风格用例覆盖过滤、排序、NULL、多行插入
- [x] 6.5 实现主键/唯一索引：写入时在同一事务内维护，冲突返回 `23505`；验证：并发/重复插入测试，回滚后索引不残留
- [x] 6.6 实现不支持的语法检测（join/聚合/子查询/窗口）返回 `0A000`；验证：单测覆盖每类语法
- [x] 6.7 建立 `tests/sqllogictest` 用例格式与 runner；验证：`cargo test -p dayudb --test sqllogictest` 全部通过，新增用例失败时输出 SQL、期望、实际

## 7. dayudb（嵌入式 API）

- [x] 7.1 实现 `Database::open` / `connect` / `Session::execute` / `query` / `transaction`；`Database` 与 `Session` 满足 `Send + Sync`；验证：`static_assertions` 或编译期断言；多线程 4 会话并发插入测试
- [x] 7.2 实现类型化 `Value` 与结果集：列元数据、按类型取值、流式迭代；验证：单测覆盖错误类型取值返回 `TypeMismatch`
- [x] 7.3 实现 `$n` 参数绑定与类型检查；验证：按主键查询、参数数量/类型错误用例
- [x] 7.4 实现显式事务对象与 drop 自动回滚；验证：drop 未提交后数据不可见；提交失败返回错误且会话可继续
- [x] 7.5 统一错误类型与 SQLSTATE 暴露；验证：测试按 SQLSTATE 匹配唯一约束、非空、语法、IO 错误

## 8. dayudb-cli

- [x] 8.1 用 `clap` 解析 `<path>` 与 `-c <SQL>`，拒绝未知参数且不创建目录；验证：`--help` 正确，缺少路径/未知参数退出码非 0
- [x] 8.2 实现非交互执行：成功输出 TSV + 退出码 0，失败输出 SQLSTATE 到 stderr + 退出码 1；NULL 用 `\N`；验证：集成测试断言 stdout/stderr 与退出码
- [x] 8.3 实现 REPL：`rustyline` 提示符、逐条执行、`\q`、`\?`、Ctrl-D、错误后继续、表格输出与行数摘要；验证：伪终端脚本或手动验收清单，错误后仍可执行下一条
- [x] 8.4 处理目录锁冲突与不可写路径，输出可诊断错误；验证：两个 CLI 进程同时打开同一目录，第二个非零退出

## 9. 文档与质量门禁

- [x] 9.1 编写 `README.md`：定位、构建、嵌入式示例、CLI 示例、M0 能力边界；验证：照文档从零构建并跑通示例
- [x] 9.2 编写 `docs/architecture.md` 与 `docs/storage-format.md`；验证：文档中的 crate 图与 `cargo metadata` 一致
- [x] 9.3 添加 CI 脚本：`cargo fmt --check`、`cargo clippy -- -D warnings`、`cargo test --workspace`、`scripts/check-deps`、崩溃测试单独 job；验证：本地 `just ci`（或 `./scripts/ci`）全绿
- [x] 9.4 运行 `openspec validate bootstrap-dayudb --strict`；验证：零错误、零警告

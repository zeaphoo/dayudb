# Design: SET 白名单与生效语义

## 1. 问题与目标

现状（`crates/dayudb-sql/src/lib.rs` 的 `SetVariable` 分支）：

```rust
self.settings.insert(name.to_ascii_lowercase(), value);
```

- 无白名单：`SET 任意名字 = 任意值` 都返回 `CommandComplete`；
- 无作用域：`SET LOCAL` 被解析器静默吞掉（`eat_word("local")` 结果丢弃）；
- 无读取点：`synchronous_commit` 不影响提交，`statement_timeout` 不生效。

目标：让每条 `SET` 要么改变可观察行为，要么返回明确 SQLSTATE。

## 2. 参数表

| 参数 | 类别 | 取值与规范化 | 生效点 |
| --- | --- | --- | --- |
| `synchronous_commit` | 实现 | `on`/`local`/`remote_write`/`remote_apply` → 同步；`off` → 缓冲 | `BufferedTxn::commit` → `WriteTransaction::set_durability` |
| `statement_timeout` | 实现 | 整数毫秒，或 `Nms`/`Ns`；`0` 关闭 | 语句起点 + 行扫描检查点 |
| `application_name` | 存储 | 任意文本（截断 64） | 审计事件、`SHOW` |
| `client_encoding` | 存储 | `UTF8`/`UTF-8`/`UNICODE` → `UTF8` | 无（仅声明） |
| `DateStyle` | 存储 | 以 `ISO` 开头（`ISO`、`ISO, MDY`、`ISO, DMY`） | 无（输出固定 ISO） |
| `TimeZone` | 存储 | `UTC`/`GMT`/`Etc/UTC` → `UTC` | 无（内部固定 UTC） |
| `extra_float_digits` | 存储 | `-15..=3` | 无（Rust 浮点输出已是最短往返，等价于 `3`） |
| `standard_conforming_strings` | 存储 | 仅 `on`/`true`/`1` | 无（词法已按标准字符串） |
| `search_path` | 存储 | 逗号分隔，元素仅 `main`/`public`/`"$user"`；其他 `3F000` | 1.2 起生效，本 change 不变 |
| `default_transaction_isolation` | 条件接受 | 仅 `read committed`（默认值）；其他 `0A000` | 无（值等于默认，不是静默变更） |
| `server_version` 等 8 项 | 只读 | — | `55P02` |
| `work_mem`、`shared_buffers`、`jit`、`enable_*`、`lock_timeout` 等 | 不支持 | — | `0A000` |
| 其他 | 未知 | — | `42704` |

`SHOW` 对未知参数报 `42704`；`SHOW ALL` 列出白名单内全部参数（`local` 覆盖会话值）。
`RESET`/`RESET ALL` 同样走白名单校验，未知参数 `42704`。

## 3. 作用域模型

`Session` 增加三个字段：

```rust
settings: HashMap<String, String>,          // 会话值（已存在）
local: HashMap<String, String>,             // SET LOCAL，仅事务内有效
tx_settings_backup: Option<HashMap<String, String>>, // 事务开始时的会话值快照
```

- `effective(name) = local.get(name).or(settings.get(name))`。
- `BEGIN`/`begin_implicit`：`tx_settings_backup = Some(settings.clone())`。
- `COMMIT`：清空 `local` 与备份；`ROLLBACK`/超时强杀：`settings = backup`，再清空。
- `SET LOCAL` 在事务外 → `25P01`（PG 是 WARNING；这里选择报错，避免“以为生效”）。
- `SET` 在事务内回滚 → 恢复备份（与 PG 一致）。

## 4. 持久性链路

存储层新增默认方法，避免影响内存引擎：

```rust
// dayudb-storage
fn set_durability(&mut self, _durability: Durability) {}
// dayudb-storage-fjall: FjallWrite { durability_override: Option<Durability> }
```

`BufferedTxn` 增加 `synchronous_commit: bool`（默认 `true`），`commit_inner` 在
`begin_write()` 之后、写数据之前设置：

```rust
apply.set_durability(if self.synchronous_commit { Durability::Sync } else { Durability::Buffered });
```

`Session` 在提交点（`mutate` 自动提交、`commit_implicit`、`COMMIT`）读取
`effective("synchronous_commit")` 并写入事务。`off` 时提交只写 journal 缓冲，
后续任一同步提交会顺带持久化（与组提交 `PersistGate` 兼容）。
可观察性：`FjallEngine::persist_calls()` 是测试断言点。

## 5. statement_timeout

`dayudb-sql/src/exec.rs` 增加线程局部 deadline 与 RAII guard：

```rust
thread_local! { static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) }; }
pub(crate) struct DeadlineGuard(Option<Instant>);   // Drop 时恢复旧值，支持嵌套
pub(crate) fn check_deadline() -> Result<()>;       // 过期返回 57014
```

- `Session::execute_inner` 按 `effective("statement_timeout")` 安装 guard；
- 检查点：`scan_table_rows` 行循环、`scan_rows` 循环、主键点查分支、语句起点；
- 超时错误 `57014`（`query_canceled`），与 PG 文案一致；
- 显式事务内超时后事务进入 aborted，后续语句 `25P02`（复用现有逻辑）；
- 嵌套（触发器/视图）共享同一 deadline。

## 6. 错误码

| 场景 | SQLSTATE |
| --- | --- |
| 未知参数（`SET`/`SHOW`/`RESET`） | `42704` |
| 已知但不支持 | `0A000` |
| 只读参数 | `55P02` |
| 非法值（超时格式、枚举值） | `22023` |
| `SET LOCAL` 在事务外 | `25P01` |
| 语句超时 | `57014` |
| `search_path` 含未知 schema | `3F000` |

## 7. 已知偏离（写入 `docs/compatibility.md`）

1. `SET LOCAL` 在无活跃事务时返回 `25P01`，PG 是 WARNING + 忽略。协议层每条简单/扩展
   查询批次都有隐式事务，所以线上行为与 PG 一致（批次结束即回滚）。
2. `extra_float_digits` 被接受但不改变输出：Rust 的浮点 `Display` 已是最短往返表示，
   与 PG `extra_float_digits=3` 的输出一致。
3. `search_path` 只接受 `main`/`public`；限定符语义在 1.2 单独实现。

## 8. 测试策略

- `crates/dayudb/tests/settings.rs`：白名单四类错误码、`SET LOCAL` 作用域、回滚恢复、
  `RESET`/`RESET ALL`、`SHOW`/`SHOW ALL`。
- 同文件（Fjall 临时目录）：`synchronous_commit = off` 时插入不增加 `persist_calls()`，
  `on` 时增加。
- `crates/dayudb/tests/settings.rs`：`statement_timeout = 1` + 大表扫描返回 `57014`；
  事务内超时后下一条语句 `25P02`。
- `crates/dayudb-server/tests/protocol.rs`：错误码经 `ErrorResponse` 传回客户端；
  `SET LOCAL` 事务外错误在 Extended 协议下同样返回。

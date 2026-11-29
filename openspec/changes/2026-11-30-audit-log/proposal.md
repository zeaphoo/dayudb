# Proposal: audit-log

## Why

变更日志（CDC）记录的是**行级 key/value 变更**，回答不了「谁在什么时候执行了什么、成功还是失败」。
`pg_stat_activity` 只有进程内的当前语句，重启即失。安全合规、越权排查、事故追责都需要一份
**只追加、可校验、可查询**的会话级审计日志。

## What Changes

- **事件采集**：`Session::execute` 在语句结束后记录事件（用户、pid、client、application、
  action、statement、SQLSTATE、affected、duration）。模式 `off|ddl|all`：
  - `off`（默认）：不记录；
  - `ddl`：DDL / GRANT / REVOKE / 角色与管理语句，以及**任何失败语句**（含 `42501`）；
  - `all`：所有语句（包括 SELECT 与事务控制）。
- **失败必记**：失败事件在事务之外写入，回滚不会丢失越权/语法错误记录。
- **存储**：`/ns/main/db/main/!audit/{ts_micros}/{seq}`，revisioned 编码；
  不进入 CDC 变更日志，也不进逻辑备份。
- **哈希链**：每条事件带 `prev_hash` 与 `hash`（SHA-256），链头存 `!cat/meta/audit_head`；
  `verify_audit` 可按顺序校验。
- **清理**：`prune_audit(before)` 删除旧事件，并把最后一个被删事件的哈希写入
  `!cat/meta/audit_anchor`，保证清理后哈希链仍可校验。
- **接口**：`dayudb DIR --audit [--audit-since RFC3339] [--audit-limit N]`、
  `--prune-audit --audit-before RFC3339`、`--verify-audit`；`--audit-mode` 控制新会话；
  server 对应 `--audit-mode`。嵌入式：`Options { audit }`、`Database::audit_events/prune_audit/verify_audit`。

**明确不做**：认证失败进审计表（当前只写服务端日志）、参数值/`COPY` 数据记录、
行级读审计、外部 SIEM 推送、审计日志复制、后台自动清理。

## Capabilities

### New Capabilities

- `audit-log`：审计事件的采集规则、存储格式、哈希链、清理与查询接口。

## Impact

- `dayudb-catalog`：`AUDIT_PREFIX` / `AUDIT_HEAD_KEY` / `AUDIT_ANCHOR_KEY`；CDC 跳过审计键。
- `dayudb-sql::audit`：事件编解码、哈希链、append/list/prune/verify、动作分类。
- `dayudb-sql::Session`：`audit` 模式、`client` 信息、`execute` 采集。
- `dayudb` / CLI / server：配置与查询入口。
- 依赖：新增 `sha2`（纯 Rust）。
- 测试：`crates/dayudb/tests/audit.rs`。
- 性能：`all` 模式下每条语句多一次审计提交（默认 `sync` 持久化）；`ddl` 模式开销可忽略。

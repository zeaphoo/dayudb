use dayudb_catalog::{
    ColumnType, PartitionKind, PolicyCommand, ReferentialAction, TriggerEvent, TriggerTiming,
};

use crate::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LikeClause {
    pub source: String,
    pub include_defaults: bool,
    pub include_constraints: bool,
    pub include_indexes: bool,
    pub include_identity: bool,
    pub include_generated: bool,
    pub include_comments: bool,
}

#[derive(Debug, Clone)]
pub enum Statement {
    /// `BACKUP SNAPSHOT TO 'file'`：在线 KV 快照（仅超级用户）。
    BackupSnapshot {
        path: String,
    },
    CreateTableAs {
        name: String,
        columns: Option<Vec<String>>,
        query: Box<Query>,
        if_not_exists: bool,
    },
    CreateTable {
        name: String,
        /// `CREATE TEMP TABLE`：建在会话私有的 `pg_temp_<pid>` schema 里。
        temp: bool,
        columns: Vec<ColumnDef>,
        /// `CREATE TABLE ... (LIKE source)`：复制源表列定义（不含约束/默认值）。
        like: Vec<LikeClause>,
        primary_key: Vec<String>,
        unique_constraints: Vec<UniqueDef>,
        checks: Vec<CheckDef>,
        foreign_keys: Vec<ForeignDef>,
        partition_by: Option<(String, PartitionKind)>,
        if_not_exists: bool,
    },
    CreatePartition {
        name: String,
        parent: String,
        bounds: PartitionBounds,
        if_not_exists: bool,
    },
    DropTable {
        name: String,
        if_exists: bool,
        cascade: bool,
    },
    Truncate {
        tables: Vec<String>,
    },
    AlterTable {
        table: String,
        action: AlterTableAction,
    },
    CreateRole {
        name: String,
        superuser: bool,
        login: bool,
        createrole: bool,
        createdb: bool,
        /// `PASSWORD 'x'`：明文口令（DDL 时转成 SCRAM 校验子）；`PASSWORD NULL` 为 `Some(None)`。
        password: Option<Option<String>>,
    },
    RenameRole {
        name: String,
        new_name: String,
    },
    AlterRole {
        name: String,
        superuser: Option<bool>,
        login: Option<bool>,
        createrole: Option<bool>,
        createdb: Option<bool>,
        /// `PASSWORD 'x'` / `PASSWORD NULL`。
        password: Option<Option<String>>,
    },
    /// `SET ROLE <name>` / `SET ROLE NONE` / `RESET ROLE`。
    SetRole {
        role: Option<String>,
    },
    SetSessionAuthorization {
        role: Option<String>,
    },
    Comment {
        object: String,
        comment: Option<String>,
    },
    CreateSchema {
        name: String,
        owner: Option<String>,
        if_not_exists: bool,
    },
    DropSchema {
        name: String,
        if_exists: bool,
        cascade: bool,
    },
    AlterSchema {
        name: String,
        owner: Option<String>,
        rename: Option<String>,
    },
    CreateDatabase {
        name: String,
    },
    DropDatabase {
        name: String,
        if_exists: bool,
    },
    DropRole {
        name: String,
        if_exists: bool,
    },
    Grant {
        privileges: Vec<String>,
        tables: Vec<String>,
        grantees: Vec<String>,
        /// `ON SCHEMA <name>`：`tables` 是 schema 名。
        schema: bool,
        /// `ON DATABASE <name>`：单库模式下的空操作（`database` 参数被忽略）。
        database: bool,
        /// `ON ALL TABLES IN SCHEMA <name>`：`tables` 是 schema 名，展开成该 schema 的表。
        all_tables_in_schema: bool,
        grant_option: bool,
    },
    Revoke {
        privileges: Vec<String>,
        tables: Vec<String>,
        grantees: Vec<String>,
        schema: bool,
        database: bool,
        all_tables_in_schema: bool,
    },
    /// `COPY`：文件形式由执行器处理，`STDIN`/`STDOUT` 由协议层处理。
    Copy(CopyStatement),
    CreateTablespace {
        name: String,
    },
    DropTablespace {
        name: String,
        if_exists: bool,
    },
    CreateMaterializedView {
        name: String,
        columns: Vec<String>,
        sql: String,
        if_not_exists: bool,
    },
    RefreshMaterializedView {
        name: String,
    },
    DropMaterializedView {
        name: String,
        if_exists: bool,
    },
    CreateEnum {
        name: String,
        labels: Vec<String>,
    },
    /// `ALTER TYPE <t> ADD VALUE [IF NOT EXISTS] 'label' [BEFORE|AFTER 'anchor']`。
    AlterTypeAddValue {
        name: String,
        label: String,
        if_not_exists: bool,
        /// `(是否 BEFORE, 锚点标签)`。
        position: Option<(bool, String)>,
    },
    /// `ALTER TYPE <t> RENAME VALUE 'old' TO 'new'`。
    AlterTypeRenameValue {
        name: String,
        old: String,
        new: String,
    },
    DropType {
        name: String,
        if_exists: bool,
    },
    /// `ALTER DOMAIN <name> <action>`。
    AlterDomain {
        name: String,
        action: AlterDomainAction,
    },
    CreateDomain {
        name: String,
        base: ColumnType,
        not_null: bool,
        default: Option<String>,
        checks: Vec<String>,
    },
    DropDomain {
        name: String,
        if_exists: bool,
    },
    CreateFunction {
        name: String,
        args: Vec<(String, ColumnType)>,
        returns: Option<ColumnType>,
        returns_trigger: bool,
        language: String,
        body: String,
        or_replace: bool,
    },
    DropFunction {
        name: String,
        if_exists: bool,
    },
    CreateTrigger {
        name: String,
        table: String,
        timing: TriggerTiming,
        events: Vec<TriggerEvent>,
        when: Option<String>,
        function: String,
    },
    DropTrigger {
        name: String,
        table: String,
        if_exists: bool,
    },
    Merge {
        target: String,
        target_alias: Option<String>,
        source: FromItem,
        on: Expr,
        whens: Vec<MergeWhen>,
    },
    CreatePolicy {
        name: String,
        table: String,
        command: PolicyCommand,
        permissive: bool,
        roles: Vec<String>,
        using: Option<String>,
        check: Option<String>,
    },
    DropPolicy {
        name: String,
        table: String,
        if_exists: bool,
    },
    CreateIndex {
        name: String,
        table: String,
        columns: Vec<IndexColumnDef>,
        unique: bool,
        if_not_exists: bool,
        /// `CREATE INDEX ... WHERE <predicate>`
        predicate: Option<String>,
    },
    DropIndex {
        name: String,
        if_exists: bool,
    },
    CreateView {
        name: String,
        columns: Vec<String>,
        sql: String,
        or_replace: bool,
    },
    DropView {
        name: String,
        if_exists: bool,
    },
    CreateSequence {
        name: String,
        if_not_exists: bool,
        start: i64,
        increment: i64,
        min: Option<i64>,
        max: Option<i64>,
        cycle: bool,
    },
    DropSequence {
        name: String,
        if_exists: bool,
    },
    Insert {
        table: String,
        columns: Option<Vec<String>>,
        rows: Vec<Vec<Expr>>,
        on_conflict: Option<OnConflict>,
        returning: Vec<SelectItem>,
        /// `OVERRIDING SYSTEM/USER VALUE`。
        overriding: Option<Overriding>,
        /// `INSERT ... SELECT` 的源查询；`VALUES` 时为 `None`。
        query: Option<Box<Query>>,
    },
    Select(Query),
    Update {
        table: String,
        assignments: Vec<(String, Expr)>,
        filter: Option<Expr>,
        returning: Vec<SelectItem>,
    },
    Delete {
        table: String,
        alias: Option<String>,
        filter: Option<Expr>,
        returning: Vec<SelectItem>,
    },
    Begin {
        isolation: Option<Isolation>,
    },
    SetTransaction {
        isolation: Isolation,
    },
    Commit,
    Rollback,
    Savepoint(String),
    RollbackTo(String),
    ReleaseSavepoint(String),
    Analyze {
        table: Option<String>,
    },
    /// `VACUUM [ANALYZE] [table]`：Fjall 无回收语义，`ANALYZE` 仍会真跑统计；
    /// `FULL`/`FREEZE` 与未知选项在解析期报 `0A000`。
    Vacuum {
        analyze: bool,
        table: Option<String>,
    },
    Explain {
        analyze: bool,
        /// `EXPLAIN (COSTS OFF)`：省略 cost/rows。
        costs: bool,
        verbose: bool,
        statement: Box<Statement>,
    },
    Prepare {
        name: String,
        statement: Box<Statement>,
    },
    ExecutePrepared {
        name: String,
        params: Vec<Expr>,
    },
    Deallocate {
        name: Option<String>,
    },
    DeclareCursor {
        name: String,
        query: Box<Query>,
        hold: bool,
    },
    Fetch {
        name: String,
        direction: FetchDirection,
        count: Option<u64>,
        all: bool,
    },
    Move {
        name: String,
        direction: FetchDirection,
        count: Option<u64>,
        all: bool,
    },
    CloseCursor {
        name: Option<String>,
    },
    SetVariable {
        name: String,
        value: String,
        /// `SET LOCAL`：仅在当前事务内生效。
        local: bool,
    },
    Show {
        name: String,
    },
    ResetVariable {
        name: Option<String>,
    },
    LockTable {
        tables: Vec<String>,
        mode: TableLockMode,
        nowait: bool,
    },
    Listen {
        channel: String,
    },
    Unlisten {
        channel: Option<String>,
    },
    Notify {
        channel: String,
        payload: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchDirection {
    Forward,
    Backward,
}

#[derive(Debug, Clone)]
pub enum MergeWhen {
    MatchedUpdate {
        assignments: Vec<(String, Expr)>,
    },
    NotMatchedInsert {
        columns: Vec<String>,
        values: Vec<Expr>,
    },
}

/// `INSERT ... ON CONFLICT ...`
#[derive(Debug, Clone)]
pub enum OnConflict {
    Nothing {
        columns: Vec<String>,
    },
    Update {
        columns: Vec<String>,
        assignments: Vec<(String, Expr)>,
        filter: Option<Expr>,
    },
}

/// 非递归公用表表达式；每次引用重新执行（与 PG12+ 内联语义一致）。
/// `FOR UPDATE` 的等待策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockWait {
    Block,
    NoWait,
    SkipLocked,
}

/// `LOCK TABLE ... IN <mode> MODE` 的锁级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableLockMode {
    AccessShare,
    RowShare,
    RowExclusive,
    ShareUpdateExclusive,
    Share,
    ShareRowExclusive,
    Exclusive,
    AccessExclusive,
}

#[derive(Debug, Clone)]
pub struct Cte {
    pub name: String,
    pub columns: Option<Vec<String>>,
    pub query: Box<Query>,
    /// `WITH RECURSIVE` 列表中的 CTE：允许自引用（真的自引用才按不动点求值）。
    pub recursive: bool,
}

#[derive(Debug, Clone)]
pub struct Query {
    pub with: Vec<Cte>,
    pub body: QueryBody,
    pub order_by: Vec<OrderBy>,
    pub limit: Option<u64>,
    pub offset: Option<u64>,
    pub lock: Option<LockMode>,
    pub lock_wait: LockWait,
    pub lock_of: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum QueryBody {
    Select(Box<Select>),
    Values(Vec<Vec<Expr>>),
    SetOp {
        op: SetOp,
        all: bool,
        left: Box<Query>,
        right: Box<Query>,
    },
    Nested(Box<Query>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetOp {
    Union,
    Intersect,
    Except,
}

#[derive(Debug, Clone)]
pub struct Select {
    pub distinct: bool,
    /// `DISTINCT ON (expr, ...)`；按这些表达式去重，保留 `ORDER BY` 后的第一行。
    pub distinct_on: Option<Vec<Expr>>,
    pub items: Vec<SelectItem>,
    pub from: Option<FromItem>,
    pub filter: Option<Expr>,
    pub group_by: Vec<Expr>,
    pub having: Option<Expr>,
}

#[derive(Debug, Clone)]
pub enum FromItem {
    Table {
        name: String,
        alias: Option<String>,
        /// `AS x(a, b)`：按位置重命名结果列。
        columns: Option<Vec<String>>,
    },
    Derived {
        query: Box<Query>,
        alias: String,
        columns: Option<Vec<String>>,
        /// `LATERAL (SELECT ...)`：可以引用左侧 FROM 项的列。
        lateral: bool,
    },
    Function {
        name: String,
        args: Vec<Expr>,
        alias: String,
        columns: Option<Vec<String>>,
        /// `LATERAL fn(...)`：参数可以引用左侧 FROM 项的列。
        lateral: bool,
    },
    Join {
        left: Box<FromItem>,
        right: Box<FromItem>,
        kind: JoinKind,
        on: Option<Expr>,
        using: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinKind {
    Inner,
    Left,
    Right,
    Full,
    Cross,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Isolation {
    ReadCommitted,
    RepeatableRead,
    Serializable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockMode {
    Update,
    Share,
}

/// `PARTITION OF ... FOR VALUES ...`
#[derive(Debug, Clone)]
pub struct PartitionBounds {
    pub kind: PartitionKind,
    pub from: Option<String>,
    pub to: Option<String>,
    pub values: Vec<String>,
    /// `FOR VALUES WITH (MODULUS m, REMAINDER r)`。
    pub modulus: Option<i64>,
    pub remainder: Option<i64>,
    /// `PARTITION OF ... DEFAULT`。
    pub is_default: bool,
}

#[derive(Debug, Clone)]
pub enum AlterTableAction {
    RenameTable(String),
    RenameColumn {
        old: String,
        new: String,
    },
    AddColumn {
        def: ColumnDef,
        if_not_exists: bool,
    },
    DropColumn {
        name: String,
        cascade: bool,
        if_exists: bool,
    },
    RenameConstraint {
        old: String,
        new: String,
    },
    SetDefault {
        column: String,
        default: Option<String>,
    },
    SetNotNull {
        column: String,
        not_null: bool,
    },
    AddUnique {
        name: Option<String>,
        columns: Vec<String>,
    },
    AddCheck {
        name: Option<String>,
        expression: String,
        not_valid: bool,
    },
    AlterColumnType {
        column: String,
        target: CastType,
        using: Option<String>,
    },
    /// `ALTER TABLE ... SET/RESET (...)`、`SET TABLESPACE`、`CLUSTER ON`：接受为空操作。
    Noop(String),
    AddForeignKey {
        def: ForeignDef,
        not_valid: bool,
    },
    AddPrimaryKey {
        name: Option<String>,
        columns: Vec<String>,
    },
    SetSchema(String),
    AttachPartition {
        child: String,
        bounds: PartitionBounds,
    },
    DetachPartition {
        child: String,
    },
    DropConstraint {
        name: String,
        if_exists: bool,
        cascade: bool,
    },
    /// `ALTER TABLE ... DROP PRIMARY KEY`（约束名由执行期按表推断）。
    DropPrimaryKey {
        cascade: bool,
    },
    ValidateConstraint(String),
    OwnerTo(String),
    RowSecurity {
        enable: bool,
    },
    ForceRowSecurity {
        force: bool,
    },
}

/// `REFERENCES table [(columns)] [ON DELETE ...] [ON UPDATE ...]`
#[derive(Debug, Clone)]
pub struct ReferenceClause {
    pub table: String,
    pub columns: Vec<String>,
    pub on_delete: ReferentialAction,
    pub on_update: ReferentialAction,
}

#[derive(Debug, Clone)]
pub struct ForeignDef {
    pub name: Option<String>,
    pub columns: Vec<String>,
    pub reference: ReferenceClause,
}

/// `GENERATED { ALWAYS | BY DEFAULT } AS IDENTITY [( ... )]`
#[derive(Debug, Clone)]
pub struct IdentityClause {
    pub always: bool,
    pub start: Option<i64>,
    pub increment: Option<i64>,
}

/// `INSERT ... OVERRIDING { SYSTEM | USER } VALUE`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overriding {
    System,
    User,
}

#[derive(Debug, Clone)]
pub struct ColumnDef {
    pub name: String,
    pub ty: ColumnType,
    pub not_null: bool,
    pub unique: bool,
    pub primary: bool,
    pub default: Option<String>,
    pub references: Option<ReferenceClause>,
    /// 命名类型（ENUM / DOMAIN）；由执行阶段解析成基类型。
    pub type_name: Option<String>,
    /// `GENERATED ALWAYS AS (expr) STORED`
    pub generated: Option<String>,
    /// PostgreSQL 声明类型名（`int4` / `varchar` / `bpchar` ...），仅用于元数据。
    pub declared_type: String,
    /// PostgreSQL `atttypmod`；无修饰符时为 `-1`。
    pub type_modifier: i32,
    /// `SERIAL` / `BIGSERIAL` / `SMALLSERIAL`：建表时创建序列并设为默认值。
    pub serial: bool,
    /// `GENERATED ... AS IDENTITY`。
    pub identity: Option<IdentityClause>,
}

#[derive(Debug, Clone)]
pub struct UniqueDef {
    pub name: Option<String>,
    pub columns: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct CheckDef {
    pub name: Option<String>,
    pub expression: String,
}

#[derive(Debug, Clone)]
pub struct IndexColumnDef {
    pub name: String,
    pub desc: bool,
}

#[derive(Debug, Clone)]
pub enum SelectItem {
    Star,
    /// `t.*`：按来源列限定符展开。
    QualifiedStar(String),
    Expr(Expr, Option<String>),
}

/// 窗口帧的单位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameUnits {
    /// 物理行偏移。
    Rows,
    /// 按 `ORDER BY` 键值的偏移。
    Range,
    /// 按 peer 组的偏移。
    Groups,
}

/// 窗口帧的一个端点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameBound {
    UnboundedPreceding,
    Preceding(i64),
    CurrentRow,
    Following(i64),
    UnboundedFollowing,
}

/// 显式窗口帧（`ROWS BETWEEN ... AND ...`）。
#[derive(Debug, Clone, Copy)]
pub struct WindowFrame {
    pub units: FrameUnits,
    pub start: FrameBound,
    pub end: FrameBound,
}

/// `COPY` 语句。
#[derive(Debug, Clone)]
pub struct CopyStatement {
    pub table: String,
    pub columns: Vec<String>,
    /// `TO`（导出）为 true，`FROM`（导入）为 false。
    pub to: bool,
    /// 文件路径；`STDIN`/`STDOUT` 为 `None`（协议层处理）。
    pub path: Option<String>,
    pub options: crate::copy::CopyOptions,
}

/// `ALTER DOMAIN` 的动作。
#[derive(Debug, Clone)]
pub enum AlterDomainAction {
    SetNotNull,
    DropNotNull,
    SetDefault(String),
    DropDefault,
    AddConstraint {
        name: Option<String>,
        expression: String,
        not_valid: bool,
    },
    DropConstraint {
        name: String,
        if_exists: bool,
    },
    ValidateConstraint(String),
    RenameTo(String),
    OwnerTo(String),
}

#[derive(Debug, Clone)]
pub struct WindowSpec {
    pub name: String,
    pub args: Vec<Expr>,
    /// `count(*) OVER (...)`。
    pub star: bool,
    pub partition_by: Vec<Expr>,
    pub order_by: Vec<OrderBy>,
    /// 显式帧；`None` 表示默认帧（`RANGE UNBOUNDED PRECEDING .. CURRENT ROW`）。
    pub frame: Option<WindowFrame>,
}

#[derive(Debug, Clone)]
pub struct OrderBy {
    pub expr: Expr,
    pub desc: bool,
    /// `NULLS FIRST/LAST`；`None` 表示按 PostgreSQL 默认：
    /// `ASC` → `NULLS LAST`，`DESC` → `NULLS FIRST`。
    pub nulls_first: Option<bool>,
}

/// 显式类型转换的目标：规范类型 + PostgreSQL 声明名/typmod。
#[derive(Debug, Clone)]
pub struct CastType {
    pub ty: ColumnType,
    pub declared: String,
    pub modifier: i32,
    /// 是否带 `[]` 数组后缀；数组值在运行期以文本数组表示。
    pub array: bool,
}

#[derive(Debug, Clone)]
pub enum Expr {
    /// 带源码字节偏移的表达式，用于在求值错误上附加 `LINE/caret` 位置。
    At(Box<Expr>, usize),
    Literal(Value),
    Column(String),
    Param(usize),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    IsNull(Box<Expr>, bool),
    /// `IS [NOT] TRUE|FALSE`；`None` 表示 `IS [NOT] UNKNOWN`（等价 IS NULL）。
    IsTruth(Box<Expr>, Option<bool>, bool),
    Cast(Box<Expr>, CastType),
    Variadic(Box<Expr>),
    Func {
        name: String,
        args: Vec<Expr>,
        star: bool,
        /// 聚合函数内部的 `ORDER BY`（如 `array_agg(x ORDER BY y)`）。
        order_by: Vec<OrderBy>,
    },
    /// 窗口函数：`name(args) OVER (PARTITION BY ... ORDER BY ...)`。
    /// 在投影前对整行集求值；不支持 frame 子句与「窗口套聚合」。
    Window(Box<WindowSpec>),
    Subquery(Box<Query>),
    Exists(Box<Query>),
    InSubquery {
        expr: Box<Expr>,
        query: Box<Query>,
        negated: bool,
    },
    InList {
        expr: Box<Expr>,
        list: Vec<Expr>,
        negated: bool,
    },
    Case {
        operand: Option<Box<Expr>>,
        branches: Vec<(Expr, Expr)>,
        else_expr: Option<Box<Expr>>,
    },
    /// 数组下标：`base[index]`（1-based；仅对数组静态类型生效）。
    Index(Box<Expr>, Box<Expr>),
    Default,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Not,
    Neg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Match,
    NotMatch,
    Arrow,
    DoubleArrow,
    Contains,
    Exists,
    Like,
    NotLike,
    ILike,
    NotILike,
    Concat,
}

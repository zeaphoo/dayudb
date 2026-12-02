//! Catalog：表、列、约束与索引元数据。元数据以 revisioned 记录存于 `!cat/` 前缀下，
//! 与用户数据走同一个事务，保证 DDL 与 DML 原子一致。

use dayudb_encoding::{decode_revisioned_version, encode_revisioned, Error as EncodingError};
use dayudb_storage::{
    Error as StorageError, ReadTransaction, Result as StorageResult, WriteTransaction,
};

pub const NAMESPACE: &str = "main";
pub const DATABASE: &str = "main";
const TABLE_TYPE: u8 = 1;
const INDEX_TYPE: u8 = 3;
const VIEW_TYPE: u8 = 4;
const SEQUENCE_TYPE: u8 = 5;
const STATS_TYPE: u8 = 6;
const ROLE_TYPE: u8 = 7;
const GRANT_TYPE: u8 = 8;
const FUNCTION_TYPE: u8 = 9;
const ENUM_TYPE: u8 = 14;
const DOMAIN_TYPE: u8 = 15;
const PARTITION_KEY_TYPE: u8 = 16;
const PARTITION_CHILD_TYPE: u8 = 17;
const TRIGGER_TYPE: u8 = 10;
const MATERIALIZED_TYPE: u8 = 11;
const CHANGE_TYPE: u8 = 12;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("table already exists: {0}")]
    TableExists(String),
    #[error("table not found: {0}")]
    TableNotFound(String),
    #[error("index already exists: {0}")]
    IndexExists(String),
    #[error("index not found: {0}")]
    IndexNotFound(String),
    #[error("view already exists: {0}")]
    ViewExists(String),
    #[error("view not found: {0}")]
    ViewNotFound(String),
    #[error("sequence already exists: {0}")]
    SequenceExists(String),
    #[error("sequence not found: {0}")]
    SequenceNotFound(String),
    #[error("role already exists: {0}")]
    RoleExists(String),
    #[error("role not found: {0}")]
    RoleNotFound(String),
    #[error("function already exists: {0}")]
    FunctionExists(String),
    #[error("type already exists: {0}")]
    TypeExists(String),
    #[error("trigger already exists: {0}")]
    TriggerExists(String),
    #[error("materialized view already exists: {0}")]
    MaterializedViewExists(String),
    #[error("corrupted catalog entry: {0}")]
    Corrupted(String),
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error(transparent)]
    Encoding(#[from] EncodingError),
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnType {
    BigInt,
    Double,
    Numeric {
        precision: u8,
        scale: u8,
    },
    Text,
    Boolean,
    Date,
    Time,
    Timestamp,
    TimestampTz,
    Interval,
    Bytea,
    Jsonb,
    Uuid,
    /// 运行期数组（`array_agg`）；不参与存储编码。
    Array(ArrayKind),
}

/// 数组的元素类别：决定 OID、元素规范类型与二进制线格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrayKind {
    Text,
    /// `int8`（`BIGINT[]`）。
    BigInt,
    /// `int4`（`INT[]` / `INTEGER[]`）：存储仍是 `BigInt`，线格式是 int32。
    Int,
    Boolean,
    /// `float8`（`DOUBLE PRECISION[]`）。
    Double,
}

impl ArrayKind {
    /// 元素的规范存储类型。
    #[must_use]
    pub fn element_type(self) -> ColumnType {
        match self {
            ArrayKind::Text => ColumnType::Text,
            ArrayKind::BigInt | ArrayKind::Int => ColumnType::BigInt,
            ArrayKind::Boolean => ColumnType::Boolean,
            ArrayKind::Double => ColumnType::Double,
        }
    }

    /// 元素在 PG 里的 OID（`array_send` 头里的 `elemtype`）。
    #[must_use]
    pub fn element_oid(self) -> u32 {
        match self {
            ArrayKind::Text => 25,
            ArrayKind::BigInt => 20,
            ArrayKind::Int => 23,
            ArrayKind::Boolean => 16,
            ArrayKind::Double => 701,
        }
    }
}

impl ColumnType {
    #[must_use]
    pub fn name(self) -> String {
        match self {
            ColumnType::BigInt => "BIGINT".into(),
            ColumnType::Double => "DOUBLE PRECISION".into(),
            ColumnType::Numeric { precision, scale } => format!("NUMERIC({precision},{scale})"),
            ColumnType::Text => "TEXT".into(),
            ColumnType::Boolean => "BOOLEAN".into(),
            ColumnType::Date => "DATE".into(),
            ColumnType::Time => "TIME".into(),
            ColumnType::Timestamp => "TIMESTAMP".into(),
            ColumnType::TimestampTz => "TIMESTAMPTZ".into(),
            ColumnType::Interval => "INTERVAL".into(),
            ColumnType::Bytea => "BYTEA".into(),
            ColumnType::Jsonb => "JSONB".into(),
            ColumnType::Uuid => "UUID".into(),
            ColumnType::Array(kind) => match kind {
                ArrayKind::Text => "TEXT[]".into(),
                ArrayKind::BigInt => "BIGINT[]".into(),
                ArrayKind::Int => "INTEGER[]".into(),
                ArrayKind::Boolean => "BOOLEAN[]".into(),
                ArrayKind::Double => "DOUBLE PRECISION[]".into(),
            },
        }
    }

    fn tag(self) -> u8 {
        match self {
            ColumnType::BigInt => 1,
            ColumnType::Double => 2,
            ColumnType::Text => 3,
            ColumnType::Boolean => 4,
            ColumnType::Numeric { .. } => 5,
            ColumnType::Date => 6,
            ColumnType::Time => 7,
            ColumnType::Timestamp => 8,
            ColumnType::TimestampTz => 9,
            ColumnType::Interval => 10,
            ColumnType::Bytea => 11,
            ColumnType::Jsonb => 12,
            ColumnType::Uuid => 13,
            // 数组列标签 20..=24；14 曾是占位，从未写入过存储。
            ColumnType::Array(ArrayKind::Text) => 20,
            ColumnType::Array(ArrayKind::BigInt) => 21,
            ColumnType::Array(ArrayKind::Int) => 22,
            ColumnType::Array(ArrayKind::Boolean) => 23,
            ColumnType::Array(ArrayKind::Double) => 24,
        }
    }

    fn from_tag(tag: u8) -> Result<Self> {
        match tag {
            1 => Ok(ColumnType::BigInt),
            2 => Ok(ColumnType::Double),
            3 => Ok(ColumnType::Text),
            4 => Ok(ColumnType::Boolean),
            5 => Ok(ColumnType::Numeric {
                precision: 38,
                scale: 9,
            }),
            6 => Ok(ColumnType::Date),
            7 => Ok(ColumnType::Time),
            8 => Ok(ColumnType::Timestamp),
            9 => Ok(ColumnType::TimestampTz),
            10 => Ok(ColumnType::Interval),
            11 => Ok(ColumnType::Bytea),
            12 => Ok(ColumnType::Jsonb),
            13 => Ok(ColumnType::Uuid),
            20 => Ok(ColumnType::Array(ArrayKind::Text)),
            21 => Ok(ColumnType::Array(ArrayKind::BigInt)),
            22 => Ok(ColumnType::Array(ArrayKind::Int)),
            23 => Ok(ColumnType::Array(ArrayKind::Boolean)),
            24 => Ok(ColumnType::Array(ArrayKind::Double)),
            other => Err(Error::Corrupted(format!("unknown column type {other}"))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedSequence {
    /// 序列名（`<table>_<column>_seq`）。
    pub name: String,
    /// `GENERATED ... AS IDENTITY` 为 true，`SERIAL` 为 false。
    pub identity: bool,
    /// identity 是否为 `GENERATED ALWAYS`。
    pub always: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    pub ty: ColumnType,
    pub not_null: bool,
    pub default: Option<String>,
    /// `GENERATED ALWAYS AS (expr) STORED`；有值时不允许显式写入。
    pub generated: Option<String>,
    /// 命名类型引用：`e:<enum>` 或 `d:<domain>`，用于校验与元数据展示。
    pub type_ref: Option<String>,
    /// PostgreSQL 声明类型名（小写）：`int4`、`varchar`、`bpchar`、`numeric` 等。
    /// 存储仍用规范类型，只用于元数据展示。
    pub declared_type: String,
    /// PostgreSQL `atttypmod`；无修饰符时为 `-1`。
    pub type_modifier: i32,
    /// `SERIAL` / `GENERATED ... AS IDENTITY` 拥有的序列。
    pub sequence: Option<OwnedSequence>,
}

impl Column {
    /// 便于构造普通列；声明类型取规范类型的默认名字。
    #[must_use]
    pub fn plain(name: &str, ty: ColumnType, not_null: bool, default: Option<String>) -> Self {
        Self {
            name: name.to_string(),
            ty,
            not_null,
            default,
            generated: None,
            type_ref: None,
            declared_type: ty.default_declared_name().to_string(),
            type_modifier: ty.default_type_modifier(),
            sequence: None,
        }
    }

    /// 声明类型名；空串时回退到规范类型名（兼容旧数据）。
    #[must_use]
    pub fn declared_name(&self) -> &str {
        if self.declared_type.is_empty() {
            self.ty.default_declared_name()
        } else {
            &self.declared_type
        }
    }
}

impl ColumnType {
    /// 规范类型对应的默认 PG 类型名（用于无声明信息的旧数据）。
    #[must_use]
    pub fn default_declared_name(self) -> &'static str {
        match self {
            ColumnType::BigInt => "int8",
            ColumnType::Double => "float8",
            ColumnType::Numeric { .. } => "numeric",
            ColumnType::Text => "text",
            ColumnType::Boolean => "bool",
            ColumnType::Date => "date",
            ColumnType::Time => "time",
            ColumnType::Timestamp => "timestamp",
            ColumnType::TimestampTz => "timestamptz",
            ColumnType::Interval => "interval",
            ColumnType::Bytea => "bytea",
            ColumnType::Jsonb => "jsonb",
            ColumnType::Uuid => "uuid",
            ColumnType::Array(kind) => match kind {
                ArrayKind::Text => "text[]",
                ArrayKind::BigInt => "int8[]",
                ArrayKind::Int => "int4[]",
                ArrayKind::Boolean => "bool[]",
                ArrayKind::Double => "float8[]",
            },
        }
    }

    /// 规范类型的默认 `atttypmod`。
    #[must_use]
    pub fn default_type_modifier(self) -> i32 {
        match self {
            ColumnType::Numeric { precision, scale } => {
                ((i32::from(precision) << 16) | i32::from(scale)) + 4
            }
            _ => -1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedView {
    pub name: String,
    /// 定义用的 SELECT 语句文本。
    pub sql: String,
    /// 列名与类型，来自定义查询的输出。
    pub columns: Vec<Column>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UniqueConstraint {
    pub name: String,
    pub columns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckConstraint {
    pub name: String,
    /// CHECK 条件的 SQL 文本，由 SQL 层解析后求值。
    pub expression: String,
    /// `NOT VALID` 添加时为 false；新写入仍会检查，`VALIDATE CONSTRAINT` 后为 true。
    pub validated: bool,
}

/// 外键的引用动作；与 PostgreSQL 的 `confdeltype`/`confupdtype` 单字符标签一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferentialAction {
    NoAction,
    Restrict,
    Cascade,
    SetNull,
    SetDefault,
}

impl ReferentialAction {
    #[must_use]
    pub fn tag(self) -> char {
        match self {
            ReferentialAction::NoAction => 'a',
            ReferentialAction::Restrict => 'r',
            ReferentialAction::Cascade => 'c',
            ReferentialAction::SetNull => 'n',
            ReferentialAction::SetDefault => 'd',
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            ReferentialAction::NoAction => "NO ACTION",
            ReferentialAction::Restrict => "RESTRICT",
            ReferentialAction::Cascade => "CASCADE",
            ReferentialAction::SetNull => "SET NULL",
            ReferentialAction::SetDefault => "SET DEFAULT",
        }
    }

    fn from_tag(tag: char) -> Result<Self> {
        Ok(match tag {
            'a' => ReferentialAction::NoAction,
            'r' => ReferentialAction::Restrict,
            'c' => ReferentialAction::Cascade,
            'n' => ReferentialAction::SetNull,
            'd' => ReferentialAction::SetDefault,
            other => {
                return Err(Error::Corrupted(format!(
                    "unknown referential action {other}"
                )))
            }
        })
    }

    /// 违反引用关系时的 SQLSTATE。
    #[must_use]
    pub fn is_blocking(self) -> bool {
        matches!(
            self,
            ReferentialAction::NoAction | ReferentialAction::Restrict
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignKey {
    pub name: String,
    /// 子表（本表）列，顺序与 `referenced_columns` 一一对应。
    pub columns: Vec<String>,
    pub referenced_table: String,
    /// 父表列；`CREATE TABLE` 中省略时由建表逻辑展开为父表主键。
    pub referenced_columns: Vec<String>,
    pub on_delete: ReferentialAction,
    pub on_update: ReferentialAction,
    /// `NOT VALID` 添加时为 false；新写入仍会检查，`VALIDATE CONSTRAINT` 后为 true。
    pub validated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    pub columns: Vec<Column>,
    pub primary_key: Vec<String>,
    pub unique_constraints: Vec<UniqueConstraint>,
    pub checks: Vec<CheckConstraint>,
    pub foreign_keys: Vec<ForeignKey>,
    /// 对象属主；属主隐含该表的全部权限。
    pub owner: String,
    pub row_security: bool,
    pub force_row_security: bool,
    pub policies: Vec<Policy>,
}

impl Table {
    #[must_use]
    pub fn column(&self, name: &str) -> Option<(usize, &Column)> {
        self.columns
            .iter()
            .enumerate()
            .find(|(_, column)| column.name == name)
    }

    #[must_use]
    pub fn primary_key_indices(&self) -> Vec<usize> {
        self.primary_key
            .iter()
            .filter_map(|name| self.column(name).map(|(index, _)| index))
            .collect()
    }

    /// 列组是否构成主键或某个唯一约束（外键引用列必须满足）。
    #[must_use]
    pub fn is_unique_column_set(&self, columns: &[String]) -> bool {
        let same = |candidate: &[String]| {
            candidate.len() == columns.len()
                && columns
                    .iter()
                    .all(|column| candidate.iter().any(|item| item == column))
        };
        same(&self.primary_key)
            || self
                .unique_constraints
                .iter()
                .any(|constraint| same(&constraint.columns))
    }

    /// 主键约束的默认名称，与 PostgreSQL 一致（`{table}_pkey`）。
    #[must_use]
    pub fn primary_key_constraint_name(&self) -> String {
        format!("{}_pkey", self.name)
    }

    #[must_use]
    pub fn unique_column_groups(&self) -> Vec<(String, Vec<usize>)> {
        self.unique_constraints
            .iter()
            .filter_map(|constraint| {
                let indices: Option<Vec<usize>> = constraint
                    .columns
                    .iter()
                    .map(|name| self.column(name).map(|(index, _)| index))
                    .collect();
                indices.map(|indices| (constraint.name.clone(), indices))
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyCommand {
    All,
    Select,
    Insert,
    Update,
    Delete,
}

impl PolicyCommand {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            PolicyCommand::All => "ALL",
            PolicyCommand::Select => "SELECT",
            PolicyCommand::Insert => "INSERT",
            PolicyCommand::Update => "UPDATE",
            PolicyCommand::Delete => "DELETE",
        }
    }

    /// PostgreSQL `pg_policy.polcmd` 的单字符表示。
    #[must_use]
    pub fn tag(self) -> char {
        match self {
            PolicyCommand::All => '*',
            PolicyCommand::Select => 'r',
            PolicyCommand::Insert => 'a',
            PolicyCommand::Update => 'w',
            PolicyCommand::Delete => 'd',
        }
    }

    fn from_tag(tag: char) -> Result<Self> {
        Ok(match tag {
            '*' => PolicyCommand::All,
            'r' => PolicyCommand::Select,
            'a' => PolicyCommand::Insert,
            'w' => PolicyCommand::Update,
            'd' => PolicyCommand::Delete,
            other => return Err(Error::Corrupted(format!("unknown policy command {other}"))),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub name: String,
    pub command: PolicyCommand,
    pub permissive: bool,
    /// 空表示 PUBLIC（对所有角色生效）。
    pub roles: Vec<String>,
    pub using: Option<String>,
    pub check: Option<String>,
}

/// 默认引导超级用户：隐式存在、不可删除。
pub const BOOTSTRAP_USER: &str = "dayudb";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Role {
    pub name: String,
    pub superuser: bool,
    pub login: bool,
    pub createrole: bool,
    pub createdb: bool,
    /// SCRAM-SHA-256 校验子；`None` 表示没有设置口令。
    pub password: Option<ScramVerifier>,
}

/// 存储的 SCRAM-SHA-256 校验子（可直接用于验证客户端 proof，不需要明文口令）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScramVerifier {
    pub iterations: u32,
    pub salt: Vec<u8>,
    pub stored_key: Vec<u8>,
    pub server_key: Vec<u8>,
}

impl ScramVerifier {
    /// `pg_authid.rolpassword` 的字符串形式：`SCRAM-SHA-256$<iter>:<salt>$<stored>:<server>`。
    #[must_use]
    pub fn to_pg_string(&self) -> String {
        use base64::Engine;
        let engine = base64::engine::general_purpose::STANDARD;
        format!(
            "SCRAM-SHA-256${}:{}${}:{}",
            self.iterations,
            engine.encode(&self.salt),
            engine.encode(&self.stored_key),
            engine.encode(&self.server_key)
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schema {
    pub name: String,
    pub owner: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Privilege {
    Select,
    Insert,
    Update,
    Delete,
    Truncate,
    References,
    Trigger,
    /// schema 级：`CREATE`
    Create,
    /// schema 级：`USAGE`
    Usage,
}

impl Privilege {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Privilege::Select => "SELECT",
            Privilege::Insert => "INSERT",
            Privilege::Update => "UPDATE",
            Privilege::Delete => "DELETE",
            Privilege::Truncate => "TRUNCATE",
            Privilege::References => "REFERENCES",
            Privilege::Trigger => "TRIGGER",
            Privilege::Create => "CREATE",
            Privilege::Usage => "USAGE",
        }
    }

    /// schema 级权限全集（`GRANT ALL ON SCHEMA`）。
    #[must_use]
    pub fn schema_all() -> &'static [Privilege] {
        &[Privilege::Usage, Privilege::Create]
    }

    #[must_use]
    pub fn all() -> &'static [Privilege] {
        &[
            Privilege::Select,
            Privilege::Insert,
            Privilege::Update,
            Privilege::Delete,
            Privilege::Truncate,
            Privilege::References,
            Privilege::Trigger,
        ]
    }

    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_uppercase().as_str() {
            "SELECT" => Privilege::Select,
            "INSERT" => Privilege::Insert,
            "UPDATE" => Privilege::Update,
            "DELETE" => Privilege::Delete,
            "TRUNCATE" => Privilege::Truncate,
            "REFERENCES" => Privilege::References,
            "TRIGGER" => Privilege::Trigger,
            "CREATE" => Privilege::Create,
            "USAGE" => Privilege::Usage,
            _ => return None,
        })
    }

    fn tag(self) -> u8 {
        match self {
            Privilege::Select => 1,
            Privilege::Insert => 2,
            Privilege::Update => 3,
            Privilege::Delete => 4,
            Privilege::Truncate => 5,
            Privilege::References => 6,
            Privilege::Trigger => 7,
            Privilege::Create => 8,
            Privilege::Usage => 9,
        }
    }

    fn from_tag(tag: u8) -> Result<Self> {
        Ok(match tag {
            1 => Privilege::Select,
            2 => Privilege::Insert,
            3 => Privilege::Update,
            4 => Privilege::Delete,
            5 => Privilege::Truncate,
            6 => Privilege::References,
            7 => Privilege::Trigger,
            8 => Privilege::Create,
            9 => Privilege::Usage,
            other => return Err(Error::Corrupted(format!("unknown privilege {other}"))),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub table: String,
    pub grantee: String,
    pub privileges: Vec<Privilege>,
    pub grant_option: bool,
}

impl Grant {
    #[must_use]
    pub fn grants(&self, privilege: Privilege) -> bool {
        self.privileges.contains(&privilege)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartitionKind {
    Range,
    List,
    /// 哈希分区：`FOR VALUES WITH (MODULUS m, REMAINDER r)`。
    Hash,
}

impl PartitionKind {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            PartitionKind::Range => "RANGE",
            PartitionKind::List => "LIST",
            PartitionKind::Hash => "HASH",
        }
    }

    fn tag(self) -> u8 {
        match self {
            PartitionKind::Range => 0,
            PartitionKind::List => 1,
            PartitionKind::Hash => 2,
        }
    }

    fn from_tag(tag: u8) -> Result<Self> {
        Ok(match tag {
            0 => PartitionKind::Range,
            1 => PartitionKind::List,
            2 => PartitionKind::Hash,
            other => return Err(Error::Corrupted(format!("unknown partition kind {other}"))),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartitionKey {
    pub table: String,
    pub column: String,
    pub kind: PartitionKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartitionChild {
    pub child: String,
    pub parent: String,
    pub kind: PartitionKind,
    /// RANGE：下界（含）；LIST：`values` 非空。
    pub from: Option<String>,
    /// RANGE：上界（不含）。
    pub to: Option<String>,
    /// LIST 的取值（SQL 字面量文本）。
    pub values: Vec<String>,
    /// HASH 的 `MODULUS`。
    pub modulus: Option<i64>,
    /// HASH 的 `REMAINDER`。
    pub remainder: Option<i64>,
    /// `DEFAULT` 分区：兜住没有其它子表匹配的行。
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumType {
    pub name: String,
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainType {
    pub name: String,
    pub base: ColumnType,
    pub not_null: bool,
    pub default: Option<String>,
    pub checks: Vec<String>,
}

/// 用户定义函数（SQL 或 PL/pgSQL 子集）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    pub name: String,
    /// 参数名与类型，按位置绑定到 `$1..$n`。
    pub args: Vec<(String, ColumnType)>,
    /// 返回类型；`RETURNS trigger` 时为 `None`。
    pub returns: Option<ColumnType>,
    pub returns_trigger: bool,
    /// `sql` 或 `plpgsql`。
    pub language: String,
    pub body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerTiming {
    Before,
    After,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerEvent {
    Insert,
    Update,
    Delete,
}

impl TriggerEvent {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            TriggerEvent::Insert => "INSERT",
            TriggerEvent::Update => "UPDATE",
            TriggerEvent::Delete => "DELETE",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trigger {
    pub name: String,
    pub table: String,
    pub timing: TriggerTiming,
    pub events: Vec<TriggerEvent>,
    pub when: Option<String>,
    pub function: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexColumn {
    pub name: String,
    pub desc: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    pub name: String,
    pub table: String,
    pub columns: Vec<IndexColumn>,
    pub unique: bool,
    /// 部分索引的谓词文本（`CREATE INDEX ... WHERE ...`）。
    pub predicate: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub name: String,
    pub columns: Vec<String>,
    pub sql: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sequence {
    pub name: String,
    pub start: i64,
    pub increment: i64,
    pub min: i64,
    pub max: i64,
    pub cycle: bool,
    pub current: i64,
    pub called: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ColumnStats {
    pub null_frac: f64,
    pub distinct: f64,
    pub min: Option<Vec<u8>>,
    pub max: Option<Vec<u8>>,
    pub avg_width: f64,
    /// 最常见值（编码后的 cell）与其频率；按频率降序。
    pub mcv: Vec<(Vec<u8>, f64)>,
    /// 等深直方图边界（编码后的 cell，升序）。
    pub histogram: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableStats {
    pub row_count: f64,
    pub total_bytes: f64,
    pub columns: Vec<ColumnStats>,
}

fn meta_prefix(kind: &str) -> Vec<u8> {
    format!("/ns/{NAMESPACE}/db/{DATABASE}/!cat/{kind}/").into_bytes()
}

#[must_use]
pub fn table_key(name: &str) -> Vec<u8> {
    let mut key = meta_prefix("tb");
    key.extend_from_slice(name.as_bytes());
    key
}

#[must_use]
pub fn index_key(name: &str) -> Vec<u8> {
    let mut key = meta_prefix("ix");
    key.extend_from_slice(name.as_bytes());
    key
}

#[must_use]
pub fn view_key(name: &str) -> Vec<u8> {
    let mut key = meta_prefix("vw");
    key.extend_from_slice(name.as_bytes());
    key
}

/// 无主键表的 rowid 计数器：`!cat/rid/<table>` → 已分配的最大 rowid（i64 大端）。
#[must_use]
pub fn comment_key(object: &str) -> Vec<u8> {
    let mut key = meta_prefix("cmt");
    key.extend_from_slice(object.as_bytes());
    key
}

pub fn comment_prefix() -> Vec<u8> {
    meta_prefix("cmt")
}

/// 所有注释：对象键（`table:name`/`column:table.column`）与文本。
pub fn list_comments(tx: &dyn ReadTransaction) -> Result<Vec<(String, String)>> {
    let prefix = comment_prefix();
    let mut comments = Vec::new();
    for pair in tx.scan_prefix(&prefix)? {
        let (key, value) = pair?;
        let Some(object) = key.strip_prefix(prefix.as_slice()) else {
            continue;
        };
        let object = String::from_utf8(object.to_vec())
            .map_err(|_| Error::Corrupted("comment key is not UTF-8".into()))?;
        let text = String::from_utf8(value)
            .map_err(|_| Error::Corrupted("comment is not UTF-8".into()))?;
        comments.push((object, text));
    }
    Ok(comments)
}

pub fn put_comment(tx: &mut dyn WriteTransaction, object: &str, comment: &str) -> Result<()> {
    tx.set(&comment_key(object), comment.as_bytes())?;
    Ok(())
}

pub fn delete_comment(tx: &mut dyn WriteTransaction, object: &str) -> Result<()> {
    tx.delete(&comment_key(object))?;
    Ok(())
}

pub fn get_comment(tx: &dyn ReadTransaction, object: &str) -> Result<Option<String>> {
    let Some(bytes) = tx.get(&comment_key(object))? else {
        return Ok(None);
    };
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| Error::Corrupted("comment is not UTF-8".into()))
}

#[must_use]
pub fn rowid_key(table: &str) -> Vec<u8> {
    let mut key = meta_prefix("rid");
    key.extend_from_slice(table.as_bytes());
    key
}

pub fn get_rowid_counter(tx: &dyn ReadTransaction, table: &str) -> Result<Option<i64>> {
    let Some(bytes) = tx.get(&rowid_key(table))? else {
        return Ok(None);
    };
    let bytes: [u8; 8] = bytes
        .try_into()
        .map_err(|_| Error::Corrupted(format!("rowid counter for {table} is malformed")))?;
    Ok(Some(i64::from_be_bytes(bytes)))
}

pub fn put_rowid_counter(tx: &mut dyn WriteTransaction, table: &str, value: i64) -> Result<()> {
    tx.set(&rowid_key(table), &value.to_be_bytes())?;
    Ok(())
}

pub fn delete_rowid_counter(tx: &mut dyn WriteTransaction, table: &str) -> Result<()> {
    tx.delete(&rowid_key(table))?;
    Ok(())
}

pub fn sequence_key(name: &str) -> Vec<u8> {
    format!("/ns/{NAMESPACE}/db/{DATABASE}/!seq/{name}").into_bytes()
}

#[must_use]
pub fn role_key(name: &str) -> Vec<u8> {
    let mut key = meta_prefix("rl");
    key.extend_from_slice(name.as_bytes());
    key
}

#[must_use]
pub fn grant_prefix(table: &str) -> Vec<u8> {
    let mut key = meta_prefix("gr");
    key.extend_from_slice(table.as_bytes());
    key.push(b'/');
    key
}

#[must_use]
pub fn grant_key(table: &str, grantee: &str) -> Vec<u8> {
    let mut key = grant_prefix(table);
    key.extend_from_slice(grantee.as_bytes());
    key
}

#[must_use]
pub fn function_key(name: &str) -> Vec<u8> {
    let mut key = meta_prefix("fn");
    key.extend_from_slice(name.as_bytes());
    key
}

#[must_use]
pub fn trigger_prefix(table: &str) -> Vec<u8> {
    let mut key = meta_prefix("tg");
    key.extend_from_slice(table.as_bytes());
    key.push(b'/');
    key
}

#[must_use]
pub fn trigger_key(table: &str, name: &str) -> Vec<u8> {
    let mut key = trigger_prefix(table);
    key.extend_from_slice(name.as_bytes());
    key
}

#[must_use]
pub fn enum_key(name: &str) -> Vec<u8> {
    let mut key = meta_prefix("en");
    key.extend_from_slice(name.as_bytes());
    key
}

#[must_use]
pub fn domain_key(name: &str) -> Vec<u8> {
    let mut key = meta_prefix("dm");
    key.extend_from_slice(name.as_bytes());
    key
}

#[must_use]
pub fn materialized_key(name: &str) -> Vec<u8> {
    let mut key = meta_prefix("mv");
    key.extend_from_slice(name.as_bytes());
    key
}

#[must_use]
pub fn materialized_row_prefix(name: &str) -> Vec<u8> {
    format!("/ns/{NAMESPACE}/db/{DATABASE}/mv/{name}/r/").into_bytes()
}

pub const CHANGELOG_PREFIX: &str = "/ns/main/db/main/!chg/";
pub const CSN_KEY: &[u8] = b"/ns/main/db/main/!cat/meta/csn";
/// 审计事件前缀：`!audit/{ts_micros}/{seq}`。
pub const AUDIT_PREFIX: &str = "/ns/main/db/main/!audit/";
/// 审计哈希链的链头（最后一条事件的哈希）。
pub const AUDIT_HEAD_KEY: &[u8] = b"/ns/main/db/main/!cat/meta/audit_head";
/// 清理审计日志时的锚点（最后一个被删除事件的哈希）。
pub const AUDIT_ANCHOR_KEY: &[u8] = b"/ns/main/db/main/!cat/meta/audit_anchor";

/// 一条变更日志：`key` 上的写入（`value = None` 表示删除）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeEntry {
    pub csn: u64,
    pub sequence: u16,
    pub key: Vec<u8>,
    pub value: Option<Vec<u8>>,
}

#[must_use]
pub fn change_key(csn: u64, sequence: u16) -> Vec<u8> {
    let mut key = CHANGELOG_PREFIX.as_bytes().to_vec();
    key.extend_from_slice(&csn.to_be_bytes());
    key.extend_from_slice(&sequence.to_be_bytes());
    key
}

static NEXT_CSN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 分配一个单调递增的 CSN。首个调用从变更日志里恢复起点（进程内缓存）。
pub fn allocate_csn(tx: &dyn ReadTransaction) -> u64 {
    use std::sync::atomic::Ordering;
    let mut current = NEXT_CSN.load(Ordering::Relaxed);
    if current == 0 {
        current = max_csn(tx);
        NEXT_CSN.store(current, Ordering::Relaxed);
    }
    NEXT_CSN.fetch_add(1, Ordering::Relaxed) + 1
}

/// 进程内已分配的最大 CSN（不扫描变更日志，用于审计等旁路记录）。
#[must_use]
pub fn cached_csn() -> u64 {
    NEXT_CSN.load(std::sync::atomic::Ordering::Relaxed)
}

/// 已提交的最大 CSN（扫描变更日志的最后一条）。
#[must_use]
pub fn max_csn(tx: &dyn ReadTransaction) -> u64 {
    let mut max = 0u64;
    if let Ok(Some(bytes)) = tx.get(CSN_KEY) {
        if bytes.len() == 8 {
            max = u64::from_be_bytes(bytes[..8].try_into().expect("length checked"));
        }
    }
    if let Ok(items) = tx.scan_prefix(CHANGELOG_PREFIX.as_bytes()) {
        for item in items.flatten() {
            let key = item.0;
            if key.len() == CHANGELOG_PREFIX.len() + 10 {
                let mut raw = [0u8; 8];
                raw.copy_from_slice(&key[CHANGELOG_PREFIX.len()..CHANGELOG_PREFIX.len() + 8]);
                max = max.max(u64::from_be_bytes(raw));
            }
        }
    }
    max
}

/// 追加变更日志（CSN 由调用方先分配，保证与提交顺序一致）。
pub fn append_changes(
    tx: &mut dyn WriteTransaction,
    writes: &std::collections::BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    csn: u64,
) -> Result<u64> {
    let mut sequence = 0u16;
    for (key, value) in writes {
        if key.starts_with(CHANGELOG_PREFIX.as_bytes())
            || key.starts_with(AUDIT_PREFIX.as_bytes())
            || key.as_slice() == CSN_KEY
            || key.as_slice() == AUDIT_HEAD_KEY
            || key.as_slice() == AUDIT_ANCHOR_KEY
        {
            continue;
        }
        tx.set(&change_key(csn, sequence), &encode_change(key, value))?;
        sequence = sequence.saturating_add(1);
    }
    Ok(csn)
}

#[must_use]
pub fn read_csn(tx: &dyn ReadTransaction) -> u64 {
    max_csn(tx)
}

pub fn list_changes(
    tx: &dyn ReadTransaction,
    since_csn: u64,
    limit: usize,
) -> Result<Vec<ChangeEntry>> {
    let mut entries = Vec::new();
    for pair in tx.scan_prefix(CHANGELOG_PREFIX.as_bytes())? {
        let (key, value) = pair?;
        if key.len() != CHANGELOG_PREFIX.len() + 10 {
            continue;
        }
        let mut raw = [0u8; 8];
        raw.copy_from_slice(&key[CHANGELOG_PREFIX.len()..CHANGELOG_PREFIX.len() + 8]);
        let csn = u64::from_be_bytes(raw);
        if csn <= since_csn {
            continue;
        }
        let sequence = u16::from_be_bytes([
            key[CHANGELOG_PREFIX.len() + 8],
            key[CHANGELOG_PREFIX.len() + 9],
        ]);
        let (key_bytes, value_opt) = decode_change(&value)?;
        entries.push(ChangeEntry {
            csn,
            sequence,
            key: key_bytes,
            value: value_opt,
        });
        if entries.len() >= limit {
            break;
        }
    }
    Ok(entries)
}

/// 删除 CSN 小于 `before_csn` 的变更日志，返回删除条数（用于日志归档后的清理）。
pub fn prune_changes(tx: &mut dyn WriteTransaction, before_csn: u64) -> Result<u64> {
    // 先记录 CSN 水位：日志清空后重启时不能回退到 1，否则会复用 CSN。
    let watermark = max_csn(tx.as_read());
    tx.set(CSN_KEY, &watermark.to_be_bytes())?;
    let mut stale = Vec::new();
    for pair in tx.scan_prefix(CHANGELOG_PREFIX.as_bytes())? {
        let (key, _) = pair?;
        if key.len() != CHANGELOG_PREFIX.len() + 10 {
            continue;
        }
        let mut raw = [0u8; 8];
        raw.copy_from_slice(&key[CHANGELOG_PREFIX.len()..CHANGELOG_PREFIX.len() + 8]);
        if u64::from_be_bytes(raw) < before_csn {
            stale.push(key);
        }
    }
    let removed = stale.len() as u64;
    for key in stale {
        tx.delete(&key)?;
    }
    Ok(removed)
}

/// 写入一条变更日志（供 PITR 重放补齐 CDC 历史）。
pub fn write_change_entry(tx: &mut dyn WriteTransaction, entry: &ChangeEntry) -> Result<()> {
    tx.set(
        &change_key(entry.csn, entry.sequence),
        &encode_change(&entry.key, &entry.value),
    )?;
    Ok(())
}

fn encode_change(key: &[u8], value: &Option<Vec<u8>>) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&(key.len() as u32).to_be_bytes());
    payload.extend_from_slice(key);
    match value {
        Some(bytes) => {
            payload.push(1);
            payload.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
            payload.extend_from_slice(bytes);
        }
        None => payload.push(0),
    }
    encode_revisioned(CHANGE_TYPE, 1, &payload)
}

fn decode_change(bytes: &[u8]) -> Result<(Vec<u8>, Option<Vec<u8>>)> {
    let payload = decode_revisioned_version(bytes, CHANGE_TYPE, 1)
        .map_err(|error| Error::Corrupted(error.to_string()))?
        .1;
    let mut cursor = Cursor::new(payload);
    let key_len = cursor.u32()? as usize;
    let key = cursor.bytes(key_len)?.to_vec();
    let value = if cursor.u8()? == 0 {
        None
    } else {
        let len = cursor.u32()? as usize;
        Some(cursor.bytes(len)?.to_vec())
    };
    Ok((key, value))
}

#[must_use]
pub fn stats_key(table: &str) -> Vec<u8> {
    let mut key = meta_prefix("st");
    key.extend_from_slice(table.as_bytes());
    key
}

pub fn put_stats(tx: &mut dyn WriteTransaction, table: &str, stats: &TableStats) -> Result<()> {
    tx.set(&stats_key(table), &encode_stats(stats))?;
    Ok(())
}

pub fn get_stats(tx: &dyn ReadTransaction, table: &str) -> Result<Option<TableStats>> {
    let Some(bytes) = tx.get(&stats_key(table))? else {
        return Ok(None);
    };
    Ok(Some(decode_stats(&bytes)?))
}

/// 删除统计信息：结构变更后列顺序/表名不再匹配，保留会产生错误的估算。
pub fn delete_stats(tx: &mut dyn WriteTransaction, table: &str) -> Result<()> {
    tx.delete(&stats_key(table))?;
    Ok(())
}

fn encode_stats(stats: &TableStats) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&stats.row_count.to_bits().to_be_bytes());
    payload.extend_from_slice(&stats.total_bytes.to_bits().to_be_bytes());
    payload.extend_from_slice(&(stats.columns.len() as u16).to_be_bytes());
    for column in &stats.columns {
        payload.extend_from_slice(&column.null_frac.to_bits().to_be_bytes());
        payload.extend_from_slice(&column.distinct.to_bits().to_be_bytes());
        payload.extend_from_slice(&column.avg_width.to_bits().to_be_bytes());
        for bound in [&column.min, &column.max] {
            match bound {
                Some(bytes) => {
                    payload.push(1);
                    payload.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
                    payload.extend_from_slice(bytes);
                }
                None => payload.push(0),
            }
        }
        payload.extend_from_slice(&(column.mcv.len() as u16).to_be_bytes());
        for (cell, frequency) in &column.mcv {
            payload.extend_from_slice(&(cell.len() as u32).to_be_bytes());
            payload.extend_from_slice(cell);
            payload.extend_from_slice(&frequency.to_bits().to_be_bytes());
        }
        payload.extend_from_slice(&(column.histogram.len() as u16).to_be_bytes());
        for bound in &column.histogram {
            payload.extend_from_slice(&(bound.len() as u32).to_be_bytes());
            payload.extend_from_slice(bound);
        }
    }
    encode_revisioned(STATS_TYPE, 2, &payload)
}

fn decode_stats(bytes: &[u8]) -> Result<TableStats> {
    let (version, payload) = decode_revisioned_version(bytes, STATS_TYPE, 2)
        .map_err(|error| Error::Corrupted(error.to_string()))?;
    let mut cursor = Cursor::new(payload);
    let row_count = f64::from_bits(cursor.u64()?);
    let total_bytes = f64::from_bits(cursor.u64()?);
    let count = cursor.u16()? as usize;
    let mut columns = Vec::with_capacity(count);
    for _ in 0..count {
        let null_frac = f64::from_bits(cursor.u64()?);
        let distinct = f64::from_bits(cursor.u64()?);
        let avg_width = f64::from_bits(cursor.u64()?);
        let min = if cursor.u8()? != 0 {
            let len = cursor.u32()? as usize;
            Some(cursor.bytes(len)?.to_vec())
        } else {
            None
        };
        let max = if cursor.u8()? != 0 {
            let len = cursor.u32()? as usize;
            Some(cursor.bytes(len)?.to_vec())
        } else {
            None
        };
        let mut mcv = Vec::new();
        let mut histogram = Vec::new();
        if version >= 2 {
            let mcv_count = cursor.u16()? as usize;
            for _ in 0..mcv_count {
                let len = cursor.u32()? as usize;
                let cell = cursor.bytes(len)?.to_vec();
                let frequency = f64::from_bits(cursor.u64()?);
                mcv.push((cell, frequency));
            }
            let bound_count = cursor.u16()? as usize;
            for _ in 0..bound_count {
                let len = cursor.u32()? as usize;
                histogram.push(cursor.bytes(len)?.to_vec());
            }
        }
        columns.push(ColumnStats {
            null_frac,
            distinct,
            min,
            max,
            avg_width,
            mcv,
            histogram,
        });
    }
    Ok(TableStats {
        row_count,
        total_bytes,
        columns,
    })
}

#[must_use]
pub fn row_prefix(table: &str) -> Vec<u8> {
    format!("/ns/{NAMESPACE}/db/{DATABASE}/tb/{table}/id/").into_bytes()
}

#[must_use]
pub fn row_key(table: &str, encoded_pk: &[u8]) -> Vec<u8> {
    let mut key = row_prefix(table);
    key.extend_from_slice(encoded_pk);
    key
}

#[must_use]
pub fn index_data_prefix(index: &str) -> Vec<u8> {
    format!("/ns/{NAMESPACE}/db/{DATABASE}/ix/{index}/v/").into_bytes()
}

/// 索引条目：key = 前缀 + 编码列值 + 编码主键；value = 编码主键（便于回表）。
#[must_use]
pub fn index_entry_key(index: &str, encoded_values: &[u8], encoded_pk: &[u8]) -> Vec<u8> {
    let mut key = index_data_prefix(index);
    key.extend_from_slice(encoded_values);
    key.extend_from_slice(encoded_pk);
    key
}

/// 仅列值前缀，用于唯一性检查与等值查找。
#[must_use]
pub fn index_values_prefix(index: &str, encoded_values: &[u8]) -> Vec<u8> {
    let mut key = index_data_prefix(index);
    key.extend_from_slice(encoded_values);
    key
}

pub fn create_table(tx: &mut dyn WriteTransaction, table: &Table) -> Result<()> {
    if get_table(tx, &table.name)?.is_some() {
        return Err(Error::TableExists(table.name.clone()));
    }
    tx.set(&table_key(&table.name), &encode_table(table))?;
    Ok(())
}

/// 覆盖写入表定义（存在则替换），供 `ALTER TABLE` 使用。
pub fn put_table(tx: &mut dyn WriteTransaction, table: &Table) -> Result<()> {
    tx.set(&table_key(&table.name), &encode_table(table))?;
    Ok(())
}

pub fn drop_table(tx: &mut dyn WriteTransaction, name: &str) -> Result<bool> {
    if get_table(tx, name)?.is_none() {
        return Ok(false);
    }
    tx.delete(&table_key(name))?;
    Ok(true)
}

pub fn get_table(tx: &dyn ReadTransaction, name: &str) -> Result<Option<Table>> {
    let Some(bytes) = tx.get(&table_key(name))? else {
        return Ok(None);
    };
    Ok(Some(decode_table(&bytes)?))
}

pub fn list_tables(tx: &dyn ReadTransaction) -> Result<Vec<Table>> {
    let mut tables = Vec::new();
    for pair in tx.scan_prefix(&meta_prefix("tb"))? {
        let (_, value) = pair?;
        tables.push(decode_table(&value)?);
    }
    Ok(tables)
}

pub fn create_index(tx: &mut dyn WriteTransaction, index: &Index) -> Result<()> {
    if get_index(tx, &index.name)?.is_some() {
        return Err(Error::IndexExists(index.name.clone()));
    }
    tx.set(&index_key(&index.name), &encode_index(index))?;
    Ok(())
}

/// 覆盖写入索引定义（存在则替换）。
pub fn put_index(tx: &mut dyn WriteTransaction, index: &Index) -> Result<()> {
    tx.set(&index_key(&index.name), &encode_index(index))?;
    Ok(())
}

pub fn drop_index(tx: &mut dyn WriteTransaction, name: &str) -> Result<bool> {
    if get_index(tx, name)?.is_none() {
        return Ok(false);
    }
    tx.delete(&index_key(name))?;
    Ok(true)
}

pub fn get_index(tx: &dyn ReadTransaction, name: &str) -> Result<Option<Index>> {
    let Some(bytes) = tx.get(&index_key(name))? else {
        return Ok(None);
    };
    Ok(Some(decode_index(&bytes)?))
}

pub fn list_indexes(tx: &dyn ReadTransaction, table: Option<&str>) -> Result<Vec<Index>> {
    let mut indexes = Vec::new();
    for pair in tx.scan_prefix(&meta_prefix("ix"))? {
        let (_, value) = pair?;
        let index = decode_index(&value)?;
        if table.is_none_or(|name| name == index.table) {
            indexes.push(index);
        }
    }
    Ok(indexes)
}

// ---------------------------------------------------------------------------
// 元数据编码
// ---------------------------------------------------------------------------

fn encode_table(table: &Table) -> Vec<u8> {
    let mut payload = Vec::new();
    push_str(&mut payload, &table.name);
    payload.extend_from_slice(&(table.columns.len() as u16).to_be_bytes());
    for column in &table.columns {
        push_str(&mut payload, &column.name);
        payload.push(column.ty.tag());
        if let ColumnType::Numeric { precision, scale } = column.ty {
            payload.push(precision);
            payload.push(scale);
        }
        payload.push(u8::from(column.not_null));
    }
    payload.extend_from_slice(&(table.primary_key.len() as u16).to_be_bytes());
    for name in &table.primary_key {
        push_str(&mut payload, name);
    }
    payload.extend_from_slice(&(table.unique_constraints.len() as u16).to_be_bytes());
    for constraint in &table.unique_constraints {
        push_str(&mut payload, &constraint.name);
        payload.extend_from_slice(&(constraint.columns.len() as u16).to_be_bytes());
        for column in &constraint.columns {
            push_str(&mut payload, column);
        }
    }
    payload.extend_from_slice(&(table.checks.len() as u16).to_be_bytes());
    for check in &table.checks {
        push_str(&mut payload, &check.name);
        push_str(&mut payload, &check.expression);
    }
    let defaults: Vec<(usize, &str)> = table
        .columns
        .iter()
        .enumerate()
        .filter_map(|(index, column)| column.default.as_deref().map(|expr| (index, expr)))
        .collect();
    payload.extend_from_slice(&(defaults.len() as u16).to_be_bytes());
    for (index, expression) in defaults {
        payload.extend_from_slice(&(index as u16).to_be_bytes());
        push_str(&mut payload, expression);
    }
    payload.extend_from_slice(&(table.foreign_keys.len() as u16).to_be_bytes());
    for foreign_key in &table.foreign_keys {
        push_str(&mut payload, &foreign_key.name);
        payload.extend_from_slice(&(foreign_key.columns.len() as u16).to_be_bytes());
        for column in &foreign_key.columns {
            push_str(&mut payload, column);
        }
        push_str(&mut payload, &foreign_key.referenced_table);
        payload.extend_from_slice(&(foreign_key.referenced_columns.len() as u16).to_be_bytes());
        for column in &foreign_key.referenced_columns {
            push_str(&mut payload, column);
        }
        payload.push(foreign_key.on_delete.tag() as u8);
        payload.push(foreign_key.on_update.tag() as u8);
    }
    push_str(&mut payload, &table.owner);
    let generated: Vec<(usize, &str)> = table
        .columns
        .iter()
        .enumerate()
        .filter_map(|(index, column)| column.generated.as_deref().map(|expr| (index, expr)))
        .collect();
    payload.extend_from_slice(&(generated.len() as u16).to_be_bytes());
    for (index, expression) in generated {
        payload.extend_from_slice(&(index as u16).to_be_bytes());
        push_str(&mut payload, expression);
    }
    let named: Vec<(usize, &str)> = table
        .columns
        .iter()
        .enumerate()
        .filter_map(|(index, column)| column.type_ref.as_deref().map(|name| (index, name)))
        .collect();
    payload.extend_from_slice(&(named.len() as u16).to_be_bytes());
    for (index, name) in named {
        payload.extend_from_slice(&(index as u16).to_be_bytes());
        push_str(&mut payload, name);
    }
    payload.push(u8::from(table.row_security));
    payload.push(u8::from(table.force_row_security));
    payload.extend_from_slice(&(table.policies.len() as u16).to_be_bytes());
    for policy in &table.policies {
        push_str(&mut payload, &policy.name);
        payload.push(policy.command.tag() as u8);
        payload.push(u8::from(policy.permissive));
        payload.extend_from_slice(&(policy.roles.len() as u16).to_be_bytes());
        for role in &policy.roles {
            push_str(&mut payload, role);
        }
        for expression in [&policy.using, &policy.check] {
            match expression {
                Some(text) => {
                    payload.push(1);
                    push_str(&mut payload, text);
                }
                None => payload.push(0),
            }
        }
    }
    let declared: Vec<(usize, &Column)> = table.columns.iter().enumerate().collect();
    payload.extend_from_slice(&(declared.len() as u16).to_be_bytes());
    for (index, column) in declared {
        payload.extend_from_slice(&(index as u16).to_be_bytes());
        push_str(&mut payload, column.declared_name());
        payload.extend_from_slice(&(column.type_modifier as u32).to_be_bytes());
    }
    let owned: Vec<(usize, &OwnedSequence)> = table
        .columns
        .iter()
        .enumerate()
        .filter_map(|(index, column)| column.sequence.as_ref().map(|sequence| (index, sequence)))
        .collect();
    payload.extend_from_slice(&(owned.len() as u16).to_be_bytes());
    for (index, sequence) in owned {
        payload.extend_from_slice(&(index as u16).to_be_bytes());
        push_str(&mut payload, &sequence.name);
        payload.push(u8::from(sequence.identity));
        payload.push(u8::from(sequence.always));
    }
    let invalid_checks: Vec<&str> = table
        .checks
        .iter()
        .filter(|check| !check.validated)
        .map(|check| check.name.as_str())
        .collect();
    payload.extend_from_slice(&(invalid_checks.len() as u16).to_be_bytes());
    for name in invalid_checks {
        push_str(&mut payload, name);
    }
    let invalid_fks: Vec<&str> = table
        .foreign_keys
        .iter()
        .filter(|fk| !fk.validated)
        .map(|fk| fk.name.as_str())
        .collect();
    payload.extend_from_slice(&(invalid_fks.len() as u16).to_be_bytes());
    for name in invalid_fks {
        push_str(&mut payload, name);
    }
    encode_revisioned(TABLE_TYPE, 11, &payload)
}

fn decode_table(bytes: &[u8]) -> Result<Table> {
    let (version, payload) = decode_revisioned_version(bytes, TABLE_TYPE, 11)
        .map_err(|error| Error::Corrupted(error.to_string()))?;
    let mut cursor = Cursor::new(payload);
    let name = cursor.string()?;
    let column_count = cursor.u16()? as usize;
    let mut columns = Vec::with_capacity(column_count);
    let mut legacy_unique = Vec::new();
    for _ in 0..column_count {
        let column_name = cursor.string()?;
        let ty = match ColumnType::from_tag(cursor.u8()?)? {
            ColumnType::Numeric { .. } if version >= 2 => ColumnType::Numeric {
                precision: cursor.u8()?,
                scale: cursor.u8()?,
            },
            other => other,
        };
        let flags = cursor.u8()?;
        if flags & 0b10 != 0 {
            legacy_unique.push(column_name.clone());
        }
        columns.push(Column {
            name: column_name,
            ty,
            not_null: flags & 0b01 != 0,
            default: None,
            generated: None,
            type_ref: None,
            declared_type: ty.default_declared_name().to_string(),
            type_modifier: ty.default_type_modifier(),
            sequence: None,
        });
    }
    let pk_count = cursor.u16()? as usize;
    let mut primary_key = Vec::with_capacity(pk_count);
    for _ in 0..pk_count {
        primary_key.push(cursor.string()?);
    }

    let mut unique_constraints = Vec::new();
    if version >= 2 {
        let count = cursor.u16()? as usize;
        for _ in 0..count {
            let name = cursor.string()?;
            let column_count = cursor.u16()? as usize;
            let mut constraint_columns = Vec::with_capacity(column_count);
            for _ in 0..column_count {
                constraint_columns.push(cursor.string()?);
            }
            unique_constraints.push(UniqueConstraint {
                name,
                columns: constraint_columns,
            });
        }
    }
    for column in legacy_unique {
        unique_constraints.push(UniqueConstraint {
            name: format!("{name}_{column}_key"),
            columns: vec![column],
        });
    }

    let mut checks = Vec::new();
    if version >= 2 {
        let count = cursor.u16()? as usize;
        for _ in 0..count {
            let name = cursor.string()?;
            let expression = cursor.string()?;
            checks.push(CheckConstraint {
                name,
                expression,
                validated: true,
            });
        }
    }

    if version >= 3 {
        let count = cursor.u16()? as usize;
        for _ in 0..count {
            let index = cursor.u16()? as usize;
            let expression = cursor.string()?;
            if let Some(column) = columns.get_mut(index) {
                column.default = Some(expression);
            }
        }
    }

    let mut foreign_keys = Vec::new();
    if version >= 4 {
        let count = cursor.u16()? as usize;
        for _ in 0..count {
            let name = cursor.string()?;
            let column_count = cursor.u16()? as usize;
            let mut fk_columns = Vec::with_capacity(column_count);
            for _ in 0..column_count {
                fk_columns.push(cursor.string()?);
            }
            let referenced_table = cursor.string()?;
            let ref_count = cursor.u16()? as usize;
            let mut referenced_columns = Vec::with_capacity(ref_count);
            for _ in 0..ref_count {
                referenced_columns.push(cursor.string()?);
            }
            let on_delete = ReferentialAction::from_tag(cursor.u8()? as char)?;
            let on_update = ReferentialAction::from_tag(cursor.u8()? as char)?;
            foreign_keys.push(ForeignKey {
                name,
                columns: fk_columns,
                referenced_table,
                referenced_columns,
                on_delete,
                on_update,
                validated: true,
            });
        }
    }

    let owner = if version >= 5 {
        cursor.string()?
    } else {
        BOOTSTRAP_USER.to_string()
    };

    if version >= 7 {
        let count = cursor.u16()? as usize;
        for _ in 0..count {
            let index = cursor.u16()? as usize;
            let expression = cursor.string()?;
            if let Some(column) = columns.get_mut(index) {
                column.generated = Some(expression);
            }
        }
    }

    if version >= 8 {
        let count = cursor.u16()? as usize;
        for _ in 0..count {
            let index = cursor.u16()? as usize;
            let name = cursor.string()?;
            if let Some(column) = columns.get_mut(index) {
                column.type_ref = Some(name);
            }
        }
    }

    let mut row_security = false;
    let mut force_row_security = false;
    let mut policies = Vec::new();
    if version >= 6 {
        row_security = cursor.u8()? != 0;
        force_row_security = cursor.u8()? != 0;
        let count = cursor.u16()? as usize;
        for _ in 0..count {
            let name = cursor.string()?;
            let command = PolicyCommand::from_tag(cursor.u8()? as char)?;
            let permissive = cursor.u8()? != 0;
            let role_count = cursor.u16()? as usize;
            let mut roles = Vec::with_capacity(role_count);
            for _ in 0..role_count {
                roles.push(cursor.string()?);
            }
            let read_expression = |cursor: &mut Cursor<'_>| -> Result<Option<String>> {
                if cursor.u8()? == 0 {
                    return Ok(None);
                }
                Ok(Some(cursor.string()?))
            };
            let using = read_expression(&mut cursor)?;
            let check = read_expression(&mut cursor)?;
            policies.push(Policy {
                name,
                command,
                permissive,
                roles,
                using,
                check,
            });
        }
    }

    if version >= 9 {
        let count = cursor.u16()? as usize;
        for _ in 0..count {
            let index = cursor.u16()? as usize;
            let name = cursor.string()?;
            let modifier = cursor.u32()? as i32;
            if let Some(column) = columns.get_mut(index) {
                column.declared_type = name;
                column.type_modifier = modifier;
            }
        }
    }

    if version >= 10 {
        let count = cursor.u16()? as usize;
        for _ in 0..count {
            let index = cursor.u16()? as usize;
            let name = cursor.string()?;
            let identity = cursor.u8()? != 0;
            let always = cursor.u8()? != 0;
            if let Some(column) = columns.get_mut(index) {
                column.sequence = Some(OwnedSequence {
                    name,
                    identity,
                    always,
                });
            }
        }
    }

    if version >= 11 {
        let count = cursor.u16()? as usize;
        let mut invalid = Vec::with_capacity(count);
        for _ in 0..count {
            invalid.push(cursor.string()?);
        }
        for check in &mut checks {
            if invalid.contains(&check.name) {
                check.validated = false;
            }
        }
        let count = cursor.u16()? as usize;
        let mut invalid = Vec::with_capacity(count);
        for _ in 0..count {
            invalid.push(cursor.string()?);
        }
        for fk in &mut foreign_keys {
            if invalid.contains(&fk.name) {
                fk.validated = false;
            }
        }
    }

    Ok(Table {
        name,
        columns,
        primary_key,
        unique_constraints,
        checks,
        foreign_keys,
        owner,
        row_security,
        force_row_security,
        policies,
    })
}

pub fn create_function(tx: &mut dyn WriteTransaction, function: &Function) -> Result<()> {
    if get_function(tx, &function.name)?.is_some() {
        return Err(Error::FunctionExists(function.name.clone()));
    }
    tx.set(&function_key(&function.name), &encode_function(function))?;
    Ok(())
}

pub fn put_function(tx: &mut dyn WriteTransaction, function: &Function) -> Result<()> {
    tx.set(&function_key(&function.name), &encode_function(function))?;
    Ok(())
}

pub fn get_function(tx: &dyn ReadTransaction, name: &str) -> Result<Option<Function>> {
    let Some(bytes) = tx.get(&function_key(name))? else {
        return Ok(None);
    };
    Ok(Some(decode_function(&bytes)?))
}

pub fn drop_function(tx: &mut dyn WriteTransaction, name: &str) -> Result<bool> {
    if get_function(tx, name)?.is_none() {
        return Ok(false);
    }
    tx.delete(&function_key(name))?;
    Ok(true)
}

pub fn list_functions(tx: &dyn ReadTransaction) -> Result<Vec<Function>> {
    let mut functions = Vec::new();
    for pair in tx.scan_prefix(&meta_prefix("fn"))? {
        let (_, value) = pair?;
        functions.push(decode_function(&value)?);
    }
    Ok(functions)
}

fn encode_function(function: &Function) -> Vec<u8> {
    let mut payload = Vec::new();
    push_str(&mut payload, &function.name);
    payload.push(u8::from(function.returns_trigger));
    match function.returns {
        Some(ty) => {
            payload.push(1);
            payload.push(ty.tag());
            if let ColumnType::Numeric { precision, scale } = ty {
                payload.push(precision);
                payload.push(scale);
            }
        }
        None => payload.push(0),
    }
    payload.extend_from_slice(&(function.args.len() as u16).to_be_bytes());
    for (name, ty) in &function.args {
        push_str(&mut payload, name);
        payload.push(ty.tag());
        if let ColumnType::Numeric { precision, scale } = ty {
            payload.push(*precision);
            payload.push(*scale);
        }
    }
    push_str(&mut payload, &function.language);
    push_str(&mut payload, &function.body);
    encode_revisioned(FUNCTION_TYPE, 1, &payload)
}

fn decode_function(bytes: &[u8]) -> Result<Function> {
    let payload = decode_revisioned_version(bytes, FUNCTION_TYPE, 1)
        .map_err(|error| Error::Corrupted(error.to_string()))?
        .1;
    let mut cursor = Cursor::new(payload);
    let name = cursor.string()?;
    let returns_trigger = cursor.u8()? != 0;
    let returns = if cursor.u8()? == 0 {
        None
    } else {
        match ColumnType::from_tag(cursor.u8()?)? {
            ColumnType::Numeric { .. } => Some(ColumnType::Numeric {
                precision: cursor.u8()?,
                scale: cursor.u8()?,
            }),
            other => Some(other),
        }
    };
    let count = cursor.u16()? as usize;
    let mut args = Vec::with_capacity(count);
    for _ in 0..count {
        let arg_name = cursor.string()?;
        let ty = match ColumnType::from_tag(cursor.u8()?)? {
            ColumnType::Numeric { .. } => ColumnType::Numeric {
                precision: cursor.u8()?,
                scale: cursor.u8()?,
            },
            other => other,
        };
        args.push((arg_name, ty));
    }
    let language = cursor.string()?;
    let body = cursor.string()?;
    Ok(Function {
        name,
        args,
        returns,
        returns_trigger,
        language,
        body,
    })
}

pub fn create_trigger(tx: &mut dyn WriteTransaction, trigger: &Trigger) -> Result<()> {
    if get_trigger(tx, &trigger.table, &trigger.name)?.is_some() {
        return Err(Error::TriggerExists(trigger.name.clone()));
    }
    tx.set(
        &trigger_key(&trigger.table, &trigger.name),
        &encode_trigger(trigger),
    )?;
    Ok(())
}

pub fn get_trigger(tx: &dyn ReadTransaction, table: &str, name: &str) -> Result<Option<Trigger>> {
    let Some(bytes) = tx.get(&trigger_key(table, name))? else {
        return Ok(None);
    };
    Ok(Some(decode_trigger(&bytes)?))
}

pub fn list_triggers(tx: &dyn ReadTransaction, table: Option<&str>) -> Result<Vec<Trigger>> {
    let mut triggers = Vec::new();
    let prefix = match table {
        Some(table) => trigger_prefix(table),
        None => meta_prefix("tg"),
    };
    for pair in tx.scan_prefix(&prefix)? {
        let (_, value) = pair?;
        let trigger = decode_trigger(&value)?;
        if table.is_none_or(|name| name == trigger.table) {
            triggers.push(trigger);
        }
    }
    triggers.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(triggers)
}

pub fn drop_trigger(tx: &mut dyn WriteTransaction, table: &str, name: &str) -> Result<bool> {
    if get_trigger(tx, table, name)?.is_none() {
        return Ok(false);
    }
    tx.delete(&trigger_key(table, name))?;
    Ok(true)
}

/// 删除某张表的全部触发器（`DROP TABLE` 时调用）。
pub fn drop_table_triggers(tx: &mut dyn WriteTransaction, table: &str) -> Result<()> {
    let keys: Vec<Vec<u8>> = tx
        .scan_prefix(&trigger_prefix(table))?
        .map(|item| item.map(|(key, _)| key))
        .collect::<StorageResult<Vec<_>>>()?;
    for key in keys {
        tx.delete(&key)?;
    }
    Ok(())
}

fn encode_trigger(trigger: &Trigger) -> Vec<u8> {
    let mut payload = Vec::new();
    push_str(&mut payload, &trigger.name);
    push_str(&mut payload, &trigger.table);
    payload.push(match trigger.timing {
        TriggerTiming::Before => 0,
        TriggerTiming::After => 1,
    });
    payload.extend_from_slice(&(trigger.events.len() as u16).to_be_bytes());
    for event in &trigger.events {
        payload.push(match event {
            TriggerEvent::Insert => 0,
            TriggerEvent::Update => 1,
            TriggerEvent::Delete => 2,
        });
    }
    match &trigger.when {
        Some(expression) => {
            payload.push(1);
            push_str(&mut payload, expression);
        }
        None => payload.push(0),
    }
    push_str(&mut payload, &trigger.function);
    encode_revisioned(TRIGGER_TYPE, 1, &payload)
}

fn decode_trigger(bytes: &[u8]) -> Result<Trigger> {
    let payload = decode_revisioned_version(bytes, TRIGGER_TYPE, 1)
        .map_err(|error| Error::Corrupted(error.to_string()))?
        .1;
    let mut cursor = Cursor::new(payload);
    let name = cursor.string()?;
    let table = cursor.string()?;
    let timing = match cursor.u8()? {
        0 => TriggerTiming::Before,
        1 => TriggerTiming::After,
        other => return Err(Error::Corrupted(format!("unknown trigger timing {other}"))),
    };
    let count = cursor.u16()? as usize;
    let mut events = Vec::with_capacity(count);
    for _ in 0..count {
        events.push(match cursor.u8()? {
            0 => TriggerEvent::Insert,
            1 => TriggerEvent::Update,
            2 => TriggerEvent::Delete,
            other => return Err(Error::Corrupted(format!("unknown trigger event {other}"))),
        });
    }
    let when = if cursor.u8()? == 0 {
        None
    } else {
        Some(cursor.string()?)
    };
    let function = cursor.string()?;
    Ok(Trigger {
        name,
        table,
        timing,
        events,
        when,
        function,
    })
}

pub fn create_enum(tx: &mut dyn WriteTransaction, value: &EnumType) -> Result<()> {
    if get_enum(tx, &value.name)?.is_some() {
        return Err(Error::TypeExists(value.name.clone()));
    }
    tx.set(&enum_key(&value.name), &encode_enum(value))?;
    Ok(())
}

pub fn put_enum(tx: &mut dyn WriteTransaction, value: &EnumType) -> Result<()> {
    tx.set(&enum_key(&value.name), &encode_enum(value))?;
    Ok(())
}

pub fn get_enum(tx: &dyn ReadTransaction, name: &str) -> Result<Option<EnumType>> {
    let Some(bytes) = tx.get(&enum_key(name))? else {
        return Ok(None);
    };
    Ok(Some(decode_enum(&bytes)?))
}

pub fn list_enums(tx: &dyn ReadTransaction) -> Result<Vec<EnumType>> {
    let mut values = Vec::new();
    for pair in tx.scan_prefix(&meta_prefix("en"))? {
        let (_, bytes) = pair?;
        values.push(decode_enum(&bytes)?);
    }
    Ok(values)
}

pub fn drop_enum(tx: &mut dyn WriteTransaction, name: &str) -> Result<bool> {
    if get_enum(tx, name)?.is_none() {
        return Ok(false);
    }
    tx.delete(&enum_key(name))?;
    Ok(true)
}

pub fn delete_domain(tx: &mut dyn WriteTransaction, name: &str) -> Result<()> {
    tx.delete(&domain_key(name))?;
    Ok(())
}

pub fn create_domain(tx: &mut dyn WriteTransaction, value: &DomainType) -> Result<()> {
    if get_domain(tx, &value.name)?.is_some() {
        return Err(Error::TypeExists(value.name.clone()));
    }
    tx.set(&domain_key(&value.name), &encode_domain(value))?;
    Ok(())
}

pub fn put_domain(tx: &mut dyn WriteTransaction, value: &DomainType) -> Result<()> {
    tx.set(&domain_key(&value.name), &encode_domain(value))?;
    Ok(())
}

pub fn get_domain(tx: &dyn ReadTransaction, name: &str) -> Result<Option<DomainType>> {
    let Some(bytes) = tx.get(&domain_key(name))? else {
        return Ok(None);
    };
    Ok(Some(decode_domain(&bytes)?))
}

pub fn list_domains(tx: &dyn ReadTransaction) -> Result<Vec<DomainType>> {
    let mut values = Vec::new();
    for pair in tx.scan_prefix(&meta_prefix("dm"))? {
        let (_, bytes) = pair?;
        values.push(decode_domain(&bytes)?);
    }
    Ok(values)
}

pub fn drop_domain(tx: &mut dyn WriteTransaction, name: &str) -> Result<bool> {
    if get_domain(tx, name)?.is_none() {
        return Ok(false);
    }
    tx.delete(&domain_key(name))?;
    Ok(true)
}

fn encode_enum(value: &EnumType) -> Vec<u8> {
    let mut payload = Vec::new();
    push_str(&mut payload, &value.name);
    payload.extend_from_slice(&(value.labels.len() as u16).to_be_bytes());
    for label in &value.labels {
        push_str(&mut payload, label);
    }
    encode_revisioned(ENUM_TYPE, 1, &payload)
}

fn decode_enum(bytes: &[u8]) -> Result<EnumType> {
    let payload = decode_revisioned_version(bytes, ENUM_TYPE, 1)
        .map_err(|error| Error::Corrupted(error.to_string()))?
        .1;
    let mut cursor = Cursor::new(payload);
    let name = cursor.string()?;
    let count = cursor.u16()? as usize;
    let mut labels = Vec::with_capacity(count);
    for _ in 0..count {
        labels.push(cursor.string()?);
    }
    Ok(EnumType { name, labels })
}

fn encode_domain(value: &DomainType) -> Vec<u8> {
    let mut payload = Vec::new();
    push_str(&mut payload, &value.name);
    payload.push(value.base.tag());
    if let ColumnType::Numeric { precision, scale } = value.base {
        payload.push(precision);
        payload.push(scale);
    }
    payload.push(u8::from(value.not_null));
    match &value.default {
        Some(text) => {
            payload.push(1);
            push_str(&mut payload, text);
        }
        None => payload.push(0),
    }
    payload.extend_from_slice(&(value.checks.len() as u16).to_be_bytes());
    for check in &value.checks {
        push_str(&mut payload, check);
    }
    encode_revisioned(DOMAIN_TYPE, 1, &payload)
}

fn decode_domain(bytes: &[u8]) -> Result<DomainType> {
    let payload = decode_revisioned_version(bytes, DOMAIN_TYPE, 1)
        .map_err(|error| Error::Corrupted(error.to_string()))?
        .1;
    let mut cursor = Cursor::new(payload);
    let name = cursor.string()?;
    let base = match ColumnType::from_tag(cursor.u8()?)? {
        ColumnType::Numeric { .. } => ColumnType::Numeric {
            precision: cursor.u8()?,
            scale: cursor.u8()?,
        },
        other => other,
    };
    let not_null = cursor.u8()? != 0;
    let default = if cursor.u8()? == 0 {
        None
    } else {
        Some(cursor.string()?)
    };
    let count = cursor.u16()? as usize;
    let mut checks = Vec::with_capacity(count);
    for _ in 0..count {
        checks.push(cursor.string()?);
    }
    Ok(DomainType {
        name,
        base,
        not_null,
        default,
        checks,
    })
}

#[must_use]
pub fn partition_key_key(table: &str) -> Vec<u8> {
    let mut key = meta_prefix("pk");
    key.extend_from_slice(table.as_bytes());
    key
}

#[must_use]
pub fn partition_child_key(child: &str) -> Vec<u8> {
    let mut key = meta_prefix("pt");
    key.extend_from_slice(child.as_bytes());
    key
}

pub fn put_partition_key(tx: &mut dyn WriteTransaction, value: &PartitionKey) -> Result<()> {
    tx.set(
        &partition_key_key(&value.table),
        &encode_partition_key(value),
    )?;
    Ok(())
}

pub fn get_partition_key(tx: &dyn ReadTransaction, table: &str) -> Result<Option<PartitionKey>> {
    let Some(bytes) = tx.get(&partition_key_key(table))? else {
        return Ok(None);
    };
    Ok(Some(decode_partition_key(&bytes)?))
}

pub fn put_partition_child(tx: &mut dyn WriteTransaction, value: &PartitionChild) -> Result<()> {
    tx.set(
        &partition_child_key(&value.child),
        &encode_partition_child(value),
    )?;
    Ok(())
}

pub fn get_partition_child(
    tx: &dyn ReadTransaction,
    child: &str,
) -> Result<Option<PartitionChild>> {
    let Some(bytes) = tx.get(&partition_child_key(child))? else {
        return Ok(None);
    };
    Ok(Some(decode_partition_child(&bytes)?))
}

pub fn list_partition_children(
    tx: &dyn ReadTransaction,
    parent: &str,
) -> Result<Vec<PartitionChild>> {
    let mut children = Vec::new();
    for pair in tx.scan_prefix(&meta_prefix("pt"))? {
        let (_, bytes) = pair?;
        let child = decode_partition_child(&bytes)?;
        if child.parent == parent {
            children.push(child);
        }
    }
    Ok(children)
}

pub fn list_all_partition_children(tx: &dyn ReadTransaction) -> Result<Vec<PartitionChild>> {
    let mut children = Vec::new();
    for pair in tx.scan_prefix(&meta_prefix("pt"))? {
        let (_, bytes) = pair?;
        children.push(decode_partition_child(&bytes)?);
    }
    Ok(children)
}

pub fn drop_partition_child(tx: &mut dyn WriteTransaction, child: &str) -> Result<()> {
    tx.delete(&partition_child_key(child))?;
    Ok(())
}

pub fn drop_partition_key(tx: &mut dyn WriteTransaction, table: &str) -> Result<()> {
    tx.delete(&partition_key_key(table))?;
    Ok(())
}

fn encode_partition_key(value: &PartitionKey) -> Vec<u8> {
    let mut payload = Vec::new();
    push_str(&mut payload, &value.table);
    push_str(&mut payload, &value.column);
    payload.push(value.kind.tag());
    encode_revisioned(PARTITION_KEY_TYPE, 1, &payload)
}

fn decode_partition_key(bytes: &[u8]) -> Result<PartitionKey> {
    let payload = decode_revisioned_version(bytes, PARTITION_KEY_TYPE, 1)
        .map_err(|error| Error::Corrupted(error.to_string()))?
        .1;
    let mut cursor = Cursor::new(payload);
    Ok(PartitionKey {
        table: cursor.string()?,
        column: cursor.string()?,
        kind: PartitionKind::from_tag(cursor.u8()?)?,
    })
}

fn encode_partition_child(value: &PartitionChild) -> Vec<u8> {
    let mut payload = Vec::new();
    push_str(&mut payload, &value.child);
    push_str(&mut payload, &value.parent);
    payload.push(value.kind.tag());
    for bound in [&value.from, &value.to] {
        match bound {
            Some(text) => {
                payload.push(1);
                push_str(&mut payload, text);
            }
            None => payload.push(0),
        }
    }
    payload.extend_from_slice(&(value.values.len() as u16).to_be_bytes());
    for item in &value.values {
        push_str(&mut payload, item);
    }
    // version 2：HASH 边界 + DEFAULT 标记
    payload.push(u8::from(value.modulus.is_some()));
    if let Some(modulus) = value.modulus {
        payload.extend_from_slice(&modulus.to_be_bytes());
    }
    payload.push(u8::from(value.remainder.is_some()));
    if let Some(remainder) = value.remainder {
        payload.extend_from_slice(&remainder.to_be_bytes());
    }
    payload.push(u8::from(value.is_default));
    encode_revisioned(PARTITION_CHILD_TYPE, 2, &payload)
}

fn decode_partition_child(bytes: &[u8]) -> Result<PartitionChild> {
    let (version, payload) = decode_revisioned_version(bytes, PARTITION_CHILD_TYPE, 2)
        .map_err(|error| Error::Corrupted(error.to_string()))?;
    let mut cursor = Cursor::new(payload);
    let child = cursor.string()?;
    let parent = cursor.string()?;
    let kind = PartitionKind::from_tag(cursor.u8()?)?;
    let read_bound = |cursor: &mut Cursor<'_>| -> Result<Option<String>> {
        if cursor.u8()? == 0 {
            return Ok(None);
        }
        Ok(Some(cursor.string()?))
    };
    let from = read_bound(&mut cursor)?;
    let to = read_bound(&mut cursor)?;
    let count = cursor.u16()? as usize;
    let mut values = Vec::with_capacity(count);
    for _ in 0..count {
        values.push(cursor.string()?);
    }
    let (modulus, remainder, is_default) = if version >= 2 {
        let modulus = if cursor.u8()? == 0 {
            None
        } else {
            Some(cursor.i64()?)
        };
        let remainder = if cursor.u8()? == 0 {
            None
        } else {
            Some(cursor.i64()?)
        };
        (modulus, remainder, cursor.u8()? != 0)
    } else {
        (None, None, false)
    };
    Ok(PartitionChild {
        child,
        parent,
        kind,
        from,
        to,
        values,
        modulus,
        remainder,
        is_default,
    })
}

pub fn create_materialized_view(
    tx: &mut dyn WriteTransaction,
    view: &MaterializedView,
) -> Result<()> {
    if get_materialized_view(tx, &view.name)?.is_some() {
        return Err(Error::MaterializedViewExists(view.name.clone()));
    }
    tx.set(&materialized_key(&view.name), &encode_materialized(view))?;
    Ok(())
}

pub fn put_materialized_view(tx: &mut dyn WriteTransaction, view: &MaterializedView) -> Result<()> {
    tx.set(&materialized_key(&view.name), &encode_materialized(view))?;
    Ok(())
}

pub fn get_materialized_view(
    tx: &dyn ReadTransaction,
    name: &str,
) -> Result<Option<MaterializedView>> {
    let Some(bytes) = tx.get(&materialized_key(name))? else {
        return Ok(None);
    };
    Ok(Some(decode_materialized(&bytes)?))
}

pub fn list_materialized_views(tx: &dyn ReadTransaction) -> Result<Vec<MaterializedView>> {
    let mut views = Vec::new();
    for pair in tx.scan_prefix(&meta_prefix("mv"))? {
        let (_, value) = pair?;
        views.push(decode_materialized(&value)?);
    }
    Ok(views)
}

pub fn drop_materialized_view(tx: &mut dyn WriteTransaction, name: &str) -> Result<bool> {
    if get_materialized_view(tx, name)?.is_none() {
        return Ok(false);
    }
    tx.delete(&materialized_key(name))?;
    let keys: Vec<Vec<u8>> = tx
        .scan_prefix(&materialized_row_prefix(name))?
        .map(|item| item.map(|(key, _)| key))
        .collect::<StorageResult<Vec<_>>>()?;
    for key in keys {
        tx.delete(&key)?;
    }
    Ok(true)
}

fn encode_materialized(view: &MaterializedView) -> Vec<u8> {
    let mut payload = Vec::new();
    push_str(&mut payload, &view.name);
    push_str(&mut payload, &view.sql);
    payload.extend_from_slice(&(view.columns.len() as u16).to_be_bytes());
    for column in &view.columns {
        push_str(&mut payload, &column.name);
        payload.push(column.ty.tag());
        if let ColumnType::Numeric { precision, scale } = column.ty {
            payload.push(precision);
            payload.push(scale);
        }
    }
    encode_revisioned(MATERIALIZED_TYPE, 1, &payload)
}

fn decode_materialized(bytes: &[u8]) -> Result<MaterializedView> {
    let payload = decode_revisioned_version(bytes, MATERIALIZED_TYPE, 1)
        .map_err(|error| Error::Corrupted(error.to_string()))?
        .1;
    let mut cursor = Cursor::new(payload);
    let name = cursor.string()?;
    let sql = cursor.string()?;
    let count = cursor.u16()? as usize;
    let mut columns = Vec::with_capacity(count);
    for _ in 0..count {
        let column_name = cursor.string()?;
        let ty = match ColumnType::from_tag(cursor.u8()?)? {
            ColumnType::Numeric { .. } => ColumnType::Numeric {
                precision: cursor.u8()?,
                scale: cursor.u8()?,
            },
            other => other,
        };
        columns.push(Column::plain(&column_name, ty, false, None));
    }
    Ok(MaterializedView { name, sql, columns })
}

// ---------------------------------------------------------------------------
// 角色与授权
// ---------------------------------------------------------------------------

fn schema_key(name: &str) -> Vec<u8> {
    let mut key = meta_prefix("sc");
    key.extend_from_slice(name.as_bytes());
    key
}

pub fn get_schema(tx: &dyn ReadTransaction, name: &str) -> Result<Option<Schema>> {
    if matches!(name, "main" | "public") {
        return Ok(Some(Schema {
            name: name.to_string(),
            owner: BOOTSTRAP_USER.to_string(),
        }));
    }
    let Some(bytes) = tx.get(&schema_key(name))? else {
        return Ok(None);
    };
    let mut cursor = Cursor::new(&bytes);
    Ok(Some(Schema {
        name: cursor.string()?,
        owner: cursor.string()?,
    }))
}

pub fn create_schema(tx: &mut dyn WriteTransaction, schema: &Schema) -> Result<()> {
    if get_schema(tx, &schema.name)?.is_some() {
        return Err(Error::TableExists(schema.name.clone()));
    }
    put_schema(tx, schema)
}

pub fn put_schema(tx: &mut dyn WriteTransaction, schema: &Schema) -> Result<()> {
    let mut payload = Vec::new();
    push_str(&mut payload, &schema.name);
    push_str(&mut payload, &schema.owner);
    tx.set(&schema_key(&schema.name), &payload)?;
    Ok(())
}

pub fn drop_schema(tx: &mut dyn WriteTransaction, name: &str) -> Result<bool> {
    if matches!(name, "main" | "public") {
        return Ok(false);
    }
    if get_schema(tx, name)?.is_none() {
        return Ok(false);
    }
    tx.delete(&schema_key(name))?;
    Ok(true)
}

pub fn list_schemas(tx: &dyn ReadTransaction) -> Result<Vec<Schema>> {
    let mut schemas = vec![
        Schema {
            name: "public".into(),
            owner: BOOTSTRAP_USER.to_string(),
        },
        Schema {
            name: "main".into(),
            owner: BOOTSTRAP_USER.to_string(),
        },
    ];
    for pair in tx.scan_prefix(&meta_prefix("sc"))? {
        let (_, bytes) = pair?;
        let mut cursor = Cursor::new(&bytes);
        let name = cursor.string()?;
        let owner = cursor.string()?;
        if !schemas.iter().any(|schema| schema.name == name) {
            schemas.push(Schema { name, owner });
        }
    }
    Ok(schemas)
}

pub fn create_role(tx: &mut dyn WriteTransaction, role: &Role) -> Result<()> {
    if role.name == BOOTSTRAP_USER || get_role(tx, &role.name)?.is_some() {
        return Err(Error::RoleExists(role.name.clone()));
    }
    tx.set(&role_key(&role.name), &encode_role(role))?;
    Ok(())
}

pub fn put_role(tx: &mut dyn WriteTransaction, role: &Role) -> Result<()> {
    tx.set(&role_key(&role.name), &encode_role(role))?;
    Ok(())
}

pub fn rename_role(tx: &mut dyn WriteTransaction, old: &str, new: &str) -> Result<()> {
    let Some(mut role) = get_role(tx, old)? else {
        return Err(Error::RoleNotFound(old.to_string()));
    };
    if old == BOOTSTRAP_USER {
        return Err(Error::RoleNotFound(old.to_string()));
    }
    tx.delete(&role_key(old))?;
    role.name = new.to_string();
    tx.set(&role_key(new), &encode_role(&role))?;
    Ok(())
}

pub fn drop_role(tx: &mut dyn WriteTransaction, name: &str) -> Result<bool> {
    if name == BOOTSTRAP_USER {
        return Err(Error::RoleNotFound(name.to_string()));
    }
    if get_role(tx, name)?.is_none() {
        return Ok(false);
    }
    tx.delete(&role_key(name))?;
    Ok(true)
}

pub fn get_role(tx: &dyn ReadTransaction, name: &str) -> Result<Option<Role>> {
    if name == BOOTSTRAP_USER {
        return Ok(Some(Role {
            name: BOOTSTRAP_USER.to_string(),
            superuser: true,
            login: true,
            createrole: true,
            createdb: true,
            password: None,
        }));
    }
    let Some(bytes) = tx.get(&role_key(name))? else {
        return Ok(None);
    };
    Ok(Some(decode_role(&bytes)?))
}

pub fn list_roles(tx: &dyn ReadTransaction) -> Result<Vec<Role>> {
    let mut roles = vec![Role {
        name: BOOTSTRAP_USER.to_string(),
        superuser: true,
        login: true,
        createrole: true,
        createdb: true,
        password: None,
    }];
    for pair in tx.scan_prefix(&meta_prefix("rl"))? {
        let (_, value) = pair?;
        roles.push(decode_role(&value)?);
    }
    Ok(roles)
}

pub fn put_grant(tx: &mut dyn WriteTransaction, grant: &Grant) -> Result<()> {
    tx.set(
        &grant_key(&grant.table, &grant.grantee),
        &encode_grant(grant),
    )?;
    Ok(())
}

pub fn get_grant(tx: &dyn ReadTransaction, table: &str, grantee: &str) -> Result<Option<Grant>> {
    let Some(bytes) = tx.get(&grant_key(table, grantee))? else {
        return Ok(None);
    };
    Ok(Some(decode_grant(&bytes)?))
}

pub fn list_grants(tx: &dyn ReadTransaction, table: Option<&str>) -> Result<Vec<Grant>> {
    let mut grants = Vec::new();
    let prefix = match table {
        Some(table) => grant_prefix(table),
        None => meta_prefix("gr"),
    };
    for pair in tx.scan_prefix(&prefix)? {
        let (_, value) = pair?;
        let grant = decode_grant(&value)?;
        if table.is_none_or(|name| name == grant.table) {
            grants.push(grant);
        }
    }
    Ok(grants)
}

pub fn delete_grant(tx: &mut dyn WriteTransaction, table: &str, grantee: &str) -> Result<()> {
    tx.delete(&grant_key(table, grantee))?;
    Ok(())
}

/// 删除某张表的全部授权（`DROP TABLE` 时调用）。
pub fn delete_table_grants(tx: &mut dyn WriteTransaction, table: &str) -> Result<()> {
    let keys: Vec<Vec<u8>> = tx
        .scan_prefix(&grant_prefix(table))?
        .map(|item| item.map(|(key, _)| key))
        .collect::<StorageResult<Vec<_>>>()?;
    for key in keys {
        tx.delete(&key)?;
    }
    Ok(())
}

fn encode_role(role: &Role) -> Vec<u8> {
    let mut payload = Vec::new();
    push_str(&mut payload, &role.name);
    payload.push(u8::from(role.superuser));
    payload.push(u8::from(role.login));
    payload.push(u8::from(role.createrole));
    payload.push(u8::from(role.createdb));
    match &role.password {
        Some(verifier) => {
            payload.push(1);
            payload.extend_from_slice(&verifier.iterations.to_be_bytes());
            payload.extend_from_slice(&(verifier.salt.len() as u16).to_be_bytes());
            payload.extend_from_slice(&verifier.salt);
            payload.extend_from_slice(&(verifier.stored_key.len() as u16).to_be_bytes());
            payload.extend_from_slice(&verifier.stored_key);
            payload.extend_from_slice(&(verifier.server_key.len() as u16).to_be_bytes());
            payload.extend_from_slice(&verifier.server_key);
        }
        None => payload.push(0),
    }
    encode_revisioned(ROLE_TYPE, 3, &payload)
}

fn decode_role(bytes: &[u8]) -> Result<Role> {
    let (version, payload) = decode_revisioned_version(bytes, ROLE_TYPE, 3)
        .map_err(|error| Error::Corrupted(error.to_string()))?;
    let mut cursor = Cursor::new(payload);
    let name = cursor.string()?;
    let superuser = cursor.u8()? != 0;
    let login = cursor.u8()? != 0;
    let (createrole, createdb) = if version >= 2 {
        (cursor.u8()? != 0, cursor.u8()? != 0)
    } else {
        (false, false)
    };
    let password = if version >= 3 && cursor.u8()? != 0 {
        let iterations = cursor.u32()?;
        let salt_len = cursor.u16()? as usize;
        let salt = cursor.bytes(salt_len)?.to_vec();
        let stored_len = cursor.u16()? as usize;
        let stored_key = cursor.bytes(stored_len)?.to_vec();
        let server_len = cursor.u16()? as usize;
        let server_key = cursor.bytes(server_len)?.to_vec();
        Some(ScramVerifier {
            iterations,
            salt,
            stored_key,
            server_key,
        })
    } else {
        None
    };
    Ok(Role {
        name,
        superuser,
        login,
        createrole,
        createdb,
        password,
    })
}

fn encode_grant(grant: &Grant) -> Vec<u8> {
    let mut payload = Vec::new();
    push_str(&mut payload, &grant.table);
    push_str(&mut payload, &grant.grantee);
    payload.push(u8::from(grant.grant_option));
    payload.extend_from_slice(&(grant.privileges.len() as u16).to_be_bytes());
    for privilege in &grant.privileges {
        payload.push(privilege.tag());
    }
    encode_revisioned(GRANT_TYPE, 1, &payload)
}

fn decode_grant(bytes: &[u8]) -> Result<Grant> {
    let payload = decode_revisioned_version(bytes, GRANT_TYPE, 1)
        .map_err(|error| Error::Corrupted(error.to_string()))?
        .1;
    let mut cursor = Cursor::new(payload);
    let table = cursor.string()?;
    let grantee = cursor.string()?;
    let grant_option = cursor.u8()? != 0;
    let count = cursor.u16()? as usize;
    let mut privileges = Vec::with_capacity(count);
    for _ in 0..count {
        privileges.push(Privilege::from_tag(cursor.u8()?)?);
    }
    Ok(Grant {
        table,
        grantee,
        privileges,
        grant_option,
    })
}

pub fn create_view(tx: &mut dyn WriteTransaction, view: &View) -> Result<()> {
    if get_view(tx, &view.name)?.is_some() || get_table(tx, &view.name)?.is_some() {
        return Err(Error::ViewExists(view.name.clone()));
    }
    tx.set(&view_key(&view.name), &encode_view(view))?;
    Ok(())
}

pub fn replace_view(tx: &mut dyn WriteTransaction, view: &View) -> Result<()> {
    if get_table(tx, &view.name)?.is_some() {
        return Err(Error::ViewExists(view.name.clone()));
    }
    tx.set(&view_key(&view.name), &encode_view(view))?;
    Ok(())
}

pub fn get_view(tx: &dyn ReadTransaction, name: &str) -> Result<Option<View>> {
    let Some(bytes) = tx.get(&view_key(name))? else {
        return Ok(None);
    };
    Ok(Some(decode_view(&bytes)?))
}

pub fn list_views(tx: &dyn ReadTransaction) -> Result<Vec<View>> {
    let mut views = Vec::new();
    for pair in tx.scan_prefix(&meta_prefix("vw"))? {
        let (_, value) = pair?;
        views.push(decode_view(&value)?);
    }
    Ok(views)
}

pub fn drop_view(tx: &mut dyn WriteTransaction, name: &str) -> Result<bool> {
    if get_view(tx, name)?.is_none() {
        return Ok(false);
    }
    tx.delete(&view_key(name))?;
    Ok(true)
}

pub fn create_sequence(tx: &mut dyn WriteTransaction, sequence: &Sequence) -> Result<()> {
    if get_sequence(tx, &sequence.name)?.is_some() {
        return Err(Error::SequenceExists(sequence.name.clone()));
    }
    put_sequence(tx, sequence)
}

pub fn get_sequence(tx: &dyn ReadTransaction, name: &str) -> Result<Option<Sequence>> {
    let Some(bytes) = tx.get(&sequence_key(name))? else {
        return Ok(None);
    };
    Ok(Some(decode_sequence(&bytes)?))
}

pub fn list_sequences(tx: &dyn ReadTransaction) -> Result<Vec<Sequence>> {
    let mut sequences = Vec::new();
    let prefix = format!("/ns/{NAMESPACE}/db/{DATABASE}/!seq/").into_bytes();
    for pair in tx.scan_prefix(&prefix)? {
        let (_, value) = pair?;
        sequences.push(decode_sequence(&value)?);
    }
    Ok(sequences)
}

pub fn put_sequence(tx: &mut dyn WriteTransaction, sequence: &Sequence) -> Result<()> {
    tx.set(&sequence_key(&sequence.name), &encode_sequence(sequence))?;
    Ok(())
}

pub fn drop_sequence(tx: &mut dyn WriteTransaction, name: &str) -> Result<bool> {
    if get_sequence(tx, name)?.is_none() {
        return Ok(false);
    }
    tx.delete(&sequence_key(name))?;
    Ok(true)
}

fn encode_view(view: &View) -> Vec<u8> {
    let mut payload = Vec::new();
    push_str(&mut payload, &view.name);
    payload.extend_from_slice(&(view.columns.len() as u16).to_be_bytes());
    for column in &view.columns {
        push_str(&mut payload, column);
    }
    push_str(&mut payload, &view.sql);
    encode_revisioned(VIEW_TYPE, 1, &payload)
}

fn decode_view(bytes: &[u8]) -> Result<View> {
    let payload = decode_revisioned_version(bytes, VIEW_TYPE, 1)
        .map_err(|error| Error::Corrupted(error.to_string()))?
        .1;
    let mut cursor = Cursor::new(payload);
    let name = cursor.string()?;
    let count = cursor.u16()? as usize;
    let mut columns = Vec::with_capacity(count);
    for _ in 0..count {
        columns.push(cursor.string()?);
    }
    let sql = cursor.string()?;
    Ok(View { name, columns, sql })
}

fn encode_sequence(sequence: &Sequence) -> Vec<u8> {
    let mut payload = Vec::with_capacity(60);
    push_str(&mut payload, &sequence.name);
    payload.extend_from_slice(&sequence.start.to_be_bytes());
    payload.extend_from_slice(&sequence.increment.to_be_bytes());
    payload.extend_from_slice(&sequence.min.to_be_bytes());
    payload.extend_from_slice(&sequence.max.to_be_bytes());
    payload.push(u8::from(sequence.cycle));
    payload.push(u8::from(sequence.called));
    payload.extend_from_slice(&sequence.current.to_be_bytes());
    encode_revisioned(SEQUENCE_TYPE, 1, &payload)
}

fn decode_sequence(bytes: &[u8]) -> Result<Sequence> {
    let payload = decode_revisioned_version(bytes, SEQUENCE_TYPE, 1)
        .map_err(|error| Error::Corrupted(error.to_string()))?
        .1;
    let mut cursor = Cursor::new(payload);
    let name = cursor.string()?;
    let start = cursor.i64()?;
    let increment = cursor.i64()?;
    let min = cursor.i64()?;
    let max = cursor.i64()?;
    let cycle = cursor.u8()? != 0;
    let called = cursor.u8()? != 0;
    let current = cursor.i64()?;
    Ok(Sequence {
        name,
        start,
        increment,
        min,
        max,
        cycle,
        current,
        called,
    })
}

fn encode_index(index: &Index) -> Vec<u8> {
    let mut payload = Vec::new();
    push_str(&mut payload, &index.name);
    push_str(&mut payload, &index.table);
    payload.push(u8::from(index.unique));
    payload.extend_from_slice(&(index.columns.len() as u16).to_be_bytes());
    for column in &index.columns {
        push_str(&mut payload, &column.name);
        payload.push(u8::from(column.desc));
    }
    match &index.predicate {
        Some(predicate) => {
            payload.push(1);
            push_str(&mut payload, predicate);
        }
        None => payload.push(0),
    }
    encode_revisioned(INDEX_TYPE, 2, &payload)
}

fn decode_index(bytes: &[u8]) -> Result<Index> {
    let (version, payload) = decode_revisioned_version(bytes, INDEX_TYPE, 2)
        .map_err(|error| Error::Corrupted(error.to_string()))?;
    let mut cursor = Cursor::new(payload);
    let name = cursor.string()?;
    let table = cursor.string()?;
    let unique = cursor.u8()? != 0;
    let count = cursor.u16()? as usize;
    let mut columns = Vec::with_capacity(count);
    for _ in 0..count {
        columns.push(IndexColumn {
            name: cursor.string()?,
            desc: cursor.u8()? != 0,
        });
    }
    let predicate = if version >= 2 && cursor.u8()? != 0 {
        Some(cursor.string()?)
    } else {
        None
    };
    Ok(Index {
        name,
        table,
        columns,
        unique,
        predicate,
    })
}

fn push_str(out: &mut Vec<u8>, value: &str) {
    out.extend_from_slice(&(value.len() as u16).to_be_bytes());
    out.extend_from_slice(value.as_bytes());
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes(1)?[0])
    }

    fn u32(&mut self) -> Result<u32> {
        let bytes = self.bytes(4)?;
        Ok(u32::from_be_bytes(
            bytes.try_into().expect("length checked"),
        ))
    }

    fn u64(&mut self) -> Result<u64> {
        let bytes = self.bytes(8)?;
        Ok(u64::from_be_bytes(
            bytes.try_into().expect("length checked"),
        ))
    }

    fn i64(&mut self) -> Result<i64> {
        let bytes = self.bytes(8)?;
        Ok(i64::from_be_bytes(
            bytes.try_into().expect("length checked"),
        ))
    }

    fn u16(&mut self) -> Result<u16> {
        let bytes = self.bytes(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| Error::Corrupted("catalog length overflow".into()))?;
        if end > self.buf.len() {
            return Err(Error::Corrupted(format!(
                "catalog entry truncated: need {len} bytes"
            )));
        }
        let out = &self.buf[self.pos..end];
        self.pos = end;
        Ok(out)
    }

    fn string(&mut self) -> Result<String> {
        let len = self.u16()? as usize;
        let bytes = self.bytes(len)?;
        String::from_utf8(bytes.to_vec())
            .map_err(|_| Error::Corrupted("catalog string is not valid UTF-8".into()))
    }
}

/// 把存储结果映射为 catalog 结果，供上层简化 `?`。
pub fn map_storage<T>(result: StorageResult<T>) -> Result<T> {
    result.map_err(Error::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dayudb_storage::{Engine, MemoryEngine};

    fn sample_table() -> Table {
        Table {
            name: "users".into(),
            columns: vec![
                Column {
                    name: "id".into(),
                    ty: ColumnType::BigInt,
                    not_null: true,
                    default: None,
                    generated: None,
                    type_ref: None,
                    declared_type: "bigint".into(),
                    type_modifier: -1,
                    sequence: None,
                },
                Column {
                    name: "name".into(),
                    ty: ColumnType::Text,
                    not_null: true,
                    default: None,
                    generated: None,
                    type_ref: None,
                    declared_type: "text".into(),
                    type_modifier: -1,
                    sequence: None,
                },
                Column {
                    name: "amount".into(),
                    ty: ColumnType::Numeric {
                        precision: 10,
                        scale: 2,
                    },
                    not_null: false,
                    default: Some("0".into()),
                    generated: None,
                    type_ref: None,
                    declared_type: "numeric".into(),
                    type_modifier: ((10i32 << 16) | 2) + 4,
                    sequence: None,
                },
            ],
            primary_key: vec!["id".into()],
            unique_constraints: vec![UniqueConstraint {
                name: "users_name_key".into(),
                columns: vec!["name".into()],
            }],
            checks: vec![CheckConstraint {
                name: "users_amount_check".into(),
                expression: "amount >= 0".into(),
                validated: true,
            }],
            owner: BOOTSTRAP_USER.to_string(),
            row_security: false,
            force_row_security: false,
            policies: Vec::new(),
            foreign_keys: vec![ForeignKey {
                name: "users_team_fkey".into(),
                columns: vec!["id".into()],
                referenced_table: "teams".into(),
                referenced_columns: vec!["id".into()],
                on_delete: ReferentialAction::Cascade,
                on_update: ReferentialAction::NoAction,
                validated: true,
            }],
        }
    }

    #[test]
    fn create_get_list_in_same_tx() {
        let engine = MemoryEngine::new();
        let mut tx = engine.begin_write().unwrap();
        create_table(&mut *tx, &sample_table()).unwrap();

        let found = get_table(tx.as_read(), "users").unwrap().unwrap();
        assert_eq!(found, sample_table());
        assert_eq!(list_tables(tx.as_read()).unwrap().len(), 1);

        let read = engine.begin_read().unwrap();
        assert!(get_table(&*read, "users").unwrap().is_none());
        tx.commit().unwrap();

        let read = engine.begin_read().unwrap();
        assert!(get_table(&*read, "users").unwrap().is_some());
    }

    #[test]
    fn duplicate_table_is_error() {
        let engine = MemoryEngine::new();
        let mut tx = engine.begin_write().unwrap();
        create_table(&mut *tx, &sample_table()).unwrap();
        assert!(matches!(
            create_table(&mut *tx, &sample_table()),
            Err(Error::TableExists(_))
        ));
    }

    #[test]
    fn drop_table_removes_metadata() {
        let engine = MemoryEngine::new();
        let mut tx = engine.begin_write().unwrap();
        create_table(&mut *tx, &sample_table()).unwrap();
        assert!(drop_table(&mut *tx, "users").unwrap());
        assert!(get_table(tx.as_read(), "users").unwrap().is_none());
        assert!(!drop_table(&mut *tx, "users").unwrap());
    }

    #[test]
    fn index_roundtrip_and_listing() {
        let engine = MemoryEngine::new();
        let mut tx = engine.begin_write().unwrap();
        let index = Index {
            predicate: None,
            name: "idx".into(),
            table: "users".into(),
            columns: vec![
                IndexColumn {
                    name: "name".into(),
                    desc: false,
                },
                IndexColumn {
                    name: "id".into(),
                    desc: true,
                },
            ],
            unique: true,
        };
        create_index(&mut *tx, &index).unwrap();
        assert_eq!(get_index(tx.as_read(), "idx").unwrap().unwrap(), index);
        assert_eq!(list_indexes(tx.as_read(), Some("users")).unwrap().len(), 1);
        assert!(list_indexes(tx.as_read(), Some("other"))
            .unwrap()
            .is_empty());
        drop_index(&mut *tx, "idx").unwrap();
        assert!(get_index(tx.as_read(), "idx").unwrap().is_none());
    }

    #[test]
    fn legacy_v1_table_is_readable() {
        // 模拟 M0 编码：flags bit1 = unique，无约束/检查段。
        let mut payload = Vec::new();
        push_str(&mut payload, "old");
        payload.extend_from_slice(&1u16.to_be_bytes());
        push_str(&mut payload, "id");
        payload.push(1);
        payload.push(0b01);
        payload.extend_from_slice(&1u16.to_be_bytes());
        push_str(&mut payload, "id");
        let bytes = encode_revisioned(TABLE_TYPE, 1, &payload);
        let table = decode_table(&bytes).unwrap();
        assert_eq!(table.name, "old");
        assert!(table.unique_constraints.is_empty());
        assert!(table.checks.is_empty());
    }
}

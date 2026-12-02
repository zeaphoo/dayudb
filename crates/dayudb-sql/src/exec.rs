use std::cell::Cell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ops::Bound;
use std::str::FromStr;
use std::sync::{Arc, Mutex};

/// 序列分配必须全局串行：`nextval` 自身是独立事务，不能与本会话的锁串行化。
static SEQUENCE_LOCK: Mutex<()> = Mutex::new(());

thread_local! {
    static SEARCH_PATH: std::cell::RefCell<Vec<String>> =
        std::cell::RefCell::new(vec!["public".to_string()]);
    /// 当前会话的临时 schema（`pg_temp_<pid>`）；用于拒绝跨会话访问。
    static TEMP_SCHEMA: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

thread_local! {
    /// 枚举顺序表：`枚举名 → 标签（定义顺序）`。由 `Session` 在 schema 变化后刷新。
    static ENUM_ORDERS: std::cell::RefCell<HashMap<String, Vec<String>>> =
        std::cell::RefCell::new(HashMap::new());
}

/// 重新加载枚举顺序表（每条 schema 语句执行前由 `Session` 调用一次）。
pub(crate) fn load_enum_orders(rt: &dyn ReadTransaction) -> Result<()> {
    let mut orders = HashMap::new();
    for value in catalog::list_enums(rt)? {
        orders.insert(value.name, value.labels);
    }
    ENUM_ORDERS.with(|slot| *slot.borrow_mut() = orders);
    Ok(())
}

/// 清空枚举顺序表（DDL 之后强制重新加载）。
pub(crate) fn invalidate_enum_orders() {
    ENUM_ORDERS.with(|slot| slot.borrow_mut().clear());
}

fn is_enum_type(name: &str) -> bool {
    ENUM_ORDERS.with(|slot| slot.borrow().contains_key(name))
}

/// 标签在枚举定义顺序里的排名（从 1 开始）。
fn enum_rank(name: &str, label: &str) -> Option<i64> {
    ENUM_ORDERS.with(|slot| {
        let orders = slot.borrow();
        let labels = orders.get(name)?;
        labels
            .iter()
            .position(|item| item == label)
            .map(|index| index as i64 + 1)
    })
}

/// 表达式的声明类型是枚举时返回枚举名。
fn enum_expr_type(expr: &Expr, columns: &[ColumnMeta]) -> Option<String> {
    match expr {
        Expr::At(inner, _) => enum_expr_type(inner, columns),
        Expr::Column(reference) => {
            let bare = reference.rsplit('.').next().unwrap_or(reference);
            let column = columns
                .iter()
                .find(|column| column.name == *reference || column.name == bare)?;
            let name = column.declared.name.as_deref()?;
            is_enum_type(name).then(|| name.to_string())
        }
        Expr::Cast(_, target) => is_enum_type(&target.declared).then(|| target.declared.clone()),
        _ => None,
    }
}

/// 目录 view 里的 `int2vector`/`oidvector` 列：允许被下标（历史宽松行为，psql `\d` 依赖）。
fn catalog_vector_column(expr: &Expr, columns: &[ColumnMeta]) -> bool {
    let Expr::Column(reference) = expr else {
        return false;
    };
    let bare = reference.rsplit('.').next().unwrap_or(reference);
    let Some(column) = columns
        .iter()
        .find(|column| column.name == *reference || column.name == bare)
    else {
        return false;
    };
    if matches!(
        column.declared.name.as_deref(),
        Some("int2vector" | "oidvector" | "regproc" | "regclass" | "regtype")
    ) {
        return true;
    }
    // 目录 view 里以文本投影的向量列（psql 的 `\d` 会对它们下标）。
    matches!(
        column.name.as_str(),
        "indkey" | "indcollation" | "indclass" | "indoption" | "proargtypes" | "proallargtypes"
    )
}

/// `ORDER BY` 键：枚举列按定义顺序排名排序（NULL 保持原值）。
fn enum_order_key(expr: &Expr, columns: &[ColumnMeta], value: Value) -> Value {
    if value.is_null() {
        return value;
    }
    let Some(name) = enum_expr_type(expr, columns) else {
        return value;
    };
    match enum_rank(&name, &value.format()) {
        Some(rank) => Value::BigInt(rank),
        None => value,
    }
}

/// 设置当前会话的临时 schema（每个语句开始时由 `Session` 刷新）。
pub(crate) fn set_temp_schema(schema: Option<String>) {
    TEMP_SCHEMA.with(|slot| *slot.borrow_mut() = schema);
}

fn temp_schema_name() -> Option<String> {
    TEMP_SCHEMA.with(|slot| slot.borrow().clone())
}

/// 其他会话的临时 schema：目录里存在，但当前会话不可访问。
fn is_foreign_temp_schema(schema: &str) -> bool {
    schema.starts_with("pg_temp_") && temp_schema_name().as_deref() != Some(schema)
}

/// 把设置里的原始 `search_path` 展开成实际路径：`$user` 替换为当前用户。
pub(crate) fn set_search_path(path: Vec<String>, user: &str) {
    let expanded = path
        .into_iter()
        .map(|element| {
            if element.eq_ignore_ascii_case("$user") {
                user.to_string()
            } else {
                element
            }
        })
        .collect();
    SEARCH_PATH.with(|current| *current.borrow_mut() = expanded);
}

fn search_path() -> Vec<String> {
    SEARCH_PATH.with(|current| current.borrow().clone())
}

/// 规范名：`public`/`main` 与裸名共用存储键，其他 schema 保留 `schema.name`。
pub(crate) fn canonical_relation_name(name: &str) -> String {
    match name.split_once('.') {
        Some(("public" | "main", base)) => base.to_string(),
        _ => name.to_string(),
    }
}

fn relation_exists(tx: &dyn ReadTransaction, name: &str) -> Result<bool> {
    Ok(catalog::get_table(tx, name)?.is_some()
        || catalog::get_view(tx, name)?.is_some()
        || catalog::get_materialized_view(tx, name)?.is_some())
}

fn resolve_sequence_read(tx: &dyn ReadTransaction, name: &str) -> Result<String> {
    if name.contains('.') {
        let canonical = canonical_relation_name(name);
        if catalog::get_sequence(tx, &canonical)?.is_some() {
            return Ok(canonical);
        }
        if catalog::get_sequence(tx, name)?.is_some() {
            return Ok(name.to_string());
        }
        return Ok(canonical);
    }
    for schema in search_path() {
        let candidate = canonical_relation_name(&format!("{schema}.{name}"));
        if catalog::get_sequence(tx, &candidate)?.is_some() {
            return Ok(candidate);
        }
        if matches!(schema.as_str(), "public" | "main") {
            let legacy = format!("{schema}.{name}");
            if catalog::get_sequence(tx, &legacy)?.is_some() {
                return Ok(legacy);
            }
        }
    }
    Ok(name.to_string())
}

fn resolve_type_read(tx: &dyn ReadTransaction, name: &str) -> Result<String> {
    if name.contains('.') {
        ensure_schema(tx, name)?;
        let canonical = canonical_relation_name(name);
        if catalog::get_enum(tx, &canonical)?.is_some()
            || catalog::get_domain(tx, &canonical)?.is_some()
        {
            return Ok(canonical);
        }
        if catalog::get_enum(tx, name)?.is_some() || catalog::get_domain(tx, name)?.is_some() {
            return Ok(name.to_string());
        }
        return Ok(canonical);
    }
    for schema in search_path() {
        let candidate = canonical_relation_name(&format!("{schema}.{name}"));
        if catalog::get_enum(tx, &candidate)?.is_some()
            || catalog::get_domain(tx, &candidate)?.is_some()
        {
            return Ok(candidate);
        }
        if matches!(schema.as_str(), "public" | "main") {
            let legacy = format!("{schema}.{name}");
            if catalog::get_enum(tx, &legacy)?.is_some()
                || catalog::get_domain(tx, &legacy)?.is_some()
            {
                return Ok(legacy);
            }
        }
    }
    Ok(name.to_string())
}

fn resolve_function_read(tx: &dyn ReadTransaction, name: &str) -> Result<String> {
    if name.contains('.') {
        ensure_schema(tx, name)?;
        let canonical = canonical_relation_name(name);
        if catalog::get_function(tx, &canonical)?.is_some() {
            return Ok(canonical);
        }
        if catalog::get_function(tx, name)?.is_some() {
            return Ok(name.to_string());
        }
        return Ok(canonical);
    }
    for schema in search_path() {
        let candidate = canonical_relation_name(&format!("{schema}.{name}"));
        if catalog::get_function(tx, &candidate)?.is_some() {
            return Ok(candidate);
        }
        if matches!(schema.as_str(), "public" | "main") {
            let legacy = format!("{schema}.{name}");
            if catalog::get_function(tx, &legacy)?.is_some() {
                return Ok(legacy);
            }
        }
    }
    Ok(name.to_string())
}

fn resolve_index_read(tx: &dyn ReadTransaction, name: &str) -> Result<String> {
    if name.contains('.') {
        let canonical = canonical_relation_name(name);
        if catalog::get_index(tx, &canonical)?.is_some() {
            return Ok(canonical);
        }
        if catalog::get_index(tx, name)?.is_some() {
            return Ok(name.to_string());
        }
        return Ok(canonical);
    }
    for schema in search_path() {
        let candidate = canonical_relation_name(&format!("{schema}.{name}"));
        if catalog::get_index(tx, &candidate)?.is_some() {
            return Ok(candidate);
        }
        if matches!(schema.as_str(), "public" | "main") {
            let legacy = format!("{schema}.{name}");
            if catalog::get_index(tx, &legacy)?.is_some() {
                return Ok(legacy);
            }
        }
    }
    Ok(name.to_string())
}

fn relation_name_in_schema(table: &str, name: &str) -> String {
    if name.contains('.') {
        return canonical_relation_name(name);
    }
    match table.rsplit_once('.') {
        Some((schema, _)) if !matches!(schema, "public" | "main") => format!("{schema}.{name}"),
        _ => name.to_string(),
    }
}

fn resolve_relation_read(tx: &dyn ReadTransaction, name: &str) -> Result<Option<String>> {
    if let Some((schema, _)) = name.split_once('.') {
        if is_foreign_temp_schema(schema) {
            // 其他会话的临时表：对本会话不存在。
            return Ok(None);
        }
    }
    if name.contains('.') {
        ensure_schema(tx, name)?;
        let canonical = canonical_relation_name(name);
        if relation_exists(tx, &canonical)? {
            return Ok(Some(canonical));
        }
        // 兼容旧版本已经写入的 `public.x` / `main.x` 元数据。
        if relation_exists(tx, name)? {
            return Ok(Some(name.to_string()));
        }
        return Ok(None);
    }
    for schema in search_path() {
        let candidate = canonical_relation_name(&format!("{schema}.{name}"));
        if relation_exists(tx, &candidate)? {
            return Ok(Some(candidate));
        }
        // 旧数据里 `public.x`/`main.x` 可能与裸名并存；只在对应 schema 位于路径中时回退。
        if matches!(schema.as_str(), "public" | "main") {
            let legacy = format!("{schema}.{name}");
            if relation_exists(tx, &legacy)? {
                return Ok(Some(legacy));
            }
        }
    }
    Ok(None)
}

fn resolve_relation_write(tx: &dyn ReadTransaction, name: &str) -> Result<String> {
    if let Some((schema, _)) = name.split_once('.') {
        if is_foreign_temp_schema(schema) {
            return Err(Error::sql(
                "3F000",
                format!("schema \"{schema}\" does not exist"),
            ));
        }
    }
    if name.contains('.') {
        let canonical = canonical_relation_name(name);
        ensure_schema(tx, &canonical)?;
        return Ok(canonical);
    }
    for schema in search_path() {
        // 会话临时 schema 永远不是持久对象的创建目标（PG 同）。
        if schema.starts_with("pg_temp_") {
            continue;
        }
        if matches!(schema.as_str(), "public" | "main") {
            return Ok(name.to_string());
        }
        if catalog::get_schema(tx, &schema)?.is_some() {
            return Ok(format!("{schema}.{name}"));
        }
    }
    Err(Error::sql(
        "3F000",
        "no schema has been selected to create in",
    ))
}
use std::time::Instant;

use bigdecimal::{BigDecimal, RoundingMode, ToPrimitive, Zero};
use dayudb_catalog::{
    self as catalog, ArrayKind, CheckConstraint, ColumnType, ForeignKey, Grant, Index,
    IndexColumn as CatalogIndexColumn, PartitionKind, PolicyCommand, Privilege, ReferentialAction,
    Sequence, Table, TriggerEvent, TriggerTiming, UniqueConstraint, View,
};
use dayudb_encoding::{decode_revisioned, encode_key, encode_revisioned, encode_row, KeyPart};
use dayudb_storage::{Engine, KeyIter, KeyRange, KvPair, ReadTransaction, WriteTransaction};
use regex::Regex;

use crate::ast::{
    AlterTableAction, BinOp, CheckDef, ColumnDef, Expr, ForeignDef, FromItem, IndexColumnDef,
    JoinKind, LikeClause, MergeWhen, OnConflict, OrderBy, Overriding, PartitionBounds, Query,
    QueryBody, Select, SelectItem, SetOp, Statement, UnOp, UniqueDef,
};
use crate::value::{
    add_interval, array_literal, coerce_numeric, parse_array_literal, parse_interval,
};
use crate::{ColumnInfo, DeclaredColumn, Error, QueryResult, Result, Value};

const ROW_TYPE: u8 = 2;

thread_local! {
    /// 当前线程正在执行的语句的截止时间；`statement_timeout` 的实现点。
    static STATEMENT_DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// 语句级 deadline 的作用域守卫；嵌套调用（触发器/视图）共享外层 deadline。
pub(crate) struct DeadlineGuard(Option<Instant>);

impl DeadlineGuard {
    pub(crate) fn new(deadline: Option<Instant>) -> Self {
        let previous = STATEMENT_DEADLINE.with(|slot| slot.replace(deadline));
        Self(previous)
    }
}

impl Drop for DeadlineGuard {
    fn drop(&mut self) {
        STATEMENT_DEADLINE.with(|slot| slot.set(self.0));
    }
}

/// 检查语句是否超时；过期返回 `57014`。
pub(crate) fn check_deadline() -> Result<()> {
    let expired = STATEMENT_DEADLINE
        .with(|slot| slot.get())
        .is_some_and(|deadline| Instant::now() >= deadline);
    if expired {
        return Err(Error::sql(
            "57014",
            "canceling statement due to statement timeout",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ColumnMeta {
    pub qualifier: Option<String>,
    pub name: String,
    pub ty: ColumnType,
    pub declared: crate::DeclaredColumn,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Relation {
    pub columns: Vec<ColumnMeta>,
    pub rows: Vec<Vec<Value>>,
    pub keys: Vec<Vec<u8>>,
}

/// 执行期共享状态：引擎、序列锁、会话 currval、视图展开栈。
pub struct ExecContext {
    engine: Arc<dyn Engine>,
    pub currval: HashMap<String, i64>,
    view_stack: Vec<String>,
    user: String,
    trigger_depth: usize,
    /// 最近一条语句从存储读取的行数（诊断用）。
    pub(crate) scanned_rows: u64,
    /// 当前查询作用域内的 CTE；每次引用重新执行。
    pub(crate) ctes: Vec<(String, crate::ast::Cte)>,
    /// 已物化的 CTE（递归 CTE 求值结果）；`cte_relation` 优先查这里。
    pub(crate) materialized_ctes: Vec<(String, Relation)>,
    /// 正在执行的 CTE（检测自引用）。
    active_ctes: Vec<String>,
    /// 登录用户（`session_user`）；`user` 是当前角色（`current_user`）。
    pub(crate) session_user: Option<String>,
    /// `CREATE TEMP TABLE` 使用的会话私有 schema（`pg_temp_<pid>`）。
    pub(crate) temp_schema: Option<String>,
    /// 单表父表查询的 `WHERE`：用于分区裁剪（`(规范化表名, 过滤条件)`）。
    pub(crate) partition_prune: Option<(String, Expr)>,
    /// 查询/函数递归深度；防止无限递归把进程栈打爆。
    query_depth: usize,
    /// 当前会话参数快照，供 `current_setting` 读取。
    pub(crate) settings: HashMap<String, String>,
}

impl ExecContext {
    #[must_use]
    pub fn new(engine: Arc<dyn Engine>) -> Self {
        Self {
            engine,
            currval: HashMap::new(),
            view_stack: Vec::new(),
            user: catalog::BOOTSTRAP_USER.to_string(),
            trigger_depth: 0,
            scanned_rows: 0,
            ctes: Vec::new(),
            materialized_ctes: Vec::new(),
            active_ctes: Vec::new(),
            session_user: None,
            temp_schema: None,
            partition_prune: None,
            query_depth: 0,
            settings: HashMap::new(),
        }
    }

    #[must_use]
    pub fn user(&self) -> &str {
        &self.user
    }

    pub fn set_user(&mut self, user: impl Into<String>) {
        self.user = user.into();
    }

    pub(crate) fn set_settings(&mut self, settings: HashMap<String, String>) {
        self.settings = settings;
    }

    /// 内置 `dayudb` 与 `CREATE ROLE ... SUPERUSER` 创建的角色都是超级用户。
    pub(crate) fn is_superuser(&self, tx: &dyn ReadTransaction) -> Result<bool> {
        if self.user == catalog::BOOTSTRAP_USER {
            return Ok(true);
        }
        Ok(catalog::get_role(tx, &self.user)?.is_some_and(|role| role.superuser))
    }

    pub(crate) fn can_create_role(&self, tx: &dyn ReadTransaction) -> Result<bool> {
        if self.is_superuser(tx)? {
            return Ok(true);
        }
        Ok(catalog::get_role(tx, &self.user)?.is_some_and(|role| role.createrole))
    }

    pub(crate) fn can_create_db(&self, tx: &dyn ReadTransaction) -> Result<bool> {
        if self.is_superuser(tx)? {
            return Ok(true);
        }
        Ok(catalog::get_role(tx, &self.user)?.is_some_and(|role| role.createdb))
    }

    fn nextval(&mut self, name: &str) -> Result<i64> {
        let _guard = SEQUENCE_LOCK.lock().expect("sequence lock poisoned");
        let mut tx = self.engine.begin_write()?;
        let name = resolve_sequence_read(&*tx, name)?;
        let name = name.as_str();
        let mut sequence = catalog::get_sequence(&*tx, name)?
            .ok_or_else(|| Error::sql("42P01", format!("sequence \"{name}\" does not exist")))?;
        let next = if !sequence.called {
            sequence.start
        } else {
            sequence
                .current
                .checked_add(sequence.increment)
                .ok_or_else(|| Error::sql("55000", "sequence out of range"))?
        };
        let next = if next > sequence.max || next < sequence.min {
            if sequence.cycle {
                if sequence.increment > 0 {
                    sequence.min
                } else {
                    sequence.max
                }
            } else {
                return Err(Error::sql(
                    "55000",
                    format!("sequence \"{name}\" is out of range"),
                ));
            }
        } else {
            next
        };
        sequence.current = next;
        sequence.called = true;
        catalog::put_sequence(&mut *tx, &sequence)?;
        tx.commit()?;
        self.currval.insert(name.to_string(), next);
        Ok(next)
    }

    fn setval(&mut self, name: &str, value: i64) -> Result<i64> {
        let _guard = SEQUENCE_LOCK.lock().expect("sequence lock poisoned");
        let mut tx = self.engine.begin_write()?;
        let name = resolve_sequence_read(&*tx, name)?;
        let name = name.as_str();
        let mut sequence = catalog::get_sequence(&*tx, name)?
            .ok_or_else(|| Error::sql("42P01", format!("sequence \"{name}\" does not exist")))?;
        sequence.current = value;
        sequence.called = true;
        catalog::put_sequence(&mut *tx, &sequence)?;
        tx.commit()?;
        self.currval.insert(name.to_string(), value);
        Ok(value)
    }
}

struct Env<'a> {
    columns: &'a [ColumnMeta],
    row: &'a [Value],
    outer: Option<&'a Env<'a>>,
}

impl<'a> Env<'a> {
    fn find_local(&self, name: &str) -> Result<Option<(usize, &'a ColumnMeta)>> {
        if let Some((qualifier, column)) = name.split_once('.') {
            return Ok(self.columns.iter().enumerate().find(|(_, meta)| {
                meta.name == column && meta.qualifier.as_deref() == Some(qualifier)
            }));
        }
        let matches: Vec<(usize, &ColumnMeta)> = self
            .columns
            .iter()
            .enumerate()
            .filter(|(_, meta)| meta.name == name)
            .collect();
        match matches.len() {
            0 => Ok(None),
            1 => Ok(Some(matches[0])),
            _ => Err(Error::sql(
                "42702",
                format!("column reference \"{name}\" is ambiguous"),
            )),
        }
    }

    fn value(&self, name: &str) -> Result<&'a Value> {
        if let Some((index, _)) = self.find_local(name)? {
            return Ok(&self.row[index]);
        }
        match self.outer {
            Some(outer) => outer.value(name),
            None => {
                if let Some((qualifier, column)) = name.split_once('.') {
                    if let Some(meta) = self
                        .columns
                        .iter()
                        .find(|meta| meta.name == column && meta.qualifier.is_some())
                    {
                        let alias = meta.qualifier.as_deref().unwrap_or_default();
                        return Err(Error::sql(
                            "42P01",
                            format!(
                                "invalid reference to FROM-clause entry for table \"{qualifier}\""
                            ),
                        )
                        .with_hint(format!(
                            "Perhaps you meant to reference the table alias \"{alias}\"."
                        )));
                    }
                }
                Err(Error::sql(
                    "42703",
                    format!("column \"{name}\" does not exist"),
                ))
            }
        }
    }

    fn type_of(&self, name: &str) -> Result<ColumnType> {
        if let Some((_, meta)) = self.find_local(name)? {
            return Ok(meta.ty);
        }
        match self.outer {
            Some(outer) => outer.type_of(name),
            None => Err(Error::sql(
                "42703",
                format!("column \"{name}\" does not exist"),
            )),
        }
    }
}

// ---------------------------------------------------------------------------
// 查询执行
// ---------------------------------------------------------------------------

pub(crate) fn execute_query(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    query: &Query,
    params: &[Value],
) -> Result<Relation> {
    execute_query_inner(rt, ctx, query, params, None)
}

#[inline(never)]
fn execute_query_inner(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    query: &Query,
    params: &[Value],
    outer: Option<&Env<'_>>,
) -> Result<Relation> {
    if ctx.query_depth >= 16 {
        return Err(Error::sql("54001", "stack depth limit exceeded"));
    }
    ctx.query_depth += 1;
    let result = execute_query_scoped(rt, ctx, query, params, outer);
    ctx.query_depth -= 1;
    result
}

fn execute_query_scoped(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    query: &Query,
    params: &[Value],
    outer: Option<&Env<'_>>,
) -> Result<Relation> {
    if query.with.is_empty() {
        return execute_query_body(rt, ctx, query, params, outer);
    }
    let saved = ctx.ctes.len();
    let saved_materialized = ctx.materialized_ctes.len();
    for cte in &query.with {
        // `WITH RECURSIVE` 里只有真的自引用的 CTE 才物化求值；其余保持惰性。
        if cte.recursive && count_query_references(&cte.query, &cte.name) > 0 {
            let relation = evaluate_recursive_cte(rt, ctx, cte, params, outer)?;
            ctx.materialized_ctes.push((cte.name.clone(), relation));
        } else {
            ctx.ctes.push((cte.name.clone(), cte.clone()));
        }
    }
    let result = execute_query_body(rt, ctx, query, params, outer);
    ctx.ctes.truncate(saved);
    ctx.materialized_ctes.truncate(saved_materialized);
    result
}

/// 递归 CTE 的迭代/行数上限：与生成函数同量级，超限 `54001`。
const RECURSIVE_ITERATION_LIMIT: usize = 1000;
const RECURSIVE_ROW_LIMIT: usize = 1_000_000;

/// 把递归 CTE 的查询体拆成 `UNION [ALL]` 链；`INTERSECT`/`EXCEPT` 与混合 ALL 拒绝。
fn flatten_union_terms<'a>(
    query: &'a Query,
    terms: &mut Vec<&'a Query>,
    all: &mut Option<bool>,
) -> Result<()> {
    match &query.body {
        QueryBody::SetOp {
            op: SetOp::Union,
            all: term_all,
            left,
            right,
        } => {
            if let Some(previous) = *all {
                if previous != *term_all {
                    return Err(Error::sql(
                        "0A000",
                        "mixing UNION and UNION ALL in a recursive CTE is not supported",
                    ));
                }
            }
            *all = Some(*term_all);
            flatten_union_terms(left, terms, all)?;
            flatten_union_terms(right, terms, all)?;
            Ok(())
        }
        QueryBody::SetOp { .. } => Err(Error::sql(
            "0A000",
            "recursive CTE requires UNION or UNION ALL",
        )),
        _ => {
            terms.push(query);
            Ok(())
        }
    }
}

/// 不动点求值：`result = 非递归项`，然后反复把 CTE 绑定到上一轮增量求递归项。
fn evaluate_recursive_cte(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    cte: &crate::ast::Cte,
    params: &[Value],
    outer: Option<&Env<'_>>,
) -> Result<Relation> {
    if cte.query.limit.is_some() || cte.query.offset.is_some() {
        return Err(Error::sql(
            "0A000",
            "LIMIT/OFFSET in a recursive CTE is not supported",
        ));
    }
    let mut terms: Vec<&Query> = Vec::new();
    let mut all = None;
    flatten_union_terms(&cte.query, &mut terms, &mut all)?;
    let Some(all) = all else {
        return Err(Error::sql(
            "0A000",
            "recursive CTE requires UNION or UNION ALL",
        ));
    };
    let recursive_terms: Vec<usize> = terms
        .iter()
        .enumerate()
        .filter(|(_, term)| count_query_references(term, &cte.name) > 0)
        .map(|(index, _)| index)
        .collect();
    if recursive_terms.len() != 1 {
        return Err(Error::sql(
            "0A000",
            "recursive CTE must reference itself in exactly one UNION term",
        ));
    }
    let recursive_index = recursive_terms[0];
    if count_query_references(terms[recursive_index], &cte.name) > 1 {
        return Err(Error::sql(
            "0A000",
            "recursive reference to the CTE must not appear more than once",
        ));
    }

    // 非递归项（可以有多项）：列定义以第一个非递归项为准。
    let mut columns: Option<Vec<ColumnMeta>> = None;
    let mut accumulated: Vec<Vec<Value>> = Vec::new();
    for (index, term) in terms.iter().enumerate() {
        if index == recursive_index {
            continue;
        }
        let relation = execute_query_inner(rt, ctx, term, params, outer)?;
        if columns.is_none() {
            columns = Some(relation.columns.clone());
        }
        accumulated.extend(relation.rows);
    }
    let Some(mut columns) = columns else {
        return Err(Error::sql(
            "42P19",
            "recursive query must have a non-recursive term",
        ));
    };
    if let Some(names) = &cte.columns {
        if names.len() != columns.len() {
            return Err(Error::sql(
                "42601",
                format!(
                    "WITH query \"{}\" has {} columns available but {} columns specified",
                    cte.name,
                    columns.len(),
                    names.len()
                ),
            ));
        }
        for (column, name) in columns.iter_mut().zip(names) {
            column.name = name.clone();
        }
    }
    if !all {
        dedupe_rows(&mut accumulated);
    }

    let mut working = accumulated.clone();
    let mut iterations = 0usize;
    while !working.is_empty() {
        iterations += 1;
        if iterations > RECURSIVE_ITERATION_LIMIT {
            return Err(Error::sql(
                "54001",
                format!(
                    "recursive query \"{}\" exceeded {} iterations",
                    cte.name, RECURSIVE_ITERATION_LIMIT
                ),
            ));
        }
        let bound = Relation {
            columns: columns.clone(),
            rows: working.clone(),
            keys: Vec::new(),
        };
        ctx.materialized_ctes.push((cte.name.clone(), bound));
        let evaluated = execute_query_inner(rt, ctx, terms[recursive_index], params, outer);
        ctx.materialized_ctes.pop();
        let relation = evaluated?;
        if relation.columns.len() != columns.len() {
            return Err(Error::sql(
                "42601",
                "each UNION query must have the same number of columns",
            ));
        }
        let mut batch = relation.rows;
        if !all {
            // UNION：与历史结果去重，批内也去重。
            batch.retain(|row| !accumulated.contains(row));
            dedupe_rows(&mut batch);
        }
        if batch.is_empty() {
            break;
        }
        accumulated.extend(batch.iter().cloned());
        if accumulated.len() > RECURSIVE_ROW_LIMIT {
            return Err(Error::sql(
                "54001",
                format!(
                    "recursive query \"{}\" exceeded {} rows",
                    cte.name, RECURSIVE_ROW_LIMIT
                ),
            ));
        }
        working = batch;
    }

    let mut relation = Relation {
        columns,
        rows: accumulated,
        keys: Vec::new(),
    };
    if !cte.query.order_by.is_empty() {
        sort_relation(&mut relation, &cte.query.order_by, params, None)?;
    }
    Ok(relation)
}

fn dedupe_rows(rows: &mut Vec<Vec<Value>>) {
    let mut seen: Vec<Vec<Value>> = Vec::new();
    rows.retain(|row| {
        if seen.contains(row) {
            false
        } else {
            seen.push(row.clone());
            true
        }
    });
}

/// 查询体里对某个关系名的引用次数（含子查询/表达式里的子查询）。
fn count_query_references(query: &Query, name: &str) -> usize {
    match &query.body {
        QueryBody::Select(select) => count_select_references(select, name),
        QueryBody::Values(rows) => rows
            .iter()
            .flatten()
            .map(|expr| count_expr_references(expr, name))
            .sum(),
        QueryBody::SetOp { left, right, .. } => {
            count_query_references(left, name) + count_query_references(right, name)
        }
        QueryBody::Nested(inner) => count_query_references(inner, name),
    }
}

fn count_select_references(select: &Select, name: &str) -> usize {
    let from = select
        .from
        .as_ref()
        .map_or(0, |item| count_from_references(item, name));
    let filter = select
        .filter
        .as_ref()
        .map_or(0, |expr| count_expr_references(expr, name));
    let group = select
        .group_by
        .iter()
        .map(|expr| count_expr_references(expr, name))
        .sum::<usize>();
    let having = select
        .having
        .as_ref()
        .map_or(0, |expr| count_expr_references(expr, name));
    let items = select
        .items
        .iter()
        .map(|item| match item {
            SelectItem::Expr(expr, _) => count_expr_references(expr, name),
            _ => 0,
        })
        .sum::<usize>();
    from + filter + group + having + items
}

fn count_from_references(item: &FromItem, name: &str) -> usize {
    match item {
        FromItem::Table { name: table, .. } => {
            usize::from(canonical_relation_name(table) == name || table == name)
        }
        FromItem::Derived { query, .. } => count_query_references(query, name),
        FromItem::Function { args, .. } => args
            .iter()
            .map(|arg| count_expr_references(arg, name))
            .sum(),
        FromItem::Join {
            left, right, on, ..
        } => {
            count_from_references(left, name)
                + count_from_references(right, name)
                + on.as_ref()
                    .map_or(0, |expr| count_expr_references(expr, name))
        }
    }
}

fn count_expr_references(expr: &Expr, name: &str) -> usize {
    match expr {
        Expr::Subquery(query) | Expr::Exists(query) => count_query_references(query, name),
        Expr::InSubquery { expr, query, .. } => {
            count_expr_references(expr, name) + count_query_references(query, name)
        }
        Expr::At(inner, _)
        | Expr::Variadic(inner)
        | Expr::Unary(_, inner)
        | Expr::IsNull(inner, _)
        | Expr::IsTruth(inner, _, _)
        | Expr::Cast(inner, _) => count_expr_references(inner, name),
        Expr::Index(base, index) => {
            count_expr_references(base, name) + count_expr_references(index, name)
        }
        Expr::Binary(_, left, right) => {
            count_expr_references(left, name) + count_expr_references(right, name)
        }
        Expr::Func { args, order_by, .. } => {
            args.iter()
                .map(|arg| count_expr_references(arg, name))
                .sum::<usize>()
                + order_by
                    .iter()
                    .map(|order| count_expr_references(&order.expr, name))
                    .sum::<usize>()
        }
        Expr::Window(spec) => {
            spec.args
                .iter()
                .map(|arg| count_expr_references(arg, name))
                .sum::<usize>()
                + spec
                    .partition_by
                    .iter()
                    .map(|arg| count_expr_references(arg, name))
                    .sum::<usize>()
                + spec
                    .order_by
                    .iter()
                    .map(|order| count_expr_references(&order.expr, name))
                    .sum::<usize>()
        }
        Expr::InList { expr, list, .. } => {
            count_expr_references(expr, name)
                + list
                    .iter()
                    .map(|item| count_expr_references(item, name))
                    .sum::<usize>()
        }
        Expr::Case {
            operand,
            branches,
            else_expr,
        } => {
            operand
                .as_deref()
                .map_or(0, |expr| count_expr_references(expr, name))
                + branches
                    .iter()
                    .map(|(when, then)| {
                        count_expr_references(when, name) + count_expr_references(then, name)
                    })
                    .sum::<usize>()
                + else_expr
                    .as_deref()
                    .map_or(0, |expr| count_expr_references(expr, name))
        }
        _ => 0,
    }
}

/// CTE 解析：命中当前作用域时执行其查询（每次引用重新执行）。
fn cte_relation(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    name: &str,
    alias: Option<&str>,
    params: &[Value],
) -> Result<Option<Relation>> {
    // 递归 CTE 已经物化：直接返回副本并套用引用处的限定符/列别名。
    if let Some(position) = ctx
        .materialized_ctes
        .iter()
        .rposition(|(cte_name, _)| cte_name == name)
    {
        let mut relation = ctx.materialized_ctes[position].1.clone();
        for column in &mut relation.columns {
            column.qualifier = Some(alias.unwrap_or(name).to_string());
        }
        // 引用处的 `AS x(a, b)` 列别名只影响本次引用。
        if let Some(alias) = alias {
            for column in &mut relation.columns {
                column.qualifier = Some(alias.to_string());
            }
        }
        return Ok(Some(relation));
    }
    let Some(position) = ctx.ctes.iter().rposition(|(cte_name, _)| cte_name == name) else {
        return Ok(None);
    };
    if ctx.active_ctes.iter().any(|active| active == name) {
        return Err(Error::sql(
            "42P01",
            format!("relation \"{name}\" does not exist"),
        ));
    }
    let cte = ctx.ctes[position].1.clone();
    ctx.active_ctes.push(name.to_string());
    let result = execute_query_inner(rt, ctx, &cte.query, params, None);
    ctx.active_ctes.pop();
    let mut relation = result?;
    if let Some(columns) = &cte.columns {
        if columns.len() != relation.columns.len() {
            return Err(Error::sql(
                "42601",
                format!(
                    "WITH query \"{name}\" has {} columns available but {} columns specified",
                    relation.columns.len(),
                    columns.len()
                ),
            ));
        }
        for (column, alias_name) in relation.columns.iter_mut().zip(columns) {
            column.name = alias_name.clone();
        }
    }
    let qualifier = alias.unwrap_or(name).to_string();
    for column in &mut relation.columns {
        column.qualifier = Some(qualifier.clone());
    }
    Ok(Some(relation))
}

fn execute_query_body(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    query: &Query,
    params: &[Value],
    outer: Option<&Env<'_>>,
) -> Result<Relation> {
    let mut relation = match &query.body {
        QueryBody::Select(select) => execute_select(rt, ctx, select, query, params, outer)?,
        QueryBody::Values(rows) => execute_values(rows, ctx, params, outer)?,
        QueryBody::Nested(inner) => execute_query_inner(rt, ctx, inner, params, outer)?,
        QueryBody::SetOp {
            op,
            all,
            left,
            right,
        } => {
            let left = execute_query_inner(rt, ctx, left, params, outer)?;
            let right = execute_query_inner(rt, ctx, right, params, outer)?;
            set_operation(*op, *all, left, right)?
        }
    };

    if !matches!(query.body, QueryBody::Select(_)) {
        sort_relation(&mut relation, &query.order_by, params, None)?;
        apply_limit(&mut relation, query.limit, query.offset);
    }
    Ok(relation)
}

pub(crate) fn eval_constant(
    engine: Arc<dyn Engine>,
    expr: &Expr,
    params: &[Value],
) -> Result<Value> {
    let mut ctx = ExecContext::new(engine);
    let env = Env {
        columns: &[],
        row: &[],
        outer: None,
    };
    eval(expr, &env, &mut ctx, params)
}

fn execute_values(
    rows: &[Vec<Expr>],
    ctx: &mut ExecContext,
    params: &[Value],
    outer: Option<&Env<'_>>,
) -> Result<Relation> {
    let width = rows.first().map_or(0, Vec::len);
    let mut output_rows = Vec::with_capacity(rows.len());
    for row in rows {
        if row.len() != width {
            return Err(Error::sql(
                "42601",
                "VALUES lists must all be the same length",
            ));
        }
        let env = Env {
            columns: &[],
            row: &[],
            outer,
        };
        output_rows.push(
            row.iter()
                .map(|expr| eval(expr, &env, ctx, params))
                .collect::<Result<Vec<_>>>()?,
        );
    }
    let mut columns = Vec::with_capacity(width);
    for index in 0..width {
        let ty = rows
            .first()
            .and_then(|row| row.get(index))
            .map_or(Ok(ColumnType::Text), |expr| {
                static_type(expr, &[], params, None)
            })?;
        columns.push(ColumnMeta {
            qualifier: None,
            name: format!("column{}", index + 1),
            ty,
            declared: DeclaredColumn::default(),
        });
    }
    Ok(Relation {
        columns,
        rows: output_rows,
        keys: Vec::new(),
    })
}

#[allow(clippy::too_many_arguments)]
/// 投影后的一行：输出值、`ORDER BY` 键、行键、`DISTINCT ON` 键。
type ProjectedRow = (Vec<Value>, Vec<Value>, Vec<u8>, Vec<Value>);

/// 单个 `ORDER BY` 项的比较：实现 PostgreSQL 的 NULL 默认顺序
/// （`ASC` → NULLS LAST，`DESC` → NULLS FIRST）与显式 `NULLS FIRST/LAST`。
fn compare_order_value(spec: &OrderBy, left: &Value, right: &Value) -> Ordering {
    let nulls_first = spec.nulls_first.unwrap_or(spec.desc);
    match (left.is_null(), right.is_null()) {
        (true, true) => Ordering::Equal,
        (true, false) => {
            if nulls_first {
                Ordering::Less
            } else {
                Ordering::Greater
            }
        }
        (false, true) => {
            if nulls_first {
                Ordering::Greater
            } else {
                Ordering::Less
            }
        }
        (false, false) => {
            let ordering = left.compare(right).unwrap_or(Ordering::Equal);
            if spec.desc {
                ordering.reverse()
            } else {
                ordering
            }
        }
    }
}

fn compare_order_keys(order_by: &[OrderBy], left: &[Value], right: &[Value]) -> Ordering {
    for (index, spec) in order_by.iter().enumerate() {
        let ordering = compare_order_value(spec, &left[index], &right[index]);
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    Ordering::Equal
}

/// 把 `ORDER BY` / `DISTINCT ON` 的表达式解析成值：位置序号、输出列名，或对源行求值。
fn reference_value(
    expr: &Expr,
    values: &[Value],
    output_columns: &[ColumnMeta],
    env: &Env<'_>,
    aggs: Option<&HashMap<String, Value>>,
    ctx: &mut ExecContext,
    params: &[Value],
) -> Result<Value> {
    if let Expr::Literal(Value::BigInt(position)) = expr {
        let index = ordinal_index(*position, values.len()).ok_or_else(|| {
            Error::sql(
                "42P10",
                format!("position {position} is not in select list"),
            )
        })?;
        return Ok(values[index].clone());
    }
    if let Expr::Column(name) = expr {
        if let Some(index) = output_columns
            .iter()
            .position(|column| &column.name == name)
        {
            return Ok(values[index].clone());
        }
    }
    match aggs {
        Some(aggs) => eval_with_aggs(expr, env, aggs, ctx, params),
        None => eval(expr, env, ctx, params),
    }
}

/// `ORDER BY` / `DISTINCT ON` 表达式在输出列表中的标签（用于 DISTINCT ON 的匹配校验）。
fn reference_label(expr: &Expr, output_columns: &[ColumnMeta]) -> String {
    if let Expr::Literal(Value::BigInt(position)) = expr {
        if let Some(index) = ordinal_index(*position, output_columns.len()) {
            return output_columns[index].name.clone();
        }
    }
    expression_label(expr)
}

/// 窗口函数的 `OVER (PARTITION BY ... ORDER BY ...)` 规格（解包 `Expr::At`）。
fn window_spec(expr: &Expr) -> Option<&crate::ast::WindowSpec> {
    match expr {
        Expr::Window(spec) => Some(spec),
        Expr::At(inner, _) => window_spec(inner),
        _ => None,
    }
}

/// 在投影前把窗口函数求值成隐藏列（`\u{1}windowN`），并把 select item 改写成列引用。
///
/// 只支持「窗口套行」：`SELECT dept, sum(v) OVER (PARTITION BY dept)`。
/// 窗口套聚合（`rank() OVER (ORDER BY sum(v))`）需要先算聚合再算窗口，返回 `0A000`。
fn prepare_windows<'a>(
    select: &'a Select,
    from: &mut Relation,
    rows: &mut [Vec<Value>],
    ctx: &mut ExecContext,
    params: &[Value],
    outer: Option<&Env<'_>>,
    aggregate: bool,
) -> Result<(std::borrow::Cow<'a, Select>, usize)> {
    let mut specs: Vec<(usize, crate::ast::WindowSpec)> = Vec::new();
    for (index, item) in select.items.iter().enumerate() {
        if let SelectItem::Expr(expr, _) = item {
            if let Some(spec) = window_spec(expr) {
                specs.push((index, spec.clone()));
            }
        }
    }
    let visible = from.columns.len();
    if specs.is_empty() {
        return Ok((std::borrow::Cow::Borrowed(select), visible));
    }
    if aggregate {
        return Err(Error::sql(
            "0A000",
            "window functions over aggregate results are not supported",
        ));
    }
    let mut rewritten = select.clone();
    for (index, spec) in specs {
        // 帧的合法性在分析期判定（与是否有行无关）。
        if let Some(frame) = &spec.frame {
            validate_window_frame(frame, &spec.order_by, &from.columns, params)?;
        }
        let values = window_values(&spec, rows, &from.columns, ctx, params, outer)?;
        let name = format!("\u{1}window{index}");
        let ty = static_type(
            &Expr::Window(Box::new(spec.clone())),
            &from.columns,
            params,
            None,
        )?;
        from.columns.push(ColumnMeta {
            qualifier: None,
            name: name.clone(),
            ty,
            declared: DeclaredColumn::default(),
        });
        for (row, value) in rows.iter_mut().zip(values) {
            row.push(value);
        }
        // 输出列名沿用原表达式标签（`row_number` / `sum` 等），不能泄漏隐藏列名。
        let alias = match &select.items[index] {
            SelectItem::Expr(_, Some(alias)) => Some(alias.clone()),
            SelectItem::Expr(expr, None) => Some(expression_label(expr)),
            _ => None,
        };
        rewritten.items[index] = SelectItem::Expr(Expr::Column(name), alias);
    }
    Ok((std::borrow::Cow::Owned(rewritten), visible))
}

fn window_values(
    spec: &crate::ast::WindowSpec,
    rows: &[Vec<Value>],
    columns: &[ColumnMeta],
    ctx: &mut ExecContext,
    params: &[Value],
    outer: Option<&Env<'_>>,
) -> Result<Vec<Value>> {
    let aggregate = matches!(
        spec.name.as_str(),
        "count"
            | "sum"
            | "avg"
            | "min"
            | "max"
            | "array_agg"
            | "string_agg"
            | "bool_and"
            | "bool_or"
    );
    if !aggregate && !matches!(spec.name.as_str(), "row_number" | "rank" | "dense_rank") {
        return Err(Error::sql(
            "42883",
            format!("window function {} does not exist", spec.name),
        ));
    }
    let mut out = vec![Value::Null; rows.len()];
    // PARTITION BY：按分区键分组，保持首次出现顺序。
    let mut partitions: Vec<(Vec<Value>, Vec<usize>)> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let env = Env {
            columns,
            row,
            outer,
        };
        let key = spec
            .partition_by
            .iter()
            .map(|expr| eval(expr, &env, ctx, params))
            .collect::<Result<Vec<_>>>()?;
        match partitions.iter_mut().find(|(existing, _)| *existing == key) {
            Some((_, members)) => members.push(index),
            None => partitions.push((key, vec![index])),
        }
    }
    for (_, members) in partitions {
        let mut ordered: Vec<(Vec<Value>, usize)> = Vec::with_capacity(members.len());
        for index in &members {
            let row = &rows[*index];
            let env = Env {
                columns,
                row,
                outer,
            };
            let key = spec
                .order_by
                .iter()
                .map(|order| eval(&order.expr, &env, ctx, params))
                .collect::<Result<Vec<_>>>()?;
            ordered.push((key, *index));
        }
        if !spec.order_by.is_empty() {
            ordered.sort_by(|left, right| compare_order_keys(&spec.order_by, &left.0, &right.0));
        }
        let len = ordered.len();
        if len == 0 {
            continue;
        }
        // 参数值每行只求一次；帧是前缀切片。
        let arg_values: Vec<Value> = if aggregate {
            let mut values = Vec::with_capacity(len);
            for (_, index) in &ordered {
                let row = &rows[*index];
                let env = Env {
                    columns,
                    row,
                    outer,
                };
                values.push(if spec.star {
                    Value::BigInt(1)
                } else if let Some(arg) = spec.args.first() {
                    eval(arg, &env, ctx, params)?
                } else {
                    Value::Null
                });
            }
            values
        } else {
            Vec::new()
        };
        // peer 组：默认帧是 RANGE UNBOUNDED PRECEDING .. CURRENT ROW（含 peers）。
        let mut peer_start = vec![0usize; len];
        let mut peer_end = vec![len - 1; len];
        let mut dense_rank = vec![1i64; len];
        let mut group_of = vec![0usize; len];
        if !spec.order_by.is_empty() {
            let mut start = 0usize;
            let mut group = 0usize;
            for position in 0..len {
                if position > 0
                    && compare_order_keys(
                        &spec.order_by,
                        &ordered[position - 1].0,
                        &ordered[position].0,
                    ) != Ordering::Equal
                {
                    start = position;
                    group += 1;
                }
                peer_start[position] = start;
                group_of[position] = group;
                dense_rank[position] = group as i64 + 1;
            }
            let mut end = 0usize;
            for position in 0..len {
                if end < position {
                    end = position;
                }
                while end + 1 < len
                    && compare_order_keys(&spec.order_by, &ordered[end + 1].0, &ordered[position].0)
                        == Ordering::Equal
                {
                    end += 1;
                }
                peer_end[position] = end;
            }
        }
        // 显式帧：算出每个位置的 [start, end]；`start > end` 表示空帧。
        let frames = match spec.frame {
            Some(frame) => window_frames(
                &frame,
                &spec.order_by,
                &ordered,
                &peer_start,
                &peer_end,
                &group_of,
            )?,
            None => None,
        };
        for position in 0..len {
            let row_index = ordered[position].1;
            out[row_index] = match spec.name.as_str() {
                "row_number" => Value::BigInt(position as i64 + 1),
                "rank" => Value::BigInt(peer_start[position] as i64 + 1),
                "dense_rank" => Value::BigInt(dense_rank[position]),
                _ => match &frames {
                    Some(frames) => match frames[position] {
                        Some((start, end)) => {
                            aggregate_from_values(&spec.name, &arg_values[start..=end], &[])?
                        }
                        None => aggregate_from_values(&spec.name, &[], &[])?,
                    },
                    None => {
                        aggregate_from_values(&spec.name, &arg_values[..=peer_end[position]], &[])?
                    }
                },
            };
        }
    }
    Ok(out)
}

/// 帧子句的分析期校验：`RANGE` 偏移帧要求恰好一个数值 `ORDER BY` 键。
fn validate_window_frame(
    frame: &crate::ast::WindowFrame,
    order_by: &[OrderBy],
    columns: &[ColumnMeta],
    params: &[Value],
) -> Result<()> {
    use crate::ast::{FrameBound, FrameUnits};
    let offset_needed = matches!(
        frame.start,
        FrameBound::Preceding(_) | FrameBound::Following(_)
    ) || matches!(
        frame.end,
        FrameBound::Preceding(_) | FrameBound::Following(_)
    );
    if frame.units != FrameUnits::Range || !offset_needed {
        return Ok(());
    }
    if order_by.len() != 1 {
        return Err(Error::sql(
            "0A000",
            "RANGE with offset PRECEDING/FOLLOWING requires exactly one ORDER BY column",
        ));
    }
    let ty = static_type(&order_by[0].expr, columns, params, None)?;
    if !matches!(
        ty,
        ColumnType::BigInt | ColumnType::Double | ColumnType::Numeric { .. }
    ) {
        return Err(Error::sql(
            "0A000",
            "RANGE offset frames require a numeric ORDER BY key",
        ));
    }
    Ok(())
}

/// 每个位置的帧区间；`None` 表示空帧。
type WindowFrameRanges = Vec<Option<(usize, usize)>>;

/// 显式窗口帧：逐位置的 `[start, end]` 下标；`None` 表示空帧，外层 `None` 表示整分区。
fn window_frames(
    frame: &crate::ast::WindowFrame,
    order_by: &[OrderBy],
    ordered: &[(Vec<Value>, usize)],
    peer_start: &[usize],
    peer_end: &[usize],
    group_of: &[usize],
) -> Result<Option<WindowFrameRanges>> {
    use crate::ast::{FrameBound, FrameUnits};
    let len = ordered.len();
    if len == 0 {
        return Ok(None);
    }
    // RANGE 的偏移帧需要恰好一个数值 ORDER BY 键。
    let offset_needed = matches!(
        frame.start,
        FrameBound::Preceding(_) | FrameBound::Following(_)
    ) || matches!(
        frame.end,
        FrameBound::Preceding(_) | FrameBound::Following(_)
    );
    if frame.units == FrameUnits::Range && offset_needed {
        if order_by.len() != 1 {
            return Err(Error::sql(
                "0A000",
                "RANGE with offset PRECEDING/FOLLOWING requires exactly one ORDER BY column",
            ));
        }
        if !ordered
            .iter()
            .all(|(keys, _)| frame_numeric(&keys[0]).is_some())
        {
            return Err(Error::sql(
                "0A000",
                "RANGE offset frames require a numeric ORDER BY key",
            ));
        }
    }

    // 每个 peer 组的首/尾位置，供 GROUPS 使用。
    let group_count = group_of[len - 1] + 1;
    let mut group_first = vec![0usize; group_count];
    let mut group_last = vec![0usize; group_count];
    for position in 0..len {
        let group = group_of[position];
        group_first[group] = peer_start[position];
        group_last[group] = peer_end[position];
    }

    let mut frames = Vec::with_capacity(len);
    for position in 0..len {
        let start = frame_start(
            frame.units,
            frame.start,
            position,
            order_by,
            ordered,
            peer_start,
            group_of,
            &group_first,
            group_count,
            len,
        )?;
        let end = frame_end(
            frame.units,
            frame.end,
            position,
            order_by,
            ordered,
            peer_end,
            group_of,
            &group_last,
            group_count,
        )?;
        frames.push(match (start, end) {
            (Some(start), Some(end)) if start <= end => Some((start, end)),
            _ => None,
        });
    }
    Ok(Some(frames))
}

fn frame_numeric(value: &Value) -> Option<bigdecimal::BigDecimal> {
    match value {
        Value::BigInt(number) => Some(bigdecimal::BigDecimal::from(*number)),
        Value::Numeric(number) => Some(number.clone()),
        Value::Double(number) => bigdecimal::BigDecimal::from_str(&number.to_string()).ok(),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn frame_start(
    units: crate::ast::FrameUnits,
    bound: crate::ast::FrameBound,
    position: usize,
    order_by: &[OrderBy],
    ordered: &[(Vec<Value>, usize)],
    peer_start: &[usize],
    group_of: &[usize],
    group_first: &[usize],
    group_count: usize,
    len: usize,
) -> Result<Option<usize>> {
    use crate::ast::{FrameBound, FrameUnits};
    Ok(Some(match (units, bound) {
        (_, FrameBound::UnboundedPreceding) => 0,
        (_, FrameBound::CurrentRow) => match units {
            FrameUnits::Rows => position,
            FrameUnits::Range | FrameUnits::Groups => peer_start[position],
        },
        // 起点 UNBOUNDED FOLLOWING 已在解析期拒绝。
        (_, FrameBound::UnboundedFollowing) => return Ok(None),
        (FrameUnits::Rows, FrameBound::Preceding(offset)) => {
            position.saturating_sub(offset as usize)
        }
        (FrameUnits::Rows, FrameBound::Following(offset)) => position
            .checked_add(offset as usize)
            .filter(|start| *start < len)
            .unwrap_or(len),
        (FrameUnits::Groups, FrameBound::Preceding(offset)) => {
            let target = group_of[position].saturating_sub(offset as usize);
            group_first[target.min(group_count.saturating_sub(1))]
        }
        (FrameUnits::Groups, FrameBound::Following(offset)) => {
            let target = group_of[position].saturating_add(offset as usize);
            if target >= group_count {
                len
            } else {
                group_first[target]
            }
        }
        (FrameUnits::Range, FrameBound::Preceding(offset)) => {
            range_start(order_by, ordered, position, offset, false)?
        }
        (FrameUnits::Range, FrameBound::Following(offset)) => {
            range_start(order_by, ordered, position, offset, true)?
        }
    }))
}

#[allow(clippy::too_many_arguments)]
fn frame_end(
    units: crate::ast::FrameUnits,
    bound: crate::ast::FrameBound,
    position: usize,
    order_by: &[OrderBy],
    ordered: &[(Vec<Value>, usize)],
    peer_end: &[usize],
    group_of: &[usize],
    group_last: &[usize],
    group_count: usize,
) -> Result<Option<usize>> {
    use crate::ast::{FrameBound, FrameUnits};
    Ok(Some(match (units, bound) {
        (_, FrameBound::UnboundedFollowing) => ordered.len().saturating_sub(1),
        (_, FrameBound::CurrentRow) => match units {
            FrameUnits::Rows => position,
            FrameUnits::Range | FrameUnits::Groups => peer_end[position],
        },
        // 终点 UNBOUNDED PRECEDING 已在解析期拒绝。
        (_, FrameBound::UnboundedPreceding) => return Ok(None),
        (FrameUnits::Rows, FrameBound::Following(offset)) => position
            .checked_add(offset as usize)
            .map(|end| end.min(ordered.len() - 1))
            .unwrap_or(ordered.len() - 1),
        (FrameUnits::Rows, FrameBound::Preceding(offset)) => {
            if offset as usize > position {
                return Ok(None);
            }
            position - offset as usize
        }
        (FrameUnits::Groups, FrameBound::Following(offset)) => {
            let target = group_of[position].saturating_add(offset as usize);
            group_last[target.min(group_count.saturating_sub(1))]
        }
        (FrameUnits::Groups, FrameBound::Preceding(offset)) => {
            let group = group_of[position];
            if offset as usize > group {
                return Ok(None);
            }
            group_last[group - offset as usize]
        }
        (FrameUnits::Range, FrameBound::Following(offset)) => {
            range_end(order_by, ordered, position, offset, true)?
        }
        (FrameUnits::Range, FrameBound::Preceding(offset)) => {
            range_end(order_by, ordered, position, offset, false)?
        }
    }))
}

/// `RANGE n PRECEDING/FOLLOWING` 的起始位置。
fn range_start(
    order_by: &[OrderBy],
    ordered: &[(Vec<Value>, usize)],
    position: usize,
    offset: i64,
    following: bool,
) -> Result<usize> {
    let desc = order_by[0].desc;
    let mut start = position;
    while start > 0 && range_within(ordered, start - 1, position, offset, following, desc)? {
        start -= 1;
    }
    Ok(start)
}

/// `RANGE n PRECEDING/FOLLOWING` 的结束位置。
fn range_end(
    order_by: &[OrderBy],
    ordered: &[(Vec<Value>, usize)],
    position: usize,
    offset: i64,
    following: bool,
) -> Result<usize> {
    let desc = order_by[0].desc;
    let mut end = position;
    while end + 1 < ordered.len()
        && range_within(ordered, end + 1, position, offset, following, desc)?
    {
        end += 1;
    }
    Ok(end)
}

/// 候选行是否落在「当前行的 RANGE n PRECEDING/FOLLOWING」边界内。
fn range_within(
    ordered: &[(Vec<Value>, usize)],
    candidate: usize,
    current: usize,
    offset: i64,
    following: bool,
    desc: bool,
) -> Result<bool> {
    let Some(current_key) = frame_numeric(&ordered[current].0[0]) else {
        return Err(Error::sql(
            "0A000",
            "RANGE offset frames require a numeric ORDER BY key",
        ));
    };
    let Some(candidate_key) = frame_numeric(&ordered[candidate].0[0]) else {
        return Err(Error::sql(
            "0A000",
            "RANGE offset frames require a numeric ORDER BY key",
        ));
    };
    let delta = candidate_key - current_key;
    let offset = bigdecimal::BigDecimal::from(offset);
    // ASC：PRECEDING 是更小的键；DESC：PRECEDING 是更大的键。
    let limit = if desc == following { -offset } else { offset };
    Ok(if desc == following {
        delta >= limit
    } else {
        delta <= limit
    })
}

fn execute_select(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    select: &Select,
    query: &Query,
    params: &[Value],
    outer: Option<&Env<'_>>,
) -> Result<Relation> {
    // 窗口函数只能出现在 SELECT 列表 / ORDER BY 中（PostgreSQL 语义）。
    if select.filter.as_ref().is_some_and(contains_window) {
        return Err(Error::sql(
            "42P20",
            "window functions are not allowed in WHERE",
        ));
    }
    if select.group_by.iter().any(contains_window) {
        return Err(Error::sql(
            "42P20",
            "window functions are not allowed in GROUP BY",
        ));
    }
    if select.having.as_ref().is_some_and(contains_window) {
        return Err(Error::sql(
            "42P20",
            "window functions are not allowed in HAVING",
        ));
    }
    // 简单单表查询：流式扫描，`LIMIT` 命中即停，避免整表物化。
    // 相关子查询（`outer` 非空）不走流式，避免丢失外层列解析上下文。
    if outer.is_none() {
        if let Some(streamed) = scan_table_rows(
            rt,
            ctx,
            select,
            query,
            params,
            None,
            query.limit.map(|limit| limit as usize),
        )? {
            return Ok(Relation {
                columns: streamed.columns,
                rows: streamed.rows,
                keys: Vec::new(),
            });
        }
    }

    // 单表父表 + WHERE：把过滤条件下推给分区裁剪（只在构建 FROM 期间生效）。
    let prune = match (&select.from, &select.filter) {
        (Some(FromItem::Table { name, .. }), Some(filter)) => {
            Some((canonical_relation_name(name), filter.clone()))
        }
        _ => None,
    };
    let previous_prune = std::mem::replace(&mut ctx.partition_prune, prune);
    // 用闭包包住构建过程：出错时也要恢复裁剪状态，避免影响下一条语句。
    let built = (|| -> Result<Relation> {
        Ok(match &select.from {
            Some(FromItem::Table { name, alias, .. }) if select.filter.is_some() => {
                let table = resolve_relation_read(rt, name)?
                    .and_then(|name| catalog::get_table(rt, &name).transpose())
                    .transpose()?;
                if let Some(table) = table {
                    let plan = estimate_access(rt, &table, select.filter.as_ref(), params)?;
                    if let AccessPath::Index(index) = plan.path {
                        scan_table_index(
                            rt,
                            ctx,
                            &table,
                            &index,
                            alias.as_deref().unwrap_or(&table.name),
                            select.filter.as_ref(),
                            params,
                        )?
                    } else {
                        build_from(rt, ctx, select.from.as_ref().expect("from"), params, outer)?
                    }
                } else {
                    build_from(rt, ctx, select.from.as_ref().expect("from"), params, outer)?
                }
            }
            Some(item) => build_from(rt, ctx, item, params, outer)?,
            None => Relation {
                columns: Vec::new(),
                rows: vec![Vec::new()],
                keys: Vec::new(),
            },
        })
    })();
    ctx.partition_prune = previous_prune;
    let mut from = built?;
    let mut rows: Vec<Vec<Value>> = Vec::new();
    for row in &from.rows {
        let env = Env {
            columns: &from.columns,
            row,
            outer,
        };
        if let Some(filter) = &select.filter {
            if eval(filter, &env, ctx, params)?.truth() != Some(true) {
                continue;
            }
        }
        rows.push(row.clone());
    }

    let output_exprs = output_expressions(select, &from.columns)?;
    let group_by = resolve_group_by(&select.group_by, &output_exprs)?;

    let aggregate = !group_by.is_empty()
        || select
            .items
            .iter()
            .any(|item| matches!(item, SelectItem::Expr(expr, _) if has_aggregate(expr)))
        || select.having.as_ref().is_some_and(has_aggregate)
        || query
            .order_by
            .iter()
            .any(|order| has_aggregate(&order.expr));

    // 窗口函数在过滤之后、投影之前对整行集求值，结果作为隐藏列附加。
    let (select, visible_width) =
        prepare_windows(select, &mut from, &mut rows, ctx, params, outer, aggregate)?;
    let select = select.as_ref();

    let mut projected: Vec<ProjectedRow> = Vec::new();
    let mut output_columns: Vec<ColumnMeta> = Vec::new();

    if aggregate {
        let mut groups: Vec<(Vec<Value>, Vec<Vec<Value>>)> = Vec::new();
        if rows.is_empty() && group_by.is_empty() {
            groups.push((Vec::new(), Vec::new()));
        }
        for row in &rows {
            let env = Env {
                columns: &from.columns,
                row,
                outer,
            };
            let key = group_by
                .iter()
                .map(|expr| eval(expr, &env, ctx, params))
                .collect::<Result<Vec<_>>>()?;
            if let Some(group) = groups.iter_mut().find(|(existing, _)| *existing == key) {
                group.1.push(row.clone());
            } else {
                groups.push((key, vec![row.clone()]));
            }
        }

        for item in &select.items {
            output_columns.push(output_meta(item, &from.columns, params, Some(rt))?);
        }

        for (_key, group_rows) in &groups {
            let empty: Vec<Value> = Vec::new();
            let base_columns: &[ColumnMeta] = if group_rows.is_empty() {
                &[]
            } else {
                &from.columns
            };
            let base_row: &[Value] = group_rows.first().map_or(&empty, Vec::as_slice);
            let env = Env {
                columns: base_columns,
                row: base_row,
                outer,
            };
            let aggs =
                compute_aggregates(select, query, group_rows, &from.columns, ctx, params, outer)?;
            if let Some(having) = &select.having {
                if eval_with_aggs(having, &env, &aggs, ctx, params)?.truth() != Some(true) {
                    continue;
                }
            }
            let values = select
                .items
                .iter()
                .map(|item| eval_with_aggs(item_expr(item), &env, &aggs, ctx, params))
                .collect::<Result<Vec<_>>>()?;
            let mut keys = Vec::new();
            for order in &query.order_by {
                let key = reference_value(
                    &order.expr,
                    &values,
                    &output_columns,
                    &env,
                    Some(&aggs),
                    ctx,
                    params,
                )?;
                keys.push(enum_order_key(&order.expr, &from.columns, key));
            }
            let mut distinct_keys = Vec::new();
            for expr in select.distinct_on.iter().flatten() {
                distinct_keys.push(reference_value(
                    expr,
                    &values,
                    &output_columns,
                    &env,
                    Some(&aggs),
                    ctx,
                    params,
                )?);
            }
            projected.push((values, keys, Vec::new(), distinct_keys));
        }
    } else {
        for item in &select.items {
            match item {
                SelectItem::Star => {
                    for column in from.columns.iter().take(visible_width) {
                        output_columns.push(column.clone());
                    }
                }
                SelectItem::QualifiedStar(qualifier) => {
                    for index in qualified_indices(&from.columns, qualifier)? {
                        output_columns.push(from.columns[index].clone());
                    }
                }
                SelectItem::Expr(expr, alias) => {
                    let name = alias.clone().unwrap_or_else(|| expression_label(expr));
                    output_columns.push(ColumnMeta {
                        qualifier: None,
                        name,
                        ty: static_type(expr, &from.columns, params, Some(rt))?,
                        declared: DeclaredColumn::default(),
                    });
                }
            }
        }

        let has_srf = select
            .items
            .iter()
            .any(|item| matches!(item, SelectItem::Expr(expr, _) if srf_name(expr).is_some()));
        for (row_index, row) in rows.iter().enumerate() {
            let env = Env {
                columns: &from.columns,
                row,
                outer,
            };
            let generated = if has_srf {
                project_rows(select, &env, ctx, params, visible_width)?
            } else {
                vec![select
                    .items
                    .iter()
                    .flat_map(|item| match item {
                        SelectItem::Star => from
                            .columns
                            .iter()
                            .enumerate()
                            .take(visible_width)
                            .map(|(index, _)| Ok(row[index].clone()))
                            .collect::<Vec<Result<Value>>>(),
                        SelectItem::QualifiedStar(qualifier) => {
                            match qualified_indices(&from.columns, qualifier) {
                                Ok(indices) => indices
                                    .into_iter()
                                    .map(|index| Ok(row[index].clone()))
                                    .collect(),
                                Err(error) => vec![Err(error)],
                            }
                        }
                        SelectItem::Expr(expr, _) => vec![eval(expr, &env, ctx, params)],
                    })
                    .collect::<Result<Vec<_>>>()?]
            };
            for values in generated {
                let mut keys = Vec::new();
                for order in &query.order_by {
                    let key = reference_value(
                        &order.expr,
                        &values,
                        &output_columns,
                        &env,
                        None,
                        ctx,
                        params,
                    )?;
                    keys.push(enum_order_key(&order.expr, &from.columns, key));
                }
                let mut distinct_keys = Vec::new();
                for expr in select.distinct_on.iter().flatten() {
                    distinct_keys.push(reference_value(
                        expr,
                        &values,
                        &output_columns,
                        &env,
                        None,
                        ctx,
                        params,
                    )?);
                }
                projected.push((
                    values,
                    keys,
                    from.keys.get(row_index).cloned().unwrap_or_default(),
                    distinct_keys,
                ));
            }
        }
    }

    if select.distinct {
        let mut seen: Vec<Vec<Value>> = Vec::new();
        projected.retain(|(values, _, _, _)| {
            if seen.contains(values) {
                false
            } else {
                seen.push(values.clone());
                true
            }
        });
    }

    if !query.order_by.is_empty() {
        for order in &query.order_by {
            if static_array_kind(&order.expr, &from.columns).is_some() {
                return Err(Error::sql(
                    "0A000",
                    "ORDER BY on array columns is not supported",
                ));
            }
        }
        projected.sort_by(|(_, left, _, _), (_, right, _, _)| {
            compare_order_keys(&query.order_by, left, right)
        });
    }

    if let Some(distinct_on) = &select.distinct_on {
        // PostgreSQL 要求 DISTINCT ON 的表达式是 ORDER BY 的前缀（否则 42P10），
        // 这样「每组保留哪一行」才有确定含义。
        if !query.order_by.is_empty() {
            for (index, expr) in distinct_on.iter().enumerate() {
                let matched = query.order_by.get(index).is_some_and(|order| {
                    reference_label(&order.expr, &output_columns)
                        == reference_label(expr, &output_columns)
                });
                if !matched {
                    return Err(Error::sql(
                        "42P10",
                        "SELECT DISTINCT ON expressions must match initial ORDER BY expressions",
                    ));
                }
            }
        }
        let mut seen: Vec<Vec<Value>> = Vec::new();
        projected.retain(|(_, _, _, keys)| {
            if seen.contains(keys) {
                false
            } else {
                seen.push(keys.clone());
                true
            }
        });
    }

    let mut relation = Relation {
        columns: output_columns,
        rows: projected
            .iter()
            .map(|(values, _, _, _)| values.clone())
            .collect(),
        keys: projected.into_iter().map(|(_, _, key, _)| key).collect(),
    };
    apply_limit(&mut relation, query.limit, query.offset);
    Ok(relation)
}

// ---------- 流式扫描：单表、无排序/聚合/DISTINCT 的查询 ----------

pub(crate) struct StreamedRows {
    pub columns: Vec<ColumnMeta>,
    pub rows: Vec<Vec<Value>>,
    pub last_key: Option<Vec<u8>>,
    pub done: bool,
}

/// 判断查询能否流式读取：单表、无聚合/分组/DISTINCT/ORDER BY/行锁。
pub(crate) fn streamable_select(select: &Select, query: &Query) -> bool {
    if !select.group_by.is_empty()
        || select.having.is_some()
        || select.distinct
        || !query.order_by.is_empty()
        || query.lock.is_some()
    {
        return false;
    }
    !select.items.iter().any(|item| {
        matches!(item, SelectItem::Expr(expr, _)
            if has_aggregate(expr) || srf_name(expr).is_some() || window_spec(expr).is_some())
    })
}

/// 服务端 portal 分批读取；`after` 是上一批最后一行的存储键（keyset 分页）。
pub(crate) fn stream_select(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    query: &Query,
    params: &[Value],
    after: Option<&[u8]>,
    max_rows: usize,
) -> Result<Option<StreamedRows>> {
    let QueryBody::Select(select) = &query.body else {
        return Ok(None);
    };
    if !streamable_select(select, query) || query.limit.is_some() || query.offset.is_some() {
        return Ok(None);
    }
    scan_table_rows(rt, ctx, select, query, params, after, Some(max_rows))
}

/// 当过滤条件覆盖全部主键列时，直接给出行键（主键点查）。
fn point_lookup_key(table: &Table, filter: &Expr, params: &[Value]) -> Option<Vec<u8>> {
    let primary_key = table.primary_key_indices();
    if primary_key.is_empty() {
        return None;
    }
    let mut values = vec![Value::Null; table.columns.len()];
    let mut found = HashSet::new();
    for part in conjuncts(filter) {
        let Expr::Binary(BinOp::Eq, left, right) = part else {
            continue;
        };
        let (name, value_expr) = match (left.as_ref(), right.as_ref()) {
            (Expr::Column(name), other) => (name, other),
            (other, Expr::Column(name)) => (name, other),
            _ => continue,
        };
        let name = name.rsplit('.').next().unwrap_or(name);
        let Some(index) = primary_key
            .iter()
            .copied()
            .find(|index| table.columns[*index].name == name)
        else {
            continue;
        };
        let Some(value) = const_value(value_expr, params) else {
            continue;
        };
        if value.is_null() {
            return None;
        }
        values[index] = value;
        found.insert(index);
    }
    if found.len() != primary_key.len() {
        return None;
    }
    row_key(table, &values).ok()
}

/// 按过滤条件选择候选行：主键等值走一次 `get`，否则整表扫描。
fn candidate_rows(
    rt: &dyn ReadTransaction,
    table: &Table,
    filter: Option<&Expr>,
    params: &[Value],
) -> Result<Vec<(Vec<u8>, Vec<Value>)>> {
    if let Some(filter) = filter {
        if let Some(key) = point_lookup_key(table, filter, params) {
            return Ok(match rt.get(&key)? {
                Some(bytes) => vec![(key, decode_stored_row(table, &bytes)?)],
                None => Vec::new(),
            });
        }
    }
    scan_rows(rt, table)
}

/// 扫描单表并把过滤/投影后的行流式返回；`max_rows = None` 表示不设上限。
/// `after` 为 `Some` 时从该键之后继续（不再应用 `OFFSET`）。
fn scan_table_rows(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    select: &Select,
    query: &Query,
    params: &[Value],
    after: Option<&[u8]>,
    max_rows: Option<usize>,
) -> Result<Option<StreamedRows>> {
    check_deadline()?;
    if !streamable_select(select, query) {
        return Ok(None);
    }
    let Some(FromItem::Table {
        name,
        alias,
        columns: alias_columns,
    }) = &select.from
    else {
        return Ok(None);
    };
    let Some(resolved) = resolve_relation_read(rt, name)? else {
        return Ok(None);
    };
    let Some(table) = catalog::get_table(rt, &resolved)? else {
        return Ok(None);
    };
    if catalog::get_partition_key(rt, &resolved)?.is_some() {
        return Ok(None);
    }
    require_privilege(rt, ctx, &table, Privilege::Select)?;
    let qualifier = alias.clone().unwrap_or_else(|| {
        resolved
            .rsplit('.')
            .next()
            .unwrap_or(resolved.as_str())
            .to_string()
    });
    let mut columns = table_column_meta(&table, Some(qualifier));
    apply_column_aliases(&mut columns, alias_columns.as_deref())?;
    let output_columns = select_output_columns(select, &columns, params, Some(rt))?;
    let policy = row_policy(rt, ctx, &table, PolicyCommand::Select, false)?;

    let prefix = catalog::row_prefix(&resolved);
    let start = after.map_or(Bound::Included(prefix.clone()), |key| {
        Bound::Excluded(key.to_vec())
    });
    let end = dayudb_storage::next_prefix(&prefix).map_or(Bound::Unbounded, Bound::Excluded);
    let offset = if after.is_none() {
        query.offset.unwrap_or(0)
    } else {
        0
    };

    let mut rows = Vec::new();
    if max_rows == Some(0) {
        return Ok(Some(StreamedRows {
            columns: output_columns,
            rows,
            last_key: None,
            done: true,
        }));
    }

    // 主键等值：一次 get 即可，不扫范围。
    if after.is_none() {
        if let Some(filter) = &select.filter {
            if let Some(key) = point_lookup_key(&table, filter, params) {
                let mut last_key = None;
                if let Some(bytes) = rt.get(&key)? {
                    let row = decode_stored_row(&table, &bytes)?;
                    let env = Env {
                        columns: &columns,
                        row: &row,
                        outer: None,
                    };
                    let allowed = match &policy {
                        Some(policy) => policy_allows(policy, &columns, &row, ctx, params)?,
                        None => true,
                    };
                    if allowed
                        && eval(filter, &env, ctx, params)?.truth() == Some(true)
                        && offset == 0
                    {
                        rows.push(project_row(select, &env, ctx, params)?);
                    }
                    last_key = Some(key);
                }
                return Ok(Some(StreamedRows {
                    columns: output_columns,
                    rows,
                    last_key,
                    done: true,
                }));
            }
        }
    }

    let mut last_key = None;
    let mut skipped = 0u64;
    let mut done = true;
    for item in rt.scan(KeyRange { start, end })? {
        check_deadline()?;
        let (key, bytes) = item?;
        ctx.scanned_rows = ctx.scanned_rows.saturating_add(1);
        let row = decode_stored_row(&table, &bytes)?;
        if let Some(policy) = &policy {
            if !policy_allows(policy, &columns, &row, ctx, params)? {
                continue;
            }
        }
        let env = Env {
            columns: &columns,
            row: &row,
            outer: None,
        };
        if let Some(filter) = &select.filter {
            if eval(filter, &env, ctx, params)?.truth() != Some(true) {
                continue;
            }
        }
        if skipped < offset {
            skipped += 1;
            last_key = Some(key);
            continue;
        }
        rows.push(project_row(select, &env, ctx, params)?);
        last_key = Some(key);
        if let Some(max_rows) = max_rows {
            if rows.len() >= max_rows {
                done = false;
                break;
            }
        }
    }

    Ok(Some(StreamedRows {
        columns: output_columns,
        rows,
        last_key,
        done,
    }))
}

fn project_row(
    select: &Select,
    env: &Env<'_>,
    ctx: &mut ExecContext,
    params: &[Value],
) -> Result<Vec<Value>> {
    let mut values = Vec::with_capacity(select.items.len());
    for item in &select.items {
        match item {
            SelectItem::Star => values.extend(env.row.iter().cloned()),
            SelectItem::QualifiedStar(qualifier) => {
                for index in qualified_indices(env.columns, qualifier)? {
                    values.push(env.row[index].clone());
                }
            }
            SelectItem::Expr(expr, _) => values.push(eval(expr, env, ctx, params)?),
        }
    }
    Ok(values)
}

fn item_expr(item: &SelectItem) -> &Expr {
    match item {
        SelectItem::Expr(expr, _) => expr,
        SelectItem::Star | SelectItem::QualifiedStar(_) => {
            unreachable!("star is expanded before aggregation")
        }
    }
}

/// `t.*` 命中的列下标；没有匹配返回 `42P01`。
fn qualified_indices(from: &[ColumnMeta], qualifier: &str) -> Result<Vec<usize>> {
    let indices: Vec<usize> = from
        .iter()
        .enumerate()
        .filter(|(_, column)| column.qualifier.as_deref() == Some(qualifier))
        .map(|(index, _)| index)
        .collect();
    if indices.is_empty() {
        return Err(Error::sql(
            "42P01",
            format!("missing FROM-clause entry for table \"{qualifier}\""),
        ));
    }
    Ok(indices)
}

/// 把 SELECT 列表展开成输出表达式序列；`*` 按来源列展开。
fn output_expressions(select: &Select, from: &[ColumnMeta]) -> Result<Vec<Expr>> {
    let mut expressions = Vec::new();
    for item in &select.items {
        match item {
            SelectItem::Star => {
                expressions.extend(from.iter().map(|column| Expr::Column(column.name.clone())));
            }
            SelectItem::QualifiedStar(qualifier) => {
                for index in qualified_indices(from, qualifier)? {
                    expressions.push(Expr::Column(from[index].name.clone()));
                }
            }
            SelectItem::Expr(expr, _) => expressions.push(expr.clone()),
        }
    }
    Ok(expressions)
}

/// `GROUP BY <序号>` 按输出列位置解析；其余表达式原样返回。
fn resolve_group_by(group_by: &[Expr], output: &[Expr]) -> Result<Vec<Expr>> {
    group_by
        .iter()
        .map(|expr| {
            let Expr::Literal(Value::BigInt(position)) = expr else {
                return Ok(expr.clone());
            };
            let index = ordinal_index(*position, output.len()).ok_or_else(|| {
                Error::sql(
                    "42P10",
                    format!("GROUP BY position {position} is not in select list"),
                )
            })?;
            let resolved = output[index].clone();
            if has_aggregate(&resolved) {
                return Err(Error::sql(
                    "42803",
                    "aggregate functions are not allowed in GROUP BY",
                ));
            }
            Ok(resolved)
        })
        .collect()
}

/// 位置序号从 1 开始；越界返回 `None`。
fn ordinal_index(position: i64, columns: usize) -> Option<usize> {
    (position >= 1 && position as usize <= columns).then(|| position as usize - 1)
}

/// 未显式起别名时的输出列名：列取列名，函数取函数名（与 PG 一致）。
fn expression_label(expr: &Expr) -> String {
    match expr {
        Expr::At(inner, _) => expression_label(inner),
        Expr::Column(name) => name.rsplit('.').next().unwrap_or(name).to_string(),
        Expr::Func { name, .. } => name.rsplit('.').next().unwrap_or(name).to_string(),
        Expr::Window(spec) => spec
            .name
            .rsplit('.')
            .next()
            .unwrap_or(&spec.name)
            .to_string(),
        Expr::Cast(_, target) => target.declared.clone(),
        _ => "?column?".into(),
    }
}

fn output_meta(
    item: &SelectItem,
    columns: &[ColumnMeta],
    params: &[Value],
    tx: Option<&dyn ReadTransaction>,
) -> Result<ColumnMeta> {
    match item {
        SelectItem::Star | SelectItem::QualifiedStar(_) => {
            Err(Error::internal("star cannot appear here"))
        }
        SelectItem::Expr(expr, alias) => {
            let name = alias.clone().unwrap_or_else(|| expression_label(expr));
            let declared = match expr {
                // 直接投影列：继承声明类型（含 `t.*` 之外的 `SELECT t.c`）。
                Expr::Column(reference) => {
                    let column_name = reference.rsplit('.').next().unwrap_or(reference);
                    columns
                        .iter()
                        .find(|column| column.name == column_name)
                        .map(|column| column.declared.clone())
                        .unwrap_or_default()
                }
                // 显式 CAST：用 CAST 目标类型（`CAST(x AS VARCHAR(5))` 报 1043）。
                Expr::Cast(_, target) => DeclaredColumn {
                    name: Some(target.declared.clone()),
                    modifier: target.modifier,
                },
                _ => DeclaredColumn::default(),
            };
            Ok(ColumnMeta {
                qualifier: None,
                name,
                ty: static_type(expr, columns, params, tx)?,
                declared,
            })
        }
    }
}

/// 把单个元素规范化成数组的元素类型（`array_append`/`array_prepend`）。
fn coerce_array_element(value: Value, element_type: ColumnType) -> Result<Value> {
    match value {
        Value::Null => Ok(Value::Null),
        other => {
            let coerced = cast(other, element_type)?;
            if element_type == ColumnType::BigInt {
                if let Value::BigInt(number) = &coerced {
                    let _ = number;
                }
            }
            Ok(coerced)
        }
    }
}

/// 按元素类型规范化数组字面量：解析 → 逐元素 cast → 重新生成规范字面量。
fn coerce_array(value: Value, kind: ArrayKind, column: &str) -> Result<Value> {
    let text = match value {
        Value::Null => return Ok(Value::Null),
        Value::Text(text) => text,
        other => {
            return Err(Error::sql(
                "42804",
                format!(
                    "column \"{column}\" is of type {} but expression is of type {}",
                    ColumnType::Array(kind).name(),
                    other.type_name()
                ),
            ))
        }
    };
    let element_type = kind.element_type();
    let mut values = Vec::new();
    for token in parse_array_literal(&text)? {
        let Some(raw) = token else {
            values.push(Value::Null);
            continue;
        };
        let element = cast(Value::Text(raw.clone()), element_type).map_err(|error| {
            Error::sql(
                "22P02",
                format!("invalid input syntax for array element \"{raw}\": {error}"),
            )
        })?;
        if kind == ArrayKind::Int {
            match &element {
                Value::BigInt(number) if i32::try_from(*number).is_err() => {
                    return Err(Error::sql(
                        "22003",
                        format!("value \"{number}\" is out of range for type integer"),
                    ))
                }
                _ => {}
            }
        }
        values.push(element);
    }
    Ok(Value::Text(array_literal(&values)))
}

/// `CAST(x AS <type>[])` 的元素类别；`declared` 是元素类型名（`int4`、`text` ...）。
fn cast_array_kind(target: &crate::ast::CastType) -> Option<ArrayKind> {
    match target.declared.trim_end_matches("[]") {
        "text" | "varchar" | "name" => Some(ArrayKind::Text),
        "int4" | "int2" | "oid" => Some(ArrayKind::Int),
        "int8" => Some(ArrayKind::BigInt),
        "bool" => Some(ArrayKind::Boolean),
        "float8" | "float4" => Some(ArrayKind::Double),
        _ => None,
    }
}

/// 数组表达式的静态元素类别：列引用与 `::type[]` 能确定，其余返回 `None`。
fn static_array_kind(expr: &Expr, columns: &[ColumnMeta]) -> Option<ArrayKind> {
    match expr {
        Expr::Column(name) => {
            let bare = name.rsplit('.').next().unwrap_or(name);
            columns
                .iter()
                .find(|column| column.name == *name || column.name == bare)
                .and_then(|column| match column.ty {
                    ColumnType::Array(kind) => Some(kind),
                    _ => None,
                })
        }
        Expr::Cast(_, target) if target.array => cast_array_kind(target),
        Expr::At(inner, _) => static_array_kind(inner, columns),
        _ => None,
    }
}

fn parse_array_items(value: &Value) -> Result<Vec<Value>> {
    parse_array_items_with(value, None)
}

/// 按已知元素类别解析数组；`kind = None` 时保留历史猜测（数字 token → BIGINT）。
fn parse_array_items_with(value: &Value, kind: Option<ArrayKind>) -> Result<Vec<Value>> {
    if let Some(kind) = kind {
        let text = match value {
            Value::Null => return Ok(Vec::new()),
            Value::Text(text) => text.clone(),
            other => {
                return Err(Error::sql(
                    "42804",
                    format!("expected an array, got {}", other.type_name()),
                ))
            }
        };
        let element_type = kind.element_type();
        return parse_array_literal(&text)?
            .into_iter()
            .map(|token| match token {
                None => Ok(Value::Null),
                Some(raw) => cast(Value::Text(raw), element_type),
            })
            .collect();
    }
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Text(text) => {
            let text = text.trim();
            if let Some(inner) = text
                .strip_prefix('{')
                .and_then(|rest| rest.strip_suffix('}'))
            {
                Ok(parse_pg_array(inner))
            } else {
                Ok(text
                    .split_whitespace()
                    .filter(|token| !token.is_empty())
                    .map(|token| match token.parse::<i64>() {
                        Ok(number) => Value::BigInt(number),
                        Err(_) => Value::Text(token.to_string()),
                    })
                    .collect())
            }
        }
        Value::BigInt(_) | Value::Double(_) | Value::Numeric(_) | Value::Boolean(_) => {
            Ok(vec![value.clone()])
        }
        other => Err(Error::sql(
            "42804",
            format!("expected an array, got {}", other.type_name()),
        )),
    }
}

fn parse_pg_array(inner: &str) -> Vec<Value> {
    let mut items = Vec::new();
    let mut buffer = String::new();
    let mut quoted = false;
    let mut present = false;
    let mut push = |buffer: &mut String, present: bool| {
        let token = std::mem::take(buffer);
        if !present || token.eq_ignore_ascii_case("NULL") {
            items.push(Value::Null);
        } else if let Ok(number) = token.parse::<i64>() {
            items.push(Value::BigInt(number));
        } else {
            items.push(Value::Text(token));
        }
    };
    let mut characters = inner.chars();
    while let Some(character) = characters.next() {
        if quoted {
            match character {
                '\\' => {
                    if let Some(next) = characters.next() {
                        buffer.push(next);
                    }
                }
                '"' => quoted = false,
                other => buffer.push(other),
            }
        } else {
            match character {
                '"' => {
                    quoted = true;
                    present = true;
                }
                ',' => {
                    push(&mut buffer, present);
                    present = false;
                }
                other => {
                    buffer.push(other);
                    present = true;
                }
            }
        }
    }
    if present {
        push(&mut buffer, true);
    }
    items
}

fn srf_name(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::At(inner, _) => srf_name(inner),
        Expr::Func { name, .. }
            if matches!(
                name.as_str(),
                "unnest" | "generate_subscripts" | "generate_series" | "regexp_matches"
            ) =>
        {
            Some(name)
        }
        _ => None,
    }
}

fn srf_arg_values(
    expr: &Expr,
    env: &Env<'_>,
    ctx: &mut ExecContext,
    params: &[Value],
) -> Result<Vec<Value>> {
    if let Some(name) = srf_name(expr) {
        return eval_srf(name, expr, env, ctx, params);
    }
    Ok(vec![eval(expr, env, ctx, params)?])
}

fn pick_srf_value(values: &[Value], index: usize) -> Option<Value> {
    match values.len() {
        0 => None,
        1 => Some(values[0].clone()),
        _ => values.get(index).cloned(),
    }
}

fn eval_generate_series_values(
    args: &[Expr],
    env: &Env<'_>,
    ctx: &mut ExecContext,
    params: &[Value],
) -> Result<Vec<Value>> {
    let Some(start_expr) = args.first() else {
        return Err(Error::sql(
            "42883",
            "generate_series requires at least 2 arguments",
        ));
    };
    let Some(stop_expr) = args.get(1) else {
        return Err(Error::sql(
            "42883",
            "generate_series requires at least 2 arguments",
        ));
    };
    let starts = srf_arg_values(start_expr, env, ctx, params)?;
    let stops = srf_arg_values(stop_expr, env, ctx, params)?;
    let steps = match args.get(2) {
        Some(step) => srf_arg_values(step, env, ctx, params)?,
        None => vec![Value::BigInt(1)],
    };
    let width = starts.len().max(stops.len()).max(steps.len());
    let mut values = Vec::new();
    for index in 0..width {
        let (Some(start), Some(stop), Some(step)) = (
            pick_srf_value(&starts, index),
            pick_srf_value(&stops, index),
            pick_srf_value(&steps, index),
        ) else {
            continue;
        };
        if start.is_null() || stop.is_null() || step.is_null() {
            continue;
        }
        let (Value::BigInt(mut current), Value::BigInt(stop), Value::BigInt(step)) =
            (start, stop, step)
        else {
            return Err(Error::sql(
                "42804",
                "generate_series arguments must be integers",
            ));
        };
        if step == 0 {
            return Err(Error::sql("22023", "step size cannot equal zero"));
        }
        while (step > 0 && current <= stop) || (step < 0 && current >= stop) {
            values.push(Value::BigInt(current));
            if values.len() > 1_000_000 {
                return Err(Error::sql(
                    "54000",
                    "generate_series result exceeds 1000000 rows",
                ));
            }
            let Some(next) = current.checked_add(step) else {
                break;
            };
            current = next;
        }
    }
    Ok(values)
}

fn eval_srf(
    name: &str,
    expr: &Expr,
    env: &Env<'_>,
    ctx: &mut ExecContext,
    params: &[Value],
) -> Result<Vec<Value>> {
    let expr = match expr {
        Expr::At(inner, _) => inner.as_ref(),
        other => other,
    };
    let Expr::Func { args, .. } = expr else {
        unreachable!("srf_name only matches functions");
    };
    match name {
        "unnest" => {
            let value = scalar_arg(args, 0, env, ctx, params, name)?;
            let kind = args
                .first()
                .and_then(|arg| static_array_kind(arg, env.columns));
            parse_array_items_with(&value, kind)
        }
        "generate_series" => eval_generate_series_values(args, env, ctx, params),
        "regexp_matches" => {
            let text = match scalar_arg(args, 0, env, ctx, params, name)? {
                Value::Text(text) => text,
                Value::Null => return Ok(Vec::new()),
                other => {
                    return Err(Error::sql(
                        "42804",
                        format!(
                            "regexp_matches source must be text, got {}",
                            other.type_name()
                        ),
                    ))
                }
            };
            let pattern = match scalar_arg(args, 1, env, ctx, params, name)? {
                Value::Text(text) => text,
                Value::Null => return Ok(Vec::new()),
                other => {
                    return Err(Error::sql(
                        "42804",
                        format!(
                            "regexp_matches pattern must be text, got {}",
                            other.type_name()
                        ),
                    ))
                }
            };
            let flags = match args.get(2) {
                Some(_) => match scalar_arg(args, 2, env, ctx, params, name)? {
                    Value::Text(text) => text,
                    Value::Null => return Ok(Vec::new()),
                    other => {
                        return Err(Error::sql(
                            "42804",
                            format!(
                                "regexp_matches flags must be text, got {}",
                                other.type_name()
                            ),
                        ))
                    }
                },
                None => String::new(),
            };
            let mut builder = regex::RegexBuilder::new(&pattern);
            builder.case_insensitive(flags.contains('i'));
            let regex = builder.build().map_err(|error| {
                Error::sql("2201B", format!("invalid regular expression: {error}"))
            })?;
            let global = flags.contains('g');
            let mut rows = Vec::new();
            for captures in regex.captures_iter(&text) {
                let mut groups = Vec::new();
                for index in 1..captures.len() {
                    groups.push(
                        captures
                            .get(index)
                            .map_or(Value::Null, |m| Value::Text(m.as_str().into())),
                    );
                }
                if groups.is_empty() {
                    groups.push(Value::Text(
                        captures.get(0).map_or("", |m| m.as_str()).into(),
                    ));
                }
                rows.push(Value::Text(array_literal(&groups)));
                if !global {
                    break;
                }
            }
            Ok(rows)
        }
        "generate_subscripts" => {
            let value = scalar_arg(args, 0, env, ctx, params, name)?;
            let dimension = match args.get(1) {
                Some(_) => match scalar_arg(args, 1, env, ctx, params, name)? {
                    Value::BigInt(value) => value,
                    Value::Null => return Ok(Vec::new()),
                    other => {
                        return Err(Error::sql(
                            "42804",
                            format!(
                                "generate_subscripts dimension must be an integer, got {}",
                                other.type_name()
                            ),
                        ))
                    }
                },
                None => 1,
            };
            if dimension != 1 {
                return Err(Error::sql(
                    "0A000",
                    "generate_subscripts only supports one-dimensional arrays",
                ));
            }
            let kind = args
                .first()
                .and_then(|arg| static_array_kind(arg, env.columns));
            let items = parse_array_items_with(&value, kind)?;
            Ok((1..=items.len())
                .map(|index| Value::BigInt(index as i64))
                .collect())
        }
        _ => unreachable!("srf_name only matches supported functions"),
    }
}

/// 展开含集合返回函数（SRF）的投影；多个 SRF 按位置 zip，缺位补 NULL。
fn project_rows(
    select: &Select,
    env: &Env<'_>,
    ctx: &mut ExecContext,
    params: &[Value],
    visible_width: usize,
) -> Result<Vec<Vec<Value>>> {
    let mut expansions: Vec<Option<Vec<Value>>> = Vec::with_capacity(select.items.len());
    let mut width = 0usize;
    let mut saw_srf = false;
    for item in &select.items {
        match item {
            SelectItem::Star | SelectItem::QualifiedStar(_) => expansions.push(None),
            SelectItem::Expr(expr, _) => match srf_name(expr) {
                Some(name) => {
                    let items = eval_srf(name, expr, env, ctx, params)?;
                    saw_srf = true;
                    width = width.max(items.len());
                    expansions.push(Some(items));
                }
                None => expansions.push(None),
            },
        }
    }
    if !saw_srf {
        width = 1;
    }
    let mut rows = Vec::with_capacity(width);
    for index in 0..width {
        let mut values = Vec::new();
        for (position, item) in select.items.iter().enumerate() {
            match (&expansions[position], item) {
                (Some(items), _) => {
                    values.push(items.get(index).cloned().unwrap_or(Value::Null));
                }
                (None, SelectItem::Star) => {
                    values.extend(env.row.iter().take(visible_width).cloned())
                }
                (None, SelectItem::QualifiedStar(qualifier)) => {
                    for index in qualified_indices(env.columns, qualifier)? {
                        values.push(env.row[index].clone());
                    }
                }
                (None, SelectItem::Expr(expr, _)) => {
                    values.push(eval(expr, env, ctx, params)?);
                }
            }
        }
        rows.push(values);
    }
    Ok(rows)
}

/// 当前查询层是否含窗口函数（不进入子查询：子查询有自己的作用域）。
fn contains_window(expr: &Expr) -> bool {
    match expr {
        Expr::Window(_) => true,
        Expr::At(inner, _)
        | Expr::Variadic(inner)
        | Expr::Unary(_, inner)
        | Expr::IsNull(inner, _)
        | Expr::IsTruth(inner, _, _)
        | Expr::Cast(inner, _) => contains_window(inner),
        Expr::Binary(_, left, right) => contains_window(left) || contains_window(right),
        Expr::Index(base, index) => contains_window(base) || contains_window(index),
        Expr::Func { args, order_by, .. } => {
            args.iter().any(contains_window)
                || order_by.iter().any(|order| contains_window(&order.expr))
        }
        Expr::InList { expr, list, .. } => {
            contains_window(expr) || list.iter().any(contains_window)
        }
        Expr::Case {
            operand,
            branches,
            else_expr,
        } => {
            operand.as_deref().is_some_and(contains_window)
                || branches
                    .iter()
                    .any(|(when, then)| contains_window(when) || contains_window(then))
                || else_expr.as_deref().is_some_and(contains_window)
        }
        _ => false,
    }
}

fn has_aggregate(expr: &Expr) -> bool {
    match expr {
        Expr::Func { name, args, .. } => {
            if matches!(
                name.as_str(),
                "count"
                    | "sum"
                    | "avg"
                    | "min"
                    | "max"
                    | "array_agg"
                    | "bool_and"
                    | "bool_or"
                    | "string_agg"
            ) {
                true
            } else {
                args.iter().any(has_aggregate)
            }
        }
        Expr::At(inner, _)
        | Expr::Unary(_, inner)
        | Expr::IsNull(inner, _)
        | Expr::Cast(inner, _)
        | Expr::Variadic(inner) => has_aggregate(inner),
        Expr::Binary(_, left, right) => has_aggregate(left) || has_aggregate(right),
        Expr::InList { expr, list, .. } => has_aggregate(expr) || list.iter().any(has_aggregate),
        Expr::InSubquery { expr, .. } => has_aggregate(expr),
        Expr::Case {
            operand,
            branches,
            else_expr,
        } => {
            operand.as_ref().is_some_and(|expr| has_aggregate(expr))
                || branches
                    .iter()
                    .any(|(condition, value)| has_aggregate(condition) || has_aggregate(value))
                || else_expr.as_ref().is_some_and(|expr| has_aggregate(expr))
        }
        _ => false,
    }
}

fn collect_aggregate_keys<'a>(expr: &'a Expr, out: &mut Vec<&'a Expr>) {
    match expr {
        Expr::Func { name, .. }
            if matches!(
                name.as_str(),
                "count"
                    | "sum"
                    | "avg"
                    | "min"
                    | "max"
                    | "array_agg"
                    | "bool_and"
                    | "bool_or"
                    | "string_agg"
            ) =>
        {
            if !out.iter().any(|item| std::ptr::eq(*item, expr)) {
                out.push(expr);
            }
        }
        Expr::Func { args, .. } => {
            for arg in args {
                collect_aggregate_keys(arg, out);
            }
        }
        Expr::At(inner, _)
        | Expr::Unary(_, inner)
        | Expr::IsNull(inner, _)
        | Expr::Cast(inner, _)
        | Expr::Variadic(inner) => {
            collect_aggregate_keys(inner, out);
        }
        Expr::Binary(_, left, right) => {
            collect_aggregate_keys(left, out);
            collect_aggregate_keys(right, out);
        }
        Expr::InList { expr, list, .. } => {
            collect_aggregate_keys(expr, out);
            for item in list {
                collect_aggregate_keys(item, out);
            }
        }
        Expr::InSubquery { expr, .. } => collect_aggregate_keys(expr, out),
        Expr::Case {
            operand,
            branches,
            else_expr,
        } => {
            if let Some(operand) = operand {
                collect_aggregate_keys(operand, out);
            }
            for (condition, value) in branches {
                collect_aggregate_keys(condition, out);
                collect_aggregate_keys(value, out);
            }
            if let Some(expr) = else_expr {
                collect_aggregate_keys(expr, out);
            }
        }
        _ => {}
    }
}

/// `MIN`/`MAX` 作用在枚举列上时按定义顺序选标签（PG 的 `pg_enum.enumsortorder`）。
fn enum_aggregate_value(
    name: &str,
    values: &[Value],
    arg: Option<&Expr>,
    columns: &[ColumnMeta],
) -> Option<Value> {
    let expr = arg?;
    let enum_name = enum_expr_type(expr, columns)?;
    let mut best: Option<(i64, Value)> = None;
    for value in values.iter().filter(|value| !value.is_null()) {
        let rank = enum_rank(&enum_name, &value.format())?;
        let replace = match best {
            None => true,
            Some((current, _)) => {
                if name == "min" {
                    rank < current
                } else {
                    rank > current
                }
            }
        };
        if replace {
            best = Some((rank, value.clone()));
        }
    }
    Some(best.map_or(Value::Null, |(_, value)| value))
}

/// 聚合函数的求值核心；`compute_aggregates` 与窗口函数共用。
fn aggregate_from_values(name: &str, values: &[Value], delimiters: &[Value]) -> Result<Value> {
    let value = match name {
        "count" => Value::BigInt(values.iter().filter(|value| !value.is_null()).count() as i64),
        "sum" | "avg" => {
            let numbers: Vec<Value> = values
                .iter()
                .filter(|value| !value.is_null())
                .cloned()
                .collect();
            if numbers.is_empty() {
                Value::Null
            } else {
                let mut sum = BigDecimal::zero();
                for number in &numbers {
                    sum += as_decimal(number).ok_or_else(|| {
                        Error::sql("42804", "aggregate requires a numeric argument")
                    })?;
                }
                if name == "avg" {
                    Value::Numeric(sum / BigDecimal::from(numbers.len() as i64))
                } else {
                    Value::Numeric(sum)
                }
            }
        }
        "min" | "max" => {
            let mut best: Option<Value> = None;
            for value in values.iter().filter(|value| !value.is_null()).cloned() {
                best = Some(match best {
                    None => value,
                    Some(current) => {
                        let ordering = value.compare(&current).unwrap_or(Ordering::Equal);
                        if (name == "min" && ordering == Ordering::Less)
                            || (name == "max" && ordering == Ordering::Greater)
                        {
                            value
                        } else {
                            current
                        }
                    }
                });
            }
            best.unwrap_or(Value::Null)
        }
        "array_agg" => {
            let items: Vec<Value> = values
                .iter()
                .filter(|value| !value.is_null())
                .cloned()
                .collect();
            Value::Text(array_literal(&items))
        }
        "string_agg" => {
            let mut result = String::new();
            let mut first = true;
            for (index, value) in values.iter().enumerate() {
                if value.is_null() {
                    continue;
                }
                if !first {
                    if let Some(delimiter) = delimiters.get(index) {
                        if !delimiter.is_null() {
                            result.push_str(&delimiter.format());
                        }
                    }
                }
                result.push_str(&value.format());
                first = false;
            }
            Value::Text(result)
        }
        "bool_and" | "bool_or" => {
            let mut result = name == "bool_and";
            let mut seen = false;
            for value in values.iter().filter(|value| !value.is_null()) {
                let truth = value
                    .truth()
                    .ok_or_else(|| Error::sql("42804", format!("{name} requires boolean input")))?;
                if name == "bool_and" {
                    result &= truth;
                } else {
                    result |= truth;
                }
                seen = true;
            }
            if seen {
                Value::Boolean(result)
            } else {
                Value::Null
            }
        }
        _ => {
            return Err(Error::sql(
                "42883",
                format!("aggregate {name} does not exist"),
            ))
        }
    };
    Ok(value)
}
fn compute_aggregates(
    select: &Select,
    query: &Query,
    rows: &[Vec<Value>],
    columns: &[ColumnMeta],
    ctx: &mut ExecContext,
    params: &[Value],
    outer: Option<&Env<'_>>,
) -> Result<HashMap<String, Value>> {
    let mut keys: Vec<&Expr> = Vec::new();
    for item in &select.items {
        if let SelectItem::Expr(expr, _) = item {
            collect_aggregate_keys(expr, &mut keys);
        }
    }
    for order in &query.order_by {
        collect_aggregate_keys(&order.expr, &mut keys);
    }
    if let Some(having) = &select.having {
        collect_aggregate_keys(having, &mut keys);
    }

    let mut result = HashMap::new();
    for expr in keys {
        let Expr::Func {
            name,
            args,
            star,
            order_by,
        } = expr
        else {
            continue;
        };
        let mut values = Vec::new();
        let mut delimiters = Vec::new();
        let mut ordered = Vec::new();
        for row in rows {
            let env = Env {
                columns,
                row,
                outer,
            };
            let value = if *star {
                Value::BigInt(1)
            } else if let Some(arg) = args.first() {
                eval(arg, &env, ctx, params)?
            } else {
                Value::Null
            };
            let delimiter = if name == "string_agg" {
                match args.get(1) {
                    Some(delimiter) => eval(delimiter, &env, ctx, params)?,
                    None => Value::Null,
                }
            } else {
                Value::Null
            };
            if order_by.is_empty() {
                values.push(value);
                delimiters.push(delimiter);
            } else {
                let mut keys = Vec::new();
                for order in order_by {
                    keys.push(eval(&order.expr, &env, ctx, params)?);
                }
                ordered.push((keys, value, delimiter));
            }
        }
        if !order_by.is_empty() {
            ordered
                .sort_by(|(left, _, _), (right, _, _)| compare_order_keys(order_by, left, right));
            let mut sorted_values = Vec::with_capacity(ordered.len());
            let mut sorted_delimiters = Vec::with_capacity(ordered.len());
            for (_, value, delimiter) in ordered {
                sorted_values.push(value);
                sorted_delimiters.push(delimiter);
            }
            values = sorted_values;
            delimiters = sorted_delimiters;
        }
        let value = if matches!(name.as_str(), "min" | "max") {
            match enum_aggregate_value(name, &values, args.first(), columns) {
                Some(value) => value,
                None => aggregate_from_values(name, &values, &delimiters)?,
            }
        } else {
            aggregate_from_values(name, &values, &delimiters)?
        };
        result.insert(format!("{expr:?}"), value);
    }
    Ok(result)
}

fn eval_with_aggs(
    expr: &Expr,
    env: &Env<'_>,
    aggs: &HashMap<String, Value>,
    ctx: &mut ExecContext,
    params: &[Value],
) -> Result<Value> {
    if let Expr::Func { name, .. } = expr {
        if matches!(
            name.as_str(),
            "count"
                | "sum"
                | "avg"
                | "min"
                | "max"
                | "array_agg"
                | "bool_and"
                | "bool_or"
                | "string_agg"
        ) {
            return Ok(aggs
                .get(&format!("{expr:?}"))
                .cloned()
                .unwrap_or(Value::Null));
        }
    }
    if let Expr::Func {
        name, args, star, ..
    } = expr
    {
        let mut resolved = Vec::with_capacity(args.len());
        for arg in args {
            let value = match arg {
                Expr::Variadic(inner) => {
                    let value = eval_with_aggs(inner, env, aggs, ctx, params)?;
                    Expr::Variadic(Box::new(Expr::Literal(value)))
                }
                other => Expr::Literal(eval_with_aggs(other, env, aggs, ctx, params)?),
            };
            resolved.push(value);
        }
        let _ = star;
        return eval_function(name, &resolved, env, ctx, params);
    }
    match expr {
        Expr::At(inner, position) => eval_with_aggs(inner, env, aggs, ctx, params)
            .map_err(|error| error.with_position(*position)),
        Expr::Variadic(inner) => eval_with_aggs(inner, env, aggs, ctx, params),
        Expr::Unary(op, inner) => {
            let value = eval_with_aggs(inner, env, aggs, ctx, params)?;
            eval_unary(*op, value)
        }
        Expr::Binary(op, left, right) => {
            let left = eval_with_aggs(left, env, aggs, ctx, params)?;
            let right = eval_with_aggs(right, env, aggs, ctx, params)?;
            eval_binary(*op, left, right)
        }
        Expr::IsNull(inner, negated) => {
            let value = eval_with_aggs(inner, env, aggs, ctx, params)?;
            Ok(Value::Boolean(value.is_null() != *negated))
        }
        Expr::IsTruth(inner, expected, negated) => {
            let value = eval_with_aggs(inner, env, aggs, ctx, params)?;
            Ok(Value::Boolean(is_truth(&value, *expected) != *negated))
        }
        Expr::Cast(inner, target) => {
            cast_typed(eval_with_aggs(inner, env, aggs, ctx, params)?, target)
        }
        Expr::Column(name) => Ok(env.value(name)?.clone()),
        Expr::Case {
            operand,
            branches,
            else_expr,
        } => {
            let operand = operand
                .as_ref()
                .map(|expr| eval_with_aggs(expr, env, aggs, ctx, params))
                .transpose()?;
            for (condition, value) in branches {
                let matched = if let Some(operand) = &operand {
                    let condition = eval_with_aggs(condition, env, aggs, ctx, params)?;
                    operand.compare(&condition) == Some(Ordering::Equal)
                } else {
                    eval_with_aggs(condition, env, aggs, ctx, params)?.truth() == Some(true)
                };
                if matched {
                    return eval_with_aggs(value, env, aggs, ctx, params);
                }
            }
            match else_expr {
                Some(expr) => eval_with_aggs(expr, env, aggs, ctx, params),
                None => Ok(Value::Null),
            }
        }
        other => eval(other, env, ctx, params),
    }
}

fn eval(expr: &Expr, env: &Env<'_>, ctx: &mut ExecContext, params: &[Value]) -> Result<Value> {
    match expr {
        Expr::Window(_) => Err(Error::sql(
            "42P20",
            "window functions are not allowed in this context",
        )),
        Expr::Index(base, index) => {
            let kind = static_array_kind(base, env.columns);
            let value = eval(base, env, ctx, params)?;
            let Some(kind) = kind else {
                // 非数组基值：只对目录 view 的 int2vector/oidvector 家族保持宽松
                // （psql 的 `\d` 依赖 `indkey[0]` 这类写法）；其余类型明确报错。
                if catalog_vector_column(base, env.columns) {
                    return Ok(value);
                }
                return Err(Error::sql(
                    "42804",
                    format!(
                        "cannot subscript type {} because it is not an array",
                        value.type_name()
                    ),
                ));
            };
            let position = eval(index, env, ctx, params)?;
            let position = match position {
                Value::Null => return Ok(Value::Null),
                Value::BigInt(number) => number,
                other => match other.format().parse::<i64>() {
                    Ok(number) => number,
                    Err(_) => {
                        return Err(Error::sql(
                            "42804",
                            format!(
                                "array subscript must be an integer, not {}",
                                other.type_name()
                            ),
                        ))
                    }
                },
            };
            let items = parse_array_items_with(&value, Some(kind))?;
            if position < 1 {
                return Ok(Value::Null);
            }
            Ok(items
                .get((position - 1) as usize)
                .cloned()
                .unwrap_or(Value::Null))
        }
        Expr::At(inner, position) => eval(inner, env, ctx, params).map_err(|error| {
            let text = error.to_string();
            if text.contains("format()")
                || text.starts_with("format ")
                || text.contains("formatted as an SQL identifier")
            {
                error
            } else {
                error.with_position(*position)
            }
        }),
        Expr::Literal(value) => Ok(value.clone()),
        Expr::Param(index) => params
            .get(index - 1)
            .cloned()
            .ok_or_else(|| Error::sql("42P02", format!("there is no parameter ${index}"))),
        Expr::Column(name) => Ok(env.value(name)?.clone()),
        Expr::Default => Err(Error::sql("42601", "DEFAULT is only allowed in INSERT")),
        Expr::Variadic(inner) => eval(inner, env, ctx, params),
        Expr::IsNull(inner, negated) => {
            let value = eval(inner, env, ctx, params)?;
            Ok(Value::Boolean(value.is_null() != *negated))
        }
        Expr::IsTruth(inner, expected, negated) => {
            let value = eval(inner, env, ctx, params)?;
            Ok(Value::Boolean(is_truth(&value, *expected) != *negated))
        }
        Expr::Cast(inner, target) => cast_typed(eval(inner, env, ctx, params)?, target),
        Expr::Unary(op, inner) => eval_unary(*op, eval(inner, env, ctx, params)?),
        Expr::Binary(op, left, right) => {
            if is_comparison(*op) {
                // 枚举：<,<=,>,>= 按定义顺序（`pg_enum.enumsortorder`）比较。
                if matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge) {
                    if let Some(name) = enum_expr_type(left, env.columns)
                        .or_else(|| enum_expr_type(right, env.columns))
                    {
                        let left_value = eval(left, env, ctx, params)?;
                        let right_value = eval(right, env, ctx, params)?;
                        if !left_value.is_null() && !right_value.is_null() {
                            let rank = |value: &Value| {
                                enum_rank(&name, &value.format())
                                    .map(Value::BigInt)
                                    .unwrap_or_else(|| value.clone())
                            };
                            return eval_binary(*op, rank(&left_value), rank(&right_value));
                        }
                        return eval_binary(*op, left_value, right_value);
                    }
                }
                // 数组排序是逐元素字典序（需要元素类型）；只支持 = / <>。
                if matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
                    && (static_array_kind(left, env.columns).is_some()
                        || static_array_kind(right, env.columns).is_some())
                {
                    return Err(Error::sql(
                        "0A000",
                        "array ordering comparisons (<, <=, >, >=) are not supported",
                    ));
                }
                let right_inner = match right.as_ref() {
                    Expr::At(inner, _) => inner.as_ref(),
                    other => other,
                };
                if let Expr::Func {
                    name: quantifier,
                    args,
                    ..
                } = right_inner
                {
                    if matches!(quantifier.as_str(), "any" | "all") {
                        let left_value = eval(left, env, ctx, params)?;
                        let array = match args.first() {
                            Some(expr) => eval(expr, env, ctx, params)?,
                            None => {
                                return Err(Error::sql(
                                    "42883",
                                    format!("{quantifier} requires an array"),
                                ))
                            }
                        };
                        let kind = args
                            .first()
                            .and_then(|arg| static_array_kind(arg, env.columns));
                        let items = parse_array_items_with(&array, kind)?;
                        return quantified_compare(*op, &left_value, &items, quantifier == "all");
                    }
                }
            }
            let mut left_value = eval(left, env, ctx, params)?;
            let mut right_value = eval(right, env, ctx, params)?;
            if is_comparison(*op) {
                left_value = cast_literal_to_peer(left, left_value, &right_value)?;
                right_value = cast_literal_to_peer(right, right_value, &left_value)?;
            }
            eval_binary(*op, left_value, right_value)
        }
        Expr::Func { name, args, .. } => eval_function(name, args, env, ctx, params),
        Expr::Subquery(query) => {
            let relation = execute_query_inner(
                // 子查询读取同一快照：通过 env 无法拿到 rt，交给 ExecContext 中的 engine 新开快照
                &*ctx.engine.begin_read()?,
                ctx,
                query,
                params,
                Some(env),
            )?;
            if relation.columns.len() != 1 {
                return Err(Error::sql("42601", "subquery must return only one column"));
            }
            match relation.rows.len() {
                0 => Ok(Value::Null),
                1 => Ok(relation.rows[0][0].clone()),
                _ => Err(Error::sql(
                    "21000",
                    "more than one row returned by a subquery",
                )),
            }
        }
        Expr::Exists(query) => {
            let relation =
                execute_query_inner(&*ctx.engine.begin_read()?, ctx, query, params, Some(env))?;
            Ok(Value::Boolean(!relation.rows.is_empty()))
        }
        Expr::InSubquery {
            expr,
            query,
            negated,
        } => {
            let mut value = eval(expr, env, ctx, params)?;
            let relation =
                execute_query_inner(&*ctx.engine.begin_read()?, ctx, query, params, Some(env))?;
            if let Some(peer) = relation
                .rows
                .iter()
                .find_map(|row| row.first())
                .filter(|value| !value.is_null())
            {
                value = cast_literal_to_peer(expr, value, peer)?;
            }
            in_values(
                &value,
                relation.rows.iter().map(|row| row[0].clone()),
                *negated,
            )
        }
        Expr::Case {
            operand,
            branches,
            else_expr,
        } => {
            let operand = operand
                .as_ref()
                .map(|expr| eval(expr, env, ctx, params))
                .transpose()?;
            for (condition, value) in branches {
                let matched = if let Some(operand) = &operand {
                    let condition = eval(condition, env, ctx, params)?;
                    operand.compare(&condition) == Some(Ordering::Equal)
                } else {
                    eval(condition, env, ctx, params)?.truth() == Some(true)
                };
                if matched {
                    return eval(value, env, ctx, params);
                }
            }
            match else_expr {
                Some(expr) => eval(expr, env, ctx, params),
                None => Ok(Value::Null),
            }
        }
        Expr::InList {
            expr,
            list,
            negated,
        } => {
            let value = eval(expr, env, ctx, params)?;
            let values = list
                .iter()
                .map(|item| {
                    let item_value = eval(item, env, ctx, params)?;
                    cast_literal_to_peer(item, item_value, &value)
                })
                .collect::<Result<Vec<_>>>()?;
            in_values(&value, values, *negated)
        }
    }
}

// ---------- 标量函数（条件、字符串、数学、时间） ----------

fn scalar_arg(
    args: &[Expr],
    index: usize,
    env: &Env<'_>,
    ctx: &mut ExecContext,
    params: &[Value],
    name: &str,
) -> Result<Value> {
    let expr = args.get(index).ok_or_else(|| {
        Error::sql(
            "42883",
            format!("{name} requires at least {} argument(s)", index + 1),
        )
    })?;
    eval(expr, env, ctx, params)
}

fn text_of(value: &Value, name: &str) -> Result<Option<String>> {
    match value {
        Value::Null => Ok(None),
        Value::Text(text) => Ok(Some(text.clone())),
        other => Err(Error::sql(
            "42804",
            format!("{name} expects text, got {}", other.type_name()),
        )),
    }
}

fn as_f64(value: &Value, name: &str) -> Result<Option<f64>> {
    match value {
        Value::Null => Ok(None),
        Value::BigInt(value) => Ok(Some(*value as f64)),
        Value::Double(value) => Ok(Some(*value)),
        Value::Numeric(value) => Ok(value.to_f64().map(Some).unwrap_or(None)),
        other => Err(Error::sql(
            "42804",
            format!("{name} expects a number, got {}", other.type_name()),
        )),
    }
}

fn as_big_decimal(value: &Value, name: &str) -> Result<Option<BigDecimal>> {
    match value {
        Value::Null => Ok(None),
        Value::BigInt(value) => Ok(Some(BigDecimal::from(*value))),
        Value::Double(value) => BigDecimal::from_str(&value.to_string())
            .map(Some)
            .map_err(|_| Error::sql("22P02", format!("{name}: invalid numeric"))),
        Value::Numeric(value) => Ok(Some(value.clone())),
        other => Err(Error::sql(
            "42804",
            format!("{name} expects a number, got {}", other.type_name()),
        )),
    }
}

fn substring_utf8(text: &str, start: i64, length: Option<i64>) -> Result<String> {
    if let Some(length) = length {
        if length < 0 {
            return Err(Error::sql("22011", "negative substring length not allowed"));
        }
    }
    let (start, length) = if start < 1 {
        let shift = 1 - start;
        (1, length.map(|length| (length - shift).max(0)))
    } else {
        (start, length)
    };
    let iter = text.chars().skip((start - 1) as usize);
    Ok(match length {
        Some(length) => iter.take(length as usize).collect(),
        None => iter.collect(),
    })
}

fn trim_chars(text: &str, chars: Option<&str>, left: bool, right: bool) -> String {
    let matches = |character: char| match chars {
        Some(set) => set.contains(character),
        None => character.is_whitespace(),
    };
    let mut result = text;
    if left {
        result = result.trim_start_matches(matches);
    }
    if right {
        result = result.trim_end_matches(matches);
    }
    result.to_string()
}

fn pad_text(text: &str, length: i64, fill: &str, left: bool) -> String {
    if length <= 0 {
        return String::new();
    }
    let target = length as usize;
    let characters: Vec<char> = text.chars().collect();
    if characters.len() >= target {
        return characters.into_iter().take(target).collect();
    }
    let fill: Vec<char> = fill.chars().collect();
    if fill.is_empty() {
        return text.to_string();
    }
    let mut padding = String::new();
    for index in 0..(target - characters.len()) {
        padding.push(fill[index % fill.len()]);
    }
    if left {
        format!("{padding}{text}")
    } else {
        format!("{text}{padding}")
    }
}

fn left_chars(text: &str, count: i64) -> String {
    if count >= 0 {
        text.chars().take(count as usize).collect()
    } else {
        let keep = (text.chars().count() as i64 + count).max(0) as usize;
        text.chars().take(keep).collect()
    }
}

fn right_chars(text: &str, count: i64) -> String {
    let total = text.chars().count();
    if count >= 0 {
        text.chars()
            .skip(total.saturating_sub(count as usize))
            .collect()
    } else {
        let drop = (-count) as usize;
        text.chars().skip(drop).collect()
    }
}

fn input_cast_type(name: &str) -> Option<(ColumnType, &'static str)> {
    Some(match name {
        "bool" | "boolean" => (ColumnType::Boolean, "bool"),
        "int2" | "smallint" => (ColumnType::BigInt, "int2"),
        "int4" | "int" | "integer" => (ColumnType::BigInt, "int4"),
        "int8" | "bigint" => (ColumnType::BigInt, "int8"),
        "float4" | "real" => (ColumnType::Double, "float4"),
        "float8" | "double precision" => (ColumnType::Double, "float8"),
        "numeric" | "decimal" => (
            ColumnType::Numeric {
                precision: 38,
                scale: 9,
            },
            "numeric",
        ),
        "date" => (ColumnType::Date, "date"),
        "time" => (ColumnType::Time, "time"),
        "timestamp" => (ColumnType::Timestamp, "timestamp"),
        "timestamptz" => (ColumnType::TimestampTz, "timestamptz"),
        "interval" => (ColumnType::Interval, "interval"),
        "uuid" => (ColumnType::Uuid, "uuid"),
        "json" | "jsonb" => (ColumnType::Jsonb, "jsonb"),
        "bytea" => (ColumnType::Bytea, "bytea"),
        _ => return None,
    })
}

#[inline(never)]
fn parse_datetime_format(text: &str, format: &str) -> Result<String> {
    fn fail(text: &str, format: &str) -> Error {
        Error::sql(
            "22007",
            format!("invalid value \"{text}\" for format \"{format}\""),
        )
    }
    fn month_number(name: &str) -> Option<u32> {
        const MONTHS: [&str; 12] = [
            "JANUARY",
            "FEBRUARY",
            "MARCH",
            "APRIL",
            "MAY",
            "JUNE",
            "JULY",
            "AUGUST",
            "SEPTEMBER",
            "OCTOBER",
            "NOVEMBER",
            "DECEMBER",
        ];
        let upper = name.to_ascii_uppercase();
        MONTHS
            .iter()
            .position(|month| *month == upper || month[..3] == upper)
            .map(|index| index as u32 + 1)
    }
    fn number(token: &str, field: &str, text: &str, format: &str) -> Result<u32> {
        token
            .trim()
            .parse::<u32>()
            .map_err(|_| fail(text, format))
            .and_then(|value| {
                if (field == "MM" || field == "DD") && !(1..=31).contains(&value) {
                    Err(fail(text, format))
                } else {
                    Ok(value)
                }
            })
    }

    let upper_format = format.to_ascii_uppercase();
    let time_marker = ["HH24", "HH12", "HH"]
        .iter()
        .find_map(|token| upper_format.find(token));
    let (date_text, date_format, time_text, time_format) = if let Some(marker) = time_marker {
        let format_date = format[..marker].trim_end();
        let format_time = format[marker..].trim();
        let mut parts = text.splitn(2, char::is_whitespace);
        let date = parts.next().unwrap_or_default();
        let time = parts.next().unwrap_or_default().trim();
        (date, format_date, time, format_time)
    } else {
        (text.trim(), format.trim(), "", "")
    };

    let iso_date = if format.len() == 8
        && upper_format == "YYYYMMDD"
        && upper_format.chars().all(|ch| ch.is_ascii_alphanumeric())
    {
        if date_text.len() != 8 {
            return Err(fail(text, format));
        }
        format!(
            "{}-{}-{}",
            &date_text[0..4],
            &date_text[4..6],
            &date_text[6..8]
        )
    } else {
        let separators = ['-', '/', '.', ' ', ','];
        let format_tokens: Vec<String> = date_format
            .split(|ch| separators.contains(&ch))
            .filter(|token| !token.is_empty())
            .map(|token| token.to_ascii_uppercase())
            .collect();
        let text_tokens: Vec<&str> = date_text
            .split(|ch| separators.contains(&ch))
            .filter(|token| !token.is_empty())
            .collect();
        if format_tokens.len() != text_tokens.len() || format_tokens.is_empty() {
            return Err(fail(text, format));
        }
        let (mut year, mut month, mut day) = (1970u32, 1u32, 1u32);
        for (token, value) in format_tokens.iter().zip(&text_tokens) {
            match token.as_str() {
                "YYYY" => year = number(value, "YYYY", text, format)?,
                "YY" => {
                    let short = number(value, "YY", text, format)?;
                    year = 2000 + short;
                }
                "MM" => month = number(value, "MM", text, format)?,
                "DD" => day = number(value, "DD", text, format)?,
                "MON" | "MONTH" => month = month_number(value).ok_or_else(|| fail(text, format))?,
                _ => {
                    return Err(Error::sql(
                        "0A000",
                        format!("to_date/to_timestamp format token \"{token}\" is not supported"),
                    ))
                }
            }
        }
        format!("{year:04}-{month:02}-{day:02}")
    };

    if time_format.is_empty() {
        return Ok(format!("{iso_date} 00:00:00"));
    }
    let format_tokens: Vec<String> = time_format
        .split(':')
        .map(|token| token.to_ascii_uppercase())
        .collect();
    let text_tokens: Vec<&str> = time_text.split(':').collect();
    if format_tokens.len() != text_tokens.len() {
        return Err(fail(text, format));
    }
    let (mut hour, mut minute, mut second) = (0u32, 0u32, 0u32);
    for (token, value) in format_tokens.iter().zip(&text_tokens) {
        match token.as_str() {
            "HH24" | "HH12" | "HH" => hour = number(value, "HH", text, format)?,
            "MI" => minute = number(value, "MI", text, format)?,
            "SS" => second = number(value, "SS", text, format)?,
            _ => {
                return Err(Error::sql(
                    "0A000",
                    format!("to_date/to_timestamp format token \"{token}\" is not supported"),
                ))
            }
        }
    }
    Ok(format!("{iso_date} {hour:02}:{minute:02}:{second:02}"))
}

fn eval_scalar_function(
    name: &str,
    args: &[Expr],
    env: &Env<'_>,
    ctx: &mut ExecContext,
    params: &[Value],
) -> Result<Option<Value>> {
    let value = match name {
        // `set_config(name, value, is_local)`：只为 PG 兼容的「无执行效果」参数而存在
        // （asyncpg 的类型自省会写 `set_config('jit','off',false)`）。
        "set_config" => {
            let name = eval(&args[0], env, ctx, params)?.format();
            let value = eval(&args[1], env, ctx, params)?.format();
            let (canonical, canonical_value) = crate::settings::set(&name, &value)?;
            if !crate::settings::is_accepted_without_effect(&canonical) {
                return Err(Error::sql(
                    "0A000",
                    format!(
                        "set_config() is only supported for parameters without execution effect; use SET {canonical}"
                    ),
                ));
            }
            Value::Text(canonical_value)
        }
        // ---- 数组函数（元素类型由数组参数的静态类型决定）----
        "array_length" | "cardinality" => {
            let array = eval(&args[0], env, ctx, params)?;
            if array.is_null() {
                return Ok(Some(Value::Null));
            }
            let kind = static_array_kind(&args[0], env.columns);
            let items = parse_array_items_with(&array, kind)?;
            if name == "cardinality" {
                Value::BigInt(items.len() as i64)
            } else {
                let dimension = eval(&args[1], env, ctx, params)?;
                let dimension = match dimension {
                    Value::BigInt(number) => number,
                    other => other.format().parse::<i64>().unwrap_or(0),
                };
                if dimension == 1 && !items.is_empty() {
                    Value::BigInt(items.len() as i64)
                } else {
                    Value::Null
                }
            }
        }
        "array_to_string" => {
            let array = eval(&args[0], env, ctx, params)?;
            if array.is_null() {
                return Ok(Some(Value::Null));
            }
            let kind = static_array_kind(&args[0], env.columns);
            let items = parse_array_items_with(&array, kind)?;
            let delimiter = eval(&args[1], env, ctx, params)?.format();
            let null_text = match args.get(2) {
                Some(expr) => {
                    let value = eval(expr, env, ctx, params)?;
                    if value.is_null() {
                        None
                    } else {
                        Some(value.format())
                    }
                }
                None => None,
            };
            let mut out = String::new();
            let mut first = true;
            for item in &items {
                if !first {
                    out.push_str(&delimiter);
                }
                first = false;
                if item.is_null() {
                    if let Some(null_text) = &null_text {
                        out.push_str(null_text);
                    }
                } else {
                    out.push_str(&item.format());
                }
            }
            Value::Text(out)
        }
        "array_append" | "array_prepend" | "array_cat" => {
            let array_index = usize::from(name == "array_prepend");
            let array = eval(&args[array_index], env, ctx, params)?;
            let kind = static_array_kind(&args[array_index], env.columns);
            let mut items = parse_array_items_with(&array, kind)?;
            let element_type = kind.map_or(ColumnType::Text, ArrayKind::element_type);
            match name {
                "array_cat" => {
                    let other = eval(&args[1], env, ctx, params)?;
                    let other_kind = static_array_kind(&args[1], env.columns).or(kind);
                    items.extend(parse_array_items_with(&other, other_kind)?);
                }
                "array_append" => {
                    let element = eval(&args[1], env, ctx, params)?;
                    items.push(coerce_array_element(element, element_type)?);
                }
                _ => {
                    let element = eval(&args[0], env, ctx, params)?;
                    items.insert(0, coerce_array_element(element, element_type)?);
                }
            }
            Value::Text(array_literal(&items))
        }
        "coalesce" => {
            for arg in args {
                let value = eval(arg, env, ctx, params)?;
                if !value.is_null() {
                    return Ok(Some(value));
                }
            }
            Value::Null
        }
        "greatest" | "least" => {
            let mut best: Option<Value> = None;
            for arg in args {
                let value = eval(arg, env, ctx, params)?;
                if value.is_null() {
                    continue;
                }
                best = Some(match best {
                    None => value,
                    Some(current) => {
                        let ordering = value.compare(&current).ok_or_else(|| {
                            Error::sql(
                                "42804",
                                format!(
                                    "cannot compare {} and {}",
                                    value.type_name(),
                                    current.type_name()
                                ),
                            )
                        })?;
                        let take = if name == "greatest" {
                            ordering == Ordering::Greater
                        } else {
                            ordering == Ordering::Less
                        };
                        if take {
                            value
                        } else {
                            current
                        }
                    }
                });
            }
            best.unwrap_or(Value::Null)
        }
        "num_nulls" | "num_nonnulls" => {
            let mut count = 0i64;
            for arg in args {
                let value = eval(arg, env, ctx, params)?;
                let matched = if name == "num_nulls" {
                    value.is_null()
                } else {
                    !value.is_null()
                };
                if matched {
                    count += 1;
                }
            }
            Value::BigInt(count)
        }
        "pg_size_bytes" => {
            let value = scalar_arg(args, 0, env, ctx, params, name)?;
            let Some(text) = text_of(&value, name)? else {
                return Ok(Some(Value::Null));
            };
            Value::BigInt(parse_size_bytes(&text)?)
        }
        "pg_size_pretty" => {
            let value = scalar_arg(args, 0, env, ctx, params, name)?;
            if value.is_null() {
                return Ok(Some(Value::Null));
            }
            Value::Text(format_size_pretty(&value)?)
        }
        "booleq" | "boolne" => {
            let left = scalar_arg(args, 0, env, ctx, params, name)?;
            let right = scalar_arg(args, 1, env, ctx, params, name)?;
            if left.is_null() || right.is_null() {
                Value::Null
            } else {
                let (Value::Boolean(a), Value::Boolean(b)) = (&left, &right) else {
                    return Err(Error::sql(
                        "42883",
                        format!("{name} expects boolean arguments"),
                    ));
                };
                Value::Boolean(if name == "booleq" { a == b } else { a != b })
            }
        }
        "length" | "char_length" | "character_length" => {
            let value = scalar_arg(args, 0, env, ctx, params, name)?;
            let text = match &value {
                Value::Null => return Ok(Some(Value::Null)),
                Value::Text(text) => text,
                _ => {
                    return Err(Error::sql(
                        "42883",
                        format!("function {name}({}) does not exist", pg_type_name(&value)),
                    )
                    .with_hint(
                        "No function matches the given name and argument types. You might need to add explicit type casts.",
                    ));
                }
            };
            Value::BigInt(text.chars().count() as i64)
        }
        "octet_length" => {
            let Some(text) = text_of(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            Value::BigInt(text.len() as i64)
        }
        "upper" | "lower" | "reverse" => {
            let Some(text) = text_of(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            Value::Text(match name {
                "upper" => text.to_uppercase(),
                "lower" => text.to_lowercase(),
                _ => text.chars().rev().collect(),
            })
        }
        "substr" | "substring" => {
            let Some(text) = text_of(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let start_value = scalar_arg(args, 1, env, ctx, params, name)?;
            if start_value.is_null() {
                return Ok(Some(Value::Null));
            }
            let start = match start_value {
                Value::BigInt(value) => value,
                other => {
                    return Err(Error::sql(
                        "42804",
                        format!("{name} start must be an integer, got {}", other.type_name()),
                    ))
                }
            };
            let length = match args.get(2) {
                Some(_) => {
                    let value = scalar_arg(args, 2, env, ctx, params, name)?;
                    match value {
                        Value::Null => return Ok(Some(Value::Null)),
                        Value::BigInt(value) => Some(value),
                        other => {
                            return Err(Error::sql(
                                "42804",
                                format!(
                                    "{name} length must be an integer, got {}",
                                    other.type_name()
                                ),
                            ))
                        }
                    }
                }
                None => None,
            };
            Value::Text(substring_utf8(&text, start, length)?)
        }
        "replace" => {
            let Some(text) = text_of(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let Some(from) = text_of(&scalar_arg(args, 1, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let Some(to) = text_of(&scalar_arg(args, 2, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            Value::Text(text.replace(&from, &to))
        }
        "btrim" | "trim" | "ltrim" | "rtrim" => {
            let Some(text) = text_of(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let chars = match args.get(1) {
                Some(_) => text_of(&scalar_arg(args, 1, env, ctx, params, name)?, name)?,
                None => None,
            };
            let (left, right) = match name {
                "ltrim" => (true, false),
                "rtrim" => (false, true),
                _ => (true, true),
            };
            Value::Text(trim_chars(&text, chars.as_deref(), left, right))
        }
        "concat" => {
            let mut result = String::new();
            for arg in args {
                let value = eval(arg, env, ctx, params)?;
                if value.is_null() {
                    continue;
                }
                result.push_str(&value.format());
            }
            Value::Text(result)
        }
        "concat_ws" => {
            let separator = scalar_arg(args, 0, env, ctx, params, name)?;
            if separator.is_null() {
                return Ok(Some(Value::Null));
            }
            let separator = separator.format();
            let mut parts = Vec::new();
            for arg in &args[1..] {
                let value = eval(arg, env, ctx, params)?;
                if !value.is_null() {
                    parts.push(value.format());
                }
            }
            Value::Text(parts.join(&separator))
        }
        "quote_literal" => {
            let value = scalar_arg(args, 0, env, ctx, params, name)?;
            if value.is_null() {
                return Ok(Some(Value::Null));
            }
            let Some(text) = text_of(&value, name)? else {
                return Ok(Some(Value::Null));
            };
            Value::Text(quote_sql_literal(&text))
        }
        "format" => {
            let value = scalar_arg(args, 0, env, ctx, params, name)?;
            if value.is_null() {
                return Ok(Some(Value::Null));
            }
            let Some(pattern) = text_of(&value, name)? else {
                return Ok(Some(Value::Null));
            };
            let mut values = Vec::with_capacity(args.len().saturating_sub(1));
            for arg in &args[1..] {
                values.push(eval(arg, env, ctx, params)?);
            }
            Value::Text(format_sql(&pattern, &values)?)
        }
        "split_part" => {
            let Some(text) = text_of(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let Some(delimiter) = text_of(&scalar_arg(args, 1, env, ctx, params, name)?, name)?
            else {
                return Ok(Some(Value::Null));
            };
            let index = match scalar_arg(args, 2, env, ctx, params, name)? {
                Value::BigInt(value) => value,
                Value::Null => return Ok(Some(Value::Null)),
                other => {
                    return Err(Error::sql(
                        "42804",
                        format!(
                            "split_part index must be an integer, got {}",
                            other.type_name()
                        ),
                    ))
                }
            };
            if index == 0 {
                return Err(Error::sql("22023", "field position must not be zero"));
            }
            let parts: Vec<&str> = text.split(&delimiter).collect();
            let result = if index > 0 {
                parts.get(index as usize - 1)
            } else {
                parts
                    .len()
                    .checked_sub((-index) as usize)
                    .and_then(|i| parts.get(i))
            };
            Value::Text(result.unwrap_or(&"").to_string())
        }
        "initcap" => {
            let Some(text) = text_of(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let mut output = String::new();
            let mut start = true;
            for ch in text.chars() {
                if ch.is_alphanumeric() {
                    if start {
                        output.extend(ch.to_uppercase());
                    } else {
                        output.extend(ch.to_lowercase());
                    }
                    start = false;
                } else {
                    output.push(ch);
                    start = true;
                }
            }
            Value::Text(output)
        }
        "translate" => {
            let Some(text) = text_of(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let Some(from) = text_of(&scalar_arg(args, 1, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let Some(to) = text_of(&scalar_arg(args, 2, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let from: Vec<char> = from.chars().collect();
            let to: Vec<char> = to.chars().collect();
            let mut output = String::new();
            for ch in text.chars() {
                if let Some(index) = from.iter().position(|item| *item == ch) {
                    if let Some(replacement) = to.get(index) {
                        output.push(*replacement);
                    }
                } else {
                    output.push(ch);
                }
            }
            Value::Text(output)
        }
        "regexp_replace" => {
            let Some(text) = text_of(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let Some(pattern) = text_of(&scalar_arg(args, 1, env, ctx, params, name)?, name)?
            else {
                return Ok(Some(Value::Null));
            };
            let Some(replacement) = text_of(&scalar_arg(args, 2, env, ctx, params, name)?, name)?
            else {
                return Ok(Some(Value::Null));
            };
            let flags = match args.get(3) {
                Some(_) => text_of(&scalar_arg(args, 3, env, ctx, params, name)?, name)?
                    .unwrap_or_default(),
                None => String::new(),
            };
            let mut builder = regex::RegexBuilder::new(&pattern);
            builder.case_insensitive(flags.contains('i'));
            let regex = builder.build().map_err(|error| {
                Error::sql("2201B", format!("invalid regular expression: {error}"))
            })?;
            let replacement = regex_replacement(&replacement);
            let result = if flags.contains('g') {
                regex.replace_all(&text, replacement.as_str())
            } else {
                regex.replace(&text, replacement.as_str())
            };
            Value::Text(result.into_owned())
        }
        "to_char" => {
            let value = scalar_arg(args, 0, env, ctx, params, name)?;
            if value.is_null() {
                return Ok(Some(Value::Null));
            }
            let Some(pattern) = text_of(&scalar_arg(args, 1, env, ctx, params, name)?, name)?
            else {
                return Ok(Some(Value::Null));
            };
            Value::Text(crate::value::to_char(&value, &pattern)?)
        }
        "to_timestamp" => {
            if args.len() == 1 {
                let value = scalar_arg(args, 0, env, ctx, params, name)?;
                if value.is_null() {
                    return Ok(Some(Value::Null));
                }
                let micros = match value {
                    Value::BigInt(seconds) => seconds.saturating_mul(1_000_000),
                    Value::Double(seconds) => (seconds * 1_000_000.0) as i64,
                    Value::Numeric(seconds) => {
                        (seconds.to_f64().unwrap_or_default() * 1_000_000.0) as i64
                    }
                    other => {
                        return Err(Error::sql(
                            "42804",
                            format!(
                                "to_timestamp expects numeric seconds, got {}",
                                other.type_name()
                            ),
                        ))
                    }
                };
                return Ok(Some(Value::TimestampTz(micros)));
            }
            let Some(text) = text_of(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let Some(format) = text_of(&scalar_arg(args, 1, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let iso = parse_datetime_format(&text, &format)?;
            Value::TimestampTz(crate::value::parse_timestamp(&iso)?)
        }
        "to_date" => {
            let Some(text) = text_of(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let Some(format) = text_of(&scalar_arg(args, 1, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let iso = parse_datetime_format(&text, &format)?;
            let date = iso.split(' ').next().unwrap_or(&iso).to_string();
            Value::Date(crate::value::parse_date(&date)?)
        }
        "left" | "right" => {
            let Some(text) = text_of(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let count = match scalar_arg(args, 1, env, ctx, params, name)? {
                Value::Null => return Ok(Some(Value::Null)),
                Value::BigInt(value) => value,
                other => {
                    return Err(Error::sql(
                        "42804",
                        format!("{name} count must be an integer, got {}", other.type_name()),
                    ))
                }
            };
            Value::Text(if name == "left" {
                left_chars(&text, count)
            } else {
                right_chars(&text, count)
            })
        }
        "strpos" | "position" => {
            let Some(text) = text_of(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let Some(needle) = text_of(&scalar_arg(args, 1, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let position = text
                .find(&needle)
                .map_or(0, |byte| text[..byte].chars().count() as i64 + 1);
            Value::BigInt(position)
        }
        "repeat" => {
            let Some(text) = text_of(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let count = match scalar_arg(args, 1, env, ctx, params, name)? {
                Value::Null => return Ok(Some(Value::Null)),
                Value::BigInt(value) => value,
                other => {
                    return Err(Error::sql(
                        "42804",
                        format!("{name} count must be an integer, got {}", other.type_name()),
                    ))
                }
            };
            Value::Text(text.repeat(count.max(0) as usize))
        }
        "lpad" | "rpad" => {
            let Some(text) = text_of(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let length = match scalar_arg(args, 1, env, ctx, params, name)? {
                Value::Null => return Ok(Some(Value::Null)),
                Value::BigInt(value) => value,
                other => {
                    return Err(Error::sql(
                        "42804",
                        format!(
                            "{name} length must be an integer, got {}",
                            other.type_name()
                        ),
                    ))
                }
            };
            let fill = match args.get(2) {
                Some(_) => match text_of(&scalar_arg(args, 2, env, ctx, params, name)?, name)? {
                    Some(fill) => fill,
                    None => return Ok(Some(Value::Null)),
                },
                None => " ".to_string(),
            };
            Value::Text(pad_text(&text, length, &fill, name == "lpad"))
        }
        "abs" => match scalar_arg(args, 0, env, ctx, params, name)? {
            Value::Null => Value::Null,
            Value::BigInt(value) => Value::BigInt(
                value
                    .checked_abs()
                    .ok_or_else(|| Error::sql("22003", "bigint out of range"))?,
            ),
            Value::Double(value) => Value::Double(value.abs()),
            Value::Numeric(value) => Value::Numeric(value.abs()),
            other => {
                return Err(Error::sql(
                    "42804",
                    format!("abs expects a number, got {}", other.type_name()),
                ))
            }
        },
        "mod" => {
            let left = scalar_arg(args, 0, env, ctx, params, name)?;
            let right = scalar_arg(args, 1, env, ctx, params, name)?;
            if left.is_null() || right.is_null() {
                Value::Null
            } else if let (Value::BigInt(left), Value::BigInt(right)) = (&left, &right) {
                if *right == 0 {
                    return Err(Error::sql("22012", "division by zero"));
                }
                Value::BigInt(
                    left.checked_rem(*right)
                        .ok_or_else(|| Error::sql("22003", "bigint out of range"))?,
                )
            } else {
                let Some(left) = as_big_decimal(&left, name)? else {
                    return Ok(Some(Value::Null));
                };
                let Some(right) = as_big_decimal(&right, name)? else {
                    return Ok(Some(Value::Null));
                };
                if right.is_zero() {
                    return Err(Error::sql("22012", "division by zero"));
                }
                Value::Numeric(left % right)
            }
        }
        "sqrt" => {
            let Some(value) = as_f64(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            if value < 0.0 {
                return Err(Error::sql(
                    "2201F",
                    "cannot take square root of a negative number",
                ));
            }
            Value::Double(value.sqrt())
        }
        "power" => {
            let Some(base) = as_f64(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let Some(exponent) = as_f64(&scalar_arg(args, 1, env, ctx, params, name)?, name)?
            else {
                return Ok(Some(Value::Null));
            };
            Value::Double(base.powf(exponent))
        }
        "round" | "floor" | "ceil" | "ceiling" | "trunc" => {
            let first = scalar_arg(args, 0, env, ctx, params, name)?;
            if first.is_null() {
                return Ok(Some(Value::Null));
            }
            let digits = match args.get(1) {
                Some(_) => match scalar_arg(args, 1, env, ctx, params, name)? {
                    Value::Null => return Ok(Some(Value::Null)),
                    Value::BigInt(value) => Some(value),
                    other => {
                        return Err(Error::sql(
                            "42804",
                            format!(
                                "{name} digits must be an integer, got {}",
                                other.type_name()
                            ),
                        ))
                    }
                },
                None => None,
            };
            let mode = match name {
                "floor" => RoundingMode::Floor,
                "ceil" | "ceiling" => RoundingMode::Ceiling,
                "trunc" => RoundingMode::Down,
                _ => RoundingMode::HalfUp,
            };
            match first {
                Value::BigInt(value) => Value::BigInt(value),
                Value::Double(value) => match name {
                    "round" if digits.is_none() => Value::Double(value.round()),
                    "floor" => Value::Double(value.floor()),
                    "ceil" | "ceiling" => Value::Double(value.ceil()),
                    "trunc" => Value::Double(value.trunc()),
                    _ => {
                        let decimal = BigDecimal::from_str(&value.to_string())
                            .map_err(|_| Error::sql("22P02", "invalid numeric"))?;
                        Value::Numeric(decimal.with_scale_round(digits.unwrap_or(0), mode))
                    }
                },
                Value::Numeric(value) => {
                    Value::Numeric(value.with_scale_round(digits.unwrap_or(0), mode))
                }
                other => {
                    return Err(Error::sql(
                        "42804",
                        format!("{name} expects a number, got {}", other.type_name()),
                    ))
                }
            }
        }
        "now" | "current_timestamp" | "localtimestamp" => {
            Value::TimestampTz(crate::value::now_micros())
        }
        "current_date" => Value::Date(crate::value::now_micros().div_euclid(86_400_000_000) as i32),
        "current_time" => Value::Time(crate::value::now_micros().rem_euclid(86_400_000_000)),
        "array" => Value::Text(array_literal(
            &args
                .iter()
                .map(|arg| eval(arg, env, ctx, params))
                .collect::<Result<Vec<_>>>()?,
        )),
        "extract" => {
            let Some(field) = text_of(&scalar_arg(args, 0, env, ctx, params, name)?, name)? else {
                return Ok(Some(Value::Null));
            };
            let value = scalar_arg(args, 1, env, ctx, params, name)?;
            if value.is_null() {
                return Ok(Some(Value::Null));
            }
            crate::value::extract_field(&field, &value)?
        }
        _ => return Ok(None),
    };
    Ok(Some(value))
}

fn expand_variadic_args(
    _name: &str,
    args: &[Expr],
    env: &Env<'_>,
    ctx: &mut ExecContext,
    params: &[Value],
) -> Result<Vec<Expr>> {
    let mut expanded = Vec::new();
    for arg in args {
        if let Expr::Variadic(inner) = arg {
            let value = eval(inner, env, ctx, params)?;
            if value.is_null() {
                continue;
            }
            let Value::Text(text) = &value else {
                return Err(Error::sql("42804", "VARIADIC argument must be an array"));
            };
            for item in parse_array_items(&Value::Text(text.clone()))? {
                expanded.push(Expr::Literal(item));
            }
        } else {
            expanded.push(arg.clone());
        }
    }
    Ok(expanded)
}

fn eval_function(
    name: &str,
    args: &[Expr],
    env: &Env<'_>,
    ctx: &mut ExecContext,
    params: &[Value],
) -> Result<Value> {
    if name == "concat" {
        for arg in args {
            if let Expr::Variadic(inner) = arg {
                if eval(inner, env, ctx, params)?.is_null() {
                    return Ok(Value::Null);
                }
            }
        }
    }
    let expanded = expand_variadic_args(name, args, env, ctx, params)?;
    let args = expanded.as_slice();
    let text_arg = |index: usize, args: &[Expr], ctx: &mut ExecContext| -> Result<String> {
        let expr = args
            .get(index)
            .ok_or_else(|| Error::sql("42883", format!("function {name} requires an argument")))?;
        match eval(expr, env, ctx, params)? {
            Value::Text(value) => Ok(value),
            other => Err(Error::sql(
                "42804",
                format!("sequence name must be TEXT, not {}", other.type_name()),
            )),
        }
    };
    if matches!(name, "row_number" | "rank" | "dense_rank") {
        // 窗口函数必须有 OVER；没有 OVER 是语法/语义错误，不能返回常量。
        return Err(Error::sql(
            "42P20",
            format!("window function {name} requires an OVER clause"),
        ));
    }
    if let Some(value) = eval_scalar_function(name, args, env, ctx, params)? {
        return Ok(value);
    }
    match name {
        "nextval" => {
            let name = text_arg(0, args, ctx)?;
            Ok(Value::BigInt(ctx.nextval(&name)?))
        }
        "currval" => {
            let name = text_arg(0, args, ctx)?;
            ctx.currval
                .get(&name)
                .copied()
                .map(Value::BigInt)
                .ok_or_else(|| {
                    Error::sql(
                        "55000",
                        format!(
                            "currval of sequence \"{name}\" is not yet defined in this session"
                        ),
                    )
                })
        }
        "setval" => {
            let name = text_arg(0, args, ctx)?;
            let value_expr = args
                .get(1)
                .ok_or_else(|| Error::sql("42883", "setval requires two arguments"))?;
            let value = match eval(value_expr, env, ctx, params)? {
                Value::BigInt(value) => value,
                other => {
                    return Err(Error::sql(
                        "42804",
                        format!("setval value must be BIGINT, not {}", other.type_name()),
                    ))
                }
            };
            Ok(Value::BigInt(ctx.setval(&name, value)?))
        }
        "version" => Ok(Value::Text(
            "PostgreSQL 16.0 (dayudb 0.1.0) on x86_64-pc-linux-gnu".into(),
        )),
        "jsonb_typeof" => match args.first() {
            Some(expr) => match eval(expr, env, ctx, params)? {
                Value::Null => Ok(Value::Null),
                Value::Jsonb(json) => Ok(Value::Text(json.type_name().to_string())),
                other => Err(Error::sql(
                    "42804",
                    format!("jsonb_typeof requires JSONB, got {}", other.type_name()),
                )),
            },
            None => Err(Error::sql("42883", "jsonb_typeof requires an argument")),
        },
        "jsonb_array_length" => match args.first() {
            Some(expr) => match eval(expr, env, ctx, params)? {
                Value::Null => Ok(Value::Null),
                Value::Jsonb(crate::json::Json::Array(items)) => {
                    Ok(Value::BigInt(items.len() as i64))
                }
                other => Err(Error::sql(
                    "42804",
                    format!(
                        "jsonb_array_length requires a JSONB array, got {}",
                        other.type_name()
                    ),
                )),
            },
            None => Err(Error::sql(
                "42883",
                "jsonb_array_length requires an argument",
            )),
        },
        "jsonb_build_object" => {
            if !args.len().is_multiple_of(2) {
                return Err(Error::sql(
                    "22023",
                    "jsonb_build_object requires an even number of arguments",
                ));
            }
            let mut entries = std::collections::BTreeMap::new();
            let mut index = 0usize;
            while index < args.len() {
                let key = match eval(&args[index], env, ctx, params)? {
                    Value::Null => return Ok(Value::Null),
                    other => other.format(),
                };
                let value = crate::value::to_jsonb(&eval(&args[index + 1], env, ctx, params)?)?;
                entries.insert(key, value);
                index += 2;
            }
            Ok(Value::Jsonb(crate::json::Json::Object(entries)))
        }
        "to_jsonb" | "to_json" => match args.first() {
            Some(expr) => {
                let value = eval(expr, env, ctx, params)?;
                Ok(Value::Jsonb(crate::value::to_jsonb(&value)?))
            }
            None => Err(Error::sql("42883", "to_jsonb requires an argument")),
        },
        "jsonb_extract_path" | "jsonb_extract_path_text" => {
            let mut arguments = args.iter();
            let Some(first) = arguments.next() else {
                return Err(Error::sql("42883", "jsonb_extract_path requires arguments"));
            };
            let document = match eval(first, env, ctx, params)? {
                Value::Jsonb(json) => json,
                Value::Null => return Ok(Value::Null),
                other => {
                    return Err(Error::sql(
                        "42804",
                        format!(
                            "jsonb_extract_path requires JSONB, got {}",
                            other.type_name()
                        ),
                    ))
                }
            };
            let mut path = Vec::new();
            for argument in arguments {
                match eval(argument, env, ctx, params)? {
                    Value::Null => return Ok(Value::Null),
                    value => path.push(value),
                }
            }
            let mut current = &document;
            let mut found = true;
            for step in &path {
                let next = match step {
                    Value::Text(key) => current.get_key(key).or_else(|| {
                        key.parse::<i64>()
                            .ok()
                            .and_then(|index| current.get_index(index))
                    }),
                    Value::BigInt(index) => current.get_index(*index),
                    other => current.get_key(&other.format()),
                };
                match next {
                    Some(value) => current = value,
                    None => {
                        found = false;
                        break;
                    }
                }
            }
            if !found {
                return Ok(Value::Null);
            }
            Ok(if name.eq_ignore_ascii_case("jsonb_extract_path_text") {
                match current {
                    crate::json::Json::String(text) => Value::Text(text.clone()),
                    crate::json::Json::Null => Value::Null,
                    other => Value::Text(other.to_canonical()),
                }
            } else {
                Value::Jsonb(current.clone())
            })
        }
        "jsonb_pretty" | "jsonb_strip_nulls" => match args.first() {
            Some(expr) => match eval(expr, env, ctx, params)? {
                Value::Jsonb(json) => Ok(Value::Text(json.to_canonical())),
                _ => Ok(Value::Null),
            },
            None => Err(Error::sql("42883", "jsonb_pretty requires an argument")),
        },
        "session_user" => Ok(Value::Text(
            ctx.session_user
                .clone()
                .unwrap_or_else(|| ctx.user().to_string()),
        )),
        "current_user" | "user" | "current_role" => Ok(Value::Text(ctx.user().to_string())),
        "current_setting" => {
            let Some(first) = args.first() else {
                return Ok(Value::Null);
            };
            let value = eval(first, env, ctx, params)?;
            let Value::Text(setting) = value else {
                return Ok(Value::Null);
            };
            let missing_ok = match args.get(1) {
                Some(expr) => eval(expr, env, ctx, params)?.truth() == Some(true),
                None => false,
            };
            match ctx.settings.get(&setting.to_ascii_lowercase()) {
                Some(value) => Ok(Value::Text(value.clone())),
                None if missing_ok => Ok(Value::Null),
                None => Err(Error::sql(
                    "42704",
                    format!("unrecognized configuration parameter \"{setting}\""),
                )),
            }
        }
        "has_table_privilege"
        | "has_schema_privilege"
        | "has_database_privilege"
        | "has_function_privilege" => {
            let mut values = Vec::new();
            for arg in args {
                values.push(eval(arg, env, ctx, params)?);
            }
            let (role, privilege) = if values.len() >= 3 {
                let Value::Text(role) = &values[0] else {
                    return Ok(Value::Null);
                };
                let Value::Text(privilege) = &values[2] else {
                    return Ok(Value::Null);
                };
                (role.clone(), privilege.clone())
            } else if values.len() == 2 {
                let Value::Text(privilege) = &values[1] else {
                    return Ok(Value::Null);
                };
                (ctx.user().to_string(), privilege.clone())
            } else {
                return Ok(Value::Null);
            };
            let read = ctx.engine.begin_read()?;
            let is_superuser = role == catalog::BOOTSTRAP_USER
                || catalog::get_role(&*read, &role)?.is_some_and(|role| role.superuser);
            if is_superuser {
                return Ok(Value::Boolean(true));
            }
            if name == "has_table_privilege" {
                let Some(Value::Text(table)) = values.get(if values.len() >= 3 { 1 } else { 0 })
                else {
                    return Ok(Value::Null);
                };
                let Some(table) = catalog::get_table(&*read, table)? else {
                    return Ok(Value::Null);
                };
                if table.owner == role {
                    return Ok(Value::Boolean(true));
                }
                let privilege = if privilege.eq_ignore_ascii_case("all") {
                    Some(Privilege::Select)
                } else {
                    Privilege::parse(&privilege)
                };
                let Some(privilege) = privilege else {
                    return Ok(Value::Null);
                };
                let allowed = catalog::get_grant(&*read, &table.name, &role)?
                    .is_some_and(|grant| grant.grants(privilege));
                return Ok(Value::Boolean(allowed));
            }
            Ok(Value::Boolean(role == ctx.user()))
        }
        "shobj_description" | "obj_description" | "col_description" => {
            let Some(first) = args.first() else {
                return Ok(Value::Null);
            };
            let value = eval(first, env, ctx, params)?;
            let Value::Text(object_name) = value else {
                return Ok(Value::Null);
            };
            let catalog_name = match args.get(1) {
                Some(expr) => match eval(expr, env, ctx, params)? {
                    Value::Text(value) => Some(value),
                    _ => None,
                },
                None => None,
            };
            let prefix = match name {
                "col_description" => "column",
                _ if catalog_name.as_deref() == Some("pg_authid") => "role",
                _ => "table",
            };
            let read = ctx.engine.begin_read()?;
            Ok(
                catalog::get_comment(&*read, &format!("{prefix}:{object_name}"))?
                    .map_or(Value::Null, Value::Text),
            )
        }
        "pg_get_viewdef" => {
            let Some(first) = args.first() else {
                return Ok(Value::Null);
            };
            let value = eval(first, env, ctx, params)?;
            let read = ctx.engine.begin_read()?;
            let view = match &value {
                Value::Text(name) => catalog::get_view(&*read, name)?,
                Value::BigInt(oid) => {
                    let mut found = None;
                    for view in catalog::list_views(&*read)? {
                        if crate::catalog_views::view_oid(&view.name) == *oid {
                            found = Some(view);
                            break;
                        }
                    }
                    found
                }
                _ => None,
            };
            Ok(view.map_or(Value::Null, |view| Value::Text(view.sql)))
        }
        "pg_index_column_has_property" => {
            let mut values = Vec::new();
            for index in 0..3 {
                values.push(scalar_arg(args, index, env, ctx, params, name)?);
            }
            let read = ctx.engine.begin_read()?;
            let index = match &values[0] {
                Value::Text(name) => catalog::get_index(&*read, name)?,
                Value::BigInt(oid) => {
                    let mut found = None;
                    for index in catalog::list_indexes(&*read, None)? {
                        if crate::catalog_views::index_oid(&index.name) == *oid {
                            found = Some(index);
                            break;
                        }
                    }
                    found
                }
                _ => None,
            };
            let Some(index) = index else {
                return Ok(Value::Null);
            };
            let Value::BigInt(position) = values[1] else {
                return Ok(Value::Null);
            };
            let Value::Text(property) = &values[2] else {
                return Ok(Value::Null);
            };
            let Some(column) = index.columns.get(position.saturating_sub(1) as usize) else {
                return Ok(Value::Null);
            };
            let result = match property.as_str() {
                "asc" => Some(!column.desc),
                "desc" => Some(column.desc),
                "nulls_first" => Some(column.desc),
                "nulls_last" => Some(!column.desc),
                "orderable" | "returnable" | "search_array" | "search_nulls" => Some(true),
                "distance_orderable" => Some(false),
                _ => None,
            };
            Ok(result.map_or(Value::Null, Value::Boolean))
        }
        "pg_index_has_property" => {
            let index_value = scalar_arg(args, 0, env, ctx, params, name)?;
            let property = scalar_arg(args, 1, env, ctx, params, name)?;
            let Value::Text(property) = property else {
                return Ok(Value::Null);
            };
            let read = ctx.engine.begin_read()?;
            let exists = match &index_value {
                Value::Text(name) => catalog::get_index(&*read, name)?.is_some(),
                Value::BigInt(oid) => catalog::list_indexes(&*read, None)?
                    .iter()
                    .any(|index| crate::catalog_views::index_oid(&index.name) == *oid),
                _ => false,
            };
            if !exists {
                return Ok(Value::Null);
            }
            let result = match property.as_str() {
                "clusterable" | "index_scan" | "bitmap_scan" | "backward_scan" => Some(true),
                "can_order" | "can_unique" | "can_multi_col" | "can_exclude" | "can_include" => {
                    Some(true)
                }
                _ => None,
            };
            Ok(result.map_or(Value::Null, Value::Boolean))
        }
        "pg_get_userbyid" => match args.first() {
            Some(expr) => match eval(expr, env, ctx, params)? {
                Value::BigInt(oid) => {
                    let read = ctx.engine.begin_read()?;
                    let name = crate::catalog_views::user_name_by_oid(&*read, oid)?;
                    Ok(Value::Text(name))
                }
                _ => Ok(Value::Null),
            },
            None => Ok(Value::Null),
        },
        "pg_encoding_to_char" => Ok(Value::Text("UTF8".into())),
        "pg_input_is_valid" => {
            let text = match args.first() {
                Some(expr) => eval(expr, env, ctx, params)?,
                None => Value::Null,
            };
            let type_name = match args.get(1) {
                Some(expr) => eval(expr, env, ctx, params)?,
                None => Value::Null,
            };
            match (text, type_name) {
                (Value::Text(text), Value::Text(name)) => {
                    let Some((ty, declared)) = input_cast_type(&name) else {
                        return Ok(Value::Null);
                    };
                    let modifier = -1;
                    let value = cast(Value::Text(text), ty)
                        .and_then(|value| enforce_declared_write(value, declared, modifier));
                    Ok(Value::Boolean(value.is_ok()))
                }
                _ => Ok(Value::Null),
            }
        }
        "pg_get_serial_sequence" => {
            let table = match args.first() {
                Some(expr) => eval(expr, env, ctx, params)?,
                None => Value::Null,
            };
            let column = match args.get(1) {
                Some(expr) => eval(expr, env, ctx, params)?,
                None => Value::Null,
            };
            match (table, column) {
                (Value::Text(table), Value::Text(column)) => {
                    let table_name = table
                        .trim_matches('"')
                        .rsplit('.')
                        .next()
                        .unwrap_or(&table)
                        .trim_matches('"')
                        .to_string();
                    let column_name = column.trim_matches('"').to_string();
                    let engine = Arc::clone(&ctx.engine);
                    let read = engine.begin_read()?;
                    let Some(table) = catalog::get_table(&*read, &table_name)? else {
                        return Ok(Value::Null);
                    };
                    match table
                        .column(&column_name)
                        .and_then(|(_, column)| column.sequence.as_ref())
                    {
                        Some(sequence) => Ok(Value::Text(format!("main.{}", sequence.name))),
                        None => Ok(Value::Null),
                    }
                }
                _ => Ok(Value::Null),
            }
        }
        "json_build_object" => Ok(Value::Text("{}".into())),
        "array_agg" | "json_agg" | "jsonb_agg" => Ok(Value::Text("[]".into())),
        "row_number" | "rank" | "dense_rank" => Ok(Value::BigInt(1)),
        "_pg_expandarray" => Ok(Value::BigInt(1)),
        "nullif" => {
            let first = args
                .first()
                .map_or(Ok(Value::Null), |expr| eval(expr, env, ctx, params))?;
            let second = args
                .get(1)
                .map_or(Ok(Value::Null), |expr| eval(expr, env, ctx, params))?;
            if first.compare(&second) == Some(Ordering::Equal) {
                Ok(Value::Null)
            } else {
                Ok(first)
            }
        }
        "array_length" => Ok(Value::Null),
        "array_to_string" => match args.first() {
            Some(expr) => Ok(eval(expr, env, ctx, params)?),
            None => Ok(Value::Null),
        },
        "any" => match args.first() {
            Some(expr) => Ok(eval(expr, env, ctx, params)?),
            None => Ok(Value::Boolean(false)),
        },
        "pg_get_statisticsobjdef_columns" => Ok(Value::Text(String::new())),
        "pg_partition_ancestors" => match args.first() {
            Some(expr) => Ok(eval(expr, env, ctx, params)?),
            None => Err(Error::sql(
                "42883",
                "pg_partition_ancestors requires an argument",
            )),
        },
        "pg_get_indexdef" => {
            let Some(index_oid) =
                eval_bigint_arg(args.first(), env, ctx, params, "pg_get_indexdef")?
            else {
                return Ok(Value::Null);
            };
            let read = ctx.engine.begin_read()?;
            let indexes = crate::catalog_views::virtual_indexes(&*read)?;
            let definition = indexes
                .iter()
                .find(|index| index.oid == index_oid)
                .map(|index| {
                    format!(
                        "CREATE {}INDEX {} ON {} USING btree ({})",
                        if index.unique { "UNIQUE " } else { "" },
                        index.name,
                        index.table,
                        index.columns.join(", ")
                    )
                })
                .unwrap_or_default();
            Ok(Value::Text(definition))
        }
        "pg_get_constraintdef" => {
            let Some(constraint_oid) =
                eval_bigint_arg(args.first(), env, ctx, params, "pg_get_constraintdef")?
            else {
                return Ok(Value::Null);
            };
            let read = ctx.engine.begin_read()?;
            let constraints = crate::catalog_views::virtual_constraints(&*read)?;
            let definition = constraints
                .iter()
                .find(|constraint| constraint.oid == constraint_oid)
                .map(|constraint| match constraint.kind {
                    'p' => format!("PRIMARY KEY ({})", constraint.columns.join(", ")),
                    'u' => format!("UNIQUE ({})", constraint.columns.join(", ")),
                    'c' => format!(
                        "CHECK ({})",
                        constraint.expression.as_deref().unwrap_or_default()
                    ),
                    'f' => {
                        let mut definition = format!(
                            "FOREIGN KEY ({}) REFERENCES {} ({})",
                            constraint.columns.join(", "),
                            constraint.referenced_table.as_deref().unwrap_or_default(),
                            constraint.referenced_columns.join(", ")
                        );
                        if constraint.on_delete != 'a' {
                            definition.push_str(&format!(
                                " ON DELETE {}",
                                referential_name(constraint.on_delete)
                            ));
                        }
                        if constraint.on_update != 'a' {
                            definition.push_str(&format!(
                                " ON UPDATE {}",
                                referential_name(constraint.on_update)
                            ));
                        }
                        definition
                    }
                    _ => String::new(),
                })
                .unwrap_or_default();
            Ok(Value::Text(definition))
        }
        "pg_get_expr" => match args.first() {
            Some(expr) => Ok(Value::Text(match eval(expr, env, ctx, params)? {
                Value::Text(value) => value,
                Value::Null => String::new(),
                other => other.format(),
            })),
            None => Err(Error::sql("42883", "pg_get_expr requires an argument")),
        },

        "pg_table_is_visible" | "pg_type_is_visible" | "pg_function_is_visible" => {
            Ok(Value::Boolean(true))
        }
        "format_type" => {
            let oid = match args.first() {
                Some(expr) => match eval(expr, env, ctx, params)? {
                    Value::BigInt(oid) => oid,
                    other => {
                        return Err(Error::sql(
                            "42804",
                            format!("format_type oid must be BIGINT, not {}", other.type_name()),
                        ))
                    }
                },
                None => return Err(Error::sql("42883", "format_type requires an argument")),
            };
            let typmod = match args.get(1) {
                Some(expr) => match eval(expr, env, ctx, params)? {
                    Value::BigInt(value) => value,
                    Value::Null => -1,
                    other => {
                        return Err(Error::sql(
                            "42804",
                            format!(
                                "format_type typmod must be BIGINT, not {}",
                                other.type_name()
                            ),
                        ))
                    }
                },
                None => -1,
            };
            let formatted = format_type_oid(oid, typmod);
            if formatted == "unknown" {
                // ENUM / DOMAIN：OID 是合成值，需要回查 Catalog。
                if let Some(name) = named_type_for_oid(ctx, oid)? {
                    return Ok(Value::Text(name));
                }
            }
            Ok(Value::Text(formatted))
        }

        "current_database" | "current_catalog" => Ok(Value::Text("main".into())),
        "getdatabaseencoding" => Ok(Value::Text("UTF8".into())),
        "current_schemas" => {
            let include_implicit = match args.first() {
                Some(arg) => eval(arg, env, ctx, params)?.truth() == Some(true),
                None => false,
            };
            let read = ctx.engine.begin_read()?;
            let mut names = Vec::new();
            if include_implicit {
                names.push("pg_catalog".to_string());
            }
            for schema in search_path() {
                if matches!(schema.as_str(), "public" | "main") {
                    if !names.iter().any(|name| name == "public") {
                        names.push("public".to_string());
                    }
                } else if catalog::get_schema(&*read, &schema)?.is_some()
                    && !names.iter().any(|name| name == &schema)
                {
                    names.push(schema);
                }
            }
            Ok(Value::Text(format!("{{{}}}", names.join(","))))
        }
        "current_schema" => {
            let read = ctx.engine.begin_read()?;
            let mut first = None;
            for schema in search_path() {
                if matches!(schema.as_str(), "public" | "main")
                    || catalog::get_schema(&*read, &schema)?.is_some()
                {
                    first = Some(schema);
                    break;
                }
            }
            Ok(match first {
                Some(schema) if matches!(schema.as_str(), "public" | "main") => {
                    Value::Text("public".into())
                }
                Some(schema) => Value::Text(schema),
                None => Value::Null,
            })
        }
        "pg_backend_pid" => Ok(Value::BigInt(std::process::id() as i64)),
        "count" | "sum" | "avg" | "min" | "max" => Err(Error::sql(
            "42803",
            "aggregate function is not allowed here",
        )),
        other => {
            // 内置函数优先；未命中时按 search_path 查用户定义函数。
            let read = ctx.engine.begin_read()?;
            let other = &resolve_function_read(&*read, other)?;
            if let Some(function) = catalog::get_function(&*read, other)? {
                if function.args.len() != args.len() {
                    return Err(Error::sql(
                        "42883",
                        format!(
                            "function {}(...) does not match the number of arguments",
                            function.name
                        ),
                    ));
                }
                let mut values = Vec::with_capacity(args.len());
                for argument in args {
                    values.push(eval(argument, env, ctx, params)?);
                }
                return call_user_function(&function, values, ctx);
            }
            Err(Error::sql(
                "42883",
                format!("function {other} does not exist"),
            ))
        }
    }
}

fn eval_bigint_arg(
    expr: Option<&Expr>,
    env: &Env<'_>,
    ctx: &mut ExecContext,
    params: &[Value],
    function: &str,
) -> Result<Option<i64>> {
    let Some(expr) = expr else {
        return Err(Error::sql(
            "42883",
            format!("{function} requires an argument"),
        ));
    };
    match eval(expr, env, ctx, params)? {
        Value::Null => Ok(None),
        Value::BigInt(value) => Ok(Some(value)),
        other => Err(Error::sql(
            "42804",
            format!("{function} oid must be BIGINT, not {}", other.type_name()),
        )),
    }
}

/// 合成 OID → ENUM / DOMAIN 名称（用于 `format_type`）。
fn named_type_for_oid(ctx: &ExecContext, oid: i64) -> Result<Option<String>> {
    if oid <= 0 {
        return Ok(None);
    }
    let read = ctx.engine.begin_read()?;
    for value in catalog::list_enums(&*read)? {
        if crate::catalog_views::object_oid("type", &value.name) == oid {
            return Ok(Some(value.name));
        }
    }
    for value in catalog::list_domains(&*read)? {
        if crate::catalog_views::object_oid("type", &value.name) == oid {
            return Ok(Some(value.name));
        }
    }
    Ok(None)
}

fn format_type_oid(oid: i64, typmod: i64) -> String {
    let suffix = match oid {
        1042 | 1043 if typmod > 4 => format!("({})", typmod - 4),
        1700 if typmod > 4 => {
            let value = typmod - 4;
            format!("({},{})", value >> 16, value & 0xffff)
        }
        1083 | 1114 | 1184 if typmod >= 0 => format!("({typmod})"),
        _ => String::new(),
    };
    match oid {
        16 => "boolean".to_string(),
        17 => "bytea".to_string(),
        18 => "\"char\"".to_string(),
        19 => "name".to_string(),
        20 => "bigint".to_string(),
        21 => "smallint".to_string(),
        23 => "integer".to_string(),
        24 => "regproc".to_string(),
        25 => "text".to_string(),
        26 => "oid".to_string(),
        114 => "json".to_string(),
        700 => "real".to_string(),
        701 => "double precision".to_string(),
        1042 => format!("character{suffix}"),
        1043 => format!("character varying{suffix}"),
        1082 => "date".to_string(),
        1083 => format!("time{suffix} without time zone"),
        1114 => format!("timestamp{suffix} without time zone"),
        1184 => format!("timestamp{suffix} with time zone"),
        1186 => "interval".to_string(),
        1700 => format!("numeric{suffix}"),
        2205 => "regclass".to_string(),
        2206 => "regtype".to_string(),
        2950 => "uuid".to_string(),
        1000 => "boolean[]".to_string(),
        1007 => "integer[]".to_string(),
        1009 => "text[]".to_string(),
        1016 => "bigint[]".to_string(),
        1022 => "double precision[]".to_string(),
        3802 => "jsonb".to_string(),
        4089 => "regnamespace".to_string(),
        4096 => "regrole".to_string(),
        _ => "unknown".to_string(),
    }
}

fn in_values(
    value: &Value,
    values: impl IntoIterator<Item = Value>,
    negated: bool,
) -> Result<Value> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    let mut saw_null = false;
    for candidate in values {
        if candidate.is_null() {
            saw_null = true;
            continue;
        }
        let ordering = value.compare(&candidate).ok_or_else(|| {
            Error::sql(
                "42804",
                format!(
                    "cannot compare values of type {} and {}",
                    value.type_name(),
                    candidate.type_name()
                ),
            )
        })?;
        if ordering == Ordering::Equal {
            return Ok(Value::Boolean(!negated));
        }
    }
    if saw_null {
        Ok(Value::Null)
    } else {
        Ok(Value::Boolean(negated))
    }
}

fn is_truth(value: &Value, expected: Option<bool>) -> bool {
    matches!(
        (expected, value),
        (Some(true), Value::Boolean(true))
            | (Some(false), Value::Boolean(false))
            | (None, Value::Null)
    )
}

fn eval_unary(op: UnOp, value: Value) -> Result<Value> {
    match (op, value) {
        (UnOp::Not, Value::Null) => Ok(Value::Null),
        (UnOp::Not, Value::Boolean(value)) => Ok(Value::Boolean(!value)),
        (UnOp::Not, other) => Err(Error::sql(
            "42804",
            format!("NOT requires BOOLEAN, not {}", other.type_name()),
        )),
        (UnOp::Neg, Value::Null) => Ok(Value::Null),
        (UnOp::Neg, Value::BigInt(value)) => value
            .checked_neg()
            .map(Value::BigInt)
            .ok_or_else(|| Error::sql("22003", "bigint out of range")),
        (UnOp::Neg, Value::Double(value)) => Ok(Value::Double(-value)),
        (UnOp::Neg, Value::Numeric(value)) => Ok(Value::Numeric(-value)),
        (UnOp::Neg, other) => Err(Error::sql(
            "42804",
            format!("cannot negate {}", other.type_name()),
        )),
    }
}

fn is_comparison(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
    )
}

/// 字符串字面量按另一侧的值类型解析（PostgreSQL 的 `unknown` 语义，目前只覆盖比较位置）。
fn cast_literal_to_peer(expr: &Expr, value: Value, peer: &Value) -> Result<Value> {
    if !matches!(expr, Expr::Literal(Value::Text(_))) {
        return Ok(value);
    }
    let target = match peer {
        Value::Date(_) => ColumnType::Date,
        Value::Time(_) => ColumnType::Time,
        Value::Timestamp(_) => ColumnType::Timestamp,
        Value::TimestampTz(_) => ColumnType::TimestampTz,
        Value::Boolean(_) => ColumnType::Boolean,
        Value::Uuid(_) => ColumnType::Uuid,
        Value::Jsonb(_) => ColumnType::Jsonb,
        _ => return Ok(value),
    };
    cast(value, target)
}

fn quantified_compare(op: BinOp, left: &Value, items: &[Value], all: bool) -> Result<Value> {
    if left.is_null() {
        return Ok(Value::Null);
    }
    let mut saw_null = false;
    let mut result = all;
    for item in items {
        if item.is_null() {
            saw_null = true;
            continue;
        }
        match eval_compare(op, left, item)? {
            Value::Boolean(true) => {
                if !all {
                    return Ok(Value::Boolean(true));
                }
            }
            Value::Boolean(false) => {
                if all {
                    return Ok(Value::Boolean(false));
                }
            }
            _ => saw_null = true,
        }
        result = all;
    }
    if saw_null {
        return Ok(Value::Null);
    }
    Ok(Value::Boolean(result))
}

fn eval_binary(op: BinOp, left: Value, right: Value) -> Result<Value> {
    match op {
        BinOp::And => eval_and(&left, &right),
        BinOp::Or => eval_or(&left, &right),
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
            eval_compare(op, &left, &right)
        }
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
            eval_arithmetic(op, &left, &right)
        }
        BinOp::Match | BinOp::NotMatch => eval_regex(op, &left, &right),
        BinOp::Like | BinOp::NotLike | BinOp::ILike | BinOp::NotILike => {
            eval_like(op, &left, &right)
        }
        BinOp::Concat => eval_concat(&left, &right),
        BinOp::Arrow | BinOp::DoubleArrow => eval_json_access(op, &left, &right),
        BinOp::Contains => eval_json_contains(&left, &right),
        BinOp::Exists => eval_json_exists(&left, &right),
    }
}

/// `->` / `->>`：按对象键或数组下标取子元素。
fn eval_json_access(op: BinOp, left: &Value, right: &Value) -> Result<Value> {
    let Value::Jsonb(document) = left else {
        if left.is_null() {
            return Ok(Value::Null);
        }
        return Err(Error::sql(
            "42804",
            format!(
                "operator {} requires a JSONB left operand, got {}",
                if op == BinOp::Arrow { "->" } else { "->>" },
                left.type_name()
            ),
        ));
    };
    if right.is_null() {
        return Ok(Value::Null);
    }
    let found = match right {
        Value::Jsonb(json) => match json {
            crate::json::Json::String(key) => document.get_key(key),
            crate::json::Json::Number(number) => {
                document.get_index(number.to_string().parse().unwrap_or(0))
            }
            _ => None,
        },
        Value::Text(key) => document.get_key(key),
        Value::BigInt(index) => document.get_index(*index),
        other => {
            return Err(Error::sql(
                "42804",
                format!(
                    "operator {} requires a TEXT or BIGINT right operand, got {}",
                    if op == BinOp::Arrow { "->" } else { "->>" },
                    other.type_name()
                ),
            ))
        }
    };
    Ok(match found {
        None => Value::Null,
        Some(crate::json::Json::String(text)) if op == BinOp::DoubleArrow => {
            Value::Text(text.clone())
        }
        Some(crate::json::Json::Null) if op == BinOp::DoubleArrow => Value::Null,
        Some(json) if op == BinOp::DoubleArrow => Value::Text(match json {
            crate::json::Json::Number(number) => number.to_string(),
            crate::json::Json::Bool(flag) => flag.to_string(),
            other => other.to_canonical(),
        }),
        Some(json) => Value::Jsonb(json.clone()),
    })
}

fn eval_json_contains(left: &Value, right: &Value) -> Result<Value> {
    match (left, right) {
        (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
        (Value::Jsonb(document), Value::Jsonb(part)) => Ok(Value::Boolean(document.contains(part))),
        (other, _) => Err(Error::sql(
            "42804",
            format!(
                "operator @> requires JSONB operands, got {}",
                other.type_name()
            ),
        )),
    }
}

fn eval_json_exists(left: &Value, right: &Value) -> Result<Value> {
    match (left, right) {
        (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
        (Value::Jsonb(document), Value::Text(key)) => Ok(Value::Boolean(match document {
            crate::json::Json::Object(entries) => entries.contains_key(key),
            crate::json::Json::Array(items) => items.iter().any(|item| {
                matches!(item, crate::json::Json::String(text) if text == key)
                    || item.to_canonical() == *key
            }),
            _ => false,
        })),
        (other, _) => Err(Error::sql(
            "42804",
            format!(
                "operator ? requires a JSONB operand, got {}",
                other.type_name()
            ),
        )),
    }
}

fn eval_like(op: BinOp, left: &Value, right: &Value) -> Result<Value> {
    match (left, right) {
        (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
        (Value::Text(text), Value::Text(pattern)) => {
            let (text, pattern) = if matches!(op, BinOp::ILike | BinOp::NotILike) {
                (text.to_lowercase(), pattern.to_lowercase())
            } else {
                (text.clone(), pattern.clone())
            };
            let mut regex = String::from("^");
            let mut chars = pattern.chars();
            while let Some(ch) = chars.next() {
                match ch {
                    '%' => regex.push_str(".*"),
                    '_' => regex.push('.'),
                    '\\' => {
                        if let Some(next) = chars.next() {
                            regex.push_str(&regex::escape(&next.to_string()));
                        }
                    }
                    other => regex.push_str(&regex::escape(&other.to_string())),
                }
            }
            regex.push('$');
            let regex = Regex::new(&regex)
                .map_err(|error| Error::sql("2201B", format!("invalid LIKE pattern: {error}")))?;
            let matched = regex.is_match(&text);
            let negated = matches!(op, BinOp::NotLike | BinOp::NotILike);
            Ok(Value::Boolean(if negated { !matched } else { matched }))
        }
        (left, right) => Err(Error::sql(
            "42804",
            format!(
                "LIKE requires TEXT, not {} and {}",
                left.type_name(),
                right.type_name()
            ),
        )),
    }
}

fn quote_ident_if_needed(text: &str) -> String {
    let simple = !text.is_empty()
        && text
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_lowercase() || ch == '_')
        && text
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_');
    if simple {
        text.to_string()
    } else {
        quote_ident_text(text)
    }
}

fn parse_size_bytes(text: &str) -> Result<i64> {
    let trimmed = text.trim();
    let mut split = 0;
    let mut allow_sign = true;
    for (index, ch) in trimmed.char_indices() {
        if ch.is_ascii_digit() || ch == '.' {
            split = index + ch.len_utf8();
            allow_sign = false;
        } else if (ch == 'e' || ch == 'E') && split > 0 {
            split = index + ch.len_utf8();
            allow_sign = true;
        } else if (ch == '+' || ch == '-') && allow_sign {
            split = index + ch.len_utf8();
            allow_sign = false;
        } else {
            break;
        }
    }
    let (number, unit) = trimmed.split_at(split);
    let unit_text = unit.trim();
    let unit = unit_text.to_ascii_lowercase();
    let valid_number = number.parse::<f64>().is_ok();
    let factor: f64 = match unit.as_str() {
        "" | "b" | "bytes" => 1.0,
        "kb" => 1024.0,
        "mb" => 1024.0 * 1024.0,
        "gb" => 1024.0 * 1024.0 * 1024.0,
        "tb" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        "pb" => 1024.0 * 1024.0 * 1024.0 * 1024.0 * 1024.0,
        "eb" => 1024.0 * 1024.0 * 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => {
            let mut error = Error::sql("22023", format!("invalid size: \"{text}\""));
            if valid_number && !unit_text.is_empty() {
                error = error
                    .with_detail(format!("Invalid size unit: \"{unit_text}\"."))
                    .with_hint(
                        "Valid units are \"bytes\", \"B\", \"kB\", \"MB\", \"GB\", \"TB\", and \"PB\".",
                    );
            }
            return Err(error);
        }
    };
    let number: f64 = number
        .parse()
        .map_err(|_| Error::sql("22023", format!("invalid size: \"{text}\"")))?;
    if !number.is_finite() {
        return Err(Error::sql("22003", "value overflows numeric format"));
    }
    let bytes = number * factor;
    if !(-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&bytes) {
        return Err(Error::sql("22003", "bigint out of range"));
    }
    Ok(bytes as i64)
}

fn half_round_f64(value: f64) -> f64 {
    (value + if value < 0.0 { -1.0 } else { 1.0 }) / 2.0
}

const SIZE_UNITS: [(&str, u64, bool, u32); 6] = [
    ("bytes", 10 * 1024, false, 0),
    ("kB", 20 * 1024 - 1, true, 10),
    ("MB", 20 * 1024 - 1, true, 20),
    ("GB", 20 * 1024 - 1, true, 30),
    ("TB", 20 * 1024 - 1, true, 40),
    ("PB", 20 * 1024 - 1, true, 50),
];

fn half_round_i128(value: i128) -> i128 {
    (value + if value < 0 { -1 } else { 1 }) / 2
}

fn format_size_pretty_i128(mut size: i128) -> String {
    let mut index = 0usize;
    loop {
        let (name, limit, round, bits) = SIZE_UNITS[index];
        let absolute = size.unsigned_abs();
        let next = SIZE_UNITS.get(index + 1);
        if next.is_none() || absolute < limit as u128 {
            if round {
                size = half_round_i128(size);
            }
            return format!("{size} {name}");
        }
        let (_, _, next_round, next_bits) = *next.expect("checked above");
        let shift = next_bits as i32 - bits as i32 - i32::from(next_round) + i32::from(round);
        size /= 1i128 << shift;
        index += 1;
    }
}

fn format_size_pretty_int(size: i64) -> String {
    format_size_pretty_i128(i128::from(size))
}

fn format_size_pretty_numeric(number: f64, original: &str, negative: bool) -> String {
    let sign = if negative { "-" } else { "" };
    let mut size = number.abs();
    let mut index = 0usize;
    loop {
        let (name, limit, round, bits) = SIZE_UNITS[index];
        let next = SIZE_UNITS.get(index + 1);
        if next.is_none() || size < limit as f64 {
            if round {
                size = half_round_f64(size);
            }
            if index == 0 {
                return format!("{sign}{} bytes", original.trim_start_matches('-'));
            }
            return format!("{sign}{:.0} {name}", size);
        }
        let (_, _, next_round, next_bits) = *next.expect("checked above");
        let shift = next_bits as i32 - bits as i32 - i32::from(next_round) + i32::from(round);
        size = (size / (1u64 << shift) as f64).trunc();
        index += 1;
    }
}

fn format_size_pretty(value: &Value) -> Result<String> {
    match value {
        Value::BigInt(value) => Ok(format_size_pretty_int(*value)),
        Value::Numeric(value) => {
            let original = value.to_string();
            let negative = original.starts_with('-');
            let magnitude = value.abs();
            if magnitude < 10240 {
                return Ok(format!(
                    "{}{} bytes",
                    if negative { "-" } else { "" },
                    original.trim_start_matches('-')
                ));
            }
            if let Some(integer) = value.to_i128() {
                return Ok(format_size_pretty_i128(integer));
            }
            let number = value
                .to_f64()
                .ok_or_else(|| Error::sql("22003", "value overflows numeric format"))?;
            Ok(format_size_pretty_numeric(number, &original, number < 0.0))
        }
        Value::Double(value) => Ok(format_size_pretty_numeric(
            *value,
            &value.to_string(),
            *value < 0.0,
        )),
        other => Err(Error::sql(
            "42804",
            format!("pg_size_pretty does not accept {}", other.type_name()),
        )),
    }
}

fn regex_replacement(replacement: &str) -> String {
    let mut output = String::new();
    let chars: Vec<char> = replacement.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '\\' && index + 1 < chars.len() && chars[index + 1].is_ascii_digit() {
            output.push('$');
            output.push(chars[index + 1]);
            index += 2;
        } else {
            output.push(chars[index]);
            index += 1;
        }
    }
    output
}

fn quote_sql_literal(text: &str) -> String {
    let escaped = text.replace('\'', "''").replace('\\', "\\\\");
    if text.contains('\\') {
        format!("E'{escaped}'")
    } else {
        format!("'{escaped}'")
    }
}

/// PG `format()` 的常用子集：`%s`、`%I`、`%L`、`%%`，以及 `%n$s` 位置参数。
fn format_sql(pattern: &str, values: &[Value]) -> Result<String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut index = 0usize;
    let mut next = 0usize;

    let too_few = || Error::sql("22023", "too few arguments for format()");
    let unterminated = || {
        Error::sql("22023", "unterminated format() type specifier")
            .with_hint("For a single \"%\" use \"%%\".")
    };
    let slot_number = |digits: &str| -> Result<usize> {
        let number: usize = digits
            .parse()
            .map_err(|_| Error::sql("22023", "format specifies an invalid argument number"))?;
        if number == 0 {
            return Err(Error::sql(
                "22023",
                "format specifies argument 0, but arguments are numbered from 1",
            ));
        }
        Ok(number - 1)
    };

    while index < chars.len() {
        let ch = chars[index];
        if ch != '%' {
            out.push(ch);
            index += 1;
            continue;
        }
        index += 1;
        if index < chars.len() && chars[index] == '%' {
            out.push('%');
            index += 1;
            continue;
        }

        let mut position = None;
        let mut width = None;
        let mut digits = String::new();
        while index < chars.len() && chars[index].is_ascii_digit() {
            digits.push(chars[index]);
            index += 1;
        }
        if !digits.is_empty() && index < chars.len() && chars[index] == '$' {
            position = Some(slot_number(&digits)?);
            index += 1;
        } else if !digits.is_empty() {
            width = Some(digits.parse::<usize>().unwrap_or(0));
        }

        let mut left = false;
        while index < chars.len() && matches!(chars[index], '-' | '0') {
            left |= chars[index] == '-';
            index += 1;
        }

        let mut width_slot = None;
        if width.is_none() && index < chars.len() && chars[index] == '*' {
            index += 1;
            let mut star_digits = String::new();
            while index < chars.len() && chars[index].is_ascii_digit() {
                star_digits.push(chars[index]);
                index += 1;
            }
            if !star_digits.is_empty() && index < chars.len() && chars[index] == '$' {
                width_slot = Some(slot_number(&star_digits)?);
                index += 1;
            } else {
                width_slot = Some(next);
                next += 1;
            }
            if let Some(slot) = width_slot {
                next = next.max(slot + 1);
            }
        } else if width.is_none() {
            let mut width_digits = String::new();
            while index < chars.len() && chars[index].is_ascii_digit() {
                width_digits.push(chars[index]);
                index += 1;
            }
            if !width_digits.is_empty() {
                width = Some(width_digits.parse::<usize>().unwrap_or(0));
            }
        }

        let mut precision = None;
        let mut precision_slot = None;
        if index < chars.len() && chars[index] == '.' {
            index += 1;
            let mut precision_digits = String::new();
            while index < chars.len() && chars[index].is_ascii_digit() {
                precision_digits.push(chars[index]);
                index += 1;
            }
            if !precision_digits.is_empty() {
                precision = Some(precision_digits.parse::<usize>().unwrap_or(0));
            } else if index < chars.len() && chars[index] == '*' {
                index += 1;
                let mut star_digits = String::new();
                while index < chars.len() && chars[index].is_ascii_digit() {
                    star_digits.push(chars[index]);
                    index += 1;
                }
                if !star_digits.is_empty() && index < chars.len() && chars[index] == '$' {
                    precision_slot = Some(slot_number(&star_digits)?);
                    index += 1;
                } else {
                    precision_slot = Some(next);
                    next += 1;
                }
                if let Some(slot) = precision_slot {
                    next = next.max(slot + 1);
                }
            }
        }

        if index >= chars.len() {
            return Err(unterminated());
        }
        let specifier = chars[index];
        index += 1;
        if !matches!(specifier, 's' | 'I' | 'L') {
            return Err(Error::sql(
                "22023",
                format!("unrecognized format() type specifier \"{specifier}\""),
            )
            .with_hint("For a single \"%\" use \"%%\"."));
        }
        let slot = match position {
            Some(slot) => slot,
            None => {
                let slot = next;
                next += 1;
                slot
            }
        };
        let Some(value) = values.get(slot) else {
            return Err(too_few());
        };
        let mut text = match specifier {
            's' => {
                if value.is_null() {
                    String::new()
                } else {
                    value.format()
                }
            }
            'I' => {
                if value.is_null() {
                    return Err(Error::sql(
                        "22023",
                        "null values cannot be formatted as an SQL identifier",
                    ));
                }
                quote_ident_if_needed(&value.format())
            }
            'L' => {
                if value.is_null() {
                    "NULL".to_string()
                } else {
                    quote_sql_literal(&value.format())
                }
            }
            _ => unreachable!(),
        };

        if let Some(slot) = precision_slot {
            match values.get(slot) {
                Some(Value::BigInt(value)) => precision = Some((*value).max(0) as usize),
                Some(Value::Null) | None => {}
                Some(_) => return Err(Error::sql("22023", "format precision must be an integer")),
            }
        }
        if let Some(limit) = precision {
            text = text.chars().take(limit).collect();
        }

        if let Some(slot) = width_slot {
            match values.get(slot) {
                Some(Value::BigInt(value)) => {
                    width = Some((*value).unsigned_abs() as usize);
                    if *value < 0 {
                        left = true;
                    }
                }
                Some(Value::Null) | None => {}
                Some(_) => return Err(Error::sql("22023", "format width must be an integer")),
            }
        }
        if let Some(width) = width {
            let length = text.chars().count();
            if length < width {
                let padding: String = std::iter::repeat_n(' ', width - length).collect();
                if left {
                    text.push_str(&padding);
                } else {
                    text = format!("{padding}{text}");
                }
            }
        }
        out.push_str(&text);
    }
    Ok(out)
}

fn pg_type_name(value: &Value) -> &'static str {
    match value {
        Value::BigInt(number) if i32::try_from(*number).is_ok() => "integer",
        Value::BigInt(_) => "bigint",
        Value::Double(_) => "numeric",
        Value::Numeric(_) => "numeric",
        Value::Boolean(_) => "boolean",
        Value::Text(_) => "text",
        Value::Date(_) => "date",
        Value::Time(_) => "time without time zone",
        Value::Timestamp(_) => "timestamp without time zone",
        Value::TimestampTz(_) => "timestamp with time zone",
        Value::Interval { .. } => "interval",
        Value::Bytea(_) => "bytea",
        Value::Jsonb(_) => "jsonb",
        Value::Uuid(_) => "uuid",
        Value::Null => "unknown",
    }
}

fn concat_text(value: &Value) -> String {
    match value {
        Value::Boolean(true) => "true".into(),
        Value::Boolean(false) => "false".into(),
        other => other.format(),
    }
}

fn eval_concat(left: &Value, right: &Value) -> Result<Value> {
    match (left, right) {
        (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
        (Value::Text(a), Value::Text(b)) => Ok(Value::Text(format!("{a}{b}"))),
        (Value::Text(a), b) => Ok(Value::Text(format!("{a}{}", concat_text(b)))),
        (a, Value::Text(b)) => Ok(Value::Text(format!("{}{b}", concat_text(a)))),
        (Value::Bytea(a), Value::Bytea(b)) => {
            let mut bytes = a.clone();
            bytes.extend_from_slice(b);
            Ok(Value::Bytea(bytes))
        }
        (a, b) => Err(Error::sql(
            "42883",
            format!(
                "operator does not exist: {} || {}",
                pg_type_name(a),
                pg_type_name(b)
            ),
        )
        .with_hint(
            "No operator matches the given name and argument types. You might need to add explicit type casts.",
        )),
    }
}

fn eval_regex(op: BinOp, left: &Value, right: &Value) -> Result<Value> {
    match (left, right) {
        (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
        (Value::Text(text), Value::Text(pattern)) => {
            let regex = Regex::new(pattern).map_err(|error| {
                Error::sql("2201B", format!("invalid regular expression: {error}"))
            })?;
            let matched = regex.is_match(text);
            Ok(Value::Boolean(if op == BinOp::NotMatch {
                !matched
            } else {
                matched
            }))
        }
        (left, right) => Err(Error::sql(
            "42804",
            format!(
                "regex match requires TEXT, not {} and {}",
                left.type_name(),
                right.type_name()
            ),
        )),
    }
}

fn eval_and(left: &Value, right: &Value) -> Result<Value> {
    let left = bool_operand(left)?;
    let right = bool_operand(right)?;
    if left == Some(false) || right == Some(false) {
        return Ok(Value::Boolean(false));
    }
    if left.is_none() || right.is_none() {
        return Ok(Value::Null);
    }
    Ok(Value::Boolean(true))
}

fn eval_or(left: &Value, right: &Value) -> Result<Value> {
    let left = bool_operand(left)?;
    let right = bool_operand(right)?;
    if left == Some(true) || right == Some(true) {
        return Ok(Value::Boolean(true));
    }
    if left.is_none() || right.is_none() {
        return Ok(Value::Null);
    }
    Ok(Value::Boolean(false))
}

fn bool_operand(value: &Value) -> Result<Option<bool>> {
    match value {
        Value::Null => Ok(None),
        Value::Boolean(value) => Ok(Some(*value)),
        other => Err(Error::sql(
            "42804",
            format!(
                "boolean operator requires BOOLEAN, not {}",
                other.type_name()
            ),
        )),
    }
}

fn eval_compare(op: BinOp, left: &Value, right: &Value) -> Result<Value> {
    if left.is_null() || right.is_null() {
        return Ok(Value::Null);
    }
    let ordering = left.compare(right).ok_or_else(|| {
        Error::sql(
            "42804",
            format!(
                "cannot compare values of type {} and {}",
                left.type_name(),
                right.type_name()
            ),
        )
    })?;
    let result = match op {
        BinOp::Eq => ordering == Ordering::Equal,
        BinOp::Ne => ordering != Ordering::Equal,
        BinOp::Lt => ordering == Ordering::Less,
        BinOp::Le => ordering != Ordering::Greater,
        BinOp::Gt => ordering == Ordering::Greater,
        BinOp::Ge => ordering != Ordering::Less,
        _ => unreachable!(),
    };
    Ok(Value::Boolean(result))
}

fn eval_arithmetic(op: BinOp, left: &Value, right: &Value) -> Result<Value> {
    if matches!(op, BinOp::Add) {
        match (left, right) {
            (
                Value::Timestamp(value),
                Value::Interval {
                    months,
                    days,
                    micros,
                },
            ) => {
                return Ok(Value::Timestamp(add_interval(
                    *value, *months, *days, *micros,
                )?))
            }
            (
                Value::Interval {
                    months,
                    days,
                    micros,
                },
                Value::Timestamp(value),
            ) => {
                return Ok(Value::Timestamp(add_interval(
                    *value, *months, *days, *micros,
                )?))
            }
            (
                Value::TimestampTz(value),
                Value::Interval {
                    months,
                    days,
                    micros,
                },
            ) => {
                return Ok(Value::TimestampTz(add_interval(
                    *value, *months, *days, *micros,
                )?))
            }
            _ => {}
        }
    }
    if left.is_null() || right.is_null() {
        return Ok(Value::Null);
    }
    if let (Value::BigInt(a), Value::BigInt(b)) = (left, right) {
        let result = match op {
            BinOp::Add => a.checked_add(*b),
            BinOp::Sub => a.checked_sub(*b),
            BinOp::Mul => a.checked_mul(*b),
            BinOp::Div => {
                if *b == 0 {
                    return Err(Error::sql("22012", "division by zero"));
                }
                a.checked_div(*b)
            }
            BinOp::Mod => {
                if *b == 0 {
                    return Err(Error::sql("22012", "division by zero"));
                }
                a.checked_rem(*b)
            }
            _ => None,
        };
        return result
            .map(Value::BigInt)
            .ok_or_else(|| Error::sql("22003", "integer out of range"));
    }
    let (Some(a), Some(b)) = (as_decimal(left), as_decimal(right)) else {
        return Err(Error::sql(
            "42804",
            format!(
                "arithmetic requires numeric operands, got {} and {}",
                left.type_name(),
                right.type_name()
            ),
        ));
    };
    if matches!(op, BinOp::Div | BinOp::Mod) && b.is_zero() {
        return Err(Error::sql("22012", "division by zero"));
    }
    Ok(match op {
        BinOp::Add => Value::Numeric(a + b),
        BinOp::Sub => Value::Numeric(a - b),
        BinOp::Mul => Value::Numeric(a * b),
        BinOp::Div => Value::Numeric(a / b),
        BinOp::Mod => Value::Numeric(a % b),
        _ => unreachable!(),
    })
}

fn as_decimal(value: &Value) -> Option<BigDecimal> {
    match value {
        Value::BigInt(value) => Some(BigDecimal::from(*value)),
        Value::Double(value) => value.to_string().parse().ok(),
        Value::Numeric(value) => Some(value.clone()),
        _ => None,
    }
}

/// 整数文本：支持十进制、`0b`/`0o`/`0x` 前缀与正负号（PG 14+ 的 `int2 '0b101'`）。
fn parse_int_text(text: &str) -> Result<i64> {
    let trimmed = text.trim();
    let (negative, digits) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let (radix, digits) = if let Some(rest) = digits
        .strip_prefix("0b")
        .or_else(|| digits.strip_prefix("0B"))
    {
        (2, rest)
    } else if let Some(rest) = digits
        .strip_prefix("0o")
        .or_else(|| digits.strip_prefix("0O"))
    {
        (8, rest)
    } else if let Some(rest) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        (16, rest)
    } else {
        (10, digits)
    };
    let value = i128::from_str_radix(digits, radix)
        .map_err(|_| Error::sql("22P02", format!("invalid input syntax for bigint: {text}")))?;
    let value = if negative { -value } else { value };
    i64::try_from(value).map_err(|_| Error::sql("22003", "bigint out of range"))
}

fn cast(value: Value, ty: ColumnType) -> Result<Value> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    let result = match ty {
        ColumnType::BigInt => match &value {
            Value::BigInt(v) => Value::BigInt(*v),
            Value::Double(v) => Value::BigInt(*v as i64),
            Value::Numeric(v) => Value::BigInt(
                v.to_i64()
                    .ok_or_else(|| Error::sql("22003", "numeric out of range for BIGINT"))?,
            ),
            Value::Text(v) => Value::BigInt(parse_int_text(v)?),
            other => return Err(unsupported_cast(other, ty)),
        },
        ColumnType::Double => match &value {
            Value::BigInt(v) => Value::Double(*v as f64),
            Value::Double(v) => Value::Double(*v),
            Value::Numeric(v) => Value::Double(
                v.to_f64()
                    .ok_or_else(|| Error::sql("22003", "numeric out of range for DOUBLE"))?,
            ),
            Value::Text(v) => Value::Double(v.trim().parse().map_err(|_| {
                Error::sql("22P02", format!("invalid input syntax for double: {v}"))
            })?),
            other => return Err(unsupported_cast(other, ty)),
        },
        ColumnType::Numeric { precision, scale } => {
            Value::Numeric(coerce_numeric(&value, precision, scale)?)
        }
        ColumnType::Text => Value::Text(match &value {
            Value::Boolean(true) => "true".into(),
            Value::Boolean(false) => "false".into(),
            other => other.format(),
        }),
        ColumnType::Boolean => match &value {
            Value::Boolean(v) => Value::Boolean(*v),
            Value::BigInt(v) => Value::Boolean(*v != 0),
            Value::Text(v) => {
                let text = v.trim().to_ascii_lowercase();
                match text.as_str() {
                    "true" | "t" | "tr" | "tru" | "yes" | "y" | "ye" | "on" | "1" => {
                        Value::Boolean(true)
                    }
                    "false" | "f" | "fa" | "fal" | "fals" | "no" | "n" | "of" | "off" | "0" => {
                        Value::Boolean(false)
                    }
                    _ => {
                        return Err(Error::sql(
                            "22P02",
                            format!("invalid input syntax for type boolean: \"{v}\""),
                        ))
                    }
                }
            }
            other => return Err(unsupported_cast(other, ty)),
        },
        ColumnType::Date => match &value {
            Value::Date(v) => Value::Date(*v),
            Value::Timestamp(v) | Value::TimestampTz(v) => {
                Value::Date(v.div_euclid(86_400_000_000) as i32)
            }
            Value::Text(v) => Value::Date(crate::value::parse_date(v)?),
            other => return Err(unsupported_cast(other, ty)),
        },
        ColumnType::Time => match &value {
            Value::Time(v) => Value::Time(*v),
            Value::Text(v) => Value::Time(crate::value::parse_time(v)?),
            other => return Err(unsupported_cast(other, ty)),
        },
        ColumnType::Timestamp | ColumnType::TimestampTz => match &value {
            Value::Timestamp(v) | Value::TimestampTz(v) => {
                if matches!(ty, ColumnType::Timestamp) {
                    Value::Timestamp(*v)
                } else {
                    Value::TimestampTz(*v)
                }
            }
            Value::Date(v) => {
                let micros = *v as i64 * 86_400_000_000;
                if matches!(ty, ColumnType::Timestamp) {
                    Value::Timestamp(micros)
                } else {
                    Value::TimestampTz(micros)
                }
            }
            Value::Text(v) => {
                let micros = crate::value::parse_timestamp(v)?;
                if matches!(ty, ColumnType::Timestamp) {
                    Value::Timestamp(micros)
                } else {
                    Value::TimestampTz(micros)
                }
            }
            other => return Err(unsupported_cast(other, ty)),
        },
        ColumnType::Interval => match &value {
            Value::Interval { .. } => value,
            Value::Text(v) => parse_interval(v)?,
            other => return Err(unsupported_cast(other, ty)),
        },
        ColumnType::Bytea => match &value {
            Value::Bytea(v) => Value::Bytea(v.clone()),
            Value::Text(v) => Value::Bytea(crate::value::parse_bytea(v)?),
            other => return Err(unsupported_cast(other, ty)),
        },
        ColumnType::Jsonb => match &value {
            Value::Jsonb(_) => value.clone(),
            Value::Text(text) => Value::Jsonb(crate::json::Json::parse(text)?),
            other if other.is_null() => Value::Null,
            other => Value::Jsonb(crate::value::to_jsonb(other)?),
        },
        ColumnType::Uuid => match &value {
            Value::Uuid(text) => Value::Uuid(text.clone()),
            Value::Text(text) => Value::Uuid(crate::value::parse_uuid(text)?),
            Value::Bytea(bytes) if bytes.len() == 16 => {
                let mut text = String::with_capacity(36);
                for (index, byte) in bytes.iter().enumerate() {
                    if matches!(index, 4 | 6 | 8 | 10) {
                        text.push('-');
                    }
                    text.push_str(&format!("{byte:02x}"));
                }
                Value::Uuid(text)
            }
            other => return Err(unsupported_cast(other, ty)),
        },
        ColumnType::Array(_) => match &value {
            Value::Text(text) => Value::Text(text.clone()),
            other => Value::Text(other.format()),
        },
    };
    Ok(result)
}

fn unsupported_cast(value: &Value, ty: ColumnType) -> Error {
    Error::sql(
        "42846",
        format!("cannot cast type {} to {}", value.type_name(), ty.name()),
    )
}

fn static_type(
    expr: &Expr,
    columns: &[ColumnMeta],
    params: &[Value],
    tx: Option<&dyn ReadTransaction>,
) -> Result<ColumnType> {
    match expr {
        Expr::At(inner, _) => static_type(inner, columns, params, tx),
        Expr::Variadic(inner) => static_type(inner, columns, params, tx),
        Expr::Index(base, _) => Ok(match static_array_kind(base, columns) {
            Some(kind) => kind.element_type(),
            None => static_type(base, columns, params, tx)?,
        }),
        Expr::Window(spec) => Ok(match spec.name.as_str() {
            "row_number" | "rank" | "dense_rank" | "count" => ColumnType::BigInt,
            "sum" | "avg" => ColumnType::Numeric {
                precision: 38,
                scale: 9,
            },
            "bool_and" | "bool_or" => ColumnType::Boolean,
            "min" | "max" => spec.args.first().map_or(Ok(ColumnType::Text), |arg| {
                static_type(arg, columns, params, tx)
            })?,
            _ => ColumnType::Text,
        }),
        Expr::Literal(value) => Ok(match value {
            Value::BigInt(_) => ColumnType::BigInt,
            Value::Double(_) => ColumnType::Double,
            Value::Numeric(_) => ColumnType::Numeric {
                precision: 38,
                scale: 9,
            },
            Value::Boolean(_) => ColumnType::Boolean,
            Value::Date(_) => ColumnType::Date,
            Value::Time(_) => ColumnType::Time,
            Value::Timestamp(_) => ColumnType::Timestamp,
            Value::TimestampTz(_) => ColumnType::TimestampTz,
            Value::Interval { .. } => ColumnType::Interval,
            Value::Bytea(_) => ColumnType::Bytea,
            Value::Jsonb(_) => ColumnType::Jsonb,
            Value::Uuid(_) => ColumnType::Uuid,
            Value::Null | Value::Text(_) => ColumnType::Text,
        }),
        Expr::Param(index) => Ok(params
            .get(index.saturating_sub(1))
            .map_or(ColumnType::Text, Value::column_type)),
        Expr::Case {
            branches,
            else_expr,
            ..
        } => {
            for (_, value) in branches {
                let ty = static_type(value, columns, params, tx)?;
                if ty != ColumnType::Text {
                    return Ok(ty);
                }
            }
            match else_expr {
                Some(expr) => static_type(expr, columns, params, tx),
                None => Ok(ColumnType::Text),
            }
        }
        Expr::Cast(_, target) => Ok(target.ty),
        Expr::Column(name) => {
            let env = Env {
                columns,
                row: &[],
                outer: None,
            };
            Ok(env.type_of(name).unwrap_or(ColumnType::Text))
        }
        Expr::IsNull(_, _)
        | Expr::IsTruth(..)
        | Expr::Exists(_)
        | Expr::InSubquery { .. }
        | Expr::InList { .. } => Ok(ColumnType::Boolean),
        Expr::Unary(UnOp::Not, _) => Ok(ColumnType::Boolean),
        Expr::Unary(UnOp::Neg, inner) => static_type(inner, columns, params, tx),
        Expr::Func { name, args, .. } => match name.as_str() {
            "count" => Ok(ColumnType::BigInt),
            "sum" | "avg" => Ok(ColumnType::Numeric {
                precision: 38,
                scale: 9,
            }),
            "min" | "max" => args.first().map_or(Ok(ColumnType::Text), |arg| {
                static_type(arg, columns, params, tx)
            }),
            "nextval" | "currval" | "setval" | "pg_backend_pid" | "row_number" | "rank"
            | "dense_rank" | "_pg_expandarray" => Ok(ColumnType::BigInt),
            "version" | "current_database" | "current_catalog" | "current_schema"
            | "current_schemas" => Ok(ColumnType::Text),
            "current_user"
            | "session_user"
            | "user"
            | "current_role"
            | "pg_get_userbyid"
            | "format_type"
            | "pg_get_expr"
            | "pg_get_indexdef"
            | "pg_get_constraintdef"
            | "pg_partition_ancestors"
            | "pg_get_statisticsobjdef_columns"
            | "pg_get_viewdef"
            | "current_setting"
            | "shobj_description"
            | "obj_description"
            | "col_description" => Ok(ColumnType::Text),
            "pg_table_is_visible"
            | "pg_type_is_visible"
            | "pg_function_is_visible"
            | "pg_index_column_has_property"
            | "pg_index_has_property"
            | "has_table_privilege"
            | "has_schema_privilege"
            | "has_database_privilege"
            | "has_function_privilege"
            | "booleq"
            | "boolne" => Ok(ColumnType::Boolean),
            "jsonb_typeof" | "jsonb_extract_path_text" | "jsonb_pretty" | "jsonb_strip_nulls" => {
                Ok(ColumnType::Text)
            }
            "jsonb_array_length" => Ok(ColumnType::BigInt),
            "jsonb_build_object" | "to_jsonb" | "to_json" | "jsonb_extract_path" => {
                Ok(ColumnType::Jsonb)
            }
            "set_config" => Ok(ColumnType::Text),
            "array_to_string" => Ok(ColumnType::Text),
            "array_length" | "cardinality" => Ok(ColumnType::BigInt),
            "array_append" | "array_prepend" | "array_cat" => {
                let source = match name.as_str() {
                    "array_prepend" => args.get(1),
                    _ => args.first(),
                };
                Ok(source
                    .and_then(|arg| static_array_kind(arg, columns))
                    .map_or(ColumnType::Text, ColumnType::Array))
            }
            "array_agg" => {
                let element = args.first().map_or(Ok(ColumnType::Text), |arg| {
                    static_type(arg, columns, params, tx)
                })?;
                Ok(ColumnType::Array(match element {
                    ColumnType::Boolean => ArrayKind::Boolean,
                    ColumnType::BigInt | ColumnType::Numeric { .. } | ColumnType::Double => {
                        ArrayKind::BigInt
                    }
                    _ => ArrayKind::Text,
                }))
            }
            "bool_and" | "bool_or" => Ok(ColumnType::Boolean),
            "string_agg" => Ok(ColumnType::Text),
            "unnest" | "generate_subscripts" | "generate_series" => Ok(ColumnType::BigInt),
            "pg_encoding_to_char"
            | "getdatabaseencoding"
            | "pg_input_is_valid"
            | "pg_get_function_result"
            | "pg_get_function_arguments"
            | "pg_get_serial_sequence"
            | "json_build_object"
            | "json_agg"
            | "jsonb_agg" => Ok(ColumnType::Text),
            "any" => Ok(ColumnType::Boolean),
            "nullif" => args.first().map_or(Ok(ColumnType::Text), |arg| {
                static_type(arg, columns, params, tx)
            }),
            "coalesce" | "greatest" | "least" => {
                for arg in args {
                    let ty = static_type(arg, columns, params, tx)?;
                    if ty != ColumnType::Text {
                        return Ok(ty);
                    }
                }
                Ok(ColumnType::Text)
            }
            "abs" | "round" | "floor" | "ceil" | "ceiling" | "trunc" | "mod" => {
                args.first().map_or(Ok(ColumnType::Text), |arg| {
                    static_type(arg, columns, params, tx)
                })
            }
            "length" | "char_length" | "character_length" | "octet_length" | "strpos"
            | "position" | "num_nulls" | "num_nonnulls" | "pg_size_bytes" => Ok(ColumnType::BigInt),
            "pg_size_pretty" => Ok(ColumnType::Text),
            "upper" | "lower" | "substr" | "substring" | "replace" | "trim" | "btrim" | "ltrim"
            | "rtrim" | "concat" | "concat_ws" | "quote_literal" | "format" | "left" | "right"
            | "repeat" | "reverse" | "lpad" | "rpad" | "split_part" | "initcap" | "translate"
            | "regexp_replace" => Ok(ColumnType::Text),
            "to_date" => Ok(ColumnType::Date),
            "to_timestamp" => Ok(ColumnType::TimestampTz),
            "to_char" => Ok(ColumnType::Text),
            "sqrt" | "power" => Ok(ColumnType::Double),
            "now" | "current_timestamp" | "localtimestamp" => Ok(ColumnType::TimestampTz),
            "current_date" => Ok(ColumnType::Date),
            "current_time" => Ok(ColumnType::Time),
            "extract" => Ok(ColumnType::Numeric {
                precision: 38,
                scale: 9,
            }),
            _ => {
                if let Some(tx) = tx {
                    if let Some(function) = catalog::get_function(tx, name)? {
                        return Ok(function.returns.unwrap_or(ColumnType::Text));
                    }
                }
                Ok(ColumnType::Text)
            }
        },
        Expr::Subquery(_) => Ok(ColumnType::Text),
        Expr::Default => Ok(ColumnType::Text),
        Expr::Binary(op, left, right) => match op {
            BinOp::And
            | BinOp::Or
            | BinOp::Eq
            | BinOp::Ne
            | BinOp::Lt
            | BinOp::Le
            | BinOp::Gt
            | BinOp::Ge
            | BinOp::Match
            | BinOp::NotMatch
            | BinOp::Like
            | BinOp::NotLike
            | BinOp::ILike
            | BinOp::NotILike
            | BinOp::Contains
            | BinOp::Exists => Ok(ColumnType::Boolean),
            BinOp::Concat => Ok(ColumnType::Text),
            BinOp::Arrow => Ok(ColumnType::Jsonb),
            BinOp::DoubleArrow => Ok(ColumnType::Text),
            _ => {
                let left = static_type(left, columns, params, tx)?;
                let right = static_type(right, columns, params, tx)?;
                if matches!(left, ColumnType::Double) || matches!(right, ColumnType::Double) {
                    Ok(ColumnType::Double)
                } else if matches!(left, ColumnType::Numeric { .. })
                    || matches!(right, ColumnType::Numeric { .. })
                {
                    Ok(ColumnType::Numeric {
                        precision: 38,
                        scale: 9,
                    })
                } else {
                    Ok(ColumnType::BigInt)
                }
            }
        },
    }
}

// ---------------------------------------------------------------------------
// FROM / JOIN
// ---------------------------------------------------------------------------

/// `AS x(a, b)`：按位置重命名结果列；数量不匹配报 42601。
fn apply_column_aliases(columns: &mut [ColumnMeta], aliases: Option<&[String]>) -> Result<()> {
    let Some(aliases) = aliases else {
        return Ok(());
    };
    if aliases.len() != columns.len() {
        return Err(Error::sql(
            "42601",
            format!(
                "table has {} columns available but {} columns specified",
                columns.len(),
                aliases.len()
            ),
        ));
    }
    for (column, name) in columns.iter_mut().zip(aliases) {
        column.name = name.clone();
    }
    Ok(())
}

fn build_from(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    item: &FromItem,
    params: &[Value],
    outer: Option<&Env<'_>>,
) -> Result<Relation> {
    match item {
        FromItem::Table {
            name,
            alias,
            columns,
        } => {
            let mut relation = load_relation(rt, ctx, name, alias.as_deref(), params, outer)?;
            apply_column_aliases(&mut relation.columns, columns.as_deref())?;
            Ok(relation)
        }
        FromItem::Derived {
            query,
            alias,
            columns,
            ..
        } => {
            let mut relation = execute_query_inner(rt, ctx, query, params, outer)?;
            apply_column_aliases(&mut relation.columns, columns.as_deref())?;
            for column in &mut relation.columns {
                column.qualifier = Some(alias.clone());
            }
            Ok(relation)
        }
        FromItem::Function {
            name,
            args,
            alias,
            columns,
            ..
        } => {
            if args.iter().any(|arg| srf_name(arg).is_some()) {
                return Err(Error::sql(
                    "0A000",
                    "set-returning functions must appear at top level of FROM",
                ));
            }
            // LATERAL 函数：参数需要看到左侧行，所以沿用 `outer` 链。
            let empty = Vec::new();
            let env = Env {
                columns: &[],
                row: &empty,
                outer,
            };
            if name == "pg_input_error_info" {
                let mut columns_meta = vec![
                    ColumnMeta {
                        qualifier: Some(alias.clone()),
                        name: "message".into(),
                        ty: ColumnType::Text,
                        declared: DeclaredColumn::default(),
                    },
                    ColumnMeta {
                        qualifier: Some(alias.clone()),
                        name: "detail".into(),
                        ty: ColumnType::Text,
                        declared: DeclaredColumn::default(),
                    },
                    ColumnMeta {
                        qualifier: Some(alias.clone()),
                        name: "hint".into(),
                        ty: ColumnType::Text,
                        declared: DeclaredColumn::default(),
                    },
                    ColumnMeta {
                        qualifier: Some(alias.clone()),
                        name: "sql_error_code".into(),
                        ty: ColumnType::Text,
                        declared: DeclaredColumn::default(),
                    },
                ];
                apply_column_aliases(&mut columns_meta, columns.as_deref())?;
                let mut rows = Vec::new();
                let text = args
                    .first()
                    .map_or(Ok(Value::Null), |arg| eval(arg, &env, ctx, params))?;
                let type_name = args
                    .get(1)
                    .map_or(Ok(Value::Null), |arg| eval(arg, &env, ctx, params))?;
                if let (Value::Text(text), Value::Text(type_name)) = (text, type_name) {
                    if let Some((ty, declared)) = input_cast_type(&type_name) {
                        if let Err(error) = cast(Value::Text(text), ty)
                            .and_then(|value| enforce_declared_write(value, declared, -1))
                        {
                            rows.push(vec![
                                Value::Text(error.to_string()),
                                error
                                    .detail()
                                    .map_or(Value::Null, |value| Value::Text(value.to_string())),
                                error
                                    .hint()
                                    .map_or(Value::Null, |value| Value::Text(value.to_string())),
                                Value::Text(error.sqlstate().to_string()),
                            ]);
                        }
                    }
                }
                return Ok(Relation {
                    columns: columns_meta,
                    rows,
                    keys: Vec::new(),
                });
            }
            let (ty, values) = match name.as_str() {
                "generate_series" => (
                    ColumnType::BigInt,
                    eval_generate_series_values(args, &env, ctx, params)?,
                ),
                "unnest" => {
                    let expression = Expr::Func {
                        name: name.clone(),
                        args: args.clone(),
                        star: false,
                        order_by: Vec::new(),
                    };
                    (
                        ColumnType::Text,
                        eval_srf("unnest", &expression, &env, ctx, params)?,
                    )
                }
                _ => {
                    return Err(Error::sql(
                        "42883",
                        format!("function \"{name}\" does not exist"),
                    ));
                }
            };
            let mut columns_meta = vec![ColumnMeta {
                qualifier: Some(alias.clone()),
                name: alias.clone(),
                ty,
                declared: DeclaredColumn::default(),
            }];
            apply_column_aliases(&mut columns_meta, columns.as_deref())?;
            Ok(Relation {
                columns: columns_meta,
                rows: values.into_iter().map(|value| vec![value]).collect(),
                keys: Vec::new(),
            })
        }
        FromItem::Join {
            left,
            right,
            kind,
            on,
            using,
        } => {
            let left = build_from(rt, ctx, left, params, outer)?;
            if is_lateral(right) {
                return lateral_join(
                    rt,
                    ctx,
                    left,
                    right,
                    *kind,
                    on.as_ref(),
                    using,
                    params,
                    outer,
                );
            }
            let right = build_from(rt, ctx, right, params, outer)?;
            join_relations(
                rt,
                ctx,
                left,
                right,
                *kind,
                on.as_ref(),
                using,
                params,
                outer,
            )
        }
    }
}

fn load_relation(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    name: &str,
    alias: Option<&str>,
    params: &[Value],
    outer: Option<&Env<'_>>,
) -> Result<Relation> {
    ensure_schema(rt, name)?;
    if let Some(relation) = cte_relation(rt, ctx, name, alias, params)? {
        return Ok(relation);
    }
    if let Some(relation) = crate::catalog_views::relation(rt, name, alias)? {
        return Ok(relation);
    }
    if matches!(
        name,
        "pg_catalog.pg_tables" | "pg_tables" | "information_schema.tables"
    ) {
        let columns = pg_tables_columns(alias.unwrap_or(name));
        let mut rows = Vec::new();
        for table in catalog::list_tables(rt)? {
            let has_indexes = !catalog::list_indexes(rt, Some(&table.name))?.is_empty();
            rows.push(vec![
                Value::Text("main".into()),
                Value::Text(table.name),
                Value::Text(table.owner),
                Value::Boolean(has_indexes),
            ]);
        }
        return Ok(Relation {
            columns,
            rows,
            keys: Vec::new(),
        });
    }
    if let Some(materialized) = catalog::get_materialized_view(rt, name)? {
        let qualifier = Some(alias.unwrap_or(name).to_string());
        let columns = materialized
            .columns
            .iter()
            .map(|column| ColumnMeta {
                qualifier: qualifier.clone(),
                name: column.name.clone(),
                ty: column.ty,
                declared: DeclaredColumn::default(),
            })
            .collect::<Vec<_>>();
        let mut rows = Vec::new();
        let mut keys = Vec::new();
        for item in rt.scan_prefix(&catalog::materialized_row_prefix(name))? {
            check_deadline()?;
            let (key, bytes) = item?;
            ctx.scanned_rows = ctx.scanned_rows.saturating_add(1);
            rows.push(decode_row_columns(&materialized.columns, &bytes)?);
            keys.push(key);
        }
        return Ok(Relation {
            columns,
            rows,
            keys,
        });
    }
    let Some(resolved_name) = resolve_relation_read(rt, name)? else {
        return Err(Error::sql(
            "42P01",
            format!("relation \"{name}\" does not exist"),
        ));
    };
    let name = resolved_name.as_str();
    if let Some(table) = catalog::get_table(rt, name)? {
        require_privilege(rt, ctx, &table, Privilege::Select)?;
        let columns = table_column_meta(&table, Some(alias.unwrap_or(name).to_string()));
        let mut rows = Vec::new();
        let mut keys = Vec::new();
        if let Some(key) = catalog::get_partition_key(rt, name)? {
            let mut children = catalog::list_partition_children(rt, name)?;
            // 单表父表查询的 WHERE 可用于裁剪子表集合。
            let prune = ctx
                .partition_prune
                .clone()
                .filter(|(target, _)| target == name);
            if let Some((_, filter)) = prune {
                children = prune_partition_children(ctx, children, &key, Some(&filter), params)?;
            }
            for child in children {
                let Some(child_table) = catalog::get_table(rt, &child.child)? else {
                    continue;
                };
                let child_rows = scan_rows(rt, &child_table)?;
                ctx.scanned_rows = ctx.scanned_rows.saturating_add(child_rows.len() as u64);
                for (key, row) in child_rows {
                    rows.push(row);
                    keys.push(key);
                }
            }
        } else {
            for item in rt.scan_prefix(&catalog::row_prefix(name))? {
                check_deadline()?;
                let (key, bytes) = item?;
                ctx.scanned_rows = ctx.scanned_rows.saturating_add(1);
                rows.push(decode_stored_row(&table, &bytes)?);
                keys.push(key);
            }
        }
        if let Some(policy) = row_policy(rt, ctx, &table, PolicyCommand::Select, false)? {
            let mut visible_rows = Vec::with_capacity(rows.len());
            let mut visible_keys = Vec::with_capacity(keys.len());
            for (row, key) in rows.into_iter().zip(keys) {
                if policy_allows(&policy, &columns, &row, ctx, params)? {
                    visible_rows.push(row);
                    visible_keys.push(key);
                }
            }
            rows = visible_rows;
            keys = visible_keys;
        }
        return Ok(Relation {
            columns,
            rows,
            keys,
        });
    }
    if let Some(view) = catalog::get_view(rt, name)? {
        if ctx.view_stack.iter().any(|item| item == name) {
            return Err(Error::sql(
                "42P17",
                format!("infinite recursion detected in view \"{name}\""),
            ));
        }
        let statement = crate::parser::parse(&view.sql)?;
        let Statement::Select(query) = statement else {
            return Err(Error::sql(
                "42P17",
                format!("view \"{name}\" is not a SELECT"),
            ));
        };
        ctx.view_stack.push(name.to_string());
        let relation = execute_query_inner(rt, ctx, &query, params, outer);
        ctx.view_stack.pop();
        let mut relation = relation?;
        if !view.columns.is_empty() {
            if view.columns.len() != relation.columns.len() {
                return Err(Error::sql(
                    "42P17",
                    format!("view \"{name}\" column count does not match"),
                ));
            }
            for (column, name) in relation.columns.iter_mut().zip(&view.columns) {
                column.name = name.clone();
            }
        }
        for column in &mut relation.columns {
            column.qualifier = Some(alias.unwrap_or(name).to_string());
        }
        return Ok(relation);
    }
    Err(Error::sql(
        "42P01",
        format!("relation \"{name}\" does not exist"),
    ))
}

// ---------- 列推断：Describe 只读目录，不执行查询 ----------

/// 推断语句的结果列。`SELECT` 返回查询列；带 `RETURNING` 的 DML 返回返回列；其余不返回结果集。
pub(crate) fn describe_statement(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    statement: &Statement,
    params: &[Value],
) -> Result<Option<Vec<ColumnMeta>>> {
    match statement {
        Statement::Select(query) => Ok(Some(plan_query_columns(rt, ctx, query, params)?)),
        Statement::Insert {
            table, returning, ..
        }
        | Statement::Update {
            table, returning, ..
        }
        | Statement::Delete {
            table, returning, ..
        } => {
            if returning.is_empty() {
                return Ok(None);
            }
            let Some(table) = catalog::get_table(rt, table)? else {
                return Err(Error::sql(
                    "42P01",
                    format!("relation \"{table}\" does not exist"),
                ));
            };
            let columns = returning_columns(&table, returning, params, Some(rt))?;
            Ok(Some(
                columns
                    .into_iter()
                    .map(|column| ColumnMeta {
                        qualifier: None,
                        name: column.name,
                        ty: column.ty,
                        declared: DeclaredColumn::default(),
                    })
                    .collect(),
            ))
        }
        _ => Ok(None),
    }
}

/// 按 AST 规划 CTE 的列定义（不执行查询）：供 Parse/Describe 与列解析使用。
fn planned_cte_columns(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    name: &str,
    alias: Option<&str>,
    params: &[Value],
) -> Result<Option<Vec<ColumnMeta>>> {
    let Some(position) = ctx.ctes.iter().rposition(|(cte_name, _)| cte_name == name) else {
        return Ok(None);
    };
    if ctx.active_ctes.iter().any(|active| active == name) {
        return Ok(None);
    }
    let cte = ctx.ctes[position].1.clone();
    ctx.active_ctes.push(name.to_string());
    let planned = if cte.recursive && count_query_references(&cte.query, &cte.name) > 0 {
        plan_recursive_cte_columns(rt, ctx, &cte, params)
    } else {
        plan_query_columns(rt, ctx, &cte.query, params)
    };
    ctx.active_ctes.pop();
    let Ok(mut columns) = planned else {
        // 规划失败时退回执行路径（例如视图/函数里的复杂形态）。
        return Ok(None);
    };
    if let Some(names) = &cte.columns {
        if names.len() != columns.len() {
            return Err(Error::sql(
                "42601",
                format!(
                    "WITH query \"{name}\" has {} columns available but {} columns specified",
                    columns.len(),
                    names.len()
                ),
            ));
        }
        for (column, name) in columns.iter_mut().zip(names) {
            column.name = name.clone();
        }
    }
    let qualifier = alias.unwrap_or(name).to_string();
    for column in &mut columns {
        column.qualifier = Some(qualifier.clone());
    }
    Ok(Some(columns))
}

/// 递归 CTE 的列定义只取非递归项（PG 同）。
fn plan_recursive_cte_columns(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    cte: &crate::ast::Cte,
    params: &[Value],
) -> Result<Vec<ColumnMeta>> {
    let mut terms: Vec<&Query> = Vec::new();
    let mut all = None;
    flatten_union_terms(&cte.query, &mut terms, &mut all)?;
    let Some(first) = terms
        .iter()
        .find(|term| count_query_references(term, &cte.name) == 0)
    else {
        return Err(Error::sql(
            "42P19",
            "recursive query must have a non-recursive term",
        ));
    };
    plan_query_columns(rt, ctx, first, params)
}

/// 在规划作用域里执行 `f`：`query.with` 的 CTE 以 AST 形式可见（不需要执行）。
fn with_planned_ctes<T>(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    query: &Query,
    params: &[Value],
    f: impl FnOnce(&dyn ReadTransaction, &mut ExecContext, &[Value]) -> Result<T>,
) -> Result<T> {
    let saved = ctx.ctes.len();
    for cte in &query.with {
        ctx.ctes.push((cte.name.clone(), cte.clone()));
    }
    let result = f(rt, ctx, params);
    ctx.ctes.truncate(saved);
    result
}

fn plan_query_columns(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    query: &Query,
    params: &[Value],
) -> Result<Vec<ColumnMeta>> {
    if query.with.is_empty() {
        return plan_query_body_columns(rt, ctx, query, params);
    }
    with_planned_ctes(rt, ctx, query, params, |rt, ctx, params| {
        plan_query_body_columns(rt, ctx, query, params)
    })
}

fn plan_query_body_columns(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    query: &Query,
    params: &[Value],
) -> Result<Vec<ColumnMeta>> {
    match &query.body {
        QueryBody::Select(select) => {
            let from = match &select.from {
                Some(item) => from_columns(rt, ctx, item, params)?,
                None => Vec::new(),
            };
            select_output_columns(select, &from, params, Some(rt))
        }
        QueryBody::Values(rows) => {
            let Some(first) = rows.first() else {
                return Ok(Vec::new());
            };
            first
                .iter()
                .map(|expr| {
                    Ok(ColumnMeta {
                        qualifier: None,
                        name: expression_label(expr),
                        ty: static_type(expr, &[], params, Some(rt))?,
                        declared: DeclaredColumn::default(),
                    })
                })
                .collect()
        }
        QueryBody::SetOp { left, .. } => plan_query_columns(rt, ctx, left, params),
        QueryBody::Nested(inner) => plan_query_columns(rt, ctx, inner, params),
    }
}

fn select_output_columns(
    select: &Select,
    from: &[ColumnMeta],
    params: &[Value],
    tx: Option<&dyn ReadTransaction>,
) -> Result<Vec<ColumnMeta>> {
    let mut columns = Vec::new();
    for item in &select.items {
        match item {
            SelectItem::Star => columns.extend(from.iter().cloned()),
            SelectItem::QualifiedStar(qualifier) => {
                for index in qualified_indices(from, qualifier)? {
                    columns.push(from[index].clone());
                }
            }
            SelectItem::Expr(_, _) => columns.push(output_meta(item, from, params, tx)?),
        }
    }
    Ok(columns)
}

fn from_columns(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    item: &FromItem,
    params: &[Value],
) -> Result<Vec<ColumnMeta>> {
    match item {
        FromItem::Table {
            name,
            alias,
            columns,
        } => {
            let mut columns_meta = relation_columns(rt, ctx, name, alias.as_deref(), params)?;
            apply_column_aliases(&mut columns_meta, columns.as_deref())?;
            Ok(columns_meta)
        }
        FromItem::Derived {
            query,
            alias,
            columns,
            ..
        } => {
            let mut columns_meta = plan_query_columns(rt, ctx, query, params)?;
            apply_column_aliases(&mut columns_meta, columns.as_deref())?;
            for column in &mut columns_meta {
                column.qualifier = Some(alias.clone());
            }
            Ok(columns_meta)
        }
        FromItem::Function {
            name,
            alias,
            columns,
            ..
        } => {
            let mut columns_meta: Vec<ColumnMeta> = if name == "pg_input_error_info" {
                ["message", "detail", "hint", "sql_error_code"]
                    .into_iter()
                    .map(|name| ColumnMeta {
                        qualifier: Some(alias.clone()),
                        name: name.to_string(),
                        ty: ColumnType::Text,
                        declared: DeclaredColumn::default(),
                    })
                    .collect()
            } else {
                vec![ColumnMeta {
                    qualifier: Some(alias.clone()),
                    name: alias.clone(),
                    ty: if name == "generate_series" {
                        ColumnType::BigInt
                    } else {
                        ColumnType::Text
                    },
                    declared: DeclaredColumn::default(),
                }]
            };
            apply_column_aliases(&mut columns_meta, columns.as_deref())?;
            Ok(columns_meta)
        }
        FromItem::Join {
            left, right, using, ..
        } => {
            let left = from_columns(rt, ctx, left, params)?;
            let right = from_columns(rt, ctx, right, params)?;
            Ok(join_output_columns(&left, &right, using)?.0)
        }
    }
}

fn relation_columns(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    name: &str,
    alias: Option<&str>,
    params: &[Value],
) -> Result<Vec<ColumnMeta>> {
    // 解析期（Parse/Describe）不执行 CTE，只按 AST 规划列定义。
    if let Some(columns) = planned_cte_columns(rt, ctx, name, alias, params)? {
        return Ok(columns);
    }
    if let Some(relation) = cte_relation(rt, ctx, name, alias, params)? {
        return Ok(relation.columns);
    }
    if let Some(relation) = crate::catalog_views::relation(rt, name, alias)? {
        return Ok(relation.columns);
    }
    if matches!(
        name,
        "pg_catalog.pg_tables" | "pg_tables" | "information_schema.tables"
    ) {
        return Ok(pg_tables_columns(alias.unwrap_or(name)));
    }
    let resolved = resolve_relation_read(rt, name)?;
    let name = resolved.as_deref().unwrap_or(name);
    if let Some(materialized) = catalog::get_materialized_view(rt, name)? {
        let qualifier = Some(alias.unwrap_or(name).to_string());
        return Ok(materialized
            .columns
            .iter()
            .map(|column| ColumnMeta {
                qualifier: qualifier.clone(),
                name: column.name.clone(),
                ty: column.ty,
                declared: DeclaredColumn::from_catalog(column),
            })
            .collect());
    }
    if let Some(table) = catalog::get_table(rt, name)? {
        require_privilege(rt, ctx, &table, Privilege::Select)?;
        return Ok(table_column_meta(
            &table,
            Some(alias.unwrap_or(name).to_string()),
        ));
    }
    if let Some(view) = catalog::get_view(rt, name)? {
        if ctx.view_stack.iter().any(|item| item == name) {
            return Err(Error::sql(
                "42P17",
                format!("infinite recursion detected in view \"{name}\""),
            ));
        }
        let statement = crate::parser::parse(&view.sql)?;
        let Statement::Select(query) = statement else {
            return Err(Error::sql(
                "42P17",
                format!("view \"{name}\" is not a SELECT"),
            ));
        };
        ctx.view_stack.push(name.to_string());
        let planned = plan_query_columns(rt, ctx, &query, params);
        ctx.view_stack.pop();
        let mut columns = planned?;
        if !view.columns.is_empty() {
            if view.columns.len() != columns.len() {
                return Err(Error::sql(
                    "42P17",
                    format!("view \"{name}\" column count does not match"),
                ));
            }
            for (column, name) in columns.iter_mut().zip(&view.columns) {
                column.name = name.clone();
            }
        }
        for column in &mut columns {
            column.qualifier = Some(alias.unwrap_or(name).to_string());
        }
        return Ok(columns);
    }
    Err(Error::sql(
        "42P01",
        format!("relation \"{name}\" does not exist"),
    ))
}

fn pg_tables_columns(qualifier: &str) -> Vec<ColumnMeta> {
    let qualifier = Some(qualifier.to_string());
    [
        ("schemaname", ColumnType::Text),
        ("tablename", ColumnType::Text),
        ("tableowner", ColumnType::Text),
        ("hasindexes", ColumnType::Boolean),
    ]
    .into_iter()
    .map(|(name, ty)| ColumnMeta {
        qualifier: qualifier.clone(),
        name: name.into(),
        ty,
        declared: DeclaredColumn::default(),
    })
    .collect()
}

fn table_column_meta(table: &Table, qualifier: Option<String>) -> Vec<ColumnMeta> {
    table
        .columns
        .iter()
        .map(|column| ColumnMeta {
            qualifier: qualifier.clone(),
            name: column.name.clone(),
            ty: column.ty,
            declared: DeclaredColumn::from_catalog(column),
        })
        .collect()
}

/// 按上下文推断参数类型（比较、赋值、`CAST`、`IN` 列表）；无法确定的参数回落为 `TEXT`。
pub(crate) fn infer_parameter_types(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    statement: &Statement,
    param_count: usize,
) -> Result<Vec<ColumnType>> {
    let mut types = vec![None; param_count];
    match statement {
        Statement::Select(query) => infer_query(rt, ctx, query, &mut types)?,
        Statement::Insert {
            table,
            columns,
            rows,
            ..
        } => {
            if let Some(table) = catalog::get_table(rt, table)? {
                for row in rows {
                    for (index, expr) in row.iter().enumerate() {
                        let column = match columns {
                            Some(names) => names
                                .get(index)
                                .and_then(|name| table.column(name))
                                .map(|(position, _)| &table.columns[position]),
                            None => table.columns.get(index),
                        };
                        if let Some(column) = column {
                            assign_parameter(expr, column.ty, &mut types);
                        }
                    }
                    for expr in row {
                        infer_expr(expr, &[], &mut types);
                    }
                }
            }
        }
        Statement::Update {
            table,
            assignments,
            filter,
            ..
        } => {
            if let Some(definition) = catalog::get_table(rt, table)? {
                for (name, expr) in assignments {
                    if let Some((position, _)) = definition.column(name) {
                        assign_parameter(expr, definition.columns[position].ty, &mut types);
                    }
                    infer_expr(expr, &[], &mut types);
                }
                if let Some(filter) = filter {
                    let columns = table_column_meta(&definition, Some(table.clone()));
                    infer_expr(filter, &columns, &mut types);
                }
            }
        }
        Statement::Delete { table, filter, .. } => {
            if let Some(definition) = catalog::get_table(rt, table)? {
                if let Some(filter) = filter {
                    let columns = table_column_meta(&definition, Some(table.clone()));
                    infer_expr(filter, &columns, &mut types);
                }
            }
        }
        _ => {}
    }
    Ok(types
        .into_iter()
        .map(|ty| ty.unwrap_or(ColumnType::Text))
        .collect())
}

fn infer_query(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    query: &Query,
    types: &mut [Option<ColumnType>],
) -> Result<()> {
    if !query.with.is_empty() {
        let saved = ctx.ctes.len();
        for cte in &query.with {
            ctx.ctes.push((cte.name.clone(), cte.clone()));
        }
        // CTE 定义里的 `$n` 同样要推断（asyncpg 的类型自省就写在 CTE 里）。
        let mut result = Ok(());
        for cte in &query.with {
            result = infer_query(rt, ctx, &cte.query, types);
            if result.is_err() {
                break;
            }
        }
        if result.is_ok() {
            result = infer_query_body(rt, ctx, query, types);
        }
        ctx.ctes.truncate(saved);
        return result;
    }
    infer_query_body(rt, ctx, query, types)
}

fn infer_query_body(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    query: &Query,
    types: &mut [Option<ColumnType>],
) -> Result<()> {
    match &query.body {
        QueryBody::Select(select) => {
            // 派生表/JOIN ON 里的 `$n` 也要推断（asyncpg 的自省查询就写在派生表里）。
            if let Some(item) = &select.from {
                infer_from(rt, ctx, item, types)?;
            }
            let from = match &select.from {
                Some(item) => from_columns(rt, ctx, item, &[])?,
                None => Vec::new(),
            };
            for item in &select.items {
                if let SelectItem::Expr(expr, _) = item {
                    infer_expr(expr, &from, types);
                }
            }
            if let Some(filter) = &select.filter {
                infer_expr(filter, &from, types);
            }
            for expr in &select.group_by {
                infer_expr(expr, &from, types);
            }
            if let Some(having) = &select.having {
                infer_expr(having, &from, types);
            }
            for order in &query.order_by {
                infer_expr(&order.expr, &from, types);
            }
        }
        QueryBody::Values(rows) => {
            for row in rows {
                for expr in row {
                    infer_expr(expr, &[], types);
                }
            }
        }
        QueryBody::SetOp { left, right, .. } => {
            infer_query(rt, ctx, left, types)?;
            infer_query(rt, ctx, right, types)?;
        }
        QueryBody::Nested(inner) => infer_query(rt, ctx, inner, types)?,
    }
    Ok(())
}

/// 推断 FROM 子树里的参数类型：派生表递归、函数参数、JOIN ON。
fn infer_from(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    item: &FromItem,
    types: &mut [Option<ColumnType>],
) -> Result<()> {
    match item {
        FromItem::Table { .. } => {}
        FromItem::Derived { query, .. } => infer_query(rt, ctx, query, types)?,
        FromItem::Function { args, .. } => {
            for arg in args {
                infer_expr(arg, &[], types);
            }
        }
        FromItem::Join {
            left, right, on, ..
        } => {
            infer_from(rt, ctx, left, types)?;
            infer_from(rt, ctx, right, types)?;
            if let Some(on) = on {
                infer_expr(on, &[], types);
            }
        }
    }
    Ok(())
}

fn infer_expr(expr: &Expr, columns: &[ColumnMeta], types: &mut [Option<ColumnType>]) {
    match expr {
        Expr::At(inner, _) => infer_expr(inner, columns, types),
        Expr::Variadic(inner) => infer_expr(inner, columns, types),
        Expr::Index(base, index) => {
            infer_expr(base, columns, types);
            infer_expr(index, columns, types);
        }
        Expr::Window(spec) => {
            for arg in &spec.args {
                infer_expr(arg, columns, types);
            }
            for arg in &spec.partition_by {
                infer_expr(arg, columns, types);
            }
            for order in &spec.order_by {
                infer_expr(&order.expr, columns, types);
            }
        }
        Expr::Cast(inner, target) => {
            // `$1::int4[]` 这类参数要按数组类型上报（驱动据此选数组编解码器）。
            match if target.array {
                cast_array_kind(target).map(ColumnType::Array)
            } else {
                Some(target.ty)
            } {
                Some(ty) => assign_parameter(inner, ty, types),
                None => assign_parameter(inner, target.ty, types),
            }
            infer_expr(inner, columns, types);
        }
        Expr::Unary(_, inner) => infer_expr(inner, columns, types),
        Expr::Binary(op, left, right) => {
            if is_comparison(*op) {
                if let Expr::Param(index) = left.as_ref() {
                    if let Ok(ty) = static_type(right, columns, &[], None) {
                        set_parameter_type(types, *index, ty);
                    }
                }
                if let Expr::Param(index) = right.as_ref() {
                    if let Ok(ty) = static_type(left, columns, &[], None) {
                        set_parameter_type(types, *index, ty);
                    }
                }
            }
            infer_expr(left, columns, types);
            infer_expr(right, columns, types);
        }
        Expr::IsNull(inner, _) | Expr::IsTruth(inner, ..) => infer_expr(inner, columns, types),
        Expr::Func { args, .. } => {
            for arg in args {
                infer_expr(arg, columns, types);
            }
        }
        Expr::InList { expr, list, .. } => {
            if let Ok(ty) = static_type(expr, columns, &[], None) {
                for item in list {
                    assign_parameter(item, ty, types);
                }
            }
            if let Expr::Param(index) = expr.as_ref() {
                if let Some(first) = list.first() {
                    if let Ok(ty) = static_type(first, columns, &[], None) {
                        set_parameter_type(types, *index, ty);
                    }
                }
            }
            infer_expr(expr, columns, types);
            for item in list {
                infer_expr(item, columns, types);
            }
        }
        Expr::Case {
            operand,
            branches,
            else_expr,
        } => {
            if let Some(operand) = operand {
                infer_expr(operand, columns, types);
            }
            for (condition, value) in branches {
                infer_expr(condition, columns, types);
                infer_expr(value, columns, types);
            }
            if let Some(else_expr) = else_expr {
                infer_expr(else_expr, columns, types);
            }
        }
        Expr::Literal(_)
        | Expr::Column(_)
        | Expr::Param(_)
        | Expr::Default
        | Expr::Subquery(_)
        | Expr::Exists(_)
        | Expr::InSubquery { .. } => {}
    }
}

fn assign_parameter(expr: &Expr, ty: ColumnType, types: &mut [Option<ColumnType>]) {
    if let Expr::Param(index) = expr {
        set_parameter_type(types, *index, ty);
    }
}

fn set_parameter_type(types: &mut [Option<ColumnType>], index: usize, ty: ColumnType) {
    // `TEXT` 视为“未知”占位，不覆盖已推断出的具体类型。
    if ty == ColumnType::Text {
        return;
    }
    if let Some(slot) = types.get_mut(index.saturating_sub(1)) {
        if slot.is_none() {
            *slot = Some(ty);
        }
    }
}

/// JOIN 的输出列：保留左侧全部列，右侧去掉 `USING` 列。
fn join_output_columns(
    left: &[ColumnMeta],
    right: &[ColumnMeta],
    using: &[String],
) -> Result<(Vec<ColumnMeta>, Vec<usize>, Vec<usize>)> {
    let right_using: Vec<usize> = using
        .iter()
        .filter_map(|name| right.iter().position(|column| &column.name == name))
        .collect();
    let left_using: Vec<usize> = using
        .iter()
        .filter_map(|name| left.iter().position(|column| &column.name == name))
        .collect();
    if using.len() != right_using.len() || using.len() != left_using.len() {
        return Err(Error::sql(
            "42703",
            "USING column does not exist on both sides",
        ));
    }
    let mut columns = left.to_vec();
    for (index, column) in right.iter().enumerate() {
        if !right_using.contains(&index) {
            columns.push(column.clone());
        }
    }
    Ok((columns, left_using, right_using))
}

#[allow(clippy::too_many_arguments)]
fn is_lateral(item: &FromItem) -> bool {
    match item {
        FromItem::Derived { lateral, .. } | FromItem::Function { lateral, .. } => *lateral,
        _ => false,
    }
}

/// `FROM t, LATERAL (...)`：右侧每一项都用左侧**单行**作为外层环境重新构建。
///
/// 复用 `join_relations` 的单行连接：外连接在右侧为空时补 NULL 的语义因此自动一致。
/// 代价是每行重建一次子查询（OLTP 规模可接受；大表横向连接会慢）。
#[allow(clippy::too_many_arguments)]
fn lateral_join(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    left: Relation,
    right_item: &FromItem,
    kind: JoinKind,
    on: Option<&Expr>,
    using: &[String],
    params: &[Value],
    outer: Option<&Env<'_>>,
) -> Result<Relation> {
    let mut result: Option<Relation> = None;
    for row in &left.rows {
        let left_env = Env {
            columns: &left.columns,
            row,
            outer,
        };
        let right = build_from(rt, ctx, right_item, params, Some(&left_env))?;
        let one_left = Relation {
            columns: left.columns.clone(),
            rows: vec![row.clone()],
            keys: vec![Vec::new()],
        };
        let joined = join_relations(rt, ctx, one_left, right, kind, on, using, params, outer)?;
        match &mut result {
            None => result = Some(joined),
            Some(acc) => {
                acc.rows.extend(joined.rows);
                acc.keys.extend(joined.keys);
            }
        }
    }
    if let Some(result) = result {
        return Ok(result);
    }
    // 左侧为空：列仍要能推断（用计划阶段的列投影），结果集为空。
    let right_columns = from_columns(rt, ctx, right_item, params)?;
    let columns = join_output_columns(&left.columns, &right_columns, using)?.0;
    Ok(Relation {
        columns,
        rows: Vec::new(),
        keys: Vec::new(),
    })
}

#[allow(clippy::too_many_arguments)]
fn join_relations(
    _rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    left: Relation,
    right: Relation,
    kind: JoinKind,
    on: Option<&Expr>,
    using: &[String],
    params: &[Value],
    outer: Option<&Env<'_>>,
) -> Result<Relation> {
    let (columns, left_using, right_using) =
        join_output_columns(&left.columns, &right.columns, using)?;

    let mut rows = Vec::new();
    let mut left_matched = vec![false; left.rows.len()];
    let mut right_matched = vec![false; right.rows.len()];

    for (li, lrow) in left.rows.iter().enumerate() {
        check_deadline()?;
        for (ri, rrow) in right.rows.iter().enumerate() {
            let combined = combine_rows(lrow, rrow, &left.columns, &right.columns, &right_using);
            let env = Env {
                columns: &columns,
                row: &combined,
                outer,
            };
            let matched = if !using.is_empty() {
                using
                    .iter()
                    .zip(&left_using)
                    .zip(&right_using)
                    .all(|((_, li), ri)| lrow[*li].compare(&rrow[*ri]) == Some(Ordering::Equal))
            } else if let Some(on) = on {
                eval(on, &env, ctx, params)?.truth() == Some(true)
            } else {
                kind == JoinKind::Cross
            };
            if matched {
                left_matched[li] = true;
                right_matched[ri] = true;
                rows.push(combined);
            }
        }
    }

    if matches!(kind, JoinKind::Left | JoinKind::Full) {
        for (index, lrow) in left.rows.iter().enumerate() {
            if !left_matched[index] {
                let nulls = vec![Value::Null; right.columns.len()];
                rows.push(combine_rows(
                    lrow,
                    &nulls,
                    &left.columns,
                    &right.columns,
                    &right_using,
                ));
            }
        }
    }
    if matches!(kind, JoinKind::Right | JoinKind::Full) {
        for (index, rrow) in right.rows.iter().enumerate() {
            if !right_matched[index] {
                let nulls = vec![Value::Null; left.columns.len()];
                rows.push(combine_rows(
                    &nulls,
                    rrow,
                    &left.columns,
                    &right.columns,
                    &right_using,
                ));
            }
        }
    }

    Ok(Relation {
        columns,
        rows,
        keys: Vec::new(),
    })
}

fn combine_rows(
    left: &[Value],
    right: &[Value],
    left_columns: &[ColumnMeta],
    right_columns: &[ColumnMeta],
    right_using: &[usize],
) -> Vec<Value> {
    let mut combined = left.to_vec();
    for (index, value) in right.iter().enumerate() {
        if right_using.contains(&index) {
            continue;
        }
        combined.push(value.clone());
    }
    // USING 列在左表为 NULL 时用右表值补齐。
    let _ = (left_columns, right_columns);
    combined
}

// ---------------------------------------------------------------------------
// 集合运算 / 排序 / LIMIT
// ---------------------------------------------------------------------------

fn set_operation(op: SetOp, all: bool, mut left: Relation, right: Relation) -> Result<Relation> {
    if left.columns.len() != right.columns.len() {
        return Err(Error::sql(
            "42601",
            "each UNION/INTERSECT/EXCEPT query must have the same number of columns",
        ));
    }
    for (left_column, right_column) in left.columns.iter().zip(&right.columns) {
        if !compatible_types(left_column.ty, right_column.ty) {
            return Err(Error::sql(
                "42804",
                format!(
                    "set operation types {} and {} cannot be matched",
                    left_column.ty.name(),
                    right_column.ty.name()
                ),
            ));
        }
    }

    let left_rows = std::mem::take(&mut left.rows);
    let mut result_rows = Vec::new();
    match op {
        SetOp::Union if all => {
            result_rows.extend(left_rows);
            result_rows.extend(right.rows);
        }
        SetOp::Union => {
            let mut seen: Vec<Vec<Value>> = Vec::new();
            for row in left_rows.into_iter().chain(right.rows) {
                if !seen.contains(&row) {
                    seen.push(row.clone());
                    result_rows.push(row);
                }
            }
        }
        SetOp::Intersect => {
            let mut right_counts = count_rows(&right.rows);
            for row in left_rows {
                let key = row_identity(&row);
                if let Some(count) = right_counts.get_mut(&key) {
                    if *count > 0 {
                        *count -= 1;
                        result_rows.push(row);
                    }
                }
            }
        }
        SetOp::Except => {
            let mut right_counts = count_rows(&right.rows);
            for row in left_rows {
                let key = row_identity(&row);
                if let Some(count) = right_counts.get_mut(&key) {
                    if *count > 0 {
                        *count -= 1;
                        continue;
                    }
                }
                result_rows.push(row);
            }
        }
    }
    Ok(Relation {
        columns: left.columns,
        rows: result_rows,
        keys: Vec::new(),
    })
}

fn compatible_types(left: ColumnType, right: ColumnType) -> bool {
    use ColumnType::*;
    matches!(
        (left, right),
        (BigInt, BigInt | Double | Numeric { .. })
            | (Double, BigInt | Double | Numeric { .. })
            | (Numeric { .. }, BigInt | Double | Numeric { .. })
            | (Text, Text)
            | (Boolean, Boolean)
            | (Date, Date)
            | (Time, Time)
            | (Timestamp, Timestamp | TimestampTz)
            | (TimestampTz, Timestamp | TimestampTz)
            | (Interval, Interval)
            | (Bytea, Bytea)
    )
}

fn count_rows(rows: &[Vec<Value>]) -> HashMap<Vec<u8>, usize> {
    let mut counts = HashMap::new();
    for row in rows {
        *counts.entry(row_identity(row)).or_insert(0) += 1;
    }
    counts
}

fn row_identity(row: &[Value]) -> Vec<u8> {
    let mut key = Vec::new();
    for value in row {
        match value.encode_cell() {
            None => key.push(0),
            Some(bytes) => {
                key.push(1);
                key.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
                key.extend_from_slice(&bytes);
            }
        }
    }
    key
}

fn sort_relation(
    relation: &mut Relation,
    order_by: &[OrderBy],
    params: &[Value],
    _outer: Option<&Env<'_>>,
) -> Result<()> {
    if order_by.is_empty() {
        return Ok(());
    }
    let mut keys = Vec::new();
    for order in order_by {
        if let Expr::Literal(Value::BigInt(index)) = &order.expr {
            let index = *index as usize;
            if index == 0 || index > relation.columns.len() {
                return Err(Error::sql("42P10", "ORDER BY position is out of range"));
            }
            keys.push(index - 1);
        } else if let Expr::Column(name) = &order.expr {
            let index = relation
                .columns
                .iter()
                .position(|column| &column.name == name)
                .ok_or_else(|| Error::sql("42703", format!("column \"{name}\" does not exist")))?;
            keys.push(index);
        } else {
            return Err(Error::sql(
                "0A000",
                "ORDER BY on a set operation only supports output columns",
            ));
        }
    }
    let _ = params;
    let aligned = relation.keys.len() == relation.rows.len();
    let mut order: Vec<usize> = (0..relation.rows.len()).collect();
    order.sort_by(|left, right| {
        let left = &relation.rows[*left];
        let right = &relation.rows[*right];
        for (position, spec) in order_by.iter().enumerate() {
            let ordering = compare_order_value(spec, &left[keys[position]], &right[keys[position]]);
            if ordering != Ordering::Equal {
                return ordering;
            }
        }
        Ordering::Equal
    });
    relation.rows = order
        .iter()
        .map(|index| relation.rows[*index].clone())
        .collect();
    if aligned {
        relation.keys = order
            .iter()
            .map(|index| relation.keys[*index].clone())
            .collect();
    }
    Ok(())
}

fn apply_limit(relation: &mut Relation, limit: Option<u64>, offset: Option<u64>) {
    let offset = offset.unwrap_or(0) as usize;
    let keep = limit.map_or(usize::MAX, |limit| limit as usize);
    relation.rows = std::mem::take(&mut relation.rows)
        .into_iter()
        .skip(offset)
        .take(keep)
        .collect();
    if relation.keys.len() >= offset {
        relation.keys = std::mem::take(&mut relation.keys)
            .into_iter()
            .skip(offset)
            .take(keep)
            .collect();
    }
}

// ---------------------------------------------------------------------------
// DML / DDL（复用 M1 逻辑，加上默认值、视图、序列）
// ---------------------------------------------------------------------------

pub(crate) fn execute_mutation(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    statement: Statement,
    params: &[Value],
) -> Result<QueryResult> {
    match statement {
        Statement::CreateTableAs {
            name,
            columns,
            query,
            if_not_exists,
        } => create_table_as(
            tx,
            ctx,
            name,
            columns.as_deref(),
            &query,
            if_not_exists,
            params,
        ),
        Statement::CreateTable {
            name,
            temp,
            columns,
            like,
            primary_key,
            unique_constraints,
            checks,
            foreign_keys,
            partition_by,
            if_not_exists,
        } => create_table(
            tx,
            ctx,
            name,
            temp,
            columns,
            like,
            primary_key,
            unique_constraints,
            checks,
            foreign_keys,
            partition_by,
            if_not_exists,
        ),
        Statement::CreatePartition {
            name,
            parent,
            bounds,
            if_not_exists,
        } => create_partition(tx, ctx, name, &parent, bounds, if_not_exists),
        Statement::DropTable {
            name,
            if_exists,
            cascade,
        } => drop_table(tx, ctx, &name, if_exists, cascade),
        Statement::Truncate { tables } => truncate(tx, ctx, &tables),
        Statement::AlterTable { table, action } => alter_table(tx, ctx, &table, action, params),
        Statement::CreateRole {
            name,
            superuser,
            login,
            createrole,
            createdb,
            password,
        } => create_role(
            tx, ctx, name, superuser, login, createrole, createdb, password,
        ),
        Statement::RenameRole { name, new_name } => {
            if !ctx.can_create_role(tx.as_read())? {
                return Err(Error::sql("42501", "permission denied to rename role"));
            }
            catalog::rename_role(tx, &name, &new_name)?;
            Ok(QueryResult::empty())
        }
        Statement::AlterRole {
            name,
            superuser,
            login,
            createrole,
            createdb,
            password,
        } => alter_role(
            tx, ctx, &name, superuser, login, createrole, createdb, password,
        ),
        Statement::DropRole { name, if_exists } => drop_role(tx, ctx, &name, if_exists),
        Statement::Comment { object, comment } => {
            let object = normalize_comment_object(&object);
            if comment.as_deref().is_some_and(|text| !text.is_empty()) {
                catalog::put_comment(tx, &object, comment.as_deref().unwrap_or_default())?;
            } else {
                catalog::delete_comment(tx, &object)?;
            }
            Ok(QueryResult::empty())
        }
        Statement::CreateSchema {
            name,
            owner,
            if_not_exists,
        } => create_schema(tx, ctx, name, owner, if_not_exists),
        Statement::DropSchema {
            name,
            if_exists,
            cascade,
        } => drop_schema(tx, ctx, &name, if_exists, cascade),
        Statement::AlterSchema {
            name,
            owner,
            rename,
        } => alter_schema(tx, ctx, &name, owner, rename),
        Statement::CreateDatabase { name } => {
            if !ctx.can_create_db(tx.as_read())? {
                return Err(Error::sql("42501", "permission denied to create database"));
            }
            let _ = name;
            Ok(QueryResult::empty())
        }
        Statement::DropDatabase { name, .. } => {
            if !ctx.can_create_db(tx.as_read())? {
                return Err(Error::sql("42501", "permission denied to drop database"));
            }
            let _ = name;
            Ok(QueryResult::empty())
        }
        Statement::Grant {
            privileges,
            tables,
            grantees,
            schema,
            database,
            all_tables_in_schema,
            grant_option,
        } => {
            if grant_option {
                return Err(Error::sql("0A000", "WITH GRANT OPTION is not supported"));
            }
            if database {
                // 单库模式：数据库级授权没有可区分的对象（文档标注）。
                Ok(QueryResult::empty())
            } else if schema && all_tables_in_schema {
                let targets = tables_in_schemas(tx, &tables)?;
                grant(tx, ctx, &privileges, &targets, &grantees)
            } else if schema {
                grant_schema(tx, ctx, &privileges, &tables, &grantees)
            } else if grant_option {
                Err(Error::sql("0A000", "WITH GRANT OPTION is not supported"))
            } else {
                grant(tx, ctx, &privileges, &tables, &grantees)
            }
        }
        Statement::Revoke {
            privileges,
            tables,
            grantees,
            schema,
            database,
            all_tables_in_schema,
        } => {
            if database {
                return Ok(QueryResult::empty());
            }
            if schema && all_tables_in_schema {
                let targets = tables_in_schemas(tx, &tables)?;
                revoke(tx, ctx, &privileges, &targets, &grantees)
            } else if schema {
                revoke_schema(tx, ctx, &privileges, &tables, &grantees)
            } else {
                revoke(tx, ctx, &privileges, &tables, &grantees)
            }
        }
        Statement::Copy(copy) => {
            let Some(path) = copy.path.as_deref() else {
                return Err(Error::sql(
                    "0A000",
                    "COPY STDIN/STDOUT must be handled by the protocol layer",
                ));
            };
            copy_file(
                tx,
                ctx,
                &copy.table,
                &copy.columns,
                copy.to,
                path,
                &copy.options,
                params,
            )
        }
        Statement::CreateTablespace { .. } | Statement::DropTablespace { .. } => {
            Ok(QueryResult::empty())
        }
        Statement::CreatePolicy {
            name,
            table,
            command,
            permissive,
            roles,
            using,
            check,
        } => create_policy(
            tx, ctx, name, &table, command, permissive, roles, using, check,
        ),
        Statement::DropPolicy {
            name,
            table,
            if_exists,
        } => drop_policy(tx, ctx, &name, &table, if_exists),
        Statement::CreateIndex {
            name,
            table,
            columns,
            unique,
            if_not_exists,
            predicate,
        } => create_index(
            tx,
            ctx,
            name,
            &table,
            columns,
            unique,
            if_not_exists,
            predicate,
        ),
        Statement::DropIndex { name, if_exists } => drop_index(tx, ctx, &name, if_exists),
        Statement::CreateView {
            name,
            columns,
            sql,
            or_replace,
        } => create_view(tx, name, columns, sql, or_replace),
        Statement::DropView { name, if_exists } => drop_view(tx, &name, if_exists),
        Statement::CreateSequence {
            name,
            if_not_exists,
            start,
            increment,
            min,
            max,
            cycle,
        } => create_sequence(tx, name, if_not_exists, start, increment, min, max, cycle),
        Statement::DropSequence { name, if_exists } => drop_sequence(tx, &name, if_exists),
        Statement::Insert {
            table,
            columns,
            rows,
            on_conflict,
            returning,
            overriding,
            query,
        } => insert(
            tx,
            ctx,
            &table,
            columns.as_deref(),
            &rows,
            query.as_deref(),
            on_conflict.as_ref(),
            &returning,
            overriding,
            params,
        ),
        Statement::Update {
            table,
            assignments,
            filter,
            returning,
        } => update(
            tx,
            ctx,
            &table,
            &assignments,
            filter.as_ref(),
            &returning,
            params,
        ),
        Statement::Delete {
            table,
            alias,
            filter,
            returning,
        } => delete(
            tx,
            ctx,
            &table,
            alias.as_deref(),
            filter.as_ref(),
            &returning,
            params,
        ),
        Statement::CreateMaterializedView {
            name,
            columns,
            sql,
            if_not_exists,
        } => create_materialized_view(tx, ctx, name, columns, sql, if_not_exists),
        Statement::RefreshMaterializedView { name } => refresh_materialized_view(tx, ctx, &name),
        Statement::DropMaterializedView { name, if_exists } => {
            drop_materialized_view(tx, ctx, &name, if_exists)
        }
        Statement::CreateEnum { name, labels } => create_enum_type(tx, ctx, name, labels),
        Statement::AlterTypeAddValue {
            name,
            label,
            if_not_exists,
            position,
        } => alter_type_add_value(tx, ctx, &name, label, if_not_exists, position),
        Statement::AlterTypeRenameValue { name, old, new } => {
            alter_type_rename_value(tx, ctx, &name, &old, &new)
        }
        Statement::DropType { name, if_exists } => drop_named_type(tx, ctx, &name, if_exists),
        Statement::CreateDomain {
            name,
            base,
            not_null,
            default,
            checks,
        } => create_domain_type(tx, ctx, name, base, not_null, default, checks),
        Statement::DropDomain { name, if_exists } => drop_domain_type(tx, ctx, &name, if_exists),
        Statement::AlterDomain { name, action } => alter_domain(tx, ctx, &name, action),
        Statement::CreateFunction {
            name,
            args,
            returns,
            returns_trigger,
            language,
            body,
            or_replace,
        } => create_function(
            tx,
            ctx,
            name,
            args,
            returns,
            returns_trigger,
            language,
            body,
            or_replace,
        ),
        Statement::DropFunction { name, if_exists } => drop_function(tx, &name, if_exists),
        Statement::CreateTrigger {
            name,
            table,
            timing,
            events,
            when,
            function,
        } => create_trigger(tx, ctx, name, &table, timing, events, when, &function),
        Statement::DropTrigger {
            name,
            table,
            if_exists,
        } => drop_trigger(tx, ctx, &name, &table, if_exists),
        Statement::Merge {
            target,
            target_alias,
            source,
            on,
            whens,
        } => merge(
            tx,
            ctx,
            &target,
            target_alias.as_deref(),
            &source,
            &on,
            &whens,
            params,
        ),
        Statement::Analyze { table } => analyze(tx, table.as_deref()),
        _ => Err(Error::internal("statement is not a mutation")),
    }
}

// 以下函数从 M1 延续，签名增加 ctx 以支持 DEFAULT 中的 nextval。

/// 解析列声明的类型：内建类型原样返回，ENUM/DOMAIN 解析成基类型 + 约束。
struct ResolvedColumn {
    ty: ColumnType,
    type_ref: Option<String>,
    default: Option<String>,
    not_null: bool,
    checks: Vec<String>,
}

fn resolve_column_type(tx: &dyn ReadTransaction, column: &ColumnDef) -> Result<ResolvedColumn> {
    let Some(type_name) = &column.type_name else {
        return Ok(ResolvedColumn {
            ty: column.ty,
            type_ref: None,
            default: column.default.clone(),
            not_null: column.not_null,
            checks: Vec::new(),
        });
    };
    let type_name = &canonical_relation_name(type_name);
    if let Some(value) = catalog::get_enum(tx, type_name)? {
        let _ = value;
        return Ok(ResolvedColumn {
            ty: ColumnType::Text,
            type_ref: Some(format!("e:{type_name}")),
            default: column.default.clone(),
            not_null: column.not_null,
            checks: Vec::new(),
        });
    }
    if let Some(domain) = catalog::get_domain(tx, type_name)? {
        // 域约束在写入时按**当前**域定义校验（`validate_domain_values`），不复制到列上：
        // 复制会在 `ALTER DOMAIN ADD/DROP CONSTRAINT` 之后留下过时的约束。
        return Ok(ResolvedColumn {
            ty: domain.base,
            type_ref: Some(format!("d:{type_name}")),
            default: column.default.clone(),
            // 域 NOT NULL 也在写入时动态校验：不复制到列上，`ALTER DOMAIN DROP NOT NULL`
            // 才能对已有列生效（列自身的 NOT NULL 仍保留）。
            not_null: column.not_null,
            checks: Vec::new(),
        });
    }
    Err(Error::sql(
        "42704",
        format!("type \"{type_name}\" does not exist"),
    ))
}

#[allow(clippy::too_many_arguments)]
fn create_table_as(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    name: String,
    column_names: Option<&[String]>,
    query: &Query,
    if_not_exists: bool,
    params: &[Value],
) -> Result<QueryResult> {
    let name = resolve_relation_write(tx.as_read(), &name)?;
    ensure_schema(tx.as_read(), &name)?;
    if catalog::get_table(tx.as_read(), &name)?.is_some()
        || catalog::get_view(tx.as_read(), &name)?.is_some()
    {
        if if_not_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42P07",
            format!("relation \"{name}\" already exists"),
        ));
    }
    let relation = execute_query(tx.as_read(), ctx, query, params)?;
    if let Some(names) = column_names {
        if names.len() != relation.columns.len() {
            return Err(Error::sql(
                "42601",
                format!(
                    "CREATE TABLE AS specifies {} column names but query has {} columns",
                    names.len(),
                    relation.columns.len()
                ),
            ));
        }
    }
    let mut columns = Vec::with_capacity(relation.columns.len());
    for (index, column) in relation.columns.iter().enumerate() {
        let column_name = column_names.map_or(column.name.as_str(), |names| names[index].as_str());
        let mut definition = catalog::Column::plain(column_name, column.ty, false, None);
        if let Some(declared) = &column.declared.name {
            definition.declared_type = declared.clone();
            definition.type_modifier = column.declared.modifier;
        }
        columns.push(definition);
    }
    let table = Table {
        name: name.clone(),
        columns,
        primary_key: Vec::new(),
        unique_constraints: Vec::new(),
        checks: Vec::new(),
        foreign_keys: Vec::new(),
        owner: ctx.user().to_string(),
        row_security: false,
        force_row_security: false,
        policies: Vec::new(),
    };
    catalog::create_table(tx, &table)?;
    catalog::put_rowid_counter(tx, &name, 0)?;
    let rows = relation
        .rows
        .into_iter()
        .map(|row| row.into_iter().map(Expr::Literal).collect::<Vec<_>>())
        .collect::<Vec<_>>();
    insert(tx, ctx, &name, None, &rows, None, None, &[], None, params)?;
    Ok(QueryResult::empty())
}

fn copy_relation_comments(
    tx: &mut dyn WriteTransaction,
    sources: &[String],
    target: &str,
) -> Result<()> {
    if sources.is_empty() {
        return Ok(());
    }
    for (object, text) in catalog::list_comments(tx.as_read())? {
        let Some((kind, rest)) = object.split_once(':') else {
            continue;
        };
        for source in sources {
            let updated = if rest == source {
                Some(format!("{kind}:{target}"))
            } else {
                rest.strip_prefix(&format!("{source}."))
                    .map(|suffix| format!("{kind}:{target}.{suffix}"))
            };
            if let Some(updated) = updated {
                catalog::put_comment(tx, &updated, &text)?;
                break;
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn create_table(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: String,
    temp: bool,
    columns: Vec<ColumnDef>,
    like: Vec<LikeClause>,
    primary_key: Vec<String>,
    unique_defs: Vec<UniqueDef>,
    check_defs: Vec<CheckDef>,
    foreign_defs: Vec<ForeignDef>,
    partition_by: Option<(String, PartitionKind)>,
    if_not_exists: bool,
) -> Result<QueryResult> {
    // TEMP 表放在会话私有 schema 里：同名表在不同会话之间互不可见。
    let name = if temp {
        let schema = ctx.temp_schema.clone().ok_or_else(|| {
            Error::internal("CREATE TEMP TABLE requires a session-scoped temp schema")
        })?;
        if catalog::get_schema(tx.as_read(), &schema)?.is_none() {
            let owner = ctx.user().to_string();
            catalog::create_schema(
                tx,
                &catalog::Schema {
                    name: schema.clone(),
                    owner,
                },
            )?;
        }
        format!("{schema}.{}", name.trim_start_matches("pg_temp."))
    } else {
        resolve_relation_write(tx.as_read(), &name)?
    };
    if catalog::get_table(tx.as_read(), &name)?.is_some()
        || catalog::get_view(tx.as_read(), &name)?.is_some()
    {
        if if_not_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42P07",
            format!("relation \"{name}\" already exists"),
        ));
    }
    if columns.is_empty() && like.is_empty() {
        return Err(Error::sql("42601", "table must have at least one column"));
    }
    let mut seen = std::collections::HashSet::new();
    for column in &columns {
        if !seen.insert(column.name.clone()) {
            return Err(Error::sql(
                "42701",
                format!("column \"{}\" specified more than once", column.name),
            ));
        }
    }
    for key in &primary_key {
        if !columns.iter().any(|column| &column.name == key) {
            return Err(Error::sql(
                "42703",
                format!("column \"{key}\" named in key does not exist"),
            ));
        }
    }

    let mut unique_constraints: Vec<UniqueConstraint> = Vec::new();
    for column in &columns {
        if column.unique {
            unique_constraints.push(UniqueConstraint {
                name: format!("{name}_{}_key", column.name),
                columns: vec![column.name.clone()],
            });
        }
    }
    for def in unique_defs {
        let constraint_name = def
            .name
            .unwrap_or_else(|| format!("{}_{}_key", name, def.columns.join("_")));
        for column in &def.columns {
            if !columns.iter().any(|item| &item.name == column) {
                return Err(Error::sql(
                    "42703",
                    format!("column \"{column}\" named in unique constraint does not exist"),
                ));
            }
        }
        unique_constraints.push(UniqueConstraint {
            name: constraint_name,
            columns: def.columns,
        });
    }

    let mut checks = Vec::new();
    for def in check_defs {
        let expression = def.expression.trim().to_string();
        crate::parser::parse_expression(&expression)?;
        checks.push(CheckConstraint {
            name: def
                .name
                .unwrap_or_else(|| format!("{name}_check{}", checks.len() + 1)),
            expression,
            validated: true,
        });
    }

    // 列级 `REFERENCES` 等价于只含该列的表级外键。
    let mut foreign_defs = foreign_defs;
    for column in &columns {
        if let Some(reference) = &column.references {
            foreign_defs.push(ForeignDef {
                name: None,
                columns: vec![column.name.clone()],
                reference: reference.clone(),
            });
        }
    }

    for column in &columns {
        if let Some(expression) = &column.generated {
            if column.default.is_some() {
                return Err(Error::sql(
                    "42601",
                    format!(
                        "column \"{}\" cannot have both DEFAULT and GENERATED",
                        column.name
                    ),
                ));
            }
            crate::parser::parse_expression(expression)?;
        }
    }

    let mut resolved = Vec::with_capacity(columns.len());
    for column in &columns {
        let resolved_column = resolve_column_type(tx.as_read(), column)?;
        for (index, expression) in resolved_column.checks.iter().enumerate() {
            checks.push(CheckConstraint {
                name: format!("{}_{}_domain_check{}", name, column.name, index),
                expression: expression.clone(),
                validated: true,
            });
        }
        resolved.push((
            column.clone(),
            resolved_column.ty,
            resolved_column.type_ref,
            resolved_column.default,
            resolved_column.not_null,
        ));
    }

    let mut table = Table {
        name,
        columns: resolved
            .into_iter()
            .map(
                |(column, ty, type_ref, default, not_null)| catalog::Column {
                    name: column.name,
                    ty,
                    not_null: not_null || column.primary,
                    default,
                    generated: column.generated,
                    type_ref,
                    declared_type: column.declared_type,
                    type_modifier: column.type_modifier,
                    sequence: None,
                },
            )
            .collect(),
        primary_key,
        unique_constraints,
        checks,
        foreign_keys: Vec::new(),
        owner: ctx.user().to_string(),
        row_security: false,
        force_row_security: false,
        policies: Vec::new(),
    };
    let mut inherited = Vec::new();
    let mut like_indexes = Vec::new();
    let mut like_identities = Vec::new();
    let mut like_comments = Vec::new();
    for clause in &like {
        let source = load_table(tx.as_read(), &clause.source)?;
        if clause.include_indexes {
            if table.primary_key.is_empty() {
                table.primary_key = source.primary_key.clone();
            }
            for constraint in &source.unique_constraints {
                if !table
                    .unique_constraints
                    .iter()
                    .any(|item| item.name == constraint.name)
                {
                    table.unique_constraints.push(constraint.clone());
                }
            }
            like_indexes.extend(catalog::list_indexes(tx.as_read(), Some(&source.name))?);
        }
        if clause.include_constraints {
            for check in &source.checks {
                let mut name = check.name.clone();
                let mut suffix = 1;
                while table.checks.iter().any(|item| item.name == name) {
                    name = format!("{}_{}_{suffix}", table.name, check.name);
                    suffix += 1;
                }
                table.checks.push(CheckConstraint {
                    name,
                    expression: check.expression.clone(),
                    validated: check.validated,
                });
            }
        }
        if clause.include_comments {
            like_comments.push(source.name.clone());
        }
        for column in source.columns {
            if clause.include_identity {
                if let Some(sequence) = &column.sequence {
                    if sequence.identity {
                        like_identities.push((column.name.clone(), sequence.clone()));
                    }
                }
            }
            inherited.push(catalog::Column {
                name: column.name,
                ty: column.ty,
                not_null: column.not_null,
                default: if clause.include_defaults {
                    column.default
                } else {
                    None
                },
                generated: if clause.include_generated {
                    column.generated
                } else {
                    None
                },
                type_ref: column.type_ref,
                declared_type: column.declared_type,
                type_modifier: column.type_modifier,
                sequence: None,
            });
        }
    }
    table.columns.splice(0..0, inherited);
    for (column_name, owned) in like_identities {
        let Some(sequence) = catalog::get_sequence(tx.as_read(), &owned.name)? else {
            continue;
        };
        let mut candidate = format!("{}_{}_seq", table.name, column_name);
        let mut suffix = 1;
        while catalog::get_sequence(tx.as_read(), &candidate)?.is_some() {
            candidate = format!("{}_{}_seq_{suffix}", table.name, column_name);
            suffix += 1;
        }
        let start = sequence.start;
        let mut sequence = sequence;
        sequence.name = candidate.clone();
        sequence.current = start;
        sequence.called = false;
        catalog::create_sequence(tx, &sequence)?;
        if let Some((index, _)) = table.column(&column_name) {
            table.columns[index].default = Some(format!("nextval('{candidate}')"));
            table.columns[index].not_null = true;
            table.columns[index].sequence = Some(catalog::OwnedSequence {
                name: candidate,
                identity: true,
                always: owned.always,
            });
        }
    }
    table.foreign_keys = build_foreign_keys(tx.as_read(), ctx, &table, foreign_defs)?;

    // SERIAL / GENERATED ... AS IDENTITY：创建自有序列，并把默认值设为 nextval。
    for (index, def) in columns.iter().enumerate() {
        if !def.serial && def.identity.is_none() {
            continue;
        }
        if def.default.is_some() {
            return Err(Error::sql(
                "42601",
                format!(
                    "column \"{}\" cannot have both DEFAULT and SERIAL/IDENTITY",
                    def.name
                ),
            ));
        }
        if !matches!(def.declared_type.as_str(), "int2" | "int4" | "int8") {
            return Err(Error::sql(
                "0A000",
                format!(
                    "SERIAL/IDENTITY column \"{}\" must be smallint, integer or bigint",
                    def.name
                ),
            ));
        }
        let sequence_name = format!("{}_{}_seq", table.name, def.name);
        let (start, increment) = def.identity.as_ref().map_or((1, 1), |identity| {
            (identity.start.unwrap_or(1), identity.increment.unwrap_or(1))
        });
        if increment == 0 {
            return Err(Error::sql("22023", "sequence increment must not be zero"));
        }
        let sequence = Sequence {
            name: sequence_name.clone(),
            start,
            increment,
            min: if increment > 0 { 1 } else { i64::MIN },
            max: if increment > 0 { i64::MAX } else { -1 },
            cycle: false,
            current: start,
            called: false,
        };
        catalog::create_sequence(tx, &sequence)?;
        let column = &mut table.columns[index];
        column.default = Some(format!("nextval('{sequence_name}')"));
        column.not_null = true;
        column.sequence = Some(catalog::OwnedSequence {
            name: sequence_name,
            identity: def.identity.is_some(),
            always: def
                .identity
                .as_ref()
                .is_some_and(|identity| identity.always),
        });
    }

    if let Some((column, kind)) = partition_by {
        if table.column(&column).is_none() {
            return Err(Error::sql(
                "42703",
                format!("partition column \"{column}\" does not exist"),
            ));
        }
        catalog::create_table(tx, &table)?;
        copy_relation_comments(tx, &like_comments, &table.name)?;
        catalog::put_partition_key(
            tx,
            &catalog::PartitionKey {
                table: table.name.clone(),
                column,
                kind,
            },
        )?;
        return Ok(QueryResult::empty());
    }
    catalog::create_table(tx, &table)?;
    copy_relation_comments(tx, &like_comments, &table.name)?;
    for mut index in like_indexes {
        let base = index.name.rsplit('.').next().unwrap_or(&index.name);
        let mut candidate = format!("{}_{}", table.name, base);
        let mut suffix = 1;
        while catalog::get_index(tx.as_read(), &candidate)?.is_some() {
            candidate = format!("{}_{}_{suffix}", table.name, base);
            suffix += 1;
        }
        index.name = candidate;
        index.table = table.name.clone();
        catalog::create_index(tx, &index)?;
    }
    if table.primary_key.is_empty() {
        catalog::put_rowid_counter(tx, &table.name, 0)?;
    }
    Ok(QueryResult::empty())
}

fn create_view(
    tx: &mut dyn WriteTransaction,
    name: String,
    columns: Vec<String>,
    sql: String,
    or_replace: bool,
) -> Result<QueryResult> {
    let name = resolve_relation_write(tx.as_read(), &name)?;
    if catalog::get_table(tx.as_read(), &name)?.is_some() {
        return Err(Error::sql(
            "42P07",
            format!("relation \"{name}\" already exists"),
        ));
    }
    if !or_replace && catalog::get_view(tx.as_read(), &name)?.is_some() {
        return Err(Error::sql(
            "42P07",
            format!("view \"{name}\" already exists"),
        ));
    }
    let Statement::Select(_) = crate::parser::parse(&sql)? else {
        return Err(Error::sql("42601", "view must be defined by SELECT"));
    };
    let view = View { name, columns, sql };
    if or_replace {
        catalog::replace_view(tx, &view)?;
    } else {
        catalog::create_view(tx, &view)?;
    }
    Ok(QueryResult::empty())
}

fn drop_view(tx: &mut dyn WriteTransaction, name: &str, if_exists: bool) -> Result<QueryResult> {
    let Some(name) = resolve_relation_read(tx.as_read(), name)? else {
        if if_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42P01",
            format!("view \"{name}\" does not exist"),
        ));
    };
    if !catalog::drop_view(tx, &name)? {
        if if_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42P01",
            format!("view \"{name}\" does not exist"),
        ));
    }
    Ok(QueryResult::empty())
}

#[allow(clippy::too_many_arguments)]
fn create_sequence(
    tx: &mut dyn WriteTransaction,
    name: String,
    if_not_exists: bool,
    start: i64,
    increment: i64,
    min: Option<i64>,
    max: Option<i64>,
    cycle: bool,
) -> Result<QueryResult> {
    let name = resolve_relation_write(tx.as_read(), &name)?;
    if catalog::get_sequence(tx.as_read(), &name)?.is_some() {
        if if_not_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42P07",
            format!("sequence \"{name}\" already exists"),
        ));
    }
    if increment == 0 {
        return Err(Error::sql("22023", "sequence increment must not be zero"));
    }
    let min = min.unwrap_or(if increment > 0 { 1 } else { i64::MIN });
    let max = max.unwrap_or(if increment > 0 { i64::MAX } else { -1 });
    if min > max {
        return Err(Error::sql(
            "22023",
            "sequence minvalue must not exceed maxvalue",
        ));
    }
    if start < min || start > max {
        return Err(Error::sql("22023", "sequence start is out of range"));
    }
    let sequence = Sequence {
        name,
        start,
        increment,
        min,
        max,
        cycle,
        current: start,
        called: false,
    };
    catalog::create_sequence(tx, &sequence)?;
    Ok(QueryResult::empty())
}

fn drop_sequence(
    tx: &mut dyn WriteTransaction,
    name: &str,
    if_exists: bool,
) -> Result<QueryResult> {
    let name = resolve_sequence_read(tx.as_read(), name)?;
    let name = name.as_str();
    if !catalog::drop_sequence(tx, name)? {
        if if_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42P01",
            format!("sequence \"{name}\" does not exist"),
        ));
    }
    Ok(QueryResult::empty())
}

fn ensure_schema(tx: &dyn ReadTransaction, name: &str) -> Result<()> {
    let Some((schema, _)) = name.split_once('.') else {
        return Ok(());
    };
    if matches!(schema, "pg_catalog" | "information_schema") {
        return Ok(());
    }
    if catalog::get_schema(tx, schema)?.is_none() {
        return Err(Error::sql(
            "3F000",
            format!("schema \"{schema}\" does not exist"),
        ));
    }
    Ok(())
}

fn load_table(tx: &dyn ReadTransaction, name: &str) -> Result<Table> {
    let Some(name) = resolve_relation_read(tx, name)? else {
        return Err(Error::sql(
            "42P01",
            format!("relation \"{name}\" does not exist"),
        ));
    };
    ensure_schema(tx, &name)?;
    catalog::get_table(tx, &name)?
        .ok_or_else(|| Error::sql("42P01", format!("relation \"{name}\" does not exist")))
}

fn table_columns(table: &Table) -> Vec<ColumnMeta> {
    table
        .columns
        .iter()
        .map(|column| ColumnMeta {
            qualifier: None,
            name: column.name.clone(),
            ty: column.ty,
            declared: DeclaredColumn::default(),
        })
        .collect()
}

fn table_lock_key(table: &str) -> Vec<u8> {
    format!("__table__/{table}").into_bytes()
}

fn load_checks(table: &Table) -> Result<Vec<(String, Expr)>> {
    table
        .checks
        .iter()
        .map(|check| {
            Ok((
                check.name.clone(),
                crate::parser::parse_expression(&check.expression)?,
            ))
        })
        .collect()
}

fn evaluate_checks(
    table: &Table,
    checks: &[(String, Expr)],
    values: &[Value],
    ctx: &mut ExecContext,
    params: &[Value],
) -> Result<()> {
    for (name, expression) in checks {
        let env = Env {
            columns: &table
                .columns
                .iter()
                .map(|column| ColumnMeta {
                    qualifier: None,
                    name: column.name.clone(),
                    ty: column.ty,
                    declared: DeclaredColumn::default(),
                })
                .collect::<Vec<_>>(),
            row: values,
            outer: None,
        };
        if eval(expression, &env, ctx, params)?.truth() == Some(false) {
            return Err(Error::sql(
                "23514",
                format!("new row violates check constraint \"{name}\""),
            ));
        }
    }
    Ok(())
}

fn scan_rows(tx: &dyn ReadTransaction, table: &Table) -> Result<Vec<(Vec<u8>, Vec<Value>)>> {
    let mut rows = Vec::new();
    for item in tx.scan_prefix(&catalog::row_prefix(&table.name))? {
        check_deadline()?;
        let (key, bytes) = item?;
        rows.push((key, decode_stored_row(table, &bytes)?));
    }
    Ok(rows)
}

/// 约束校验专用读视图：看「最新已提交 + 本事务写入」，不受 `REPEATABLE READ`
/// 快照影响。
///
/// PostgreSQL 的唯一/外键校验也不是用事务快照：它读索引页上的最新状态
/// （`SnapshotDirty` / `FOR KEY SHARE`）后再等待/报错，否则快照隔离下会出现
/// 唯一约束重复与悬挂外键。这里只放宽*校验*的读源，事务自身的查询仍走快照。
struct LatestRead<'a>(&'a dyn WriteTransaction);

impl ReadTransaction for LatestRead<'_> {
    fn get(&self, key: &[u8]) -> dayudb_storage::Result<Option<Vec<u8>>> {
        self.0.get_latest(key)
    }

    fn scan(&self, range: KeyRange) -> dayudb_storage::Result<KeyIter<'_>> {
        let pairs: Vec<dayudb_storage::Result<KvPair>> =
            self.0.scan_latest(range)?.into_iter().map(Ok).collect();
        Ok(Box::new(pairs.into_iter()))
    }

    fn scan_reverse(&self, range: KeyRange) -> dayudb_storage::Result<KeyIter<'_>> {
        let pairs: Vec<dayudb_storage::Result<KvPair>> = self
            .0
            .scan_latest(range)?
            .into_iter()
            .rev()
            .map(Ok)
            .collect();
        Ok(Box::new(pairs.into_iter()))
    }
}

/// 普通表直接扫描；分区父表按子表顺序合并所有子表行。
fn scan_rows_with_partitions(
    tx: &dyn ReadTransaction,
    table: &Table,
) -> Result<Vec<(Vec<u8>, Vec<Value>)>> {
    if catalog::get_partition_key(tx, &table.name)?.is_none() {
        return scan_rows(tx, table);
    }
    let mut rows = Vec::new();
    for child in catalog::list_partition_children(tx, &table.name)? {
        let Some(child_table) = catalog::get_table(tx, &child.child)? else {
            continue;
        };
        rows.extend(scan_rows(tx, &child_table)?);
    }
    Ok(rows)
}

fn encode_stored_row(values: &[Value]) -> Vec<u8> {
    let cells: Vec<Option<Vec<u8>>> = values.iter().map(Value::encode_cell).collect();
    encode_revisioned(ROW_TYPE, 1, &encode_row(&cells))
}

fn decode_stored_row(table: &Table, bytes: &[u8]) -> Result<Vec<Value>> {
    decode_row_columns(&table.columns, bytes)
}

fn decode_row_columns(columns: &[catalog::Column], bytes: &[u8]) -> Result<Vec<Value>> {
    let payload = decode_revisioned(bytes, ROW_TYPE, 1)?;
    let cells = dayudb_encoding::decode_row(payload)?;
    if cells.len() != columns.len() {
        return Err(Error::internal("row column count does not match schema"));
    }
    let mut values = Vec::with_capacity(cells.len());
    for (cell, column) in cells.into_iter().zip(columns) {
        values.push(match cell {
            None => Value::Null,
            Some(bytes) => Value::decode_cell(column.ty, &bytes)?,
        });
    }
    Ok(values)
}

/// 无主键表：分配下一个 rowid（调用方需持有表级排他锁）。
fn allocate_rowid(tx: &mut dyn WriteTransaction, table: &Table) -> Result<i64> {
    let current = catalog::get_rowid_counter(tx, &table.name)?.unwrap_or(0);
    let next = current
        .checked_add(1)
        .ok_or_else(|| Error::sql("22003", "rowid exhausted"))?;
    catalog::put_rowid_counter(tx, &table.name, next)?;
    Ok(next)
}

fn row_key_from_rowid(table: &Table, rowid: i64) -> Vec<u8> {
    catalog::row_key(&table.name, &encode_key(&[KeyPart::Int(rowid)]))
}

fn row_key(table: &Table, values: &[Value]) -> Result<Vec<u8>> {
    let mut parts = Vec::with_capacity(table.primary_key.len());
    for index in table.primary_key_indices() {
        let value = &values[index];
        if value.is_null() {
            return Err(Error::sql(
                "23502",
                format!(
                    "null value in column \"{}\" violates not-null constraint",
                    table.columns[index].name
                ),
            ));
        }
        parts.push(key_part(value)?);
    }
    Ok(catalog::row_key(&table.name, &encode_key(&parts)))
}

fn key_part(value: &Value) -> Result<KeyPart<'_>> {
    Ok(match value {
        Value::BigInt(value) => KeyPart::Int(*value),
        Value::Double(value) => KeyPart::Float(*value),
        Value::Numeric(value) => KeyPart::Numeric(value),
        Value::Text(value) => KeyPart::Text(value),
        Value::Boolean(value) => KeyPart::Bool(*value),
        Value::Date(value) => KeyPart::Date(*value),
        Value::Time(value) => KeyPart::Time(*value),
        Value::Timestamp(value) => KeyPart::Timestamp(*value),
        Value::TimestampTz(value) => KeyPart::TimestampTz(*value),
        Value::Interval {
            months,
            days,
            micros,
        } => KeyPart::Interval(*months, *days, *micros),
        Value::Bytea(value) => KeyPart::Bytes(value),
        Value::Jsonb(value) => KeyPart::OwnedText(value.to_canonical()),
        Value::Uuid(value) => KeyPart::Text(value),
        Value::Null => KeyPart::Null,
    })
}

fn extract_pk(table: &Table, key: &[u8]) -> Result<Vec<u8>> {
    let prefix = catalog::row_prefix(&table.name);
    key.strip_prefix(prefix.as_slice())
        .map(|value| value.to_vec())
        .ok_or_else(|| Error::internal("row key does not match table prefix"))
}

fn validate_row(table: &Table, values: &[Value]) -> Result<()> {
    for (index, column) in table.columns.iter().enumerate() {
        let is_pk = table.primary_key.iter().any(|name| name == &column.name);
        if (column.not_null || is_pk) && values[index].is_null() {
            let row = values
                .iter()
                .map(|value| value.format())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Error::sql(
                "23502",
                format!(
                    "null value in column \"{}\" violates not-null constraint",
                    column.name
                ),
            )
            .with_detail(format!("Failing row contains ({row}).")));
        }
    }
    Ok(())
}

/// PostgreSQL 风格的键值详情：`(a, b)=(1, 2)`。
fn primary_key_detail(table: &Table, values: &[Value]) -> String {
    let columns = table.primary_key.clone();
    let keys = columns
        .iter()
        .filter_map(|name| table.column(name).map(|(index, _)| values[index].clone()))
        .collect::<Vec<_>>();
    format!("Key {} already exists.", key_values(&columns, &keys))
}

fn key_values(columns: &[String], values: &[Value]) -> String {
    let values = values
        .iter()
        .map(|value| value.format())
        .collect::<Vec<_>>()
        .join(", ");
    format!("({})=({values})", columns.join(", "))
}

fn check_unique_constraints(
    tx: &dyn ReadTransaction,
    table: &Table,
    values: &[Value],
    skip_key: Option<&[u8]>,
) -> Result<()> {
    for (name, indices) in table.unique_column_groups() {
        if indices.iter().any(|index| values[*index].is_null()) {
            continue;
        }
        for (key, row) in scan_rows(tx, table)? {
            if skip_key.is_some_and(|skip| skip == key.as_slice()) {
                continue;
            }
            if indices
                .iter()
                .all(|index| row[*index].compare(&values[*index]) == Some(Ordering::Equal))
            {
                let columns = indices
                    .iter()
                    .map(|index| table.columns[*index].name.clone())
                    .collect::<Vec<_>>();
                let keys = indices
                    .iter()
                    .map(|index| values[*index].clone())
                    .collect::<Vec<_>>();
                return Err(Error::sql(
                    "23505",
                    format!("duplicate key value violates unique constraint \"{name}\""),
                )
                .with_detail(format!(
                    "Key {} already exists.",
                    key_values(&columns, &keys)
                )));
            }
        }
    }
    Ok(())
}

fn coerce(value: Value, ty: ColumnType, column: &str) -> Result<Value> {
    if let ColumnType::Array(kind) = ty {
        return coerce_array(value, kind, column);
    }
    let result = match (value, ty) {
        (Value::Null, _) => Value::Null,
        (Value::BigInt(value), ColumnType::BigInt) => Value::BigInt(value),
        (Value::BigInt(value), ColumnType::Double) => Value::Double(value as f64),
        (Value::Double(value), ColumnType::Double) => Value::Double(value),
        (Value::Numeric(value), ColumnType::Numeric { .. }) => Value::Numeric(value),
        (
            value @ (Value::BigInt(_) | Value::Double(_) | Value::Text(_)),
            ColumnType::Numeric { precision, scale },
        ) => Value::Numeric(coerce_numeric(&value, precision, scale)?),
        (Value::Text(value), ColumnType::Text) => Value::Text(value),
        (Value::Boolean(value), ColumnType::Boolean) => Value::Boolean(value),
        (Value::Date(value), ColumnType::Date) => Value::Date(value),
        (Value::Time(value), ColumnType::Time) => Value::Time(value),
        (Value::Timestamp(value), ColumnType::Timestamp) => Value::Timestamp(value),
        (Value::Timestamp(value), ColumnType::TimestampTz) => Value::TimestampTz(value),
        (Value::TimestampTz(value), ColumnType::TimestampTz) => Value::TimestampTz(value),
        (
            Value::Interval {
                months,
                days,
                micros,
            },
            ColumnType::Interval,
        ) => Value::Interval {
            months,
            days,
            micros,
        },
        (Value::Bytea(value), ColumnType::Bytea) => Value::Bytea(value),
        (Value::Jsonb(value), ColumnType::Jsonb) => Value::Jsonb(value),
        (Value::Uuid(value), ColumnType::Uuid) => Value::Uuid(value),
        (
            value @ Value::Text(_),
            ty @ (ColumnType::Date
            | ColumnType::Time
            | ColumnType::Timestamp
            | ColumnType::TimestampTz
            | ColumnType::Boolean
            | ColumnType::BigInt
            | ColumnType::Double),
        ) => cast(value, ty)?,
        (value @ Value::Text(_), ColumnType::Uuid) => {
            Value::Uuid(crate::value::parse_uuid(&value.format())?)
        }
        (value @ Value::Text(_), ColumnType::Jsonb) => {
            Value::Jsonb(crate::json::Json::parse(&value.format())?)
        }
        (value, ty) => {
            return Err(Error::sql(
                "42804",
                format!(
                    "column \"{column}\" is of type {} but expression is of type {}",
                    ty.name(),
                    value.type_name()
                ),
            )
            .with_hint("You will need to rewrite or cast the expression."))
        }
    };
    Ok(result)
}

/// 写入路径：规范类型转换 + 声明类型约束（`VARCHAR(n)`/`CHAR(n)`/`int2`/`int4`/`float4`）。
fn coerce_column(value: Value, column: &catalog::Column) -> Result<Value> {
    let value = coerce(value, column.ty, &column.name)?;
    enforce_declared_write(value, &column.declared_type, column.type_modifier)
}

fn enforce_declared_write(value: Value, declared: &str, modifier: i32) -> Result<Value> {
    match (declared, &value) {
        ("varchar", Value::Text(text)) => {
            if let Some(limit) = declared_limit(modifier) {
                if text.chars().count() > limit {
                    // PG：超出部分全是空格时截断，否则报错。
                    let trimmed = text.trim_end_matches(' ');
                    if trimmed.chars().count() > limit {
                        return Err(Error::sql(
                            "22001",
                            format!("value too long for type character varying({limit})"),
                        ));
                    }
                    return Ok(Value::Text(trimmed.to_string()));
                }
            }
            Ok(value)
        }
        ("bpchar", Value::Text(text)) => {
            let mut text = text.trim_end_matches(' ').to_string();
            if let Some(limit) = declared_limit(modifier) {
                if text.chars().count() > limit {
                    let trimmed = text.trim_end_matches(' ');
                    if trimmed.chars().count() > limit {
                        return Err(Error::sql(
                            "22001",
                            format!("value too long for type character({limit})"),
                        ));
                    }
                    text = trimmed.to_string();
                }
            }
            Ok(Value::Text(text))
        }
        ("int2", Value::BigInt(number)) => {
            if i16::try_from(*number).is_err() {
                return Err(Error::sql(
                    "22003",
                    format!("value \"{number}\" is out of range for type smallint"),
                ));
            }
            Ok(value)
        }
        ("int4", Value::BigInt(number)) => {
            if i32::try_from(*number).is_err() {
                return Err(Error::sql(
                    "22003",
                    format!("value \"{number}\" is out of range for type integer"),
                ));
            }
            Ok(value)
        }
        ("float4", Value::Double(number)) => {
            let narrowed = *number as f32;
            if narrowed.is_infinite() && number.is_finite() {
                return Err(Error::sql("22003", "value out of range for type real"));
            }
            Ok(Value::Double(f64::from(narrowed)))
        }
        _ => Ok(value),
    }
}

/// 显式 `CAST`：先规范转换，再按 PG 语义截断/检查范围（不报长度错误）。
fn cast_typed(value: Value, target: &crate::ast::CastType) -> Result<Value> {
    // `oid::regtype::text` 这类 OID 到名字的转换：PG 的 reg*out 对 InvalidOid 输出 `-`。
    if matches!(
        target.declared.as_str(),
        "regtype" | "regclass" | "regproc" | "regnamespace" | "regrole"
    ) {
        if let Value::BigInt(oid) = value {
            return Ok(Value::Text(if oid == 0 {
                "-".to_string()
            } else {
                format_type_oid(oid, -1)
            }));
        }
    }
    if target.array {
        return Ok(match value {
            Value::Null => Value::Null,
            Value::Text(text) => Value::Text(text),
            other => Value::Text(other.format()),
        });
    }
    if target.declared == "numeric" && target.modifier == -1 {
        let natural = match value {
            Value::Numeric(number) => number,
            Value::BigInt(number) => BigDecimal::from(number),
            Value::Double(number) => BigDecimal::from_str(&number.to_string())
                .map_err(|_| Error::sql("22P02", format!("invalid numeric literal: {number}")))?,
            Value::Text(text) => crate::value::parse_numeric(&text)?,
            Value::Null => return Ok(Value::Null),
            other => return Err(unsupported_cast(&other, target.ty)),
        };
        return Ok(Value::Numeric(natural));
    }
    let value = cast(value, target.ty)?;
    match (target.declared.as_str(), &value) {
        ("varchar", Value::Text(text)) => {
            let Some(limit) = declared_limit(target.modifier) else {
                return Ok(value);
            };
            Ok(Value::Text(text.chars().take(limit).collect()))
        }
        ("bpchar", Value::Text(text)) => {
            let text = text.trim_end_matches(' ');
            let Some(limit) = declared_limit(target.modifier) else {
                return Ok(Value::Text(text.to_string()));
            };
            Ok(Value::Text(text.chars().take(limit).collect()))
        }
        ("int2", Value::BigInt(number)) => {
            if i16::try_from(*number).is_err() {
                return Err(Error::sql(
                    "22003",
                    format!("value \"{number}\" is out of range for type smallint"),
                ));
            }
            Ok(value)
        }
        ("int4", Value::BigInt(number)) => {
            if i32::try_from(*number).is_err() {
                return Err(Error::sql(
                    "22003",
                    format!("value \"{number}\" is out of range for type integer"),
                ));
            }
            Ok(value)
        }
        ("float4", Value::Double(number)) => {
            let narrowed = *number as f32;
            if narrowed.is_infinite() && number.is_finite() {
                return Err(Error::sql("22003", "value out of range for type real"));
            }
            Ok(Value::Double(f64::from(narrowed)))
        }
        _ => Ok(value),
    }
}

fn declared_limit(modifier: i32) -> Option<usize> {
    (modifier > 4).then_some((modifier - 4) as usize)
}

fn decode_default(table: &Table, index: usize) -> Result<Option<Expr>> {
    table.columns[index]
        .default
        .as_deref()
        .map(crate::parser::parse_expression)
        .transpose()
}

/// 域自带的 DEFAULT：列没有自己的默认值时回退到当前域定义（`ALTER DOMAIN SET DEFAULT`
/// 因此对已存在的列也生效）。
fn decode_domain_default(
    tx: &dyn ReadTransaction,
    table: &Table,
    index: usize,
) -> Result<Option<Expr>> {
    let Some(reference) = table.columns[index].type_ref.as_deref() else {
        return Ok(None);
    };
    let Some(name) = reference.strip_prefix("d:") else {
        return Ok(None);
    };
    let Some(domain) = catalog::get_domain(tx, name)? else {
        return Ok(None);
    };
    domain
        .default
        .as_deref()
        .map(crate::parser::parse_expression)
        .transpose()
}

#[allow(clippy::too_many_arguments)]
fn insert(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    table_name: &str,
    columns: Option<&[String]>,
    rows: &[Vec<Expr>],
    query: Option<&Query>,
    on_conflict: Option<&OnConflict>,
    returning: &[SelectItem],
    overriding: Option<Overriding>,
    params: &[Value],
) -> Result<QueryResult> {
    let table = load_table(tx.as_read(), table_name)?;
    require_privilege(tx.as_read(), ctx, &table, Privilege::Insert)?;
    let partitioned = catalog::get_partition_key(tx.as_read(), table_name)?.is_some();
    if partitioned && on_conflict.is_some() {
        return Err(Error::sql(
            "0A000",
            "ON CONFLICT is not supported on partitioned tables",
        ));
    }
    let indexes = catalog::list_indexes(tx.as_read(), Some(table_name))?;
    let checks = load_checks(&table)?;
    // 有跨行唯一约束时串行化写事务，否则并发插入会同时通过唯一性检查。
    let needs_serialization = table.primary_key.is_empty()
        || !table.unique_constraints.is_empty()
        || indexes.iter().any(|index| index.unique);
    tx.lock(&table_lock_key(table_name), needs_serialization)?;
    if needs_serialization {
        tx.refresh_snapshot()?;
    }

    let insert_policy = row_policy(tx.as_read(), ctx, &table, PolicyCommand::Insert, true)?;
    let generated: Vec<(usize, Expr)> = table
        .columns
        .iter()
        .enumerate()
        .filter_map(|(index, column)| {
            column
                .generated
                .as_deref()
                .map(|text| crate::parser::parse_expression(text).map(|expr| (index, expr)))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut result_columns: Vec<ColumnInfo> = Vec::new();
    let mut result_rows: Vec<Vec<Value>> = Vec::new();
    // `INSERT ... SELECT`：先物化源查询（读取快照），再复用逐行写入路径。
    let query_rows: Vec<Vec<Expr>> = match query {
        Some(query) => {
            let relation = execute_query(tx.as_read(), ctx, query, params)?;
            relation
                .rows
                .into_iter()
                .map(|row| row.into_iter().map(Expr::Literal).collect())
                .collect()
        }
        None => Vec::new(),
    };
    let rows: Vec<&Vec<Expr>> = if query.is_some() {
        query_rows.iter().collect()
    } else {
        rows.iter().collect()
    };

    let targets: Vec<usize> = match columns {
        Some(names) => {
            let mut seen = std::collections::HashSet::new();
            let mut targets = Vec::with_capacity(names.len());
            for name in names {
                if !seen.insert(name) {
                    return Err(Error::sql(
                        "42701",
                        format!("column \"{name}\" specified more than once"),
                    ));
                }
                let (index, _) = table.column(name).ok_or_else(|| {
                    Error::sql(
                        "42703",
                        format!(
                            "column \"{name}\" of relation \"{}\" does not exist",
                            table.name
                        ),
                    )
                })?;
                targets.push(index);
            }
            targets
        }
        None => (0..table.columns.len()).collect(),
    };

    for index in targets.iter() {
        if generated
            .iter()
            .any(|(generated_index, _)| generated_index == index)
        {
            return Err(Error::sql(
                "428C9",
                format!(
                    "column \"{}\" can only be updated to DEFAULT",
                    table.columns[*index].name
                ),
            ));
        }
    }

    let mut affected = 0;
    for expressions in rows {
        let defaults_only = expressions.is_empty() && columns.is_none();
        if !defaults_only && expressions.len() != targets.len() {
            return Err(Error::sql(
                "42601",
                format!(
                    "INSERT has {} expressions but {} target columns",
                    expressions.len(),
                    targets.len()
                ),
            ));
        }
        let mut values = vec![Value::Null; table.columns.len()];
        let empty: &[Value] = &[];
        let env = Env {
            columns: &[],
            row: empty,
            outer: None,
        };
        if defaults_only {
            for (index, _) in table.columns.iter().enumerate() {
                if let Some(default) = decode_default(&table, index)? {
                    values[index] = eval(&default, &env, ctx, params)?;
                } else if let Some(default) = decode_domain_default(tx.as_read(), &table, index)? {
                    values[index] = eval(&default, &env, ctx, params)?;
                }
            }
        } else {
            for (expression, index) in expressions.iter().zip(&targets) {
                let identity = table.columns[*index]
                    .sequence
                    .as_ref()
                    .filter(|sequence| sequence.identity);
                if let Some(sequence) = identity {
                    let explicit = !matches!(expression, Expr::Default);
                    if sequence.always && explicit && overriding != Some(Overriding::System) {
                        return Err(Error::sql(
                            "428C9",
                            format!(
                                "cannot insert a non-DEFAULT value into column \"{}\"",
                                table.columns[*index].name
                            ),
                        )
                        .with_detail(format!(
                            "Column \"{}\" is an identity column defined as GENERATED ALWAYS.",
                            table.columns[*index].name
                        ))
                        .with_hint("Use OVERRIDING SYSTEM VALUE to override."));
                    }
                }
                let use_default = matches!(expression, Expr::Default)
                    || (identity.is_some_and(|sequence| !sequence.always)
                        && overriding == Some(Overriding::User)
                        && !matches!(expression, Expr::Default));
                values[*index] = if use_default {
                    match decode_default(&table, *index)? {
                        Some(default) => eval(&default, &env, ctx, params)?,
                        None => Value::Null,
                    }
                } else {
                    eval(expression, &env, ctx, params)?
                };
            }
            for (index, _) in table.columns.iter().enumerate() {
                if !targets.contains(&index) {
                    if let Some(default) = decode_default(&table, index)? {
                        values[index] = eval(&default, &env, ctx, params)?;
                    } else if let Some(default) =
                        decode_domain_default(tx.as_read(), &table, index)?
                    {
                        values[index] = eval(&default, &env, ctx, params)?;
                    }
                }
            }
        }
        for (index, column) in table.columns.iter().enumerate() {
            values[index] = coerce_column(values[index].clone(), column)?;
        }
        let generated_columns = table_columns(&table);
        for (index, expression) in &generated {
            let env = Env {
                columns: &generated_columns,
                row: &values,
                outer: None,
            };
            let column = &table.columns[*index];
            values[*index] = coerce_column(eval(expression, &env, ctx, params)?, column)?;
        }
        validate_enum_values(tx.as_read(), &table, &values)?;
        validate_domain_values(tx, ctx, &table, &values)?;
        validate_row(&table, &values)?;
        evaluate_checks(&table, &checks, &values, ctx, params)?;

        if let Some(partition_key) = catalog::get_partition_key(tx.as_read(), &table.name)? {
            if let Some(policy) = insert_policy.as_ref() {
                let columns = table_columns(&table);
                if !policy_allows(policy, &columns, &values, ctx, params)? {
                    return Err(policy_violation(&table.name, "INSERT"));
                }
            }
            let target = route_partition(tx, ctx, &table, &partition_key, &values, params)?
                .ok_or_else(|| {
                    Error::sql(
                        "23514",
                        format!("no partition of relation \"{}\" found for row", table.name),
                    )
                })?;
            let columns: Vec<String> = table
                .columns
                .iter()
                .map(|column| column.name.clone())
                .collect();
            let literals: Vec<Expr> = values
                .iter()
                .map(|value| Expr::Literal(value.clone()))
                .collect();
            let inserted = insert(
                tx,
                ctx,
                &target,
                Some(columns.as_slice()),
                &[literals],
                None,
                None,
                &[],
                None,
                params,
            )?;
            if !returning.is_empty() {
                push_returning(
                    &mut result_rows,
                    &mut result_columns,
                    &table,
                    returning,
                    &values,
                    ctx,
                    params,
                )?;
            }
            affected += inserted.affected;
            continue;
        }

        let key = if table.primary_key.is_empty() {
            row_key_from_rowid(&table, allocate_rowid(tx, &table)?)
        } else {
            row_key(&table, &values)?
        };
        let conflict = if let Some(bytes) = tx.get_latest(&key)? {
            Some((key.clone(), decode_stored_row(&table, &bytes)?))
        } else {
            find_unique_conflict(&LatestRead(&*tx), ctx, &table, &indexes, &values)?
        };
        if let Some((existing_key, existing_row)) = conflict {
            match on_conflict {
                None => {
                    return Err(Error::sql(
                        "23505",
                        format!(
                            "duplicate key value violates unique constraint \"{}_pkey\"",
                            table.name
                        ),
                    )
                    .with_detail(primary_key_detail(&table, &values)))
                }
                Some(OnConflict::Nothing { .. }) => continue,
                Some(OnConflict::Update {
                    assignments,
                    filter,
                    ..
                }) => {
                    let mut columns: Vec<ColumnMeta> = table
                        .columns
                        .iter()
                        .map(|column| ColumnMeta {
                            qualifier: Some(table.name.clone()),
                            name: column.name.clone(),
                            ty: column.ty,
                            declared: DeclaredColumn::default(),
                        })
                        .collect();
                    let mut env_row = existing_row.clone();
                    for column in &table.columns {
                        columns.push(ColumnMeta {
                            qualifier: Some("excluded".into()),
                            name: column.name.clone(),
                            ty: column.ty,
                            declared: DeclaredColumn::default(),
                        });
                        let index = table.column(&column.name).expect("column exists").0;
                        env_row.push(values[index].clone());
                    }
                    let env = Env {
                        columns: &columns,
                        row: &env_row,
                        outer: None,
                    };
                    if let Some(filter) = filter {
                        if eval(filter, &env, ctx, params)?.truth() != Some(true) {
                            continue;
                        }
                    }
                    let mut updated = existing_row.clone();
                    for (name, expression) in assignments {
                        let (index, column) = table.column(name).ok_or_else(|| {
                            Error::sql(
                                "42703",
                                format!(
                                    "column \"{name}\" of relation \"{}\" does not exist",
                                    table.name
                                ),
                            )
                        })?;
                        updated[index] =
                            coerce_column(eval(expression, &env, ctx, params)?, column)?;
                    }
                    if let Some(policy) = insert_policy.as_ref() {
                        if !policy_allows(
                            policy,
                            &columns[..table.columns.len()],
                            &updated,
                            ctx,
                            params,
                        )? {
                            return Err(policy_violation(&table.name, "INSERT"));
                        }
                    }
                    update_child_row(
                        tx,
                        ctx,
                        &table,
                        &existing_key,
                        &existing_row,
                        updated.clone(),
                        0,
                        params,
                    )?;
                    if !returning.is_empty() {
                        push_returning(
                            &mut result_rows,
                            &mut result_columns,
                            &table,
                            returning,
                            &updated,
                            ctx,
                            params,
                        )?;
                    }
                    affected += 1;
                    continue;
                }
            }
        }
        if let Some(policy) = insert_policy.as_ref() {
            let columns = table_columns(&table);
            if !policy_allows(policy, &columns, &values, ctx, params)? {
                return Err(policy_violation(&table.name, "INSERT"));
            }
        }
        if !fire_triggers(
            tx,
            ctx,
            &table,
            TriggerTiming::Before,
            TriggerEvent::Insert,
            Some(&values),
            None,
            params,
        )? {
            continue;
        }
        check_unique_constraints(&LatestRead(&*tx), &table, &values, None)?;
        check_unique_indexes(&LatestRead(&*tx), ctx, &indexes, &table, &values, None)?;
        lock_foreign_parents(tx, &table, &values)?;
        check_outgoing_foreign_keys(&LatestRead(&*tx), &table, &values)?;
        tx.set(&key, &encode_stored_row(&values))?;
        write_index_entries(
            tx,
            ctx,
            &indexes,
            &table,
            &values,
            &extract_pk(&table, &key)?,
        )?;
        fire_triggers(
            tx,
            ctx,
            &table,
            TriggerTiming::After,
            TriggerEvent::Insert,
            Some(&values),
            None,
            params,
        )?;
        if !returning.is_empty() {
            push_returning(
                &mut result_rows,
                &mut result_columns,
                &table,
                returning,
                &values,
                ctx,
                params,
            )?;
        }
        affected += 1;
    }
    Ok(QueryResult {
        columns: result_columns,
        rows: result_rows,
        affected,
    })
}

#[allow(clippy::too_many_arguments)]
fn update(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    table_name: &str,
    assignments: &[(String, Expr)],
    filter: Option<&Expr>,
    returning: &[SelectItem],
    params: &[Value],
) -> Result<QueryResult> {
    if filter.is_some_and(contains_window) {
        return Err(Error::sql(
            "42P20",
            "window functions are not allowed in WHERE",
        ));
    }
    let table = load_table(tx.as_read(), table_name)?;
    require_privilege(tx.as_read(), ctx, &table, Privilege::Update)?;
    if let Some(key) = catalog::get_partition_key(tx.as_read(), table_name)? {
        tx.lock(&table_lock_key(table_name), false)?;
        let mut result = QueryResult::default();
        let children = prune_partition_children(
            ctx,
            catalog::list_partition_children(tx.as_read(), table_name)?,
            &key,
            filter,
            params,
        )?;
        for child in children {
            let one = update(
                tx,
                ctx,
                &child.child,
                assignments,
                filter,
                returning,
                params,
            )?;
            if result.columns.is_empty() {
                result.columns = one.columns;
            }
            result.rows.extend(one.rows);
            result.affected += one.affected;
        }
        return Ok(result);
    }
    let indexes = catalog::list_indexes(tx.as_read(), Some(table_name))?;
    let checks = load_checks(&table)?;
    let needs_serialization = table.primary_key.is_empty()
        || !table.unique_constraints.is_empty()
        || indexes.iter().any(|index| index.unique);
    tx.lock(&table_lock_key(table_name), needs_serialization)?;
    if needs_serialization {
        tx.refresh_snapshot()?;
    }

    let mut seen = std::collections::HashSet::new();
    for (name, expression) in assignments {
        if !seen.insert(name.clone()) {
            return Err(Error::sql(
                "42601",
                format!("column \"{name}\" assigned more than once"),
            ));
        }
        if let Some((_, column)) = table.column(name) {
            if column.generated.is_some() {
                return Err(Error::sql(
                    "428C9",
                    format!("column \"{name}\" can only be updated to DEFAULT"),
                ));
            }
            if column
                .sequence
                .as_ref()
                .is_some_and(|sequence| sequence.identity && sequence.always)
                && !matches!(expression, Expr::Default)
            {
                return Err(Error::sql(
                    "428C9",
                    format!("column \"{name}\" can only be updated to DEFAULT"),
                )
                .with_detail(format!(
                    "Column \"{name}\" is an identity column defined as GENERATED ALWAYS."
                )));
            }
        } else {
            return Err(Error::sql(
                "42703",
                format!(
                    "column \"{name}\" of relation \"{}\" does not exist",
                    table.name
                ),
            ));
        }
    }

    let generated: Vec<(usize, Expr)> = table
        .columns
        .iter()
        .enumerate()
        .filter_map(|(index, column)| {
            column
                .generated
                .as_deref()
                .map(|text| crate::parser::parse_expression(text).map(|expr| (index, expr)))
        })
        .collect::<Result<Vec<_>>>()?;

    let using_policy = row_policy(tx.as_read(), ctx, &table, PolicyCommand::Update, false)?;
    let check_policy = row_policy(tx.as_read(), ctx, &table, PolicyCommand::Update, true)?;
    let policy_columns = table_columns(&table);
    let mut result_columns: Vec<ColumnInfo> = Vec::new();
    let mut result_rows: Vec<Vec<Value>> = Vec::new();
    let mut affected = 0;
    for (key, row) in candidate_rows(tx.as_read(), &table, filter, params)? {
        let columns = table
            .columns
            .iter()
            .map(|column| ColumnMeta {
                qualifier: None,
                name: column.name.clone(),
                ty: column.ty,
                declared: DeclaredColumn::default(),
            })
            .collect::<Vec<_>>();
        let env = Env {
            columns: &columns,
            row: &row,
            outer: None,
        };
        if let Some(filter) = filter {
            if eval(filter, &env, ctx, params)?.truth() != Some(true) {
                continue;
            }
        }
        if let Some(policy) = using_policy.as_ref() {
            if !policy_allows(policy, &policy_columns, &row, ctx, params)? {
                continue;
            }
        }
        tx.lock(&key, true)?;
        let mut values = row.clone();
        for (name, expression) in assignments {
            let (index, column) = table.column(name).expect("validated above");
            let value = match expression {
                Expr::Default => match decode_default(&table, index)? {
                    Some(default) => eval(&default, &env, ctx, params)?,
                    None => Value::Null,
                },
                other => eval(other, &env, ctx, params)?,
            };
            values[index] = coerce_column(value, column)?;
        }
        let generated_columns = table_columns(&table);
        for (index, expression) in &generated {
            let env = Env {
                columns: &generated_columns,
                row: &values,
                outer: None,
            };
            let column = &table.columns[*index];
            values[*index] = coerce_column(eval(expression, &env, ctx, params)?, column)?;
        }
        if !fire_triggers(
            tx,
            ctx,
            &table,
            TriggerTiming::Before,
            TriggerEvent::Update,
            Some(&values),
            Some(&row),
            params,
        )? {
            continue;
        }
        validate_enum_values(tx.as_read(), &table, &values)?;
        validate_domain_values(tx, ctx, &table, &values)?;
        validate_row(&table, &values)?;
        evaluate_checks(&table, &checks, &values, ctx, params)?;
        if let Some(policy) = check_policy.as_ref() {
            if !policy_allows(policy, &policy_columns, &values, ctx, params)? {
                return Err(policy_violation(&table.name, "UPDATE"));
            }
        }

        let new_key = if table.primary_key.is_empty() {
            key.clone()
        } else {
            row_key(&table, &values)?
        };
        if new_key != key && tx.get(&new_key)?.is_some() {
            return Err(Error::sql(
                "23505",
                format!(
                    "duplicate key value violates unique constraint \"{}_pkey\"",
                    table.name
                ),
            )
            .with_detail(primary_key_detail(&table, &values)));
        }
        let old_pk = extract_pk(&table, &key)?;
        check_unique_constraints(&LatestRead(&*tx), &table, &values, Some(&key))?;
        check_unique_indexes(
            &LatestRead(&*tx),
            ctx,
            &indexes,
            &table,
            &values,
            Some((&key, &old_pk)),
        )?;

        lock_foreign_parents(tx, &table, &values)?;
        check_outgoing_foreign_keys(&LatestRead(&*tx), &table, &values)?;

        delete_index_entries(tx, ctx, &indexes, &table, &row, &old_pk)?;
        if new_key != key {
            tx.delete(&key)?;
        }
        let new_pk = extract_pk(&table, &new_key)?;
        tx.set(&new_key, &encode_stored_row(&values))?;
        write_index_entries(tx, ctx, &indexes, &table, &values, &new_pk)?;
        enforce_parent_change(
            tx,
            ctx,
            &table,
            &row,
            &ParentChange::Update {
                old: &row,
                new: &values,
            },
            0,
            params,
        )?;
        fire_triggers(
            tx,
            ctx,
            &table,
            TriggerTiming::After,
            TriggerEvent::Update,
            Some(&values),
            Some(&row),
            params,
        )?;
        if !returning.is_empty() {
            push_returning(
                &mut result_rows,
                &mut result_columns,
                &table,
                returning,
                &values,
                ctx,
                params,
            )?;
        }
        affected += 1;
    }
    Ok(QueryResult {
        columns: result_columns,
        rows: result_rows,
        affected,
    })
}

fn delete(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    table_name: &str,
    alias: Option<&str>,
    filter: Option<&Expr>,
    returning: &[SelectItem],
    params: &[Value],
) -> Result<QueryResult> {
    if filter.is_some_and(contains_window) {
        return Err(Error::sql(
            "42P20",
            "window functions are not allowed in WHERE",
        ));
    }
    let table = load_table(tx.as_read(), table_name)?;
    require_privilege(tx.as_read(), ctx, &table, Privilege::Delete)?;
    if let Some(key) = catalog::get_partition_key(tx.as_read(), table_name)? {
        tx.lock(&table_lock_key(table_name), false)?;
        let mut result = QueryResult::default();
        let children = prune_partition_children(
            ctx,
            catalog::list_partition_children(tx.as_read(), table_name)?,
            &key,
            filter,
            params,
        )?;
        for child in children {
            let one = delete(tx, ctx, &child.child, alias, filter, returning, params)?;
            if result.columns.is_empty() {
                result.columns = one.columns;
            }
            result.rows.extend(one.rows);
            result.affected += one.affected;
        }
        return Ok(result);
    }
    let indexes = catalog::list_indexes(tx.as_read(), Some(table_name))?;
    let delete_policy = row_policy(tx.as_read(), ctx, &table, PolicyCommand::Delete, false)?;
    let policy_columns = table_columns(&table);
    let mut result_columns: Vec<ColumnInfo> = Vec::new();
    let mut result_rows: Vec<Vec<Value>> = Vec::new();
    tx.lock(&table_lock_key(table_name), false)?;
    let mut affected = 0;
    let qualifier = Some(alias.unwrap_or(table_name).to_string());
    for (key, row) in candidate_rows(tx.as_read(), &table, filter, params)? {
        let columns = table
            .columns
            .iter()
            .map(|column| ColumnMeta {
                qualifier: qualifier.clone(),
                name: column.name.clone(),
                ty: column.ty,
                declared: DeclaredColumn::default(),
            })
            .collect::<Vec<_>>();
        let env = Env {
            columns: &columns,
            row: &row,
            outer: None,
        };
        if let Some(filter) = filter {
            if eval(filter, &env, ctx, params)?.truth() != Some(true) {
                continue;
            }
        }
        if let Some(policy) = delete_policy.as_ref() {
            if !policy_allows(policy, &policy_columns, &row, ctx, params)? {
                continue;
            }
        }
        if !fire_triggers(
            tx,
            ctx,
            &table,
            TriggerTiming::Before,
            TriggerEvent::Delete,
            None,
            Some(&row),
            params,
        )? {
            continue;
        }
        tx.lock(&key, true)?;
        enforce_parent_change(tx, ctx, &table, &row, &ParentChange::Delete, 0, params)?;
        let pk = extract_pk(&table, &key)?;
        delete_index_entries(tx, ctx, &indexes, &table, &row, &pk)?;
        tx.delete(&key)?;
        fire_triggers(
            tx,
            ctx,
            &table,
            TriggerTiming::After,
            TriggerEvent::Delete,
            None,
            Some(&row),
            params,
        )?;
        if !returning.is_empty() {
            push_returning(
                &mut result_rows,
                &mut result_columns,
                &table,
                returning,
                &row,
                ctx,
                params,
            )?;
        }
        affected += 1;
    }
    Ok(QueryResult {
        columns: result_columns,
        rows: result_rows,
        affected,
    })
}

fn returning_columns(
    table: &Table,
    items: &[SelectItem],
    params: &[Value],
    tx: Option<&dyn ReadTransaction>,
) -> Result<Vec<ColumnInfo>> {
    let columns = table_columns(table);
    let mut result = Vec::new();
    for item in items {
        match item {
            SelectItem::Star => {
                for column in &columns {
                    result.push(ColumnInfo {
                        name: column.name.clone(),
                        ty: column.ty,
                        declared: DeclaredColumn::default(),
                    });
                }
            }
            SelectItem::QualifiedStar(qualifier) => {
                if qualifier != &table.name {
                    return Err(Error::sql(
                        "42P01",
                        format!("missing FROM-clause entry for table \"{qualifier}\""),
                    ));
                }
                for column in &columns {
                    result.push(ColumnInfo {
                        name: column.name.clone(),
                        ty: column.ty,
                        declared: DeclaredColumn::default(),
                    });
                }
            }
            SelectItem::Expr(expression, alias) => {
                let name = alias
                    .clone()
                    .unwrap_or_else(|| expression_label(expression));
                result.push(ColumnInfo {
                    name,
                    ty: static_type(expression, &columns, params, tx)?,
                    declared: DeclaredColumn::default(),
                });
            }
        }
    }
    Ok(result)
}

fn push_returning(
    rows: &mut Vec<Vec<Value>>,
    columns: &mut Vec<ColumnInfo>,
    table: &Table,
    items: &[SelectItem],
    row: &[Value],
    ctx: &mut ExecContext,
    params: &[Value],
) -> Result<()> {
    if columns.is_empty() {
        let read = ctx.engine.begin_read()?;
        *columns = returning_columns(table, items, params, Some(&*read))?;
    }
    let meta = table_columns(table);
    let env = Env {
        columns: &meta,
        row,
        outer: None,
    };
    let mut values = Vec::new();
    for item in items {
        match item {
            SelectItem::Star => values.extend_from_slice(row),
            SelectItem::QualifiedStar(qualifier) => {
                if qualifier != &table.name {
                    return Err(Error::sql(
                        "42P01",
                        format!("missing FROM-clause entry for table \"{qualifier}\""),
                    ));
                }
                values.extend_from_slice(row);
            }
            SelectItem::Expr(expression, _) => values.push(eval(expression, &env, ctx, params)?),
        }
    }
    rows.push(values);
    Ok(())
}

/// 查找与 `values` 冲突的唯一约束/唯一索引行（不含主键，主键由调用方先行判断）。
fn find_unique_conflict(
    tx: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    table: &Table,
    indexes: &[Index],
    values: &[Value],
) -> Result<Option<(Vec<u8>, Vec<Value>)>> {
    for (_, indices) in table.unique_column_groups() {
        if indices.iter().any(|index| values[*index].is_null()) {
            continue;
        }
        for (key, row) in scan_rows(tx, table)? {
            if indices
                .iter()
                .all(|index| row[*index].compare(&values[*index]) == Some(Ordering::Equal))
            {
                return Ok(Some((key, row)));
            }
        }
    }
    for index in indexes.iter().filter(|index| index.unique) {
        if values_contain_null(index, values, table)?
            || !index_predicate_allows(index, table, values, ctx)?
        {
            continue;
        }
        let encoded = encode_index_values(index, table, values)?;
        if let Some((_, pk)) = first_index_entry(tx, index, &encoded)? {
            let key = catalog::row_key(&table.name, &pk);
            if let Some(bytes) = tx.get(&key)? {
                return Ok(Some((key, decode_stored_row(table, &bytes)?)));
            }
        }
    }
    Ok(None)
}

// ---------------------------------------------------------------------------
// 索引
// ---------------------------------------------------------------------------

fn encode_index_values(index: &Index, table: &Table, row: &[Value]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for column in &index.columns {
        let (idx, _) = table.column(&column.name).ok_or_else(|| {
            Error::sql(
                "42703",
                format!("index column \"{}\" does not exist", column.name),
            )
        })?;
        let mut encoded = encode_key(&[key_part(&row[idx])?]);
        if column.desc {
            for byte in &mut encoded {
                *byte ^= 0xFF;
            }
        }
        out.extend_from_slice(&encoded);
    }
    Ok(out)
}

fn values_contain_null(index: &Index, row: &[Value], table: &Table) -> Result<bool> {
    for column in &index.columns {
        let (idx, _) = table.column(&column.name).ok_or_else(|| {
            Error::sql(
                "42703",
                format!("index column \"{}\" does not exist", column.name),
            )
        })?;
        if row[idx].is_null() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 部分索引：谓词为假的行不写索引项。
fn index_predicate_allows(
    index: &Index,
    table: &Table,
    row: &[Value],
    ctx: &mut ExecContext,
) -> Result<bool> {
    let Some(text) = &index.predicate else {
        return Ok(true);
    };
    let expression = crate::parser::parse_expression(text)?;
    let columns = table_column_meta(table, None);
    let env = Env {
        columns: &columns,
        row,
        outer: None,
    };
    Ok(eval(&expression, &env, ctx, &[])?.truth() == Some(true))
}

fn write_index_entries(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    indexes: &[Index],
    table: &Table,
    values: &[Value],
    pk: &[u8],
) -> Result<()> {
    for index in indexes {
        if !index_predicate_allows(index, table, values, ctx)? {
            continue;
        }
        let encoded = encode_index_values(index, table, values)?;
        tx.set(&catalog::index_entry_key(&index.name, &encoded, pk), pk)?;
    }
    Ok(())
}

fn delete_index_entries(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    indexes: &[Index],
    table: &Table,
    values: &[Value],
    pk: &[u8],
) -> Result<()> {
    for index in indexes {
        if !index_predicate_allows(index, table, values, ctx)? {
            continue;
        }
        let encoded = encode_index_values(index, table, values)?;
        tx.delete(&catalog::index_entry_key(&index.name, &encoded, pk))?;
    }
    Ok(())
}

fn delete_all_index_entries(tx: &mut dyn WriteTransaction, name: &str) -> Result<()> {
    let keys: Vec<Vec<u8>> = tx
        .scan_prefix(&catalog::index_data_prefix(name))?
        .map(|item| item.map(|(key, _)| key))
        .collect::<std::result::Result<_, _>>()?;
    for key in keys {
        tx.delete(&key)?;
    }
    Ok(())
}

fn first_index_entry(
    tx: &dyn ReadTransaction,
    index: &Index,
    encoded_values: &[u8],
) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    let item = tx
        .scan_prefix(&catalog::index_values_prefix(&index.name, encoded_values))?
        .next()
        .transpose()?;
    Ok(item)
}

fn check_unique_indexes(
    tx: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    indexes: &[Index],
    table: &Table,
    values: &[Value],
    skip: Option<(&[u8], &[u8])>,
) -> Result<()> {
    for index in indexes.iter().filter(|index| index.unique) {
        if values_contain_null(index, values, table)?
            || !index_predicate_allows(index, table, values, ctx)?
        {
            continue;
        }
        let encoded = encode_index_values(index, table, values)?;
        if let Some((_, existing)) = first_index_entry(tx, index, &encoded)? {
            if let Some((_, old_pk)) = skip {
                if existing == old_pk {
                    continue;
                }
            }
            let columns = index
                .columns
                .iter()
                .map(|column| column.name.clone())
                .collect::<Vec<_>>();
            let keys = index
                .columns
                .iter()
                .filter_map(|column| {
                    table
                        .column(&column.name)
                        .map(|(index, _)| values[index].clone())
                })
                .collect::<Vec<_>>();
            return Err(Error::sql(
                "23505",
                format!(
                    "duplicate key value violates unique constraint \"{}\"",
                    index.name
                ),
            )
            .with_detail(format!(
                "Key {} already exists.",
                key_values(&columns, &keys)
            )));
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn create_index(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    name: String,
    table_name: &str,
    columns: Vec<IndexColumnDef>,
    unique: bool,
    if_not_exists: bool,
    predicate: Option<String>,
) -> Result<QueryResult> {
    let table = load_table(tx.as_read(), table_name)?;
    let name = relation_name_in_schema(&table.name, &name);
    if catalog::get_index(tx.as_read(), &name)?.is_some() {
        if if_not_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42P07",
            format!("index \"{name}\" already exists"),
        ));
    }
    require_owner(tx.as_read(), ctx, &table)?;
    if catalog::get_partition_key(tx.as_read(), &table.name)?.is_some() {
        return Err(Error::sql(
            "0A000",
            "CREATE INDEX on partitioned tables is not supported; create the index on each partition",
        ));
    }
    let mut index_columns = Vec::new();
    for column in &columns {
        if table.column(&column.name).is_none() {
            return Err(Error::sql(
                "42703",
                format!(
                    "column \"{}\" of relation \"{table_name}\" does not exist",
                    column.name
                ),
            ));
        }
        index_columns.push(CatalogIndexColumn {
            name: column.name.clone(),
            desc: column.desc,
        });
    }
    let index = Index {
        name: name.clone(),
        table: table.name.clone(),
        columns: index_columns,
        unique,
        predicate: predicate.clone(),
    };
    if let Some(text) = &predicate {
        crate::parser::parse_expression(text)?;
    }
    tx.lock(&table_lock_key(&table.name), true)?;
    for (key, row) in scan_rows(tx.as_read(), &table)? {
        if !index_predicate_allows(&index, &table, &row, ctx)? {
            continue;
        }
        let encoded = encode_index_values(&index, &table, &row)?;
        let pk = extract_pk(&table, &key)?;
        if unique && !values_contain_null(&index, &row, &table)? {
            if let Some((_, existing)) = first_index_entry(tx.as_read(), &index, &encoded)? {
                if existing != pk {
                    return Err(Error::sql(
                        "23505",
                        format!("duplicate key value violates unique constraint \"{name}\""),
                    ));
                }
            }
        }
        tx.set(&catalog::index_entry_key(&name, &encoded, &pk), &pk)?;
    }
    catalog::create_index(tx, &index)?;
    Ok(QueryResult::empty())
}

fn drop_index(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: &str,
    if_exists: bool,
) -> Result<QueryResult> {
    let name = resolve_index_read(tx.as_read(), name)?;
    let name = name.as_str();
    if let Some(index) = catalog::get_index(tx.as_read(), name)? {
        let table = load_table(tx.as_read(), &index.table)?;
        require_owner(tx.as_read(), ctx, &table)?;
    }
    if catalog::get_index(tx.as_read(), name)?.is_none() {
        if if_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42704",
            format!("index \"{name}\" does not exist"),
        ));
    }
    delete_all_index_entries(tx, name)?;
    catalog::drop_index(tx, name)?;
    Ok(QueryResult::empty())
}

// ---------------------------------------------------------------------------
// 角色与权限
// ---------------------------------------------------------------------------

/// 把值渲染成 SQL 字面量，用于触发器内部语句改写。
fn sql_literal(value: &Value) -> String {
    match value {
        Value::Null => "NULL".to_string(),
        Value::Boolean(value) => if *value { "TRUE" } else { "FALSE" }.to_string(),
        Value::BigInt(value) => value.to_string(),
        Value::Double(value) => format!("{value:?}"),
        Value::Numeric(value) => value.to_string(),
        Value::Text(value) => format!("'{}'", value.replace('\'', "''")),
        other => format!("'{}'", other.format().replace('\'', "''")),
    }
}

fn require_privilege(
    tx: &dyn ReadTransaction,
    ctx: &ExecContext,
    table: &Table,
    privilege: Privilege,
) -> Result<()> {
    if ctx.is_superuser(tx)? || table.owner == ctx.user() {
        return Ok(());
    }
    if let Some(grant) = catalog::get_grant(tx, &table.name, ctx.user())? {
        if grant.grants(privilege) {
            return Ok(());
        }
    }
    Err(Error::sql(
        "42501",
        format!(
            "permission denied for table {} (need {})",
            table.name,
            privilege.name()
        ),
    ))
}

fn require_owner(tx: &dyn ReadTransaction, ctx: &ExecContext, table: &Table) -> Result<()> {
    if ctx.is_superuser(tx)? || table.owner == ctx.user() {
        return Ok(());
    }
    Err(Error::sql(
        "42501",
        format!("must be owner of table {}", table.name),
    ))
}

/// `ON ALL TABLES IN SCHEMA s`：展开成该 schema 下的表名。
fn tables_in_schemas(tx: &mut dyn WriteTransaction, schemas: &[String]) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for schema in schemas {
        if catalog::get_schema(tx.as_read(), schema)?.is_none()
            && !matches!(schema.as_str(), "public" | "main")
        {
            return Err(Error::sql(
                "3F000",
                format!("schema \"{schema}\" does not exist"),
            ));
        }
        for table in catalog::list_tables(tx.as_read())? {
            if relation_schema(&table.name) == *schema
                || (matches!(schema.as_str(), "public" | "main") && !table.name.contains('.'))
            {
                names.push(table.name);
            }
        }
    }
    Ok(names)
}

/// schema 级权限名（`ALL` = USAGE + CREATE）。
fn expand_schema_privileges(names: &[String]) -> Result<Vec<catalog::Privilege>> {
    let mut privileges = Vec::new();
    for name in names {
        if name.eq_ignore_ascii_case("all") {
            privileges.extend_from_slice(catalog::Privilege::schema_all());
            continue;
        }
        let privilege = catalog::Privilege::parse(name).ok_or_else(|| {
            Error::sql("42601", format!("unrecognized privilege type: \"{name}\""))
        })?;
        if !matches!(
            privilege,
            catalog::Privilege::Create | catalog::Privilege::Usage
        ) {
            return Err(Error::sql(
                "42601",
                format!("privilege \"{name}\" is not valid for schema"),
            ));
        }
        privileges.push(privilege);
    }
    privileges.sort();
    privileges.dedup();
    Ok(privileges)
}

fn schema_grant_key(schema: &str) -> String {
    format!("schema:{schema}")
}

/// 当前用户对某个 schema 是否拥有 `CREATE`（超级用户 / owner / 显式授权）。
fn require_schema_create(tx: &dyn ReadTransaction, ctx: &ExecContext, schema: &str) -> Result<()> {
    if ctx.is_superuser(tx)? {
        return Ok(());
    }
    let Some(definition) = catalog::get_schema(tx, schema)? else {
        return Err(Error::sql(
            "3F000",
            format!("schema \"{schema}\" does not exist"),
        ));
    };
    if definition.owner == ctx.user() {
        return Ok(());
    }
    for grantee in [ctx.user(), "public"] {
        if let Some(grant) = catalog::get_grant(tx, &schema_grant_key(schema), grantee)? {
            if grant.grants(catalog::Privilege::Create) {
                return Ok(());
            }
        }
    }
    Err(Error::sql(
        "42501",
        format!("permission denied for schema {schema}"),
    ))
}

/// 名字所属的 schema（未限定 → `public`）。
fn relation_schema(name: &str) -> String {
    name.rsplit_once('.')
        .map_or_else(|| "public".to_string(), |(schema, _)| schema.to_string())
}

fn grant_schema(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    privileges: &[String],
    schemas: &[String],
    grantees: &[String],
) -> Result<QueryResult> {
    let privileges = expand_schema_privileges(privileges)?;
    for schema_name in schemas {
        let Some(definition) = catalog::get_schema(tx.as_read(), schema_name)? else {
            return Err(Error::sql(
                "3F000",
                format!("schema \"{schema_name}\" does not exist"),
            ));
        };
        if !ctx.is_superuser(tx.as_read())? && definition.owner != ctx.user() {
            return Err(Error::sql(
                "42501",
                format!("must be owner of schema {schema_name}"),
            ));
        }
        for grantee in grantees {
            if grantee != "public" && catalog::get_role(tx.as_read(), grantee)?.is_none() {
                return Err(Error::sql(
                    "42704",
                    format!("role \"{grantee}\" does not exist"),
                ));
            }
            let key = schema_grant_key(schema_name);
            let mut current = catalog::get_grant(tx.as_read(), &key, grantee)?.unwrap_or(Grant {
                table: key.clone(),
                grantee: grantee.clone(),
                privileges: Vec::new(),
                grant_option: false,
            });
            for privilege in &privileges {
                if !current.privileges.contains(privilege) {
                    current.privileges.push(*privilege);
                }
            }
            current.privileges.sort();
            catalog::put_grant(tx, &current)?;
        }
    }
    Ok(QueryResult::empty())
}

fn revoke_schema(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    privileges: &[String],
    schemas: &[String],
    grantees: &[String],
) -> Result<QueryResult> {
    let privileges = expand_schema_privileges(privileges)?;
    for schema_name in schemas {
        let Some(definition) = catalog::get_schema(tx.as_read(), schema_name)? else {
            return Err(Error::sql(
                "3F000",
                format!("schema \"{schema_name}\" does not exist"),
            ));
        };
        if !ctx.is_superuser(tx.as_read())? && definition.owner != ctx.user() {
            return Err(Error::sql(
                "42501",
                format!("must be owner of schema {schema_name}"),
            ));
        }
        let key = schema_grant_key(schema_name);
        for grantee in grantees {
            let Some(mut current) = catalog::get_grant(tx.as_read(), &key, grantee)? else {
                continue;
            };
            current
                .privileges
                .retain(|privilege| !privileges.contains(privilege));
            if current.privileges.is_empty() {
                catalog::delete_grant(tx, &key, grantee)?;
            } else {
                catalog::put_grant(tx, &current)?;
            }
        }
    }
    Ok(QueryResult::empty())
}

fn expand_privileges(names: &[String]) -> Result<Vec<Privilege>> {
    let mut privileges = Vec::new();
    for name in names {
        if name.eq_ignore_ascii_case("all") {
            privileges.extend_from_slice(Privilege::all());
            continue;
        }
        let privilege = Privilege::parse(name).ok_or_else(|| {
            Error::sql("42601", format!("unrecognized privilege type: \"{name}\""))
        })?;
        privileges.push(privilege);
    }
    privileges.sort();
    privileges.dedup();
    Ok(privileges)
}

fn normalize_comment_object(object: &str) -> String {
    let Some((kind, name)) = object.split_once(':') else {
        return object.to_string();
    };
    match kind {
        "table" | "view" | "materialized view" | "index" | "sequence" | "type" | "domain" => {
            format!("{kind}:{}", canonical_relation_name(name))
        }
        "column" => {
            // `column:t.c`：只规范化两段中的表名；三段名不在当前 parser 范围。
            if let Some((table, column)) = name.rsplit_once('.') {
                format!("column:{}.{column}", canonical_relation_name(table))
            } else {
                object.to_string()
            }
        }
        _ => object.to_string(),
    }
}

fn create_schema(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: String,
    owner: Option<String>,
    if_not_exists: bool,
) -> Result<QueryResult> {
    if catalog::get_schema(tx.as_read(), &name)?.is_some() {
        if if_not_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42P07",
            format!("schema \"{name}\" already exists"),
        ));
    }
    let owner = owner.unwrap_or_else(|| ctx.user().to_string());
    if owner != ctx.user() && !ctx.is_superuser(tx.as_read())? {
        return Err(Error::sql(
            "42501",
            "must be superuser to create a schema for another role",
        ));
    }
    if catalog::get_role(tx.as_read(), &owner)?.is_none() {
        return Err(Error::sql(
            "42704",
            format!("role \"{owner}\" does not exist"),
        ));
    }
    catalog::create_schema(tx, &catalog::Schema { name, owner })?;
    Ok(QueryResult::empty())
}

fn alter_schema(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: &str,
    owner: Option<String>,
    rename: Option<String>,
) -> Result<QueryResult> {
    let Some(mut schema) = catalog::get_schema(tx.as_read(), name)? else {
        return Err(Error::sql(
            "3F000",
            format!("schema \"{name}\" does not exist"),
        ));
    };
    if !ctx.is_superuser(tx.as_read())? && schema.owner != ctx.user() {
        return Err(Error::sql("42501", "must be owner of schema"));
    }
    if let Some(rename) = rename {
        return rename_schema(tx, ctx, &schema, &rename);
    }
    if let Some(owner) = owner {
        if catalog::get_role(tx.as_read(), &owner)?.is_none() {
            return Err(Error::sql(
                "42704",
                format!("role \"{owner}\" does not exist"),
            ));
        }
        schema.owner = owner;
        catalog::put_schema(tx, &schema)?;
    }
    Ok(QueryResult::empty())
}

fn rename_prefixed(name: &str, old: &str, new: &str) -> Option<String> {
    let prefix = format!("{old}.");
    name.strip_prefix(&prefix)
        .map(|suffix| format!("{new}.{suffix}"))
}

fn rewrite_schema_qualifiers(sql: &str, old: &str, new: &str) -> Result<String> {
    let tokens = crate::lexer::lex(sql)?;
    let quoted = format!("\"{}\"", new.replace('"', "\"\""));
    let replacement = if needs_quoting(new) {
        quoted.as_str()
    } else {
        new
    };
    let mut out = String::with_capacity(sql.len());
    let mut last = 0usize;
    for (index, token) in tokens.iter().enumerate() {
        match &token.kind {
            crate::lexer::TokenKind::Word(word) if word.eq_ignore_ascii_case(old) => {}
            crate::lexer::TokenKind::QuotedIdent(word) if word == old => {}
            _ => continue,
        }
        let Some(next) = tokens.get(index + 1) else {
            continue;
        };
        if !next.is_symbol(".") || token.pos < last || next.pos + 1 > sql.len() {
            continue;
        }
        out.push_str(&sql[last..token.pos]);
        out.push_str(replacement);
        out.push('.');
        last = next.pos + 1;
    }
    out.push_str(&sql[last..]);
    Ok(out)
}

fn rename_schema(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    schema: &catalog::Schema,
    new_name: &str,
) -> Result<QueryResult> {
    if matches!(schema.name.as_str(), "main" | "public") {
        return Err(Error::sql("2BP01", "cannot rename a system schema"));
    }
    if new_name == schema.name {
        return Ok(QueryResult::empty());
    }
    if matches!(new_name, "pg_catalog" | "information_schema") {
        return Err(Error::sql(
            "42939",
            format!("unacceptable schema name \"{new_name}\""),
        ));
    }
    if catalog::get_schema(tx.as_read(), new_name)?.is_some() {
        return Err(Error::sql(
            "42P07",
            format!("schema \"{new_name}\" already exists"),
        ));
    }
    if !ctx.is_superuser(tx.as_read())? && schema.owner != ctx.user() {
        return Err(Error::sql("42501", "must be owner of schema"));
    }
    let old = schema.name.clone();
    let prefix = format!("{old}.");
    catalog::put_schema(
        tx,
        &catalog::Schema {
            name: new_name.to_string(),
            owner: schema.owner.clone(),
        },
    )?;

    let tables: Vec<String> = catalog::list_tables(tx.as_read())?
        .into_iter()
        .map(|table| table.name)
        .filter(|name| name.starts_with(&prefix))
        .collect();
    for old_table in tables {
        let Some(new_table) = rename_prefixed(&old_table, &old, new_name) else {
            continue;
        };
        let table = load_table(tx.as_read(), &old_table)?;
        move_relation(tx, table, new_table)?;
    }

    // 分区父子记录在表搬移后统一修正，避免移动顺序影响父名。
    for mut child in catalog::list_all_partition_children(tx.as_read())? {
        let old_key = child.child.clone();
        if let Some(name) = rename_prefixed(&child.child, &old, new_name) {
            child.child = name;
        }
        if let Some(name) = rename_prefixed(&child.parent, &old, new_name) {
            child.parent = name;
        }
        if child.child != old_key {
            catalog::drop_partition_child(tx, &old_key)?;
        }
        catalog::put_partition_child(tx, &child)?;
    }

    let views: Vec<catalog::View> = catalog::list_views(tx.as_read())?
        .into_iter()
        .filter(|view| view.name.starts_with(&prefix))
        .collect();
    for view in views {
        let Some(new_view) = rename_prefixed(&view.name, &old, new_name) else {
            continue;
        };
        let sql = rewrite_schema_qualifiers(&view.sql, &old, new_name)?;
        catalog::drop_view(tx, &view.name)?;
        catalog::replace_view(
            tx,
            &catalog::View {
                name: new_view,
                sql,
                columns: view.columns,
            },
        )?;
    }

    let materialized: Vec<catalog::MaterializedView> =
        catalog::list_materialized_views(tx.as_read())?
            .into_iter()
            .filter(|view| view.name.starts_with(&prefix))
            .collect();
    for view in materialized {
        let Some(new_view) = rename_prefixed(&view.name, &old, new_name) else {
            continue;
        };
        let sql = rewrite_schema_qualifiers(&view.sql, &old, new_name)?;
        move_key_prefix(
            tx,
            &catalog::materialized_row_prefix(&view.name),
            &catalog::materialized_row_prefix(&new_view),
        )?;
        catalog::drop_materialized_view(tx, &view.name)?;
        catalog::put_materialized_view(
            tx,
            &catalog::MaterializedView {
                name: new_view,
                sql,
                columns: view.columns,
            },
        )?;
    }

    let sequences: Vec<catalog::Sequence> = catalog::list_sequences(tx.as_read())?
        .into_iter()
        .filter(|sequence| sequence.name.starts_with(&prefix))
        .collect();
    for mut sequence in sequences {
        let Some(new_sequence) = rename_prefixed(&sequence.name, &old, new_name) else {
            continue;
        };
        catalog::drop_sequence(tx, &sequence.name)?;
        sequence.name = new_sequence;
        catalog::put_sequence(tx, &sequence)?;
    }

    for mut value in catalog::list_enums(tx.as_read())?
        .into_iter()
        .filter(|value| value.name.starts_with(&prefix))
        .collect::<Vec<_>>()
    {
        let Some(new_value) = rename_prefixed(&value.name, &old, new_name) else {
            continue;
        };
        catalog::drop_enum(tx, &value.name)?;
        value.name = new_value;
        catalog::put_enum(tx, &value)?;
    }
    for mut value in catalog::list_domains(tx.as_read())?
        .into_iter()
        .filter(|value| value.name.starts_with(&prefix))
        .collect::<Vec<_>>()
    {
        let Some(new_value) = rename_prefixed(&value.name, &old, new_name) else {
            continue;
        };
        catalog::drop_domain(tx, &value.name)?;
        value.name = new_value;
        catalog::put_domain(tx, &value)?;
    }
    for mut function in catalog::list_functions(tx.as_read())?
        .into_iter()
        .filter(|function| function.name.starts_with(&prefix))
        .collect::<Vec<_>>()
    {
        let Some(new_function) = rename_prefixed(&function.name, &old, new_name) else {
            continue;
        };
        catalog::drop_function(tx, &function.name)?;
        function.name = new_function;
        function.body = rewrite_schema_qualifiers(&function.body, &old, new_name)?;
        catalog::put_function(tx, &function)?;
    }
    // 其他 schema 里的函数体也可能引用旧 schema。
    for mut function in catalog::list_functions(tx.as_read())? {
        let rewritten = rewrite_schema_qualifiers(&function.body, &old, new_name)?;
        if rewritten != function.body {
            function.body = rewritten;
            catalog::put_function(tx, &function)?;
        }
    }

    // 所有视图（包括其他 schema 中的）都可能引用旧 schema。
    let all_views = catalog::list_views(tx.as_read())?;
    for view in all_views {
        let rewritten = rewrite_schema_qualifiers(&view.sql, &old, new_name)?;
        if rewritten != view.sql {
            catalog::replace_view(
                tx,
                &catalog::View {
                    name: view.name,
                    sql: rewritten,
                    columns: view.columns,
                },
            )?;
        }
    }

    // 所有表的默认值、CHECK、序列引用、命名类型引用都可能跨 schema 引用旧名。
    let all_tables: Vec<String> = catalog::list_tables(tx.as_read())?
        .into_iter()
        .map(|table| table.name)
        .collect();
    for table_name in all_tables {
        let mut table = load_table(tx.as_read(), &table_name)?;
        let mut changed = false;
        for column in &mut table.columns {
            if let Some(sequence) = &mut column.sequence {
                if let Some(name) = rename_prefixed(&sequence.name, &old, new_name) {
                    sequence.name = name;
                    changed = true;
                }
            }
            if let Some(type_ref) = &mut column.type_ref {
                let (kind, name) = type_ref.split_at(2.min(type_ref.len()));
                if let Some(name) = rename_prefixed(name, &old, new_name) {
                    *type_ref = format!("{kind}{name}");
                    changed = true;
                }
            }
            if let Some(default) = &mut column.default {
                let mut rewritten = rewrite_schema_qualifiers(default, &old, new_name)?;
                rewritten = rewritten.replace(&format!("{old}."), &format!("{new_name}."));
                if rewritten != *default {
                    *default = rewritten;
                    changed = true;
                }
            }
            if let Some(generated) = &mut column.generated {
                let rewritten = rewrite_schema_qualifiers(generated, &old, new_name)?;
                if rewritten != *generated {
                    *generated = rewritten;
                    changed = true;
                }
            }
        }
        for check in &mut table.checks {
            let rewritten = rewrite_schema_qualifiers(&check.expression, &old, new_name)?;
            if rewritten != check.expression {
                check.expression = rewritten;
                changed = true;
            }
        }
        if changed {
            catalog::put_table(tx, &table)?;
        }
    }

    // 注释键：table:old.t、column:old.t.c 等。
    for (object, text) in catalog::list_comments(tx.as_read())? {
        let Some((kind, rest)) = object.split_once(':') else {
            continue;
        };
        let Some(rest) = rename_prefixed(rest, &old, new_name) else {
            continue;
        };
        let updated = format!("{kind}:{rest}");
        catalog::delete_comment(tx, &object)?;
        catalog::put_comment(tx, &updated, &text)?;
    }

    catalog::drop_schema(tx, &old)?;
    Ok(QueryResult::empty())
}

pub(crate) fn drop_schema(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: &str,
    if_exists: bool,
    cascade: bool,
) -> Result<QueryResult> {
    let Some(schema) = catalog::get_schema(tx.as_read(), name)? else {
        if if_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "3F000",
            format!("schema \"{name}\" does not exist"),
        ));
    };
    if matches!(name, "main" | "public") {
        return Err(Error::sql("2BP01", "cannot drop a system schema"));
    }
    if !ctx.is_superuser(tx.as_read())? && schema.owner != ctx.user() {
        return Err(Error::sql("42501", "must be owner of schema"));
    }
    let prefix = format!("{name}.");
    let mut tables: Vec<String> = catalog::list_tables(tx.as_read())?
        .into_iter()
        .map(|table| table.name)
        .filter(|table| table.starts_with(&prefix))
        .collect();
    let views: Vec<String> = catalog::list_views(tx.as_read())?
        .into_iter()
        .map(|view| view.name)
        .filter(|view| view.starts_with(&prefix))
        .collect();
    let sequences: Vec<String> = catalog::list_sequences(tx.as_read())?
        .into_iter()
        .map(|sequence| sequence.name)
        .filter(|sequence| sequence.starts_with(&prefix))
        .collect();
    let materialized: Vec<String> = catalog::list_materialized_views(tx.as_read())?
        .into_iter()
        .map(|view| view.name)
        .filter(|view| view.starts_with(&prefix))
        .collect();
    let enums: Vec<String> = catalog::list_enums(tx.as_read())?
        .into_iter()
        .map(|value| value.name)
        .filter(|value| value.starts_with(&prefix))
        .collect();
    let domains: Vec<String> = catalog::list_domains(tx.as_read())?
        .into_iter()
        .map(|value| value.name)
        .filter(|value| value.starts_with(&prefix))
        .collect();
    let functions: Vec<String> = catalog::list_functions(tx.as_read())?
        .into_iter()
        .map(|function| function.name)
        .filter(|function| function.starts_with(&prefix))
        .collect();
    let has_dependents = !(tables.is_empty()
        && views.is_empty()
        && sequences.is_empty()
        && materialized.is_empty()
        && enums.is_empty()
        && domains.is_empty()
        && functions.is_empty());
    if !cascade && has_dependents {
        return Err(Error::sql(
            "2BP01",
            format!("cannot drop schema \"{name}\" because other objects depend on it"),
        ));
    }
    tables.sort();
    for table in tables {
        drop_table(tx, ctx, &table, true, true)?;
    }
    for view in views {
        drop_view(tx, &view, true)?;
    }
    for view in materialized {
        drop_materialized_view(tx, ctx, &view, true)?;
    }
    for sequence in sequences {
        drop_sequence(tx, &sequence, true)?;
    }
    for value in enums {
        drop_named_type(tx, ctx, &value, true)?;
    }
    for value in domains {
        drop_domain_type(tx, ctx, &value, true)?;
    }
    for function in functions {
        drop_function(tx, &function, true)?;
    }
    catalog::drop_schema(tx, name)?;
    Ok(QueryResult::empty())
}

#[allow(clippy::too_many_arguments)]
fn create_role(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: String,
    superuser: bool,
    login: bool,
    createrole: bool,
    createdb: bool,
    password: Option<Option<String>>,
) -> Result<QueryResult> {
    if !ctx.can_create_role(tx.as_read())? {
        return Err(Error::sql("42501", "permission denied to create role"));
    }
    let password = password.and_then(|value| value.map(resolve_role_password));
    catalog::create_role(
        tx,
        &catalog::Role {
            name,
            superuser,
            login,
            createrole,
            createdb,
            password,
        },
    )?;
    Ok(QueryResult::empty())
}

/// `PASSWORD 'x'` → SCRAM 校验子；已带 `SCRAM-SHA-256$...` 前缀时直接解析（便于恢复）。
fn resolve_role_password(plain: String) -> catalog::ScramVerifier {
    crate::auth::parse_verifier(&plain).unwrap_or_else(|| crate::auth::scram_verifier(&plain))
}

#[allow(clippy::too_many_arguments)]
fn alter_role(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: &str,
    superuser: Option<bool>,
    login: Option<bool>,
    createrole: Option<bool>,
    createdb: Option<bool>,
    password: Option<Option<String>>,
) -> Result<QueryResult> {
    if !ctx.can_create_role(tx.as_read())? {
        return Err(Error::sql("42501", "permission denied to alter role"));
    }
    let Some(mut role) = catalog::get_role(tx.as_read(), name)? else {
        return Err(Error::sql(
            "42704",
            format!("role \"{name}\" does not exist"),
        ));
    };
    if let Some(superuser) = superuser {
        role.superuser = superuser;
    }
    if let Some(login) = login {
        role.login = login;
    }
    if let Some(createrole) = createrole {
        role.createrole = createrole;
    }
    if let Some(createdb) = createdb {
        role.createdb = createdb;
    }
    if let Some(password) = password {
        role.password = password.map(resolve_role_password);
    }
    catalog::put_role(tx, &role)?;
    Ok(QueryResult::empty())
}

fn drop_role(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: &str,
    if_exists: bool,
) -> Result<QueryResult> {
    if !ctx.can_create_role(tx.as_read())? {
        return Err(Error::sql("42501", "permission denied to drop role"));
    }
    if name == catalog::BOOTSTRAP_USER {
        return Err(Error::sql(
            "42501",
            format!("role \"{name}\" is the bootstrap superuser and cannot be dropped"),
        ));
    }
    for table in catalog::list_tables(tx.as_read())? {
        if table.owner == name {
            return Err(Error::sql(
                "2BP01",
                format!(
                    "role \"{name}\" cannot be dropped because it owns table \"{}\"",
                    table.name
                ),
            ));
        }
    }
    let grants = catalog::list_grants(tx.as_read(), None)?;
    for grant in grants {
        if grant.grantee == name {
            catalog::delete_grant(tx, &grant.table, &grant.grantee)?;
        }
    }
    if !catalog::drop_role(tx, name)? && !if_exists {
        return Err(Error::sql(
            "42704",
            format!("role \"{name}\" does not exist"),
        ));
    }
    Ok(QueryResult::empty())
}

fn grant(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    privileges: &[String],
    tables: &[String],
    grantees: &[String],
) -> Result<QueryResult> {
    let names: Vec<String> = privileges
        .iter()
        .filter(|name| !name.eq_ignore_ascii_case("maintain"))
        .cloned()
        .collect();
    let privileges = expand_privileges(&names)?;
    for table_name in tables {
        let table = load_table(tx.as_read(), table_name)?;
        require_owner(tx.as_read(), ctx, &table)?;
        for grantee in grantees {
            if grantee != "public" && catalog::get_role(tx.as_read(), grantee)?.is_none() {
                return Err(Error::sql(
                    "42704",
                    format!("role \"{grantee}\" does not exist"),
                ));
            }
            let mut current =
                catalog::get_grant(tx.as_read(), &table.name, grantee)?.unwrap_or(Grant {
                    table: table.name.clone(),
                    grantee: grantee.clone(),
                    privileges: Vec::new(),
                    grant_option: false,
                });
            for privilege in &privileges {
                if !current.privileges.contains(privilege) {
                    current.privileges.push(*privilege);
                }
            }
            current.privileges.sort();
            catalog::put_grant(tx, &current)?;
        }
    }
    Ok(QueryResult::empty())
}

fn revoke(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    privileges: &[String],
    tables: &[String],
    grantees: &[String],
) -> Result<QueryResult> {
    let names: Vec<String> = privileges
        .iter()
        .filter(|name| !name.eq_ignore_ascii_case("maintain"))
        .cloned()
        .collect();
    let privileges = expand_privileges(&names)?;
    for table_name in tables {
        let table = load_table(tx.as_read(), table_name)?;
        require_owner(tx.as_read(), ctx, &table)?;
        for grantee in grantees {
            let Some(mut current) = catalog::get_grant(tx.as_read(), &table.name, grantee)? else {
                continue;
            };
            current
                .privileges
                .retain(|privilege| !privileges.contains(privilege));
            if current.privileges.is_empty() {
                catalog::delete_grant(tx, &table.name, grantee)?;
            } else {
                catalog::put_grant(tx, &current)?;
            }
        }
    }
    Ok(QueryResult::empty())
}

fn set_owner(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    mut table: Table,
    role: String,
) -> Result<QueryResult> {
    require_owner(tx.as_read(), ctx, &table)?;
    let role = if role.is_empty() {
        ctx.user().to_string()
    } else {
        role
    };
    if catalog::get_role(tx.as_read(), &role)?.is_none() {
        return Err(Error::sql(
            "42704",
            format!("role \"{role}\" does not exist"),
        ));
    }
    table.owner = role;
    catalog::put_table(tx, &table)?;
    Ok(QueryResult::empty())
}

// ---------------------------------------------------------------------------
// 行级安全
// ---------------------------------------------------------------------------

/// 组合后的策略集合：`permissive` 为 OR，`restrictive` 为 AND，两组之间取 AND。
struct RowPolicy {
    permissive: Vec<Option<Expr>>,
    restrictive: Vec<Option<Expr>>,
}

fn policy_applies(policy: &catalog::Policy, user: &str, command: PolicyCommand) -> bool {
    if !matches!(policy.command, PolicyCommand::All) && policy.command != command {
        return false;
    }
    if policy.roles.is_empty() {
        return true;
    }
    policy
        .roles
        .iter()
        .any(|role| role == user || role == "public")
}

/// 计算某个命令下生效的策略；`None` 表示不做行级检查。
fn row_policy(
    tx: &dyn ReadTransaction,
    ctx: &ExecContext,
    table: &Table,
    command: PolicyCommand,
    use_check: bool,
) -> Result<Option<RowPolicy>> {
    if !table.row_security || ctx.is_superuser(tx)? {
        return Ok(None);
    }
    if table.owner == ctx.user() && !table.force_row_security {
        return Ok(None);
    }
    let mut policy = RowPolicy {
        permissive: Vec::new(),
        restrictive: Vec::new(),
    };
    for item in &table.policies {
        if !policy_applies(item, ctx.user(), command) {
            continue;
        }
        let expression = if use_check {
            item.check.as_ref().or(item.using.as_ref())
        } else {
            item.using.as_ref()
        };
        let parsed = expression
            .map(|text| crate::parser::parse_expression(text))
            .transpose()?;
        if item.permissive {
            policy.permissive.push(parsed);
        } else {
            policy.restrictive.push(parsed);
        }
    }
    Ok(Some(policy))
}

fn policy_expression_allows(
    expression: &Option<Expr>,
    columns: &[ColumnMeta],
    row: &[Value],
    ctx: &mut ExecContext,
    params: &[Value],
) -> Result<bool> {
    let Some(expression) = expression else {
        return Ok(true);
    };
    let env = Env {
        columns,
        row,
        outer: None,
    };
    Ok(eval(expression, &env, ctx, params)?.truth() == Some(true))
}

fn policy_allows(
    policy: &RowPolicy,
    columns: &[ColumnMeta],
    row: &[Value],
    ctx: &mut ExecContext,
    params: &[Value],
) -> Result<bool> {
    if policy.permissive.is_empty() {
        return Ok(false);
    }
    let mut allowed = false;
    for expression in &policy.permissive {
        if policy_expression_allows(expression, columns, row, ctx, params)? {
            allowed = true;
            break;
        }
    }
    if !allowed {
        return Ok(false);
    }
    for expression in &policy.restrictive {
        if !policy_expression_allows(expression, columns, row, ctx, params)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn policy_violation(table: &str, command: &str) -> Error {
    Error::sql(
        "42501",
        format!("new row violates row-level security policy for table \"{table}\" ({command})"),
    )
}

#[allow(clippy::too_many_arguments)]
fn create_policy(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: String,
    table_name: &str,
    command: PolicyCommand,
    permissive: bool,
    roles: Vec<String>,
    using: Option<String>,
    check: Option<String>,
) -> Result<QueryResult> {
    let mut table = load_table(tx.as_read(), table_name)?;
    require_owner(tx.as_read(), ctx, &table)?;
    if table.policies.iter().any(|policy| policy.name == name) {
        return Err(Error::sql(
            "42710",
            format!("policy \"{name}\" for table \"{table_name}\" already exists"),
        ));
    }
    for role in &roles {
        if role != "public" && catalog::get_role(tx.as_read(), role)?.is_none() {
            return Err(Error::sql(
                "42704",
                format!("role \"{role}\" does not exist"),
            ));
        }
    }
    for expression in [&using, &check].into_iter().flatten() {
        crate::parser::parse_expression(expression)?;
    }
    table.policies.push(catalog::Policy {
        name,
        command,
        permissive,
        roles,
        using,
        check,
    });
    catalog::put_table(tx, &table)?;
    Ok(QueryResult::empty())
}

fn drop_policy(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: &str,
    table_name: &str,
    if_exists: bool,
) -> Result<QueryResult> {
    let mut table = load_table(tx.as_read(), table_name)?;
    require_owner(tx.as_read(), ctx, &table)?;
    let position = table.policies.iter().position(|policy| policy.name == name);
    let Some(position) = position else {
        if if_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42704",
            format!("policy \"{name}\" for table \"{table_name}\" does not exist"),
        ));
    };
    table.policies.remove(position);
    catalog::put_table(tx, &table)?;
    Ok(QueryResult::empty())
}

// ---------------------------------------------------------------------------
// ENUM / DOMAIN
// ---------------------------------------------------------------------------

/// `ALTER TYPE ... ADD VALUE [IF NOT EXISTS] 'label' [BEFORE|AFTER 'anchor']`。
fn alter_type_add_value(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: &str,
    label: String,
    if_not_exists: bool,
    position: Option<(bool, String)>,
) -> Result<QueryResult> {
    let name = resolve_relation_write(tx.as_read(), name)?;
    if !ctx.is_superuser(tx.as_read())? {
        return Err(Error::sql("42501", "permission denied to alter type"));
    }
    let Some(mut value) = catalog::get_enum(tx.as_read(), &name)? else {
        return Err(Error::sql(
            "42704",
            format!("type \"{name}\" does not exist"),
        ));
    };
    if value.labels.iter().any(|existing| existing == &label) {
        if if_not_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42710",
            format!("enum label \"{label}\" already exists"),
        ));
    }
    let index = match position {
        None => value.labels.len(),
        Some((before, anchor)) => {
            let Some(found) = value.labels.iter().position(|item| item == &anchor) else {
                return Err(Error::sql(
                    "42704",
                    format!("enum label \"{anchor}\" does not exist"),
                ));
            };
            if before {
                found
            } else {
                found + 1
            }
        }
    };
    value.labels.insert(index, label);
    catalog::put_enum(tx, &value)?;
    invalidate_enum_orders();
    Ok(QueryResult::empty())
}

/// `ALTER TYPE ... RENAME VALUE 'old' TO 'new'`。
fn alter_type_rename_value(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: &str,
    old: &str,
    new: &str,
) -> Result<QueryResult> {
    let name = resolve_relation_write(tx.as_read(), name)?;
    if !ctx.is_superuser(tx.as_read())? {
        return Err(Error::sql("42501", "permission denied to alter type"));
    }
    let Some(mut value) = catalog::get_enum(tx.as_read(), &name)? else {
        return Err(Error::sql(
            "42704",
            format!("type \"{name}\" does not exist"),
        ));
    };
    let Some(index) = value.labels.iter().position(|item| item == old) else {
        return Err(Error::sql(
            "42704",
            format!("enum label \"{old}\" does not exist"),
        ));
    };
    if value.labels.iter().any(|item| item == new) {
        return Err(Error::sql(
            "42710",
            format!("enum label \"{new}\" already exists"),
        ));
    }
    value.labels[index] = new.to_string();
    catalog::put_enum(tx, &value)?;
    invalidate_enum_orders();
    Ok(QueryResult::empty())
}

fn create_enum_type(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: String,
    labels: Vec<String>,
) -> Result<QueryResult> {
    let name = resolve_relation_write(tx.as_read(), &name)?;
    require_schema_create(tx.as_read(), ctx, &relation_schema(&name))?;
    if labels.is_empty() {
        return Err(Error::sql(
            "42601",
            "enum type must have at least one label",
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for label in &labels {
        if !seen.insert(label.clone()) {
            return Err(Error::sql(
                "42710",
                format!("enum label \"{label}\" is duplicated"),
            ));
        }
    }
    if catalog::get_enum(tx.as_read(), &name)?.is_some()
        || catalog::get_domain(tx.as_read(), &name)?.is_some()
    {
        return Err(Error::sql(
            "42710",
            format!("type \"{name}\" already exists"),
        ));
    }
    catalog::create_enum(tx, &catalog::EnumType { name, labels })?;
    Ok(QueryResult::empty())
}

/// 使用某个域的列（表名 → 列下标）。
fn domain_usages(tx: &dyn ReadTransaction, domain: &str) -> Result<Vec<(Table, Vec<usize>)>> {
    let reference = format!("d:{domain}");
    let mut usages = Vec::new();
    for table in catalog::list_tables(tx)? {
        let indices: Vec<usize> = table
            .columns
            .iter()
            .enumerate()
            .filter(|(_, column)| column.type_ref.as_deref() == Some(reference.as_str()))
            .map(|(index, _)| index)
            .collect();
        if !indices.is_empty() {
            usages.push((table, indices));
        }
    }
    Ok(usages)
}

/// `ALTER DOMAIN <name> ...`。
fn alter_domain(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    name: &str,
    action: crate::ast::AlterDomainAction,
) -> Result<QueryResult> {
    use crate::ast::AlterDomainAction;
    let name = resolve_relation_write(tx.as_read(), name)?;
    if !ctx.is_superuser(tx.as_read())? {
        return Err(Error::sql("42501", "permission denied to alter domain"));
    }
    let Some(mut domain) = catalog::get_domain(tx.as_read(), &name)? else {
        return Err(Error::sql(
            "42704",
            format!("type \"{name}\" does not exist"),
        ));
    };
    match action {
        AlterDomainAction::SetNotNull => {
            for (table, indices) in domain_usages(tx.as_read(), &name)? {
                for (_, row) in scan_rows(tx.as_read(), &table)? {
                    if indices.iter().any(|index| row[*index].is_null()) {
                        return Err(Error::sql(
                            "23502",
                            format!(
                                "column of table \"{}\" contains null values (domain {name} NOT NULL)",
                                table.name
                            ),
                        ));
                    }
                }
            }
            domain.not_null = true;
            catalog::put_domain(tx, &domain)?;
        }
        AlterDomainAction::DropNotNull => {
            domain.not_null = false;
            catalog::put_domain(tx, &domain)?;
        }
        AlterDomainAction::SetDefault(text) => {
            domain.default = Some(text);
            catalog::put_domain(tx, &domain)?;
        }
        AlterDomainAction::DropDefault => {
            domain.default = None;
            catalog::put_domain(tx, &domain)?;
        }
        AlterDomainAction::AddConstraint {
            name: constraint,
            expression,
            not_valid,
        } => {
            let base = name.rsplit('.').next().unwrap_or(&name).to_string();
            let check = match constraint {
                Some(constraint) => format!("{} {} CHECK ({expression})", base, constraint),
                None => expression.clone(),
            };
            let _ = check;
            if !not_valid {
                validate_domain_rows(tx, ctx, &name, &expression)?;
            }
            domain.checks.push(expression);
            catalog::put_domain(tx, &domain)?;
        }
        AlterDomainAction::DropConstraint {
            name: constraint,
            if_exists,
        } => {
            let base = name.rsplit('.').next().unwrap_or(&name).to_string();
            let position = (0..domain.checks.len()).find(|index| {
                format!("{base}_check{index}") == constraint
                    || format!("{}_check{index}", base.replace('.', "_")) == constraint
            });
            match position {
                Some(position) => {
                    domain.checks.remove(position);
                    catalog::put_domain(tx, &domain)?;
                }
                None => {
                    if if_exists {
                        return Ok(QueryResult::empty());
                    }
                    return Err(Error::sql(
                        "42704",
                        format!("constraint \"{constraint}\" for domain {name} does not exist"),
                    ));
                }
            }
        }
        AlterDomainAction::ValidateConstraint(constraint) => {
            let base = name.rsplit('.').next().unwrap_or(&name).to_string();
            let position = (0..domain.checks.len()).find(|index| {
                format!("{base}_check{index}") == constraint
                    || format!("{}_check{index}", base.replace('.', "_")) == constraint
            });
            let Some(position) = position else {
                return Err(Error::sql(
                    "42704",
                    format!("constraint \"{constraint}\" for domain {name} does not exist"),
                ));
            };
            let expression = domain.checks[position].clone();
            validate_domain_rows(tx, ctx, &name, &expression)?;
        }
        AlterDomainAction::RenameTo(new) => {
            let new_name = resolve_relation_write(tx.as_read(), &new)?;
            if catalog::get_enum(tx.as_read(), &new_name)?.is_some()
                || catalog::get_domain(tx.as_read(), &new_name)?.is_some()
            {
                return Err(Error::sql(
                    "42710",
                    format!("type \"{new_name}\" already exists"),
                ));
            }
            // 引用列的类型引用与声明名一起改名。
            for (mut table, indices) in domain_usages(tx.as_read(), &name)? {
                for index in indices {
                    table.columns[index].type_ref = Some(format!("d:{new_name}"));
                    table.columns[index].declared_type = new_name.clone();
                }
                catalog::put_table(tx, &table)?;
            }
            catalog::delete_domain(tx, &name)?;
            domain.name = new_name;
            catalog::put_domain(tx, &domain)?;
        }
        AlterDomainAction::OwnerTo(_) => {
            return Err(Error::sql(
                "0A000",
                "ALTER DOMAIN ... OWNER TO is not supported",
            ));
        }
    }
    Ok(QueryResult::empty())
}

/// 校验所有引用该域的行满足域 CHECK。
fn validate_domain_rows(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    domain: &str,
    expression: &str,
) -> Result<()> {
    for (table, indices) in domain_usages(tx.as_read(), domain)? {
        let columns = table_column_meta(&table, Some(table.name.clone()));
        for index in indices {
            let column_name = table.columns[index].name.clone();
            let rewritten = crate::parser::parse_expression(&rewrite_identifiers(
                expression,
                "value",
                &column_name,
            )?)?;
            for (key, row) in scan_rows(tx.as_read(), &table)? {
                let env = Env {
                    columns: &columns,
                    row: &row,
                    outer: None,
                };
                if eval(&rewritten, &env, ctx, &[])?.truth() != Some(true) {
                    return Err(Error::sql(
                        "23514",
                        format!(
                            "value for domain {domain} violates check constraint \"{domain}_check\""
                        ),
                    )
                    .with_detail(format!(
                        "Failing row: table \"{}\" row {}",
                        table.name,
                        String::from_utf8_lossy(&key)
                    )));
                }
            }
        }
    }
    Ok(())
}

fn create_domain_type(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: String,
    base: ColumnType,
    not_null: bool,
    default: Option<String>,
    checks: Vec<String>,
) -> Result<QueryResult> {
    let name = resolve_relation_write(tx.as_read(), &name)?;
    require_schema_create(tx.as_read(), ctx, &relation_schema(&name))?;
    for check in &checks {
        crate::parser::parse_expression(check)?;
    }
    if let Some(expression) = &default {
        crate::parser::parse_expression(expression)?;
    }
    if catalog::get_enum(tx.as_read(), &name)?.is_some()
        || catalog::get_domain(tx.as_read(), &name)?.is_some()
    {
        return Err(Error::sql(
            "42710",
            format!("type \"{name}\" already exists"),
        ));
    }
    catalog::create_domain(
        tx,
        &catalog::DomainType {
            name,
            base,
            not_null,
            default,
            checks,
        },
    )?;
    Ok(QueryResult::empty())
}

/// 命名类型是否仍被列引用（DROP 前检查）。
fn named_type_in_use(tx: &dyn ReadTransaction, reference: &str) -> Result<Option<String>> {
    for table in catalog::list_tables(tx)? {
        for column in &table.columns {
            if column.type_ref.as_deref() == Some(reference) {
                return Ok(Some(format!("{}.{}", table.name, column.name)));
            }
        }
    }
    Ok(None)
}

fn drop_named_type(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: &str,
    if_exists: bool,
) -> Result<QueryResult> {
    let name = resolve_type_read(tx.as_read(), name)?;
    let name = name.as_str();
    if !ctx.is_superuser(tx.as_read())? {
        return Err(Error::sql("42501", "permission denied to drop type"));
    }
    let reference = format!("e:{name}");
    if let Some(usage) = named_type_in_use(tx.as_read(), &reference)? {
        return Err(Error::sql(
            "2BP01",
            format!("cannot drop type \"{name}\" because column {usage} depends on it"),
        ));
    }
    if !catalog::drop_enum(tx, name)? && !if_exists {
        return Err(Error::sql(
            "42704",
            format!("type \"{name}\" does not exist"),
        ));
    }
    Ok(QueryResult::empty())
}

fn drop_domain_type(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: &str,
    if_exists: bool,
) -> Result<QueryResult> {
    let name = resolve_type_read(tx.as_read(), name)?;
    let name = name.as_str();
    if !ctx.is_superuser(tx.as_read())? {
        return Err(Error::sql("42501", "permission denied to drop domain"));
    }
    let reference = format!("d:{name}");
    if let Some(usage) = named_type_in_use(tx.as_read(), &reference)? {
        return Err(Error::sql(
            "2BP01",
            format!("cannot drop domain \"{name}\" because column {usage} depends on it"),
        ));
    }
    if !catalog::drop_domain(tx, name)? && !if_exists {
        return Err(Error::sql(
            "42704",
            format!("domain \"{name}\" does not exist"),
        ));
    }
    Ok(QueryResult::empty())
}

/// 校验 ENUM 列取值是否属于标签集合。
fn validate_enum_values(tx: &dyn ReadTransaction, table: &Table, values: &[Value]) -> Result<()> {
    for (index, column) in table.columns.iter().enumerate() {
        let Some(reference) = column.type_ref.as_deref() else {
            continue;
        };
        let Some(name) = reference.strip_prefix("e:") else {
            continue;
        };
        if values[index].is_null() {
            continue;
        }
        let Some(value) = catalog::get_enum(tx, name)? else {
            continue;
        };
        let text = values[index].format();
        if !value.labels.iter().any(|label| label == &text) {
            return Err(Error::sql(
                "22P02",
                format!("invalid input value for enum {}: \"{}\"", value.name, text),
            ));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 物化视图
// ---------------------------------------------------------------------------

fn materialized_rows(
    ctx: &mut ExecContext,
    sql: &str,
    params: &[Value],
) -> Result<(Vec<ColumnInfo>, Vec<Vec<Value>>)> {
    let statement = crate::parser::parse(sql)?;
    let Statement::Select(query) = statement else {
        return Err(Error::sql(
            "42601",
            "materialized view must be defined by SELECT",
        ));
    };
    let read = ctx.engine.begin_read()?;
    let relation = execute_query_inner(&*read, ctx, &query, params, None)?;
    let columns = relation
        .columns
        .iter()
        .map(|column| ColumnInfo {
            name: column.name.clone(),
            ty: column.ty,
            declared: DeclaredColumn::default(),
        })
        .collect();
    Ok((columns, relation.rows))
}

#[allow(clippy::too_many_arguments)]
fn create_materialized_view(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    name: String,
    columns: Vec<String>,
    sql: String,
    if_not_exists: bool,
) -> Result<QueryResult> {
    let name = resolve_relation_write(tx.as_read(), &name)?;
    if catalog::get_table(tx.as_read(), &name)?.is_some()
        || catalog::get_view(tx.as_read(), &name)?.is_some()
        || catalog::get_materialized_view(tx.as_read(), &name)?.is_some()
    {
        if if_not_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42P07",
            format!("relation \"{name}\" already exists"),
        ));
    }
    let (mut result_columns, rows) = materialized_rows(ctx, &sql, &[])?;
    if !columns.is_empty() {
        if columns.len() != result_columns.len() {
            return Err(Error::sql(
                "42P17",
                "materialized view column count does not match definition",
            ));
        }
        for (column, alias) in result_columns.iter_mut().zip(columns) {
            column.name = alias;
        }
    }
    let view = catalog::MaterializedView {
        name: name.clone(),
        sql,
        columns: result_columns
            .iter()
            .map(|column| catalog::Column::plain(&column.name, column.ty, false, None))
            .collect(),
    };
    catalog::create_materialized_view(tx, &view)?;
    write_materialized_rows(tx, &name, &rows)?;
    Ok(QueryResult::empty())
}

fn write_materialized_rows(
    tx: &mut dyn WriteTransaction,
    name: &str,
    rows: &[Vec<Value>],
) -> Result<()> {
    for (index, row) in rows.iter().enumerate() {
        let mut key = catalog::materialized_row_prefix(name);
        key.extend_from_slice(&(index as u64).to_be_bytes());
        tx.set(&key, &encode_stored_row(row))?;
    }
    Ok(())
}

fn refresh_materialized_view(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    name: &str,
) -> Result<QueryResult> {
    let Some(name) = resolve_relation_read(tx.as_read(), name)? else {
        return Err(Error::sql(
            "42P01",
            format!("materialized view \"{name}\" does not exist"),
        ));
    };
    let view = catalog::get_materialized_view(tx.as_read(), &name)?.ok_or_else(|| {
        Error::sql(
            "42P01",
            format!("materialized view \"{name}\" does not exist"),
        )
    })?;
    let (columns, rows) = materialized_rows(ctx, &view.sql, &[])?;
    let keys: Vec<Vec<u8>> = tx
        .scan_prefix(&catalog::materialized_row_prefix(&name))?
        .map(|item| item.map(|(key, _)| key))
        .collect::<std::result::Result<_, _>>()?;
    for key in keys {
        tx.delete(&key)?;
    }
    write_materialized_rows(tx, &name, &rows)?;
    let updated = catalog::MaterializedView {
        name: view.name,
        sql: view.sql,
        columns: columns
            .iter()
            .map(|column| catalog::Column::plain(&column.name, column.ty, false, None))
            .collect(),
    };
    catalog::put_materialized_view(tx, &updated)?;
    Ok(QueryResult::empty())
}

fn drop_materialized_view(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: &str,
    if_exists: bool,
) -> Result<QueryResult> {
    let Some(name) = resolve_relation_read(tx.as_read(), name)? else {
        if if_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42P01",
            format!("materialized view \"{name}\" does not exist"),
        ));
    };
    let Some(view) = catalog::get_materialized_view(tx.as_read(), &name)? else {
        if if_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42P01",
            format!("materialized view \"{name}\" does not exist"),
        ));
    };
    let _ = view;
    if !ctx.is_superuser(tx.as_read())? {
        return Err(Error::sql(
            "42501",
            "permission denied to drop materialized view",
        ));
    }
    catalog::drop_materialized_view(tx, &name)?;
    Ok(QueryResult::empty())
}

// ---------------------------------------------------------------------------
// 用户定义函数与 PL/pgSQL 子集
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn create_function(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: String,
    args: Vec<(String, ColumnType)>,
    returns: Option<ColumnType>,
    returns_trigger: bool,
    language: String,
    body: String,
    or_replace: bool,
) -> Result<QueryResult> {
    let name = resolve_relation_write(tx.as_read(), &name)?;
    if !ctx.is_superuser(tx.as_read())? {
        return Err(Error::sql("42501", "permission denied to create function"));
    }
    if returns.is_none() && !returns_trigger {
        return Err(Error::sql("42601", "function must declare a return type"));
    }
    let function = catalog::Function {
        name: name.clone(),
        args,
        returns,
        returns_trigger,
        language: language.clone(),
        body: body.clone(),
    };
    // 建函数时就把语法错误拒掉，而不是等到调用时。
    if language == "sql" {
        let statement = crate::parser::parse(&body)?;
        if !matches!(statement, Statement::Select(_)) {
            return Err(Error::sql(
                "0A000",
                "SQL function body must be a SELECT statement",
            ));
        }
    } else {
        let mut parser = PlParser::new(&body);
        parser.parse_body()?;
    }
    if catalog::get_function(tx.as_read(), &name)?.is_some() {
        if !or_replace {
            return Err(Error::sql(
                "42723",
                format!("function \"{name}\" already exists"),
            ));
        }
        catalog::put_function(tx, &function)?;
        return Ok(QueryResult::empty());
    }
    catalog::create_function(tx, &function)?;
    Ok(QueryResult::empty())
}

fn drop_function(
    tx: &mut dyn WriteTransaction,
    name: &str,
    if_exists: bool,
) -> Result<QueryResult> {
    let name = resolve_function_read(tx.as_read(), name)?;
    let name = name.as_str();
    if !catalog::drop_function(tx, name)? && !if_exists {
        return Err(Error::sql(
            "42883",
            format!("function \"{name}\" does not exist"),
        ));
    }
    Ok(QueryResult::empty())
}

/// 函数体里可以返回的东西；触发器用 `New`/`Old` 表示整行。
#[derive(Debug, Clone)]
enum PlValue {
    Value(Value),
    New,
    Old,
}

/// PL/pgSQL 子集的语句树：`RETURN`、`IF/ELSIF/ELSE`、`NULL`。
enum PlStmt {
    Return(String),
    Sql(String),
    If {
        branches: Vec<(String, Vec<PlStmt>)>,
        otherwise: Vec<PlStmt>,
    },
    Null,
}

/// `IF` 的分支结构：`(条件, 语句块)` 列表 + `ELSE` 块。
type PlIf = (Vec<(String, Vec<PlStmt>)>, Vec<PlStmt>);

struct PlParser {
    chars: Vec<char>,
    pos: usize,
}

impl PlParser {
    fn new(body: &str) -> Self {
        Self {
            chars: body.chars().collect(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        loop {
            while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
                self.pos += 1;
            }
            if self.pos + 1 < self.chars.len()
                && self.chars[self.pos] == '-'
                && self.chars[self.pos + 1] == '-'
            {
                while self.pos < self.chars.len() && self.chars[self.pos] != '\n' {
                    self.pos += 1;
                }
                continue;
            }
            break;
        }
    }

    fn peek_word(&mut self) -> Option<String> {
        self.skip_ws();
        let start = self.pos;
        let mut end = start;
        while end < self.chars.len()
            && (self.chars[end].is_alphanumeric() || self.chars[end] == '_')
        {
            end += 1;
        }
        if start == end {
            return None;
        }
        Some(
            self.chars[start..end]
                .iter()
                .collect::<String>()
                .to_ascii_lowercase(),
        )
    }

    fn eat_word(&mut self, word: &str) -> bool {
        let Some(found) = self.peek_word() else {
            return false;
        };
        if found != word {
            return false;
        }
        self.pos += found.chars().count();
        true
    }

    fn expect_word(&mut self, word: &str) -> Result<()> {
        if self.eat_word(word) {
            Ok(())
        } else {
            Err(Error::sql(
                "42601",
                format!("expected {}", word.to_uppercase()),
            ))
        }
    }

    /// 读到 stop 关键字（不消费），返回中间文本。
    fn take_until(&mut self, stops: &[&str]) -> Result<String> {
        let start = self.pos;
        let mut depth = 0i32;
        let mut quote: Option<char> = None;
        while self.pos < self.chars.len() {
            let current = self.chars[self.pos];
            if let Some(q) = quote {
                if current == q {
                    quote = None;
                }
                self.pos += 1;
                continue;
            }
            match current {
                '\'' | '"' => {
                    quote = Some(current);
                    self.pos += 1;
                    continue;
                }
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            if depth == 0 && (current.is_alphabetic() || current == '_') {
                let saved = self.pos;
                if let Some(word) = self.peek_word() {
                    if stops.contains(&word.as_str()) {
                        self.pos = saved;
                        return Ok(self.chars[start..saved]
                            .iter()
                            .collect::<String>()
                            .trim()
                            .to_string());
                    }
                }
                self.pos = saved;
            }
            self.pos += 1;
        }
        Ok(self.chars[start..]
            .iter()
            .collect::<String>()
            .trim()
            .to_string())
    }

    fn take_statement(&mut self) -> Result<String> {
        let start = self.pos;
        let mut depth = 0i32;
        let mut quote: Option<char> = None;
        while self.pos < self.chars.len() {
            let current = self.chars[self.pos];
            if let Some(q) = quote {
                if current == q {
                    quote = None;
                }
                self.pos += 1;
                continue;
            }
            match current {
                '\'' | '"' => {
                    quote = Some(current);
                    self.pos += 1;
                }
                '(' => {
                    depth += 1;
                    self.pos += 1;
                }
                ')' => {
                    depth -= 1;
                    self.pos += 1;
                }
                ';' if depth == 0 => {
                    let text: String = self.chars[start..self.pos].iter().collect();
                    self.pos += 1;
                    return Ok(text.trim().to_string());
                }
                _ => self.pos += 1,
            }
        }
        Err(Error::sql("42601", "unterminated PL/pgSQL statement"))
    }

    fn eat_semicolon(&mut self) -> Result<()> {
        self.skip_ws();
        if self.pos < self.chars.len() && self.chars[self.pos] == ';' {
            self.pos += 1;
            Ok(())
        } else {
            Err(Error::sql("42601", "expected `;` after statement"))
        }
    }

    /// 解析整个函数体（可带 `BEGIN ... END` 包裹）。
    fn parse_body(&mut self) -> Result<Vec<PlStmt>> {
        self.skip_ws();
        if self.eat_word("begin") {
            let body = self.parse_block()?;
            self.expect_word("end")?;
            let _ = self.eat_semicolon();
            self.skip_ws();
            if self.pos < self.chars.len() {
                return Err(Error::sql("42601", "unexpected text after END"));
            }
            return Ok(body);
        }
        if self.eat_word("declare") {
            return Err(Error::sql("0A000", "DECLARE sections are not supported"));
        }
        self.parse_block()
    }

    fn parse_block(&mut self) -> Result<Vec<PlStmt>> {
        let mut statements = Vec::new();
        loop {
            self.skip_ws();
            if self.pos >= self.chars.len() {
                return Ok(statements);
            }
            match self.peek_word().as_deref() {
                Some("end") | Some("else") | Some("elsif") => return Ok(statements),
                Some("if") => {
                    self.eat_word("if");
                    let condition = self.take_until(&["then"])?;
                    if condition.is_empty() {
                        return Err(Error::sql("42601", "IF requires a condition"));
                    }
                    self.expect_word("then")?;
                    let (branches, otherwise) = self.parse_if_tail(condition)?;
                    statements.push(PlStmt::If {
                        branches,
                        otherwise,
                    });
                }
                Some("return") => {
                    self.eat_word("return");
                    let text = self.take_statement()?;
                    if text.is_empty() {
                        return Err(Error::sql("42601", "RETURN requires an expression"));
                    }
                    statements.push(PlStmt::Return(text));
                }
                Some("null") => {
                    self.eat_word("null");
                    self.eat_semicolon()?;
                    statements.push(PlStmt::Null);
                }
                Some(word @ ("insert" | "update" | "delete" | "select")) => {
                    let _ = word;
                    let text = self.take_statement()?;
                    statements.push(PlStmt::Sql(text));
                }
                Some("begin") => {
                    self.eat_word("begin");
                    let body = self.parse_block()?;
                    self.expect_word("end")?;
                    let _ = self.eat_semicolon();
                    statements.extend(body);
                }
                Some(word) => {
                    return Err(Error::sql(
                        "0A000",
                        format!("unsupported PL/pgSQL statement: {word}"),
                    ))
                }
                None => return Err(Error::sql("42601", "unexpected character in function body")),
            }
        }
    }

    fn parse_if_tail(&mut self, first: String) -> Result<PlIf> {
        let mut branches = Vec::new();
        let mut condition = first;
        loop {
            let body = self.parse_block()?;
            branches.push((condition, body));
            if self.eat_word("elsif") {
                condition = self.take_until(&["then"])?;
                self.expect_word("then")?;
                continue;
            }
            if self.eat_word("else") {
                let otherwise = self.parse_block()?;
                self.expect_word("end")?;
                self.expect_word("if")?;
                let _ = self.eat_semicolon();
                return Ok((branches, otherwise));
            }
            self.expect_word("end")?;
            self.expect_word("if")?;
            let _ = self.eat_semicolon();
            return Ok((branches, Vec::new()));
        }
    }
}

/// 函数/触发器执行期的变量绑定。
struct PlRuntime<'a> {
    function: &'a catalog::Function,
    args: Vec<Value>,
    /// 触发器上下文：表列 + NEW/OLD 行。
    table_columns: Option<&'a [ColumnMeta]>,
    new_row: Option<Vec<Value>>,
    old_row: Option<Vec<Value>>,
}

impl PlRuntime<'_> {
    fn env_columns(&self) -> Vec<ColumnMeta> {
        let mut columns: Vec<ColumnMeta> = self
            .function
            .args
            .iter()
            .map(|(name, ty)| ColumnMeta {
                qualifier: None,
                name: name.clone(),
                ty: *ty,
                declared: DeclaredColumn::default(),
            })
            .collect();
        if let Some(table_columns) = self.table_columns {
            for (qualifier, present) in [
                ("new", self.new_row.is_some()),
                ("old", self.old_row.is_some()),
            ] {
                if !present {
                    continue;
                }
                for column in table_columns {
                    columns.push(ColumnMeta {
                        qualifier: Some(qualifier.to_string()),
                        name: column.name.clone(),
                        ty: column.ty,
                        declared: DeclaredColumn::default(),
                    });
                }
            }
        }
        columns
    }

    fn env_row(&self) -> Vec<Value> {
        let mut row = self.args.clone();
        if let Some(values) = &self.new_row {
            row.extend(values.clone());
        }
        if let Some(values) = &self.old_row {
            row.extend(values.clone());
        }
        row
    }

    fn evaluate(&self, text: &str, ctx: &mut ExecContext) -> Result<Value> {
        let expression = crate::parser::parse_expression(text)?;
        let columns = self.env_columns();
        let row = self.env_row();
        let env = Env {
            columns: &columns,
            row: &row,
            outer: None,
        };
        eval(&expression, &env, ctx, &self.args)
    }

    fn evaluate_bool(&self, text: &str, ctx: &mut ExecContext) -> Result<bool> {
        Ok(self.evaluate(text, ctx)?.truth() == Some(true))
    }

    /// 把 PL 体里的 `NEW.col` / `OLD.col` 替换成字面量，便于在嵌套 DML 中复用普通执行路径。
    fn substitute_trigger_rows(&self, text: &str) -> Result<String> {
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::with_capacity(text.len());
        let mut index = 0usize;
        while index < chars.len() {
            let mut replaced = false;
            for (prefix, is_new) in [("new.", true), ("old.", false)] {
                let prefix_chars: Vec<char> = prefix.chars().collect();
                if index + prefix_chars.len() > chars.len() {
                    continue;
                }
                let candidate: String = chars[index..index + prefix_chars.len()]
                    .iter()
                    .collect::<String>()
                    .to_ascii_lowercase();
                let before_ok =
                    index == 0 || !(chars[index - 1].is_alphanumeric() || chars[index - 1] == '_');
                if candidate != prefix || !before_ok {
                    continue;
                }
                let mut end = index + prefix_chars.len();
                while end < chars.len() && (chars[end].is_alphanumeric() || chars[end] == '_') {
                    end += 1;
                }
                if end == index + prefix_chars.len() {
                    continue;
                }
                let column: String = chars[index + prefix_chars.len()..end].iter().collect();
                let Some(table_columns) = self.table_columns else {
                    return Err(Error::sql("42601", "NEW/OLD can only be used in a trigger"));
                };
                let Some(position) = table_columns
                    .iter()
                    .position(|meta| meta.name.eq_ignore_ascii_case(&column))
                else {
                    return Err(Error::sql(
                        "42703",
                        format!("column \"{column}\" does not exist"),
                    ));
                };
                let row = if is_new {
                    self.new_row.as_ref()
                } else {
                    self.old_row.as_ref()
                };
                let Some(values) = row else {
                    return Err(Error::sql(
                        "42601",
                        if is_new {
                            "NEW is not available in this trigger"
                        } else {
                            "OLD is not available in this trigger"
                        },
                    ));
                };
                out.push_str(&sql_literal(&values[position]));
                index = end;
                replaced = true;
                break;
            }
            if !replaced {
                out.push(chars[index]);
                index += 1;
            }
        }
        Ok(out)
    }

    fn evaluate_return(&self, text: &str, ctx: &mut ExecContext) -> Result<PlValue> {
        let trimmed = text.trim();
        if trimmed.eq_ignore_ascii_case("new") {
            return Ok(PlValue::New);
        }
        if trimmed.eq_ignore_ascii_case("old") {
            return Ok(PlValue::Old);
        }
        if trimmed.eq_ignore_ascii_case("null") {
            return Ok(PlValue::Value(Value::Null));
        }
        Ok(PlValue::Value(self.evaluate(trimmed, ctx)?))
    }
}

fn eval_pl_statements(
    statements: &[PlStmt],
    runtime: &PlRuntime<'_>,
    ctx: &mut ExecContext,
    tx: &mut Option<&mut dyn WriteTransaction>,
) -> Result<Option<PlValue>> {
    for statement in statements {
        match statement {
            PlStmt::Null => {}
            PlStmt::Sql(text) => {
                let Some(transaction) = tx.as_deref_mut() else {
                    return Err(Error::sql(
                        "0A000",
                        "DML inside a function requires a trigger context",
                    ));
                };
                let rewritten = runtime.substitute_trigger_rows(text)?;
                let parsed = crate::parser::parse(&rewritten)?;
                execute_mutation(transaction, ctx, parsed, &runtime.args)?;
            }
            PlStmt::Return(text) => return Ok(Some(runtime.evaluate_return(text, ctx)?)),
            PlStmt::If {
                branches,
                otherwise,
            } => {
                let mut taken = false;
                for (condition, body) in branches {
                    if runtime.evaluate_bool(condition, ctx)? {
                        taken = true;
                        if let Some(value) = eval_pl_statements(body, runtime, ctx, tx)? {
                            return Ok(Some(value));
                        }
                        break;
                    }
                }
                if !taken {
                    if let Some(value) = eval_pl_statements(otherwise, runtime, ctx, tx)? {
                        return Ok(Some(value));
                    }
                }
            }
        }
    }
    Ok(None)
}

/// 调用用户定义函数：`sql` 语言执行 SELECT 体，`plpgsql` 走子集解释器。
fn call_user_function(
    function: &catalog::Function,
    args: Vec<Value>,
    ctx: &mut ExecContext,
) -> Result<Value> {
    if function.language == "sql" {
        let statement = crate::parser::parse(&function.body)?;
        let Statement::Select(query) = statement else {
            return Err(Error::sql(
                "0A000",
                "SQL function body must be a SELECT statement",
            ));
        };
        // 参数名在 SQL 体里当列名解析：通过 outer 环境绑定。
        let columns: Vec<ColumnMeta> = function
            .args
            .iter()
            .map(|(name, ty)| ColumnMeta {
                qualifier: None,
                name: name.clone(),
                ty: *ty,
                declared: DeclaredColumn::default(),
            })
            .collect();
        let env = Env {
            columns: &columns,
            row: &args,
            outer: None,
        };
        let read = ctx.engine.begin_read()?;
        let relation = execute_query_inner(&*read, ctx, &query, &args, Some(&env))?;
        if relation.columns.len() != 1 {
            return Err(Error::sql(
                "42804",
                format!(
                    "function \"{}\" returns {} columns, expected 1",
                    function.name,
                    relation.columns.len()
                ),
            ));
        }
        if relation.rows.len() > 1 {
            return Err(Error::sql(
                "21000",
                format!("function \"{}\" returned more than one row", function.name),
            ));
        }
        return Ok(relation
            .rows
            .first()
            .map(|row| row[0].clone())
            .unwrap_or(Value::Null));
    }

    let mut parser = PlParser::new(&function.body);
    let statements = parser.parse_body()?;
    let runtime = PlRuntime {
        function,
        args,
        table_columns: None,
        new_row: None,
        old_row: None,
    };
    let mut transaction: Option<&mut dyn WriteTransaction> = None;
    let value = eval_pl_statements(&statements, &runtime, ctx, &mut transaction)?;
    match value {
        Some(PlValue::Value(value)) => Ok(value),
        Some(PlValue::New | PlValue::Old) => Err(Error::sql(
            "42601",
            "NEW/OLD can only be used in a trigger function",
        )),
        None => Err(Error::sql(
            "42601",
            format!(
                "control reached end of function \"{}\" without RETURN",
                function.name
            ),
        )),
    }
}

// ---------------------------------------------------------------------------
// 触发器
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn create_trigger(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: String,
    table_name: &str,
    timing: TriggerTiming,
    events: Vec<TriggerEvent>,
    when: Option<String>,
    function_name: &str,
) -> Result<QueryResult> {
    let table = load_table(tx.as_read(), table_name)?;
    require_owner(tx.as_read(), ctx, &table)?;
    let function_name = resolve_function_read(tx.as_read(), function_name)?;
    let function = catalog::get_function(tx.as_read(), &function_name)?.ok_or_else(|| {
        Error::sql(
            "42883",
            format!("function \"{function_name}\" does not exist"),
        )
    })?;
    if !function.returns_trigger || function.language != "plpgsql" {
        return Err(Error::sql(
            "42809",
            format!("\"{function_name}\" is not a trigger function"),
        ));
    }
    if let Some(condition) = &when {
        crate::parser::parse_expression(condition)?;
    }
    catalog::create_trigger(
        tx,
        &catalog::Trigger {
            name,
            table: table.name.clone(),
            timing,
            events,
            when,
            function: function_name.clone(),
        },
    )?;
    Ok(QueryResult::empty())
}

fn drop_trigger(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: &str,
    table_name: &str,
    if_exists: bool,
) -> Result<QueryResult> {
    let table = load_table(tx.as_read(), table_name)?;
    require_owner(tx.as_read(), ctx, &table)?;
    if !catalog::drop_trigger(tx, table_name, name)? && !if_exists {
        return Err(Error::sql(
            "42704",
            format!("trigger \"{name}\" for table \"{table_name}\" does not exist"),
        ));
    }
    Ok(QueryResult::empty())
}

/// 运行单个触发器函数；`NEW`/`OLD` 通过 `PlRuntime` 绑定。
fn run_trigger_function(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    table: &Table,
    function_name: &str,
    new_row: Option<Vec<Value>>,
    old_row: Option<Vec<Value>>,
) -> Result<PlValue> {
    let function = catalog::get_function(tx.as_read(), function_name)?.ok_or_else(|| {
        Error::sql(
            "42883",
            format!("function \"{function_name}\" does not exist"),
        )
    })?;
    let mut parser = PlParser::new(&function.body);
    let statements = parser.parse_body()?;
    let columns = table_columns(table);
    let runtime = PlRuntime {
        function: &function,
        args: Vec::new(),
        table_columns: Some(&columns),
        new_row,
        old_row,
    };
    let mut transaction: Option<&mut dyn WriteTransaction> = Some(tx);
    let value = eval_pl_statements(&statements, &runtime, ctx, &mut transaction)?;
    Ok(value.unwrap_or(PlValue::Value(Value::Null)))
}

/// 触发行级触发器，返回 `false` 表示该行应被跳过（`RETURN NULL`）。
#[allow(clippy::too_many_arguments)]
fn fire_triggers(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    table: &Table,
    timing: TriggerTiming,
    event: TriggerEvent,
    new_row: Option<&[Value]>,
    old_row: Option<&[Value]>,
    params: &[Value],
) -> Result<bool> {
    let triggers = catalog::list_triggers(tx.as_read(), Some(&table.name))?;
    for trigger in triggers {
        if trigger.timing != timing || !trigger.events.contains(&event) {
            continue;
        }
        if let Some(condition) = &trigger.when {
            let mut columns = Vec::new();
            let mut row = Vec::new();
            if let Some(values) = new_row {
                for column in table_columns(table) {
                    columns.push(ColumnMeta {
                        qualifier: Some("new".into()),
                        name: column.name.clone(),
                        ty: column.ty,
                        declared: DeclaredColumn::default(),
                    });
                }
                row.extend(values.to_vec());
            }
            if let Some(values) = old_row {
                for column in table_columns(table) {
                    columns.push(ColumnMeta {
                        qualifier: Some("old".into()),
                        name: column.name.clone(),
                        ty: column.ty,
                        declared: DeclaredColumn::default(),
                    });
                }
                row.extend(values.to_vec());
            }
            let env = Env {
                columns: &columns,
                row: &row,
                outer: None,
            };
            let expression = crate::parser::parse_expression(condition)?;
            if eval(&expression, &env, ctx, params)?.truth() != Some(true) {
                continue;
            }
        }
        if ctx.trigger_depth >= 16 {
            return Err(Error::sql("54001", "trigger recursion depth exceeded"));
        }
        ctx.trigger_depth += 1;
        let result = run_trigger_function(
            tx,
            ctx,
            table,
            &trigger.function,
            new_row.map(<[Value]>::to_vec),
            old_row.map(<[Value]>::to_vec),
        );
        ctx.trigger_depth -= 1;
        match result? {
            PlValue::New | PlValue::Old => {}
            PlValue::Value(Value::Null) => {
                if timing == TriggerTiming::Before {
                    return Ok(false);
                }
            }
            PlValue::Value(other) => {
                return Err(Error::sql(
                    "42804",
                    format!(
                        "trigger function \"{}\" must return NEW, OLD or NULL, not {}",
                        trigger.function,
                        other.type_name()
                    ),
                ))
            }
        }
    }
    Ok(true)
}

// ---------------------------------------------------------------------------
// 域约束的动态校验
// ---------------------------------------------------------------------------

/// 按**当前**域定义校验 NOT NULL 与 CHECK（`VALUE` → 列名）。
///
/// 域约束不复制到列上，因此 `ALTER DOMAIN ADD/DROP CONSTRAINT` 立即对所有引用列生效，
/// 也不会因为复制而残留过时约束。
fn validate_domain_values(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    table: &Table,
    values: &[Value],
) -> Result<()> {
    for (index, column) in table.columns.iter().enumerate() {
        let Some(reference) = column.type_ref.as_deref() else {
            continue;
        };
        let Some(name) = reference.strip_prefix("d:") else {
            continue;
        };
        let Some(domain) = catalog::get_domain(tx.as_read(), name)? else {
            continue;
        };
        if domain.not_null && values[index].is_null() {
            return Err(Error::sql(
                "23502",
                format!("domain {name} does not allow null values"),
            ));
        }
        if values[index].is_null() || domain.checks.is_empty() {
            continue;
        }
        let columns = table_column_meta(table, Some(table.name.clone()));
        for check in &domain.checks {
            let rewritten = crate::parser::parse_expression(&rewrite_identifiers(
                check,
                "value",
                &column.name,
            )?)?;
            let env = Env {
                columns: &columns,
                row: values,
                outer: None,
            };
            if eval(&rewritten, &env, ctx, &[])?.truth() != Some(true) {
                return Err(Error::sql(
                    "23514",
                    format!("value for domain {name} violates check constraint"),
                ));
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 分区表
// ---------------------------------------------------------------------------

/// 把 `PARTITION OF` 的字面量文本求值成 `Value`。
fn partition_bound_value(ctx: &mut ExecContext, text: &str, params: &[Value]) -> Result<Value> {
    let expression = crate::parser::parse_expression(text)?;
    let env = Env {
        columns: &[],
        row: &[],
        outer: None,
    };
    eval(&expression, &env, ctx, params)
}

fn attach_partition(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    parent: Table,
    child_name: String,
    bounds: PartitionBounds,
) -> Result<QueryResult> {
    let child = load_table(tx.as_read(), &child_name)?;
    if child.name == parent.name {
        return Err(Error::sql(
            "42P16",
            "cannot attach a table to itself as a partition",
        ));
    }
    if catalog::get_partition_child(tx.as_read(), &child.name)?.is_some() {
        return Err(Error::sql(
            "42P17",
            format!("\"{}\" is already a partition", child.name),
        ));
    }
    let key = catalog::get_partition_key(tx.as_read(), &parent.name)?.ok_or_else(|| {
        Error::sql(
            "42809",
            format!("\"{}\" is not a partitioned table", parent.name),
        )
    })?;
    // DEFAULT 分区没有自己的边界类型：沿用父表的 kind。
    let mut bounds = bounds;
    if bounds.is_default {
        bounds.kind = key.kind;
    }
    if key.kind != bounds.kind {
        return Err(Error::sql(
            "42601",
            format!(
                "partition bound type {} does not match parent type {}",
                bounds.kind.name(),
                key.kind.name()
            ),
        ));
    }
    if parent.columns.len() != child.columns.len() {
        return Err(Error::sql(
            "42804",
            "table has a different number of columns than the partitioned table",
        ));
    }
    for (parent_column, child_column) in parent.columns.iter().zip(&child.columns) {
        if parent_column.name != child_column.name || parent_column.ty != child_column.ty {
            return Err(Error::sql(
                "42804",
                format!(
                    "column \"{}\" of the partition does not match the parent column",
                    child_column.name
                ),
            ));
        }
    }

    let bound_check = match bounds.kind {
        PartitionKind::Range => {
            let from = bounds
                .from
                .as_deref()
                .ok_or_else(|| Error::sql("42601", "RANGE partition needs FROM"))?;
            let to = bounds
                .to
                .as_deref()
                .ok_or_else(|| Error::sql("42601", "RANGE partition needs TO"))?;
            format!(
                "{} >= ({from}) AND {} < ({to})",
                quote_ident_text(&key.column),
                quote_ident_text(&key.column)
            )
        }
        PartitionKind::List if bounds.is_default => {
            // DEFAULT 分区：允许任何行；真正的「不得属于其它分区」在插入时保证。
            "TRUE".to_string()
        }
        PartitionKind::List => {
            if bounds.values.is_empty() {
                return Err(Error::sql(
                    "42601",
                    "LIST partition needs at least one value",
                ));
            }
            format!(
                "{} IN ({})",
                quote_ident_text(&key.column),
                bounds.values.join(", ")
            )
        }
        PartitionKind::Hash => {
            let (Some(modulus), Some(remainder)) = (bounds.modulus, bounds.remainder) else {
                return Err(Error::sql(
                    "42601",
                    "HASH partition needs MODULUS and REMAINDER",
                ));
            };
            if modulus <= 0 || remainder < 0 || remainder >= modulus {
                return Err(Error::sql(
                    "22023",
                    "HASH partition MODULUS/REMAINDER is invalid",
                ));
            }
            // 校验用与路由一致的哈希（表达式里没有 hash 函数，这里用 false 占位，
            // 实际行校验在下面按 Value 计算）。
            let _ = (modulus, remainder);
            "TRUE".to_string()
        }
    };
    let mut attached = child;
    let check = CheckConstraint {
        name: format!("{}_partition_bound", attached.name),
        expression: bound_check,
        validated: true,
    };
    let parsed = crate::parser::parse_expression(&check.expression)?;
    let columns = table_column_meta(&attached, None);
    let key_index = attached
        .column(&key.column)
        .map(|(index, _)| index)
        .ok_or_else(|| Error::sql("42703", "partition column does not exist"))?;
    for (_, row) in scan_rows(tx.as_read(), &attached)? {
        if bounds.kind == PartitionKind::Hash {
            let (Some(modulus), Some(remainder)) = (bounds.modulus, bounds.remainder) else {
                return Err(Error::sql(
                    "42601",
                    "HASH partition needs MODULUS and REMAINDER",
                ));
            };
            if hash_partition_slot(&row[key_index], modulus) != remainder {
                return Err(Error::sql(
                    "23514",
                    format!(
                        "partition \"{}\" contains a row that violates the partition bound",
                        attached.name
                    ),
                ));
            }
            continue;
        }
        let env = Env {
            columns: &columns,
            row: &row,
            outer: None,
        };
        if eval(&parsed, &env, ctx, &[])?.truth() == Some(false) {
            return Err(Error::sql(
                "23514",
                format!(
                    "partition \"{}\" contains a row that violates the partition bound",
                    attached.name
                ),
            ));
        }
    }
    attached.checks.push(check);
    catalog::put_table(tx, &attached)?;
    catalog::put_partition_child(
        tx,
        &catalog::PartitionChild {
            child: attached.name,
            parent: parent.name,
            kind: bounds.kind,
            from: bounds.from,
            to: bounds.to,
            values: bounds.values,
            modulus: bounds.modulus,
            remainder: bounds.remainder,
            is_default: bounds.is_default,
        },
    )?;
    Ok(QueryResult::empty())
}

fn detach_partition(
    tx: &mut dyn WriteTransaction,
    parent: Table,
    child_name: &str,
) -> Result<QueryResult> {
    let mut child = load_table(tx.as_read(), child_name)?;
    let Some(record) = catalog::get_partition_child(tx.as_read(), &child.name)? else {
        return Err(Error::sql(
            "42809",
            format!("\"{}\" is not a partition", child.name),
        ));
    };
    if record.parent != parent.name {
        return Err(Error::sql(
            "42809",
            format!(
                "\"{}\" is not a partition of \"{}\"",
                child.name, parent.name
            ),
        ));
    }
    let check_name = format!("{}_partition_bound", child.name);
    child.checks.retain(|check| check.name != check_name);
    catalog::put_table(tx, &child)?;
    catalog::drop_partition_child(tx, &child.name)?;
    Ok(QueryResult::empty())
}

fn create_partition(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    name: String,
    parent_name: &str,
    bounds: PartitionBounds,
    if_not_exists: bool,
) -> Result<QueryResult> {
    let parent = load_table(tx.as_read(), parent_name)?;
    let name = relation_name_in_schema(&parent.name, &name);
    require_owner(tx.as_read(), ctx, &parent)?;
    if catalog::get_table(tx.as_read(), &name)?.is_some() {
        if if_not_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42P07",
            format!("relation \"{name}\" already exists"),
        ));
    }
    let key = catalog::get_partition_key(tx.as_read(), &parent.name)?.ok_or_else(|| {
        Error::sql(
            "42809",
            format!("\"{}\" is not a partitioned table", parent.name),
        )
    })?;
    // DEFAULT 分区没有自己的边界类型：沿用父表 kind。
    let mut bounds = bounds;
    if bounds.is_default {
        bounds.kind = key.kind;
    }
    if key.kind != bounds.kind {
        return Err(Error::sql(
            "42601",
            format!(
                "partition bound type {} does not match parent type {}",
                bounds.kind.name(),
                key.kind.name()
            ),
        ));
    }
    // 子分区沿用父表的列、主键、唯一约束与 CHECK。
    let mut child = catalog::Table {
        name: name.clone(),
        columns: parent.columns.clone(),
        primary_key: parent.primary_key.clone(),
        unique_constraints: parent.unique_constraints.clone(),
        checks: parent.checks.clone(),
        foreign_keys: Vec::new(),
        owner: ctx.user().to_string(),
        row_security: false,
        force_row_security: false,
        policies: Vec::new(),
    };
    // 用 CHECK 把分区边界写死在子表上，直接写子表也会被拦下。
    // HASH / DEFAULT 的边界无法用 SQL 表达式表达（依赖内部哈希），不生成 CHECK；
    // 父表路由仍然只写入正确的子表（文档标注直接写子表不做校验）。
    let bound_check = if bounds.is_default {
        None
    } else {
        match bounds.kind {
            PartitionKind::Range => Some({
                let from = bounds
                    .from
                    .as_deref()
                    .ok_or_else(|| Error::sql("42601", "RANGE partition needs FROM"))?;
                let to = bounds
                    .to
                    .as_deref()
                    .ok_or_else(|| Error::sql("42601", "RANGE partition needs TO"))?;
                format!(
                    "{} >= ({from}) AND {} < ({to})",
                    quote_ident_text(&key.column),
                    quote_ident_text(&key.column)
                )
            }),
            PartitionKind::List if bounds.is_default => None,
            PartitionKind::List => {
                if bounds.values.is_empty() {
                    return Err(Error::sql(
                        "42601",
                        "LIST partition needs at least one value",
                    ));
                }
                Some(format!(
                    "{} IN ({})",
                    quote_ident_text(&key.column),
                    bounds.values.join(", ")
                ))
            }
            PartitionKind::Hash => {
                let (Some(modulus), Some(remainder)) = (bounds.modulus, bounds.remainder) else {
                    return Err(Error::sql(
                        "42601",
                        "HASH partition needs MODULUS and REMAINDER",
                    ));
                };
                if modulus <= 0 || remainder < 0 || remainder >= modulus {
                    return Err(Error::sql(
                        "22023",
                        "HASH partition MODULUS/REMAINDER is invalid",
                    ));
                }
                None
            }
        }
    };
    if let Some(expression) = bound_check {
        child.checks.push(catalog::CheckConstraint {
            name: format!("{name}_partition_bound"),
            expression,
            validated: true,
        });
    }
    catalog::create_table(tx, &child)?;
    if child.primary_key.is_empty() {
        catalog::put_rowid_counter(tx, &child.name, 0)?;
    }
    catalog::put_partition_child(
        tx,
        &catalog::PartitionChild {
            child: name,
            parent: parent.name.clone(),
            kind: bounds.kind,
            from: bounds.from,
            to: bounds.to,
            values: bounds.values,
            modulus: bounds.modulus,
            remainder: bounds.remainder,
            is_default: bounds.is_default,
        },
    )?;
    Ok(QueryResult::empty())
}

fn quote_ident_text(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// 子分区是否容纳该值。
fn partition_contains(
    ctx: &mut ExecContext,
    child: &catalog::PartitionChild,
    value: &Value,
    params: &[Value],
) -> Result<bool> {
    if value.is_null() {
        return Ok(false);
    }
    if child.is_default {
        // DEFAULT 分区是否命中由 routPartition 兜底判断（见 `route_partition`）。
        return Ok(false);
    }
    match child.kind {
        PartitionKind::Hash => {
            let (Some(modulus), Some(remainder)) = (child.modulus, child.remainder) else {
                return Ok(false);
            };
            Ok(hash_partition_slot(value, modulus) == remainder)
        }
        PartitionKind::List => {
            for text in &child.values {
                let bound = partition_bound_value(ctx, text, params)?;
                if value.compare(&bound) == Some(Ordering::Equal) {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        PartitionKind::Range => {
            if let Some(from) = &child.from {
                let bound = partition_bound_value(ctx, from, params)?;
                if value.compare(&bound) == Some(Ordering::Less) {
                    return Ok(false);
                }
            }
            if let Some(to) = &child.to {
                let bound = partition_bound_value(ctx, to, params)?;
                if value.compare(&bound) != Some(Ordering::Less) {
                    return Ok(false);
                }
            }
            Ok(true)
        }
    }
}

/// 分区键上的裁剪约束。
#[derive(Debug, Default)]
struct PruneConstraints {
    /// 每个 `AND` 合取项一组备选值（`IN (...)` 多项、`=` 单项）：
    /// 子表必须对**每组**至少容纳一个值才可能命中。
    equals: Vec<Vec<Value>>,
    low: Option<(Value, bool)>,
    high: Option<(Value, bool)>,
}

impl PruneConstraints {
    fn is_empty(&self) -> bool {
        self.equals.is_empty() && self.low.is_none() && self.high.is_none()
    }

    fn tighten_low(&mut self, value: Value, inclusive: bool) {
        let replace = match &self.low {
            None => true,
            Some((current, current_inclusive)) => match value.compare(current) {
                Some(Ordering::Greater) => true,
                Some(Ordering::Equal) => inclusive && !current_inclusive,
                _ => false,
            },
        };
        if replace {
            self.low = Some((value, inclusive));
        }
    }

    fn tighten_high(&mut self, value: Value, inclusive: bool) {
        let replace = match &self.high {
            None => true,
            Some((current, current_inclusive)) => match value.compare(current) {
                Some(Ordering::Less) => true,
                Some(Ordering::Equal) => inclusive && !current_inclusive,
                _ => false,
            },
        };
        if replace {
            self.high = Some((value, inclusive));
        }
    }
}

/// 把表达式求成常量（`Literal` / `Param` / `CAST(literal)`）。
fn prune_constant(expr: &Expr, params: &[Value]) -> Option<Value> {
    match expr {
        Expr::Literal(value) => Some(value.clone()),
        Expr::Param(index) => params.get(index.saturating_sub(1)).cloned(),
        Expr::At(inner, _) => prune_constant(inner, params),
        Expr::Cast(inner, target) => {
            let value = prune_constant(inner, params)?;
            cast_typed(value, target).ok()
        }
        _ => None,
    }
}

/// 从过滤条件里提取分区键约束；无法安全推理时返回 `None`（不裁剪）。
fn partition_prune_constraints(
    filter: &Expr,
    key_column: &str,
    params: &[Value],
) -> Option<PruneConstraints> {
    let mut constraints = PruneConstraints::default();
    for conjunct in conjuncts(filter) {
        // OR/NOT 里出现分区键：无法推导区间，整体放弃。
        if matches!(
            conjunct,
            Expr::Binary(BinOp::Or, _, _) | Expr::Unary(UnOp::Not, _)
        ) && expr_mentions_column(conjunct, key_column)
        {
            return None;
        }
        collect_prune_constraint(conjunct, key_column, params, &mut constraints);
    }
    if constraints.is_empty() {
        None
    } else {
        Some(constraints)
    }
}

fn expr_mentions_column(expr: &Expr, column: &str) -> bool {
    match expr {
        Expr::Column(name) => name.rsplit('.').next() == Some(column),
        Expr::At(inner, _)
        | Expr::Variadic(inner)
        | Expr::Unary(_, inner)
        | Expr::IsNull(inner, _)
        | Expr::IsTruth(inner, _, _)
        | Expr::Cast(inner, _) => expr_mentions_column(inner, column),
        Expr::Binary(_, left, right) => {
            expr_mentions_column(left, column) || expr_mentions_column(right, column)
        }
        Expr::Index(base, index) => {
            expr_mentions_column(base, column) || expr_mentions_column(index, column)
        }
        Expr::InList { expr, list, .. } => {
            expr_mentions_column(expr, column)
                || list.iter().any(|item| expr_mentions_column(item, column))
        }
        _ => false,
    }
}

fn is_key_column(expr: &Expr, key_column: &str) -> bool {
    matches!(expr, Expr::Column(name) if name.rsplit('.').next() == Some(key_column))
}

fn collect_prune_constraint(
    expr: &Expr,
    key_column: &str,
    params: &[Value],
    constraints: &mut PruneConstraints,
) {
    match expr {
        Expr::Binary(op, left, right) => {
            // 键在左、常量在右（或反过来，比较符取反）。
            let (op, constant_side) = if is_key_column(left, key_column) {
                (*op, right.as_ref())
            } else if is_key_column(right, key_column) {
                (reverse_comparison(*op), left.as_ref())
            } else {
                return;
            };
            let Some(value) = prune_constant(constant_side, params) else {
                return;
            };
            if value.is_null() {
                return;
            }
            match op {
                BinOp::Eq => constraints.equals.push(vec![value]),
                BinOp::Gt => constraints.tighten_low(value, false),
                BinOp::Ge => constraints.tighten_low(value, true),
                BinOp::Lt => constraints.tighten_high(value, false),
                BinOp::Le => constraints.tighten_high(value, true),
                _ => {}
            }
        }
        Expr::InList {
            expr,
            list,
            negated: false,
        } if is_key_column(expr, key_column) => {
            let mut set = Vec::with_capacity(list.len());
            for item in list {
                if let Some(value) = prune_constant(item, params) {
                    if !value.is_null() {
                        set.push(value);
                    }
                }
            }
            if !set.is_empty() {
                constraints.equals.push(set);
            }
        }
        _ => {}
    }
}

fn reverse_comparison(op: BinOp) -> BinOp {
    match op {
        BinOp::Lt => BinOp::Gt,
        BinOp::Le => BinOp::Ge,
        BinOp::Gt => BinOp::Lt,
        BinOp::Ge => BinOp::Le,
        other => other,
    }
}

/// 子表是否可能包含满足约束的行。
fn partition_child_may_match(
    ctx: &mut ExecContext,
    child: &catalog::PartitionChild,
    constraints: &PruneConstraints,
    params: &[Value],
) -> Result<bool> {
    // DEFAULT 分区可能兜住任何值；HASH 分区没有可用的边界条件 → 不裁剪。
    if child.is_default || child.kind == PartitionKind::Hash {
        return Ok(true);
    }
    match child.kind {
        PartitionKind::List => {
            if constraints.equals.is_empty() {
                // 只有区间约束：保守保留。
                return Ok(true);
            }
            for set in &constraints.equals {
                let mut matched = false;
                for value in set {
                    if partition_contains(ctx, child, value, params)? {
                        matched = true;
                        break;
                    }
                }
                if !matched {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        PartitionKind::Range => {
            for set in &constraints.equals {
                let mut matched = false;
                for value in set {
                    if partition_contains(ctx, child, value, params)? {
                        matched = true;
                        break;
                    }
                }
                if !matched {
                    return Ok(false);
                }
            }
            // 下界：子表上界（开）必须严格大于过滤下界。
            if let Some((low, _)) = &constraints.low {
                if let Some(to) = &child.to {
                    let to = partition_bound_value(ctx, to, params)?;
                    if matches!(
                        to.compare(low),
                        Some(Ordering::Less | Ordering::Equal) | None
                    ) {
                        return Ok(false);
                    }
                }
            }
            // 上界：子表下界（闭）必须小于过滤上界；相等时只有 `<=` 才可能命中。
            if let Some((high, inclusive)) = &constraints.high {
                if let Some(from) = &child.from {
                    let from = partition_bound_value(ctx, from, params)?;
                    match from.compare(high) {
                        Some(Ordering::Greater) => return Ok(false),
                        Some(Ordering::Equal) if !inclusive => return Ok(false),
                        _ => {}
                    }
                }
            }
            Ok(true)
        }
        PartitionKind::Hash => Ok(true),
    }
}

/// 分区裁剪：只保留可能命中的子表；无法识别条件时原样返回。
fn prune_partition_children(
    ctx: &mut ExecContext,
    children: Vec<catalog::PartitionChild>,
    key: &catalog::PartitionKey,
    filter: Option<&Expr>,
    params: &[Value],
) -> Result<Vec<catalog::PartitionChild>> {
    let Some(filter) = filter else {
        return Ok(children);
    };
    let Some(constraints) = partition_prune_constraints(filter, &key.column, params) else {
        return Ok(children);
    };
    let mut kept = Vec::with_capacity(children.len());
    for child in children {
        if partition_child_may_match(ctx, &child, &constraints, params)? {
            kept.push(child);
        }
    }
    Ok(kept)
}

/// 按分区键为一行找到目标子表。
fn route_partition(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    parent: &Table,
    key: &catalog::PartitionKey,
    values: &[Value],
    params: &[Value],
) -> Result<Option<String>> {
    let (index, _) = parent.column(&key.column).ok_or_else(|| {
        Error::sql(
            "42703",
            format!("partition column \"{}\" does not exist", key.column),
        )
    })?;
    let children = catalog::list_partition_children(tx.as_read(), &parent.name)?;
    for child in &children {
        if !child.is_default && partition_contains(ctx, child, &values[index], params)? {
            return Ok(Some(child.child.clone()));
        }
    }
    // 没有子表命中时落到 DEFAULT 分区。
    Ok(children
        .into_iter()
        .find(|child| child.is_default)
        .map(|child| child.child))
}

/// HASH 分区的槽位：`hash(value) % modulus`（哈希函数与 PG 不同，属实现细节）。
fn hash_partition_slot(value: &Value, modulus: i64) -> i64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in value.format().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    if modulus <= 0 {
        return 0;
    }
    (hash % modulus as u64) as i64
}

// ---------------------------------------------------------------------------
// MERGE
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn merge(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    target: &str,
    target_alias: Option<&str>,
    source: &FromItem,
    on: &Expr,
    whens: &[MergeWhen],
    params: &[Value],
) -> Result<QueryResult> {
    let table = load_table(tx.as_read(), target)?;
    if catalog::get_partition_key(tx.as_read(), target)?.is_some() {
        return Err(Error::sql(
            "0A000",
            "MERGE on partitioned tables is not supported",
        ));
    }
    let matched_update = whens.iter().find_map(|item| match item {
        MergeWhen::MatchedUpdate { assignments } => Some(assignments),
        MergeWhen::NotMatchedInsert { .. } => None,
    });
    let not_matched_insert = whens.iter().find_map(|item| match item {
        MergeWhen::NotMatchedInsert { columns, values } => Some((columns, values)),
        MergeWhen::MatchedUpdate { .. } => None,
    });
    if matched_update.is_some() {
        require_privilege(tx.as_read(), ctx, &table, Privilege::Update)?;
    }
    if not_matched_insert.is_some() {
        require_privilege(tx.as_read(), ctx, &table, Privilege::Insert)?;
    }
    tx.lock(&table_lock_key(target), false)?;

    let qualifier = target_alias.unwrap_or(target).to_string();
    let target_columns: Vec<ColumnMeta> = table
        .columns
        .iter()
        .map(|column| ColumnMeta {
            qualifier: Some(qualifier.clone()),
            name: column.name.clone(),
            ty: column.ty,
            declared: DeclaredColumn::default(),
        })
        .collect();
    let source_relation = build_from(tx.as_read(), ctx, source, params, None)?;
    let source_columns = source_relation.columns.clone();
    let mut env_columns = target_columns.clone();
    env_columns.extend(source_columns.clone());

    let mut affected = 0;
    let mut matched_keys: std::collections::HashSet<Vec<u8>> = std::collections::HashSet::new();
    for source_row in &source_relation.rows {
        let mut matches = Vec::new();
        for (key, row) in scan_rows(tx.as_read(), &table)? {
            let mut env_row = row.clone();
            env_row.extend(source_row.clone());
            let env = Env {
                columns: &env_columns,
                row: &env_row,
                outer: None,
            };
            if eval(on, &env, ctx, params)?.truth() == Some(true) {
                matches.push((key, row, env_row));
            }
        }
        if matches.len() > 1 {
            return Err(Error::sql(
                "21000",
                format!("MERGE command cannot affect row a second time on table \"{target}\""),
            ));
        }
        if let Some((key, row, env_row)) = matches.pop() {
            let Some(assignments) = matched_update else {
                continue;
            };
            if !matched_keys.insert(key.clone()) {
                continue;
            }
            let env = Env {
                columns: &env_columns,
                row: &env_row,
                outer: None,
            };
            let mut updated = row.clone();
            for (name, expression) in assignments {
                let (index, column) = table.column(name).ok_or_else(|| {
                    Error::sql(
                        "42703",
                        format!(
                            "column \"{name}\" of relation \"{}\" does not exist",
                            table.name
                        ),
                    )
                })?;
                updated[index] = coerce_column(eval(expression, &env, ctx, params)?, column)?;
            }
            update_child_row(tx, ctx, &table, &key, &row, updated, 0, params)?;
            affected += 1;
            continue;
        }
        let Some((columns, values)) = not_matched_insert else {
            continue;
        };
        let env = Env {
            columns: &source_columns,
            row: source_row,
            outer: None,
        };
        let mut literals = Vec::with_capacity(values.len());
        for expression in values {
            literals.push(Expr::Literal(eval(expression, &env, ctx, params)?));
        }
        let column_slice = if columns.is_empty() {
            None
        } else {
            Some(columns.as_slice())
        };
        let inserted = insert(
            tx,
            ctx,
            target,
            column_slice,
            &[literals],
            None,
            None,
            &[],
            None,
            params,
        )?;
        affected += inserted.affected;
    }
    Ok(QueryResult {
        affected,
        ..QueryResult::default()
    })
}

// ---------------------------------------------------------------------------
// 外键与引用完整性
// ---------------------------------------------------------------------------

/// 级联深度上限：防止自引用环把栈打穿；超过后返回 `0A000`。
const FK_DEPTH_LIMIT: usize = 16;

struct ResolvedFk {
    child_columns: Vec<usize>,
    parent: Table,
    parent_names: Vec<String>,
    parent_columns: Vec<usize>,
}

enum ParentChange<'a> {
    Delete,
    Update { old: &'a [Value], new: &'a [Value] },
}

fn same_column_set(left: &[String], right: &[String]) -> bool {
    left.len() == right.len() && left.iter().all(|item| right.contains(item))
}

/// 校验并规范化外键定义（展开省略的父列、生成约束名）。
fn build_foreign_keys(
    tx: &dyn ReadTransaction,
    ctx: &ExecContext,
    table: &Table,
    defs: Vec<ForeignDef>,
) -> Result<Vec<ForeignKey>> {
    let mut foreign_keys: Vec<ForeignKey> = Vec::new();
    for def in defs {
        let (columns, reference) = (def.columns, def.reference);
        if columns.is_empty() {
            return Err(Error::sql(
                "42601",
                "foreign key must have at least one column",
            ));
        }
        for column in &columns {
            if table.column(column).is_none() {
                return Err(Error::sql(
                    "42703",
                    format!(
                        "column \"{column}\" referenced in foreign key constraint does not exist"
                    ),
                ));
            }
        }
        let mut unique = std::collections::HashSet::new();
        for column in &columns {
            if !unique.insert(column.clone()) {
                return Err(Error::sql(
                    "42701",
                    format!("column \"{column}\" appears twice in foreign key constraint"),
                ));
            }
        }

        let parent_name = canonical_relation_name(&reference.table);
        let parent = if parent_name == table.name {
            table.clone()
        } else {
            catalog::get_table(tx, &parent_name)?.ok_or_else(|| {
                Error::sql(
                    "42P01",
                    format!("relation \"{parent_name}\" does not exist"),
                )
            })?
        };
        let parent_names = if reference.columns.is_empty() {
            parent.primary_key.clone()
        } else {
            reference.columns.clone()
        };
        if parent_names.is_empty() {
            return Err(Error::sql(
                "42830",
                format!(
                    "there is no primary key for referenced table \"{}\"",
                    parent.name
                ),
            ));
        }
        let mut parent_indices = Vec::with_capacity(parent_names.len());
        for name in &parent_names {
            let (index, _) = parent.column(name).ok_or_else(|| {
                Error::sql(
                    "42703",
                    format!(
                        "column \"{name}\" referenced in foreign key constraint does not exist"
                    ),
                )
            })?;
            parent_indices.push(index);
        }
        if parent_names.len() != columns.len() {
            return Err(Error::sql(
                "42830",
                "number of referencing and referenced columns for foreign key disagree",
            ));
        }
        for ((child, parent_name), parent_index) in
            columns.iter().zip(&parent_names).zip(&parent_indices)
        {
            let (_, child_column) = table.column(child).expect("validated above");
            let parent_type = parent.columns[*parent_index].ty;
            if child_column.ty != parent_type {
                return Err(Error::sql(
                    "42804",
                    format!(
                        "foreign key constraint cannot be implemented: column \"{child}\" is of type {} but referenced column \"{parent_name}\" is of type {}",
                        child_column.ty.name(),
                        parent_type.name()
                    ),
                ));
            }
        }
        if parent.name != table.name {
            require_privilege(tx, ctx, &parent, Privilege::References)?;
        }
        if !parent.is_unique_column_set(&parent_names) {
            return Err(Error::sql(
                "42830",
                format!(
                    "there is no unique constraint matching given keys for referenced table \"{}\"",
                    parent.name
                ),
            ));
        }

        let name = def
            .name
            .unwrap_or_else(|| format!("{}_{}_fkey", table.name, columns.join("_")));
        if foreign_keys.iter().any(|fk| fk.name == name) {
            return Err(Error::sql(
                "42710",
                format!(
                    "constraint \"{name}\" of relation \"{}\" already exists",
                    table.name
                ),
            ));
        }
        foreign_keys.push(ForeignKey {
            name,
            columns,
            referenced_table: parent.name.clone(),
            referenced_columns: parent_names,
            on_delete: reference.on_delete,
            on_update: reference.on_update,
            validated: true,
        });
    }
    Ok(foreign_keys)
}

fn resolve_foreign_key(
    tx: &dyn ReadTransaction,
    table: &Table,
    fk: &ForeignKey,
) -> Result<ResolvedFk> {
    let mut child_columns = Vec::with_capacity(fk.columns.len());
    for column in &fk.columns {
        let (index, _) = table.column(column).ok_or_else(|| {
            Error::sql(
                "42703",
                format!(
                    "column \"{column}\" referenced in foreign key constraint \"{}\" does not exist",
                    fk.name
                ),
            )
        })?;
        child_columns.push(index);
    }
    let parent = load_table(tx, &fk.referenced_table)?;
    let parent_names = if fk.referenced_columns.is_empty() {
        parent.primary_key.clone()
    } else {
        fk.referenced_columns.clone()
    };
    let mut parent_columns = Vec::with_capacity(parent_names.len());
    for column in &parent_names {
        let (index, _) = parent.column(column).ok_or_else(|| {
            Error::sql(
                "42703",
                format!("column \"{column}\" referenced in foreign key constraint does not exist"),
            )
        })?;
        parent_columns.push(index);
    }
    Ok(ResolvedFk {
        child_columns,
        parent,
        parent_names,
        parent_columns,
    })
}

/// 校验子行写入：外键任一分量为 NULL 时跳过（`MATCH SIMPLE`）。
fn check_outgoing_foreign_keys(
    tx: &dyn ReadTransaction,
    table: &Table,
    values: &[Value],
) -> Result<()> {
    for fk in &table.foreign_keys {
        let resolved = resolve_foreign_key(tx, table, fk)?;
        if resolved
            .child_columns
            .iter()
            .any(|index| values[*index].is_null())
        {
            continue;
        }
        let child_values: Vec<Value> = resolved
            .child_columns
            .iter()
            .map(|index| values[*index].clone())
            .collect();
        if !parent_row_exists(tx, &resolved, &child_values)? {
            let columns = resolved
                .child_columns
                .iter()
                .map(|index| table.columns[*index].name.clone())
                .collect::<Vec<_>>();
            return Err(Error::sql(
                "23503",
                format!(
                    "insert or update on table \"{}\" violates foreign key constraint \"{}\"",
                    table.name, fk.name
                ),
            )
            .with_detail(format!(
                "Key {} is not present in table \"{}\".",
                key_values(&columns, &child_values),
                resolved.parent.name
            )));
        }
    }
    Ok(())
}

fn parent_row_key(fk: &ResolvedFk, child_values: &[Value]) -> Result<Option<Vec<u8>>> {
    // 快路径：引用列与父表主键等价时可以直接拼出父行键（可加行级锁）。
    if !same_column_set(&fk.parent_names, &fk.parent.primary_key) {
        return Ok(None);
    }
    let mut key_values = vec![Value::Null; fk.parent.columns.len()];
    for (name, value) in fk.parent_names.iter().zip(child_values) {
        let (index, _) = fk.parent.column(name).expect("resolved above");
        key_values[index] = value.clone();
    }
    Ok(Some(row_key(&fk.parent, &key_values)?))
}

/// 子表写入前锁定父行（PostgreSQL `FOR KEY SHARE` 的近似）。
///
/// 引用列等于父表主键时只在父行键上加共享锁；引用非主键列时退化为父表排他锁，
/// 因为校验需要扫表。父行 DELETE/UPDATE 已经持有父行（或父表）排他锁，因此
/// 「删除父行」与「插入子行」被串行化，不会同时通过校验留下悬挂外键。
fn lock_foreign_parents(
    tx: &mut dyn WriteTransaction,
    table: &Table,
    values: &[Value],
) -> Result<()> {
    for fk in &table.foreign_keys {
        let resolved = resolve_foreign_key(tx.as_read(), table, fk)?;
        if resolved
            .child_columns
            .iter()
            .any(|index| values[*index].is_null())
        {
            continue;
        }
        let child_values: Vec<Value> = resolved
            .child_columns
            .iter()
            .map(|index| values[*index].clone())
            .collect();
        match parent_row_key(&resolved, &child_values)? {
            Some(key) => tx.lock(&key, false)?,
            None => tx.lock(&table_lock_key(&resolved.parent.name), true)?,
        }
    }
    Ok(())
}

fn parent_row_exists(
    tx: &dyn ReadTransaction,
    fk: &ResolvedFk,
    child_values: &[Value],
) -> Result<bool> {
    let parent = &fk.parent;
    if let Some(key) = parent_row_key(fk, child_values)? {
        return Ok(tx.get(&key)?.is_some());
    }
    for (_, row) in scan_rows(tx, parent)? {
        if fk
            .parent_columns
            .iter()
            .zip(child_values)
            .all(|(index, value)| row[*index].compare(value) == Some(Ordering::Equal))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 父行被删除或更新时，按外键动作处理所有引用它的子行。
#[allow(clippy::too_many_arguments)]
fn enforce_parent_change(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    parent: &Table,
    old_values: &[Value],
    change: &ParentChange,
    depth: usize,
    params: &[Value],
) -> Result<()> {
    if depth > FK_DEPTH_LIMIT {
        return Err(Error::sql("0A000", "foreign key cascade depth exceeded"));
    }
    let tables = catalog::list_tables(tx.as_read())?;
    for child in tables {
        if child.foreign_keys.is_empty() {
            continue;
        }
        for fk in child.foreign_keys.clone() {
            if fk.referenced_table != parent.name {
                continue;
            }
            let resolved = resolve_foreign_key(tx.as_read(), &child, &fk)?;
            let old_ref: Vec<Value> = resolved
                .parent_columns
                .iter()
                .map(|index| old_values[*index].clone())
                .collect();
            if old_ref.iter().any(Value::is_null) {
                continue;
            }
            let new_ref: Option<Vec<Value>> = match change {
                ParentChange::Delete => None,
                ParentChange::Update { old, new } => {
                    let old_ref: Vec<Value> = resolved
                        .parent_columns
                        .iter()
                        .map(|index| old[*index].clone())
                        .collect();
                    let new_ref: Vec<Value> = resolved
                        .parent_columns
                        .iter()
                        .map(|index| new[*index].clone())
                        .collect();
                    if old_ref
                        .iter()
                        .zip(&new_ref)
                        .all(|(left, right)| left.compare(right) == Some(Ordering::Equal))
                    {
                        continue;
                    }
                    Some(new_ref)
                }
            };
            let action = match change {
                ParentChange::Delete => fk.on_delete,
                ParentChange::Update { .. } => fk.on_update,
            };
            // 子行必须看「最新已提交」：父行写入持有排他锁，只等待了本事务的锁，
            // 用旧快照会漏掉刚提交的子行（悬挂外键）。
            let matched = matching_child_rows(&LatestRead(&*tx), &child, &resolved, &old_ref)?;
            if matched.is_empty() {
                continue;
            }
            if action.is_blocking() {
                let operation = match change {
                    ParentChange::Delete => "delete",
                    ParentChange::Update { .. } => "update",
                };
                let columns = resolved
                    .child_columns
                    .iter()
                    .map(|index| child.columns[*index].name.clone())
                    .collect::<Vec<_>>();
                return Err(Error::sql(
                    "23503",
                    format!(
                        "{operation} on table \"{}\" violates foreign key constraint \"{}\" on table \"{}\"",
                        parent.name, fk.name, child.name
                    ),
                )
                .with_detail(format!(
                    "Key {} is still referenced from table \"{}\".",
                    key_values(&columns, &old_ref),
                    child.name
                )));
            }
            let deleting = matches!(change, ParentChange::Delete);
            for (key, row) in matched {
                if deleting && action == ReferentialAction::Cascade {
                    delete_child_row(tx, ctx, &child, &key, &row, depth, params)?;
                    continue;
                }
                let mut new_row = row.clone();
                match action {
                    ReferentialAction::Cascade => {
                        let new_ref = new_ref
                            .as_ref()
                            .cloned()
                            .ok_or_else(|| Error::internal("cascade update without new values"))?;
                        for (index, value) in resolved.child_columns.iter().zip(new_ref) {
                            new_row[*index] = value;
                        }
                    }
                    ReferentialAction::SetNull => {
                        for index in &resolved.child_columns {
                            new_row[*index] = Value::Null;
                        }
                    }
                    ReferentialAction::SetDefault => {
                        for index in &resolved.child_columns {
                            new_row[*index] =
                                column_default(tx.as_read(), ctx, &child, *index, params)?;
                        }
                    }
                    ReferentialAction::NoAction | ReferentialAction::Restrict => {
                        return Err(Error::internal(
                            "blocking referential action reached propagation",
                        ));
                    }
                }
                update_child_row(tx, ctx, &child, &key, &row, new_row, depth, params)?;
            }
        }
    }
    Ok(())
}

fn matching_child_rows(
    tx: &dyn ReadTransaction,
    child: &Table,
    resolved: &ResolvedFk,
    parent_values: &[Value],
) -> Result<Vec<(Vec<u8>, Vec<Value>)>> {
    let mut matched = Vec::new();
    for (key, row) in scan_rows(tx, child)? {
        if resolved
            .child_columns
            .iter()
            .zip(parent_values)
            .all(|(index, value)| row[*index].compare(value) == Some(Ordering::Equal))
        {
            matched.push((key, row));
        }
    }
    Ok(matched)
}

fn column_default(
    tx: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    table: &Table,
    index: usize,
    params: &[Value],
) -> Result<Value> {
    let _ = tx;
    let Some(expression) = decode_default(table, index)? else {
        return Ok(Value::Null);
    };
    let env = Env {
        columns: &[],
        row: &[],
        outer: None,
    };
    let value = eval(&expression, &env, ctx, params)?;
    coerce_column(value, &table.columns[index])
}

fn delete_child_row(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    table: &Table,
    key: &[u8],
    row: &[Value],
    depth: usize,
    params: &[Value],
) -> Result<()> {
    enforce_parent_change(
        tx,
        ctx,
        table,
        row,
        &ParentChange::Delete,
        depth + 1,
        params,
    )?;
    let indexes = catalog::list_indexes(tx.as_read(), Some(&table.name))?;
    let pk = extract_pk(table, key)?;
    delete_index_entries(tx, ctx, &indexes, table, row, &pk)?;
    tx.delete(key)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn update_child_row(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    table: &Table,
    key: &[u8],
    old_row: &[Value],
    new_row: Vec<Value>,
    depth: usize,
    params: &[Value],
) -> Result<()> {
    validate_enum_values(tx.as_read(), table, &new_row)?;
    validate_row(table, &new_row)?;
    let checks = load_checks(table)?;
    evaluate_checks(table, &checks, &new_row, ctx, params)?;
    lock_foreign_parents(tx, table, &new_row)?;
    check_outgoing_foreign_keys(&LatestRead(&*tx), table, &new_row)?;
    let indexes = catalog::list_indexes(tx.as_read(), Some(&table.name))?;
    let new_key = if table.primary_key.is_empty() {
        key.to_vec()
    } else {
        row_key(table, &new_row)?
    };
    if new_key != key && tx.get(&new_key)?.is_some() {
        return Err(Error::sql(
            "23505",
            format!(
                "duplicate key value violates unique constraint \"{}_pkey\"",
                table.name
            ),
        )
        .with_detail(primary_key_detail(table, &new_row)));
    }
    let old_pk = extract_pk(table, key)?;
    check_unique_constraints(&LatestRead(&*tx), table, &new_row, Some(key))?;
    check_unique_indexes(
        &LatestRead(&*tx),
        ctx,
        &indexes,
        table,
        &new_row,
        Some((key, &old_pk)),
    )?;
    tx.lock(&new_key, true)?;
    delete_index_entries(tx, ctx, &indexes, table, old_row, &old_pk)?;
    if new_key != key {
        tx.delete(key)?;
    }
    let new_pk = extract_pk(table, &new_key)?;
    tx.set(&new_key, &encode_stored_row(&new_row))?;
    write_index_entries(tx, ctx, &indexes, table, &new_row, &new_pk)?;
    enforce_parent_change(
        tx,
        ctx,
        table,
        old_row,
        &ParentChange::Update {
            old: old_row,
            new: &new_row,
        },
        depth + 1,
        params,
    )?;
    Ok(())
}

/// 找出所有引用指定表的外键（跨表依赖检测用）。
fn inbound_foreign_keys(tx: &dyn ReadTransaction, table: &str) -> Result<Vec<(Table, ForeignKey)>> {
    let mut inbound = Vec::new();
    for child in catalog::list_tables(tx)? {
        for fk in &child.foreign_keys {
            if fk.referenced_table == table {
                inbound.push((child.clone(), fk.clone()));
            }
        }
    }
    Ok(inbound)
}

// ---------------------------------------------------------------------------
// TRUNCATE 与 ALTER TABLE
// ---------------------------------------------------------------------------

fn truncate(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    tables: &[String],
) -> Result<QueryResult> {
    let mut affected = 0;
    let mut expanded: Vec<String> = Vec::new();
    for name in tables {
        if !expanded.contains(name) {
            expanded.push(name.clone());
        }
        for child in catalog::list_partition_children(tx.as_read(), name)? {
            if !expanded.contains(&child.child) {
                expanded.push(child.child);
            }
        }
    }
    for name in &expanded {
        let table = load_table(tx.as_read(), name)?;
        let name = &table.name;
        require_privilege(tx.as_read(), ctx, &table, Privilege::Truncate)?;
        tx.lock(&table_lock_key(name), true)?;
        let referenced = inbound_foreign_keys(tx.as_read(), name)?
            .into_iter()
            .filter(|(child, _)| &child.name != name)
            .collect::<Vec<_>>();
        if !referenced.is_empty() {
            let names = referenced
                .iter()
                .map(|(child, fk)| format!("{} ({})", child.name, fk.name))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Error::sql(
                "0A000",
                format!("cannot truncate a table referenced in a foreign key constraint: {names}"),
            ));
        }
        for index in catalog::list_indexes(tx.as_read(), Some(name))? {
            delete_all_index_entries(tx, &index.name)?;
        }
        let keys: Vec<Vec<u8>> = tx
            .scan_prefix(&catalog::row_prefix(name))?
            .map(|item| item.map(|(key, _)| key))
            .collect::<std::result::Result<_, _>>()?;
        affected += keys.len() as u64;
        for key in keys {
            tx.delete(&key)?;
        }
        if table.primary_key.is_empty() {
            catalog::put_rowid_counter(tx, name, 0)?;
        }
    }
    Ok(QueryResult {
        affected,
        ..QueryResult::default()
    })
}

fn alter_table(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    name: &str,
    action: AlterTableAction,
    params: &[Value],
) -> Result<QueryResult> {
    let table = load_table(tx.as_read(), name)?;
    tx.lock(&table_lock_key(&table.name), true)?;
    match action {
        AlterTableAction::OwnerTo(role) => set_owner(tx, ctx, table, role),
        _ => {
            require_owner(tx.as_read(), ctx, &table)?;
            alter_table_action(tx, ctx, table, action, params)
        }
    }
}

fn alter_table_action(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    table: Table,
    action: AlterTableAction,
    params: &[Value],
) -> Result<QueryResult> {
    match action {
        AlterTableAction::RenameTable(new_name) => rename_table(tx, table, new_name),
        AlterTableAction::RenameColumn { old, new } => rename_column(tx, table, &old, &new),
        AlterTableAction::RenameConstraint { old, new } => rename_constraint(tx, table, &old, &new),
        AlterTableAction::AddColumn { def, if_not_exists } => {
            add_column(tx, ctx, table, def, if_not_exists, params)
        }
        AlterTableAction::DropColumn {
            name,
            cascade,
            if_exists,
        } => drop_column(tx, table, &name, cascade, if_exists),
        AlterTableAction::SetDefault { column, default } => {
            set_default(tx, table, &column, default)
        }
        AlterTableAction::SetNotNull { column, not_null } => {
            set_not_null(tx, table, &column, not_null)
        }
        AlterTableAction::AddUnique { name, columns } => {
            add_unique_constraint(tx, table, name, columns)
        }
        AlterTableAction::AddCheck {
            name,
            expression,
            not_valid,
        } => add_check_constraint(tx, ctx, table, name, expression, not_valid, params),
        AlterTableAction::AlterColumnType {
            column,
            target,
            using,
        } => alter_column_type(tx, ctx, table, &column, &target, using.as_deref(), params),
        AlterTableAction::Noop(_) => Ok(QueryResult::empty()),
        AlterTableAction::AddForeignKey { def, not_valid } => {
            add_foreign_key(tx, ctx, table, def, not_valid)
        }
        AlterTableAction::AddPrimaryKey { name, columns } => {
            add_primary_key(tx, ctx, table, name, columns)
        }
        AlterTableAction::SetSchema(schema) => set_table_schema(tx, table, schema),
        AlterTableAction::AttachPartition { child, bounds } => {
            attach_partition(tx, ctx, table, child, bounds)
        }
        AlterTableAction::DetachPartition { child } => detach_partition(tx, table, &child),
        AlterTableAction::DropConstraint {
            name,
            if_exists,
            cascade,
        } => drop_constraint(tx, ctx, table, &name, if_exists, cascade),
        AlterTableAction::DropPrimaryKey { cascade } => {
            let name = table.primary_key_constraint_name();
            drop_constraint(tx, ctx, table, &name, false, cascade)
        }
        AlterTableAction::ValidateConstraint(name) => validate_constraint(tx, ctx, table, &name),
        AlterTableAction::OwnerTo(_) => Err(Error::internal(
            "ALTER TABLE ... OWNER TO must be handled before generic actions",
        )),
        AlterTableAction::RowSecurity { enable } => {
            let mut table = table;
            table.row_security = enable;
            if !enable {
                table.force_row_security = false;
            }
            catalog::put_table(tx, &table)?;
            Ok(QueryResult::empty())
        }
        AlterTableAction::ForceRowSecurity { force } => {
            let mut table = table;
            table.row_security = true;
            table.force_row_security = force;
            catalog::put_table(tx, &table)?;
            Ok(QueryResult::empty())
        }
    }
}

fn add_primary_key(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    mut table: Table,
    name: Option<String>,
    columns: Vec<String>,
) -> Result<QueryResult> {
    if !table.primary_key.is_empty() {
        return Err(Error::sql("42P16", "table already has a primary key"));
    }
    if columns.is_empty() {
        return Err(Error::sql(
            "42601",
            "PRIMARY KEY requires at least one column",
        ));
    }
    if catalog::get_partition_key(tx.as_read(), &table.name)?.is_some() {
        return Err(Error::sql(
            "0A000",
            "adding PRIMARY KEY to a partitioned table is not supported",
        ));
    }
    let mut seen = std::collections::HashSet::new();
    let mut indices = Vec::with_capacity(columns.len());
    for column in &columns {
        let Some((index, _)) = table.column(column) else {
            return Err(Error::sql(
                "42703",
                format!(
                    "column \"{column}\" of relation \"{}\" does not exist",
                    table.name
                ),
            ));
        };
        if !seen.insert(index) {
            return Err(Error::sql(
                "42701",
                format!("column \"{column}\" appears twice in primary key constraint"),
            ));
        }
        indices.push(index);
    }

    let old_rows = scan_rows(tx.as_read(), &table)?;
    for index in &indices {
        table.columns[*index].not_null = true;
    }
    table.primary_key = columns.clone();
    let indexes = catalog::list_indexes(tx.as_read(), Some(&table.name))?;

    let mut seen_keys = std::collections::HashSet::new();
    let mut new_rows = Vec::with_capacity(old_rows.len());
    for (old_key, row) in old_rows {
        let new_key = row_key(&table, &row)?;
        if !seen_keys.insert(new_key.clone()) {
            let values = indices
                .iter()
                .map(|index| row[*index].format())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Error::sql(
                "23505",
                format!(
                    "duplicate key value violates unique constraint \"{}\"",
                    table.primary_key_constraint_name()
                ),
            )
            .with_detail(format!(
                "Key ({}) = ({values}) already exists.",
                columns.join(", ")
            )));
        }
        new_rows.push((old_key, new_key, row));
    }

    for (old_key, _, _) in &new_rows {
        tx.delete(old_key)?;
    }
    for index in &indexes {
        delete_all_index_entries(tx, &index.name)?;
    }
    for (_, new_key, row) in &new_rows {
        tx.set(new_key, &encode_stored_row(row))?;
    }
    for (_, new_key, row) in &new_rows {
        let pk = extract_pk(&table, new_key)?;
        check_unique_indexes(tx.as_read(), ctx, &indexes, &table, row, None)?;
        write_index_entries(tx, ctx, &indexes, &table, row, &pk)?;
    }

    catalog::put_table(tx, &table)?;
    catalog::delete_rowid_counter(tx, &table.name)?;
    let _ = name;
    Ok(QueryResult::empty())
}

fn set_table_schema(
    tx: &mut dyn WriteTransaction,
    table: Table,
    schema: String,
) -> Result<QueryResult> {
    ensure_schema(tx.as_read(), &format!("{schema}.x"))?;
    let base = table
        .name
        .rsplit('.')
        .next()
        .unwrap_or(&table.name)
        .to_string();
    let new_name = canonical_relation_name(&format!("{schema}.{base}"));
    move_relation(tx, table, new_name)?;
    Ok(QueryResult::empty())
}

/// `ALTER TABLE ... ALTER COLUMN ... TYPE`：重写行、重建索引。
fn alter_column_type(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    mut table: Table,
    column: &str,
    target: &crate::ast::CastType,
    using: Option<&str>,
    params: &[Value],
) -> Result<QueryResult> {
    let (position, _) = table
        .column(column)
        .ok_or_else(|| Error::sql("42703", format!("column \"{column}\" does not exist")))?;
    let primary_key_change = table.primary_key.iter().any(|name| name == column);
    if primary_key_change {
        if catalog::get_partition_key(tx.as_read(), &table.name)?.is_some() {
            return Err(Error::sql(
                "0A000",
                "changing the type of a partitioned key column is not supported",
            ));
        }
        for (child, fk) in inbound_foreign_keys(tx.as_read(), &table.name)? {
            if child.name != table.name && fk.referenced_columns.iter().any(|name| name == column) {
                return Err(Error::sql(
                    "0A000",
                    "cannot alter type of a primary key column referenced by a foreign key",
                ));
            }
        }
    }
    let old_table = table.clone();
    let using = using.map(crate::parser::parse_expression).transpose()?;
    let using_columns = table_column_meta(&old_table, None);

    table.columns[position].ty = target.ty;
    table.columns[position].declared_type = target.declared.clone();
    table.columns[position].type_modifier = target.modifier;
    let checks = load_checks(&table)?;

    let keys: Vec<Vec<u8>> = tx
        .scan_prefix(&catalog::row_prefix(&table.name))?
        .map(|item| item.map(|(key, _)| key))
        .collect::<std::result::Result<_, _>>()?;
    let mut rows = Vec::with_capacity(keys.len());
    let mut new_keys = std::collections::HashSet::new();
    for key in &keys {
        let Some(bytes) = tx.get(key)? else {
            continue;
        };
        let mut row = decode_stored_row(&old_table, &bytes)?;
        let value = if let Some(expression) = &using {
            let env = Env {
                columns: &using_columns,
                row: &row,
                outer: None,
            };
            let value = eval(expression, &env, ctx, params)?;
            cast(value, target.ty)?
        } else {
            cast(row[position].clone(), target.ty)?
        };
        row[position] = enforce_declared_write(value, &target.declared, target.modifier)?;
        validate_row(&table, &row)?;
        evaluate_checks(&table, &checks, &row, ctx, params)?;
        let new_key = if primary_key_change {
            let new_key = row_key(&table, &row)?;
            if !new_keys.insert(new_key.clone()) {
                return Err(Error::sql(
                    "23505",
                    format!(
                        "duplicate key value violates unique constraint \"{}\"",
                        table.primary_key_constraint_name()
                    ),
                ));
            }
            new_key
        } else {
            key.clone()
        };
        rows.push((key.clone(), new_key, row));
    }

    for (old_key, _, _) in &rows {
        tx.delete(old_key)?;
    }
    for (_, new_key, row) in &rows {
        tx.set(new_key, &encode_stored_row(row))?;
    }

    let indexes = catalog::list_indexes(tx.as_read(), Some(&table.name))?;
    for index in &indexes {
        delete_all_index_entries(tx, &index.name)?;
    }
    for (_, new_key, row) in &rows {
        let pk = extract_pk(&table, new_key)?;
        check_unique_indexes(tx.as_read(), ctx, &indexes, &table, row, None)?;
        write_index_entries(tx, ctx, &indexes, &table, row, &pk)?;
    }
    catalog::put_table(tx, &table)?;
    Ok(QueryResult::empty())
}

/// 服务端文件 COPY（文本格式）；需要超级用户。
#[allow(clippy::too_many_arguments)]
fn copy_file(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    table_name: &str,
    columns: &[String],
    to: bool,
    path: &str,
    options: &crate::copy::CopyOptions,
    params: &[Value],
) -> Result<QueryResult> {
    let table = load_table(tx.as_read(), table_name)?;
    if !ctx.is_superuser(tx.as_read())? {
        return Err(Error::sql(
            "42501",
            "permission denied to COPY to/from a file",
        ));
    }
    let targets: Vec<usize> = if columns.is_empty() {
        (0..table.columns.len()).collect()
    } else {
        columns
            .iter()
            .map(|name| {
                table
                    .column(name)
                    .map(|(index, _)| index)
                    .ok_or_else(|| Error::sql("42703", format!("column \"{name}\" does not exist")))
            })
            .collect::<Result<_>>()?
    };
    if to {
        require_privilege(tx.as_read(), ctx, &table, Privilege::Select)?;
        let mut output = String::new();
        if options.header {
            let fields = targets
                .iter()
                .map(|index| Some(table.columns[*index].name.clone()))
                .collect::<Vec<_>>();
            output.push_str(&write_copy_line(&fields, options));
            output.push('\n');
        }
        let mut count = 0u64;
        for (_, row) in scan_rows_with_partitions(tx.as_read(), &table)? {
            let fields = targets
                .iter()
                .map(|index| {
                    if row[*index].is_null() {
                        None
                    } else {
                        Some(row[*index].format())
                    }
                })
                .collect::<Vec<_>>();
            output.push_str(&write_copy_line(&fields, options));
            output.push('\n');
            count += 1;
        }
        std::fs::write(path, output).map_err(|error| {
            Error::sql(
                "58P01",
                format!("could not write COPY file \"{path}\": {error}"),
            )
        })?;
        return Ok(QueryResult {
            affected: count,
            ..QueryResult::empty()
        });
    }
    require_privilege(tx.as_read(), ctx, &table, Privilege::Insert)?;
    let content = std::fs::read_to_string(path).map_err(|error| {
        Error::sql(
            "58P01",
            format!("could not open COPY file \"{path}\": {error}"),
        )
    })?;
    let records = match options.format {
        crate::copy::CopyFormat::Csv => crate::copy::parse_csv(&content, options)?,
        crate::copy::CopyFormat::Text => content
            .lines()
            .filter(|line| *line != "\\.")
            .map(|line| crate::copy::parse_text_line(line, options))
            .collect(),
    };
    let rows = if options.header {
        records.into_iter().skip(1).collect()
    } else {
        records
    };
    // 逐行走正规 INSERT 路径：约束、索引、触发器、声明类型校验都不必重复实现。
    let column_names = if columns.is_empty() {
        None
    } else {
        Some(columns.to_vec())
    };
    let mut inserted = 0u64;
    for fields in rows {
        if fields.len() != targets.len() {
            return Err(Error::sql(
                "22P04",
                format!(
                    "extra or missing columns: expected {}, got {}",
                    targets.len(),
                    fields.len()
                ),
            ));
        }
        let expressions: Vec<Expr> = fields
            .into_iter()
            .map(|field| {
                Expr::Literal(match field {
                    Some(text) => Value::Text(text),
                    None => Value::Null,
                })
            })
            .collect();
        insert(
            tx,
            ctx,
            table_name,
            column_names.as_deref(),
            &[expressions],
            None,
            None,
            &[],
            None,
            params,
        )?;
        inserted += 1;
    }
    Ok(QueryResult {
        affected: inserted,
        ..QueryResult::empty()
    })
}

/// 按格式输出一行（不含换行）。
fn write_copy_line(fields: &[Option<String>], options: &crate::copy::CopyOptions) -> String {
    match options.format {
        crate::copy::CopyFormat::Csv => crate::copy::write_csv_line(fields, options),
        crate::copy::CopyFormat::Text => crate::copy::write_text_line(fields, options),
    }
}

fn move_key_prefix(
    tx: &mut dyn WriteTransaction,
    old_prefix: &[u8],
    new_prefix: &[u8],
) -> Result<()> {
    if old_prefix == new_prefix {
        return Ok(());
    }
    let entries: Vec<(Vec<u8>, Vec<u8>)> = tx
        .scan_prefix(old_prefix)?
        .collect::<std::result::Result<_, _>>()?;
    for (key, value) in entries {
        let suffix = key
            .strip_prefix(old_prefix)
            .ok_or_else(|| Error::internal("key does not match prefix"))?;
        let mut new_key = new_prefix.to_vec();
        new_key.extend_from_slice(suffix);
        tx.set(&new_key, &value)?;
        tx.delete(&key)?;
    }
    Ok(())
}

fn move_relation_comments(tx: &mut dyn WriteTransaction, old: &str, new: &str) -> Result<()> {
    let old_dot = format!("{old}.");
    for (object, text) in catalog::list_comments(tx.as_read())? {
        let Some((kind, rest)) = object.split_once(':') else {
            continue;
        };
        let updated = if rest == old {
            format!("{kind}:{new}")
        } else if let Some(suffix) = rest.strip_prefix(&old_dot) {
            format!("{kind}:{new}.{suffix}")
        } else {
            continue;
        };
        catalog::delete_comment(tx, &object)?;
        catalog::put_comment(tx, &updated, &text)?;
    }
    Ok(())
}

/// 把一个表/索引/序列附属对象整体搬到新名字；调用者负责校验目标名。
fn move_relation(tx: &mut dyn WriteTransaction, mut table: Table, new_name: String) -> Result<()> {
    let old_name = table.name.clone();
    if new_name == old_name {
        return Ok(());
    }
    if catalog::get_table(tx.as_read(), &new_name)?.is_some()
        || catalog::get_view(tx.as_read(), &new_name)?.is_some()
        || catalog::get_materialized_view(tx.as_read(), &new_name)?.is_some()
    {
        return Err(Error::sql(
            "42P07",
            format!("relation \"{new_name}\" already exists"),
        ));
    }

    move_key_prefix(
        tx,
        &catalog::row_prefix(&old_name),
        &catalog::row_prefix(&new_name),
    )?;

    if let Some(counter) = catalog::get_rowid_counter(tx.as_read(), &old_name)? {
        catalog::put_rowid_counter(tx, &new_name, counter)?;
        catalog::delete_rowid_counter(tx, &old_name)?;
    }
    if let Some(stats) = catalog::get_stats(tx.as_read(), &old_name)? {
        catalog::put_stats(tx, &new_name, &stats)?;
        catalog::delete_stats(tx, &old_name)?;
    }

    for mut index in catalog::list_indexes(tx.as_read(), Some(&old_name))? {
        let base = index.name.rsplit('.').next().unwrap_or(&index.name);
        let new_index = relation_name_in_schema(&new_name, base);
        if new_index != index.name {
            move_key_prefix(
                tx,
                &catalog::index_data_prefix(&index.name),
                &catalog::index_data_prefix(&new_index),
            )?;
            catalog::drop_index(tx, &index.name)?;
        }
        index.name = new_index;
        index.table = new_name.clone();
        catalog::put_index(tx, &index)?;
    }

    for mut grant in catalog::list_grants(tx.as_read(), Some(&old_name))? {
        catalog::delete_grant(tx, &old_name, &grant.grantee)?;
        grant.table = new_name.clone();
        catalog::put_grant(tx, &grant)?;
    }
    for mut trigger in catalog::list_triggers(tx.as_read(), Some(&old_name))? {
        catalog::drop_trigger(tx, &old_name, &trigger.name)?;
        trigger.table = new_name.clone();
        catalog::create_trigger(tx, &trigger)?;
    }

    if let Some(mut key) = catalog::get_partition_key(tx.as_read(), &old_name)? {
        catalog::drop_partition_key(tx, &old_name)?;
        key.table = new_name.clone();
        catalog::put_partition_key(tx, &key)?;
    }
    if let Some(mut child) = catalog::get_partition_child(tx.as_read(), &old_name)? {
        catalog::drop_partition_child(tx, &old_name)?;
        child.child = new_name.clone();
        if child.parent == old_name {
            child.parent = new_name.clone();
        }
        catalog::put_partition_child(tx, &child)?;
    }

    move_relation_comments(tx, &old_name, &new_name)?;

    for (child, fk) in inbound_foreign_keys(tx.as_read(), &old_name)? {
        if child.name == old_name {
            continue;
        }
        let mut updated = child;
        for item in &mut updated.foreign_keys {
            if item.name == fk.name {
                item.referenced_table = new_name.clone();
            }
        }
        catalog::put_table(tx, &updated)?;
    }

    table.name = new_name.clone();
    for fk in &mut table.foreign_keys {
        if fk.referenced_table == old_name {
            fk.referenced_table = new_name.clone();
        }
    }
    catalog::put_table(tx, &table)?;
    catalog::drop_table(tx, &old_name)?;
    Ok(())
}

fn rename_table(
    tx: &mut dyn WriteTransaction,
    table: Table,
    new_name: String,
) -> Result<QueryResult> {
    move_relation(tx, table, new_name)?;
    Ok(QueryResult::empty())
}

fn rename_column(
    tx: &mut dyn WriteTransaction,
    mut table: Table,
    old: &str,
    new: &str,
) -> Result<QueryResult> {
    let (index, _) = table.column(old).ok_or_else(|| {
        Error::sql(
            "42703",
            format!(
                "column \"{old}\" of relation \"{}\" does not exist",
                table.name
            ),
        )
    })?;
    if table.column(new).is_some() {
        return Err(Error::sql(
            "42701",
            format!(
                "column \"{new}\" of relation \"{}\" already exists",
                table.name
            ),
        ));
    }

    table.columns[index].name = new.to_string();
    if let Some(default) = table.columns[index].default.clone() {
        table.columns[index].default = Some(rewrite_identifiers(&default, old, new)?);
    }
    for column in &mut table.primary_key {
        if column == old {
            *column = new.to_string();
        }
    }
    for constraint in &mut table.unique_constraints {
        for column in &mut constraint.columns {
            if column == old {
                *column = new.to_string();
            }
        }
    }
    for check in &mut table.checks {
        check.expression = rewrite_identifiers(&check.expression, old, new)?;
    }
    for fk in &mut table.foreign_keys {
        for column in &mut fk.columns {
            if column == old {
                *column = new.to_string();
            }
        }
        if fk.referenced_table == table.name {
            for column in &mut fk.referenced_columns {
                if column == old {
                    *column = new.to_string();
                }
            }
        }
    }
    for (child, fk) in inbound_foreign_keys(tx.as_read(), &table.name)? {
        if child.name == table.name {
            continue;
        }
        let mut updated = child;
        for item in &mut updated.foreign_keys {
            if item.name == fk.name {
                for column in &mut item.referenced_columns {
                    if column == old {
                        *column = new.to_string();
                    }
                }
            }
        }
        catalog::put_table(tx, &updated)?;
    }

    for mut index in catalog::list_indexes(tx.as_read(), Some(&table.name))? {
        let mut changed = false;
        for column in &mut index.columns {
            if column.name == old {
                column.name = new.to_string();
                changed = true;
            }
        }
        if changed {
            catalog::put_index(tx, &index)?;
        }
    }

    catalog::put_table(tx, &table)?;
    catalog::delete_stats(tx, &table.name)?;
    Ok(QueryResult::empty())
}

fn add_column(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    mut table: Table,
    def: ColumnDef,
    if_not_exists: bool,
    params: &[Value],
) -> Result<QueryResult> {
    if table.column(&def.name).is_some() {
        if if_not_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42701",
            format!(
                "column \"{}\" of relation \"{}\" already exists",
                def.name, table.name
            ),
        ));
    }
    let column_name = def.name.clone();
    let primary = def.primary;
    let unique = def.unique;
    if primary && !table.primary_key.is_empty() {
        return Err(Error::sql("42P16", "table already has a primary key"));
    }
    let mut def = def;
    if primary {
        def.not_null = true;
    }

    let resolved = resolve_column_type(tx.as_read(), &def)?;
    for (index, expression) in resolved.checks.iter().enumerate() {
        table.checks.push(CheckConstraint {
            name: format!("{}_{}_domain_check{}", table.name, def.name, index),
            expression: expression.clone(),
            validated: true,
        });
    }
    let def = ColumnDef {
        ty: resolved.ty,
        default: resolved.default.clone(),
        not_null: resolved.not_null,
        ..def
    };
    let def = ColumnDef {
        type_name: None,
        ..def
    };
    let rows = scan_rows(tx.as_read(), &table)?;
    if def.not_null && def.default.is_none() && !rows.is_empty() {
        return Err(Error::sql(
            "23502",
            format!(
                "column \"{}\" of relation \"{}\" contains null values",
                def.name, table.name
            ),
        ));
    }

    let fill = match &def.default {
        Some(text) => {
            let expression = crate::parser::parse_expression(text)?;
            let env = Env {
                columns: &[],
                row: &[],
                outer: None,
            };
            Some(enforce_declared_write(
                coerce(eval(&expression, &env, ctx, params)?, def.ty, &def.name)?,
                &def.declared_type,
                def.type_modifier,
            )?)
        }
        None => None,
    };

    let fill = fill.unwrap_or(Value::Null);
    for (key, mut values) in rows {
        values.push(fill.clone());
        tx.set(&key, &encode_stored_row(&values))?;
    }

    table.columns.push(catalog::Column {
        sequence: None,
        name: def.name,
        ty: def.ty,
        not_null: def.not_null,
        default: def.default,
        generated: def.generated,
        type_ref: resolved.type_ref,
        declared_type: def.declared_type,
        type_modifier: def.type_modifier,
    });
    catalog::put_table(tx, &table)?;
    catalog::delete_stats(tx, &table.name)?;
    if primary {
        add_primary_key(tx, ctx, table, None, vec![column_name])?;
    } else if unique {
        add_unique_constraint(tx, table, None, vec![column_name])?;
    }
    Ok(QueryResult::empty())
}

fn drop_column(
    tx: &mut dyn WriteTransaction,
    mut table: Table,
    name: &str,
    cascade: bool,
    if_exists: bool,
) -> Result<QueryResult> {
    let Some((index, _)) = table.column(name) else {
        if if_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42703",
            format!(
                "column \"{name}\" of relation \"{}\" does not exist",
                table.name
            ),
        ));
    };
    if table.primary_key.iter().any(|column| column == name) {
        return Err(Error::sql(
            "2BP01",
            format!(
                "cannot drop column \"{name}\" of relation \"{}\" because it is part of the primary key",
                table.name
            ),
        ));
    }
    if table.columns.len() == 1 {
        return Err(Error::sql(
            "42601",
            format!("cannot drop the only column of relation \"{}\"", table.name),
        ));
    }

    let indexes = catalog::list_indexes(tx.as_read(), Some(&table.name))?;
    let mut dependents: Vec<String> = Vec::new();
    for constraint in &table.unique_constraints {
        if constraint.columns.iter().any(|column| column == name) {
            dependents.push(format!("constraint \"{}\"", constraint.name));
        }
    }
    for idx in &indexes {
        if idx.columns.iter().any(|column| column.name == name) {
            dependents.push(format!("index \"{}\"", idx.name));
        }
    }
    for check in &table.checks {
        if expression_references(&check.expression, name)? {
            dependents.push(format!("constraint \"{}\"", check.name));
        }
    }
    for fk in &table.foreign_keys {
        let touches_child = fk.columns.iter().any(|column| column == name);
        let touches_parent = fk.referenced_table == table.name
            && fk.referenced_columns.iter().any(|column| column == name);
        if touches_child || touches_parent {
            dependents.push(format!("constraint \"{}\"", fk.name));
        }
    }
    let inbound = inbound_foreign_keys(tx.as_read(), &table.name)?
        .into_iter()
        .filter(|(child, fk)| {
            child.name != table.name && fk.referenced_columns.iter().any(|column| column == name)
        })
        .collect::<Vec<_>>();
    for (child, fk) in &inbound {
        dependents.push(format!(
            "constraint \"{}\" on table \"{}\"",
            fk.name, child.name
        ));
    }
    if !dependents.is_empty() && !cascade {
        return Err(Error::sql(
            "2BP01",
            format!(
                "cannot drop column \"{name}\" of relation \"{}\" because other objects depend on it: {}; use DROP COLUMN ... CASCADE",
                table.name,
                dependents.join(", ")
            ),
        ));
    }

    if cascade {
        for idx in indexes {
            if idx.columns.iter().any(|column| column.name == name) {
                delete_all_index_entries(tx, &idx.name)?;
                catalog::drop_index(tx, &idx.name)?;
            }
        }
        let mut kept = Vec::new();
        for mut constraint in table.unique_constraints.drain(..) {
            constraint.columns.retain(|column| column != name);
            if !constraint.columns.is_empty() {
                kept.push(constraint);
            }
        }
        table.unique_constraints = kept;
        let mut checks = Vec::new();
        for check in table.checks.drain(..) {
            if !expression_references(&check.expression, name)? {
                checks.push(check);
            }
        }
        table.checks = checks;
        table.foreign_keys.retain(|fk| {
            !fk.columns.iter().any(|column| column == name)
                && !fk.referenced_columns.iter().any(|column| column == name)
        });
        for (child, fk) in inbound {
            if child.name == table.name {
                continue;
            }
            let mut updated = child;
            updated.foreign_keys.retain(|item| item.name != fk.name);
            catalog::put_table(tx, &updated)?;
        }
    }

    let rows = scan_rows(tx.as_read(), &table)?;
    for (key, mut values) in rows {
        values.remove(index);
        tx.set(&key, &encode_stored_row(&values))?;
    }

    table.columns.remove(index);
    catalog::put_table(tx, &table)?;
    catalog::delete_stats(tx, &table.name)?;
    Ok(QueryResult::empty())
}

fn set_default(
    tx: &mut dyn WriteTransaction,
    mut table: Table,
    column: &str,
    default: Option<String>,
) -> Result<QueryResult> {
    let (index, _) = table.column(column).ok_or_else(|| {
        Error::sql(
            "42703",
            format!(
                "column \"{column}\" of relation \"{}\" does not exist",
                table.name
            ),
        )
    })?;
    if let Some(text) = &default {
        crate::parser::parse_expression(text)?;
    }
    table.columns[index].default = default;
    catalog::put_table(tx, &table)?;
    Ok(QueryResult::empty())
}

fn set_not_null(
    tx: &mut dyn WriteTransaction,
    mut table: Table,
    column: &str,
    not_null: bool,
) -> Result<QueryResult> {
    let (index, _) = table.column(column).ok_or_else(|| {
        Error::sql(
            "42703",
            format!(
                "column \"{column}\" of relation \"{}\" does not exist",
                table.name
            ),
        )
    })?;
    if not_null {
        for (_, values) in scan_rows(tx.as_read(), &table)? {
            if values[index].is_null() {
                return Err(Error::sql(
                    "23502",
                    format!(
                        "column \"{column}\" of relation \"{}\" contains null values",
                        table.name
                    ),
                ));
            }
        }
    }
    table.columns[index].not_null = not_null;
    catalog::put_table(tx, &table)?;
    Ok(QueryResult::empty())
}

fn add_unique_constraint(
    tx: &mut dyn WriteTransaction,
    mut table: Table,
    name: Option<String>,
    columns: Vec<String>,
) -> Result<QueryResult> {
    let mut indices = Vec::with_capacity(columns.len());
    for column in &columns {
        let (index, _) = table.column(column).ok_or_else(|| {
            Error::sql(
                "42703",
                format!(
                    "column \"{column}\" of relation \"{}\" does not exist",
                    table.name
                ),
            )
        })?;
        indices.push(index);
    }
    let constraint_name =
        name.unwrap_or_else(|| format!("{}_{}_key", table.name, columns.join("_")));
    if table
        .unique_constraints
        .iter()
        .any(|constraint| constraint.name == constraint_name)
    {
        return Err(Error::sql(
            "42710",
            format!(
                "constraint \"{constraint_name}\" of relation \"{}\" already exists",
                table.name
            ),
        ));
    }

    let probe = Index {
        predicate: None,
        name: String::new(),
        table: table.name.clone(),
        columns: columns
            .iter()
            .map(|name| CatalogIndexColumn {
                name: name.clone(),
                desc: false,
            })
            .collect(),
        unique: true,
    };
    let mut seen: std::collections::HashSet<Vec<u8>> = std::collections::HashSet::new();
    for (_, values) in scan_rows(tx.as_read(), &table)? {
        if indices.iter().any(|index| values[*index].is_null()) {
            continue;
        }
        let encoded = encode_index_values(&probe, &table, &values)?;
        if !seen.insert(encoded) {
            return Err(Error::sql(
                "23505",
                format!("duplicate key value violates unique constraint \"{constraint_name}\""),
            ));
        }
    }

    table.unique_constraints.push(UniqueConstraint {
        name: constraint_name,
        columns,
    });
    catalog::put_table(tx, &table)?;
    Ok(QueryResult::empty())
}

fn add_check_constraint(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    mut table: Table,
    name: Option<String>,
    expression: String,
    not_valid: bool,
    params: &[Value],
) -> Result<QueryResult> {
    let parsed = crate::parser::parse_expression(&expression)?;
    let constraint_name =
        name.unwrap_or_else(|| format!("{}_check{}", table.name, table.checks.len() + 1));
    if table
        .checks
        .iter()
        .any(|check| check.name == constraint_name)
    {
        return Err(Error::sql(
            "42710",
            format!(
                "constraint \"{constraint_name}\" of relation \"{}\" already exists",
                table.name
            ),
        ));
    }
    let columns: Vec<ColumnMeta> = table
        .columns
        .iter()
        .map(|column| ColumnMeta {
            qualifier: None,
            name: column.name.clone(),
            ty: column.ty,
            declared: DeclaredColumn::default(),
        })
        .collect();
    if !not_valid {
        for (_, values) in scan_rows(tx.as_read(), &table)? {
            let env = Env {
                columns: &columns,
                row: &values,
                outer: None,
            };
            if eval(&parsed, &env, ctx, params)?.truth() == Some(false) {
                return Err(Error::sql(
                    "23514",
                    format!("new row violates check constraint \"{constraint_name}\""),
                ));
            }
        }
    }
    table.checks.push(CheckConstraint {
        name: constraint_name,
        expression,
        validated: !not_valid,
    });
    catalog::put_table(tx, &table)?;
    Ok(QueryResult::empty())
}

fn add_foreign_key(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    table: Table,
    def: ForeignDef,
    not_valid: bool,
) -> Result<QueryResult> {
    let name = def
        .name
        .clone()
        .unwrap_or_else(|| format!("{}_{}_fkey", table.name, def.columns.join("_")));
    if table.foreign_keys.iter().any(|fk| fk.name == name)
        || table.unique_constraints.iter().any(|c| c.name == name)
        || table.checks.iter().any(|c| c.name == name)
        || table.primary_key_constraint_name() == name
    {
        return Err(Error::sql(
            "42710",
            format!(
                "constraint \"{name}\" of relation \"{}\" already exists",
                table.name
            ),
        ));
    }
    let mut def = def;
    def.name = Some(name);
    let mut foreign_keys = build_foreign_keys(tx.as_read(), ctx, &table, vec![def])?;
    for fk in &mut foreign_keys {
        fk.validated = !not_valid;
    }
    let mut candidate = table.clone();
    candidate.foreign_keys.extend(foreign_keys);
    if !not_valid {
        // 已有行必须满足新外键。
        for (_, values) in scan_rows(tx.as_read(), &table)? {
            check_outgoing_foreign_keys(tx.as_read(), &candidate, &values)?;
        }
    }
    catalog::put_table(tx, &candidate)?;
    Ok(QueryResult::empty())
}

fn drop_primary_key(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    mut table: Table,
    name: &str,
    cascade: bool,
) -> Result<QueryResult> {
    let primary_key = table.primary_key.clone();
    let inbound = inbound_foreign_keys(tx.as_read(), &table.name)?;
    let mut blocking = Vec::new();
    for (child, fk) in inbound {
        if child.name != table.name && same_column_set(&fk.referenced_columns, &primary_key) {
            blocking.push((child, fk));
        }
    }
    if !blocking.is_empty() {
        if !cascade {
            return Err(Error::sql(
                "2BP01",
                format!(
                    "cannot drop constraint \"{name}\" of relation \"{}\" because other objects depend on it",
                    table.name
                ),
            ));
        }
        for (mut child, fk) in blocking {
            child.foreign_keys.retain(|item| item.name != fk.name);
            catalog::put_table(tx, &child)?;
        }
    }

    let old_rows = scan_rows(tx.as_read(), &table)?;
    table.primary_key.clear();
    let indexes = catalog::list_indexes(tx.as_read(), Some(&table.name))?;
    let mut new_rows = Vec::with_capacity(old_rows.len());
    let mut rowid = 0i64;
    for (old_key, row) in old_rows {
        rowid = rowid
            .checked_add(1)
            .ok_or_else(|| Error::sql("22003", "rowid exhausted"))?;
        let new_key = row_key_from_rowid(&table, rowid);
        new_rows.push((old_key, new_key, row));
    }
    for (old_key, _, _) in &new_rows {
        tx.delete(old_key)?;
    }
    for index in &indexes {
        delete_all_index_entries(tx, &index.name)?;
    }
    for (_, new_key, row) in &new_rows {
        tx.set(new_key, &encode_stored_row(row))?;
    }
    for (_, new_key, row) in &new_rows {
        let pk = extract_pk(&table, new_key)?;
        check_unique_indexes(tx.as_read(), ctx, &indexes, &table, row, None)?;
        write_index_entries(tx, ctx, &indexes, &table, row, &pk)?;
    }
    catalog::put_rowid_counter(tx, &table.name, rowid)?;
    catalog::put_table(tx, &table)?;
    catalog::delete_stats(tx, &table.name)?;
    Ok(QueryResult::empty())
}

fn rename_constraint(
    tx: &mut dyn WriteTransaction,
    mut table: Table,
    old: &str,
    new: &str,
) -> Result<QueryResult> {
    if old == new {
        return Ok(QueryResult::empty());
    }
    if table.primary_key_constraint_name() == old {
        return Err(Error::sql(
            "0A000",
            "renaming a primary key constraint is not supported",
        ));
    }
    let exists = table
        .unique_constraints
        .iter()
        .any(|constraint| constraint.name == old)
        || table.checks.iter().any(|check| check.name == old)
        || table.foreign_keys.iter().any(|fk| fk.name == old);
    if !exists {
        return Err(Error::sql(
            "42704",
            format!(
                "constraint \"{old}\" of relation \"{}\" does not exist",
                table.name
            ),
        ));
    }
    let new_exists = table.primary_key_constraint_name() == new
        || table
            .unique_constraints
            .iter()
            .any(|constraint| constraint.name == new)
        || table.checks.iter().any(|check| check.name == new)
        || table.foreign_keys.iter().any(|fk| fk.name == new);
    if new_exists {
        return Err(Error::sql(
            "42710",
            format!(
                "constraint \"{new}\" for relation \"{}\" already exists",
                table.name
            ),
        ));
    }
    for constraint in &mut table.unique_constraints {
        if constraint.name == old {
            constraint.name = new.to_string();
        }
    }
    for check in &mut table.checks {
        if check.name == old {
            check.name = new.to_string();
        }
    }
    for fk in &mut table.foreign_keys {
        if fk.name == old {
            fk.name = new.to_string();
        }
    }
    catalog::put_table(tx, &table)?;
    Ok(QueryResult::empty())
}

fn validate_constraint(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    mut table: Table,
    name: &str,
) -> Result<QueryResult> {
    if let Some(position) = table.checks.iter().position(|check| check.name == name) {
        if table.checks[position].validated {
            return Ok(QueryResult::empty());
        }
        let parsed = crate::parser::parse_expression(&table.checks[position].expression)?;
        let columns: Vec<ColumnMeta> = table
            .columns
            .iter()
            .map(|column| ColumnMeta {
                qualifier: None,
                name: column.name.clone(),
                ty: column.ty,
                declared: DeclaredColumn::default(),
            })
            .collect();
        for (_, values) in scan_rows(tx.as_read(), &table)? {
            let env = Env {
                columns: &columns,
                row: &values,
                outer: None,
            };
            if eval(&parsed, &env, ctx, &[])?.truth() == Some(false) {
                return Err(Error::sql(
                    "23514",
                    format!("check constraint \"{name}\" is violated by some row"),
                ));
            }
        }
        table.checks[position].validated = true;
        catalog::put_table(tx, &table)?;
        return Ok(QueryResult::empty());
    }
    if let Some(position) = table.foreign_keys.iter().position(|fk| fk.name == name) {
        if table.foreign_keys[position].validated {
            return Ok(QueryResult::empty());
        }
        let mut probe = table.clone();
        let fk = table.foreign_keys[position].clone();
        probe.foreign_keys = vec![fk];
        for (_, values) in scan_rows(tx.as_read(), &table)? {
            check_outgoing_foreign_keys(tx.as_read(), &probe, &values)?;
        }
        table.foreign_keys[position].validated = true;
        catalog::put_table(tx, &table)?;
        return Ok(QueryResult::empty());
    }
    Err(Error::sql(
        "42704",
        format!(
            "constraint \"{name}\" of relation \"{}\" does not exist",
            table.name
        ),
    ))
}

fn drop_constraint(
    tx: &mut dyn WriteTransaction,
    ctx: &mut ExecContext,
    mut table: Table,
    name: &str,
    if_exists: bool,
    cascade: bool,
) -> Result<QueryResult> {
    if table.primary_key_constraint_name() == name {
        return drop_primary_key(tx, ctx, table, name, cascade);
    }
    if let Some(position) = table
        .unique_constraints
        .iter()
        .position(|constraint| constraint.name == name)
    {
        let columns = table.unique_constraints[position].columns.clone();
        let inbound = inbound_foreign_keys(tx.as_read(), &table.name)?;
        let mut blocking = Vec::new();
        for (child, fk) in &inbound {
            if same_column_set(&fk.referenced_columns, &columns) {
                blocking.push((child.clone(), fk.clone()));
            }
        }
        if !blocking.is_empty() {
            if !cascade {
                return Err(Error::sql(
                    "2BP01",
                    format!(
                        "cannot drop constraint \"{name}\" of relation \"{}\" because other objects depend on it",
                        table.name
                    ),
                ));
            }
            for (mut child, fk) in blocking {
                child.foreign_keys.retain(|item| item.name != fk.name);
                catalog::put_table(tx, &child)?;
            }
        }
        table.unique_constraints.remove(position);
        catalog::put_table(tx, &table)?;
        return Ok(QueryResult::empty());
    }
    if let Some(position) = table.foreign_keys.iter().position(|fk| fk.name == name) {
        table.foreign_keys.remove(position);
        catalog::put_table(tx, &table)?;
        return Ok(QueryResult::empty());
    }
    if let Some(position) = table.checks.iter().position(|check| check.name == name) {
        table.checks.remove(position);
        catalog::put_table(tx, &table)?;
        return Ok(QueryResult::empty());
    }
    if if_exists {
        return Ok(QueryResult::empty());
    }
    Err(Error::sql(
        "42704",
        format!(
            "constraint \"{name}\" of relation \"{}\" does not exist",
            table.name
        ),
    ))
}

fn referential_name(tag: char) -> &'static str {
    match tag {
        'r' => "RESTRICT",
        'c' => "CASCADE",
        'n' => "SET NULL",
        'd' => "SET DEFAULT",
        _ => "NO ACTION",
    }
}

/// 只重写与列名匹配的标识符 token，保留字符串字面量、注释与空白。
fn rewrite_identifiers(sql: &str, old: &str, new: &str) -> Result<String> {
    let tokens = crate::lexer::lex(sql)?;
    let quoted = format!("\"{}\"", new.replace('"', "\"\""));
    let replacement_text = if needs_quoting(new) {
        quoted.as_str()
    } else {
        new
    };
    let mut out = String::with_capacity(sql.len());
    let mut last = 0usize;
    for token in &tokens {
        let length = match &token.kind {
            crate::lexer::TokenKind::Word(word) if word.eq_ignore_ascii_case(old) => word.len(),
            crate::lexer::TokenKind::QuotedIdent(word) if word == old => {
                quoted_ident_len(sql, token.pos)
            }
            _ => continue,
        };
        if token.pos < last || token.pos + length > sql.len() {
            continue;
        }
        out.push_str(&sql[last..token.pos]);
        out.push_str(replacement_text);
        last = token.pos + length;
    }
    out.push_str(&sql[last..]);
    Ok(out)
}

fn needs_quoting(ident: &str) -> bool {
    if ident.is_empty() || ident.starts_with(|ch: char| ch.is_ascii_digit()) {
        return true;
    }
    if !ident
        .chars()
        .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
    {
        return true;
    }
    matches!(
        ident,
        "select" | "from" | "where" | "table" | "and" | "or" | "not" | "null"
    )
}

fn quoted_ident_len(sql: &str, pos: usize) -> usize {
    let bytes = sql.as_bytes();
    let mut index = pos + 1;
    while index < bytes.len() {
        if bytes[index] == b'"' {
            if bytes.get(index + 1) == Some(&b'"') {
                index += 2;
                continue;
            }
            return index + 1 - pos;
        }
        index += 1;
    }
    sql.len() - pos
}

/// 判断表达式文本是否引用了某个列（按标识符 token 判断，不受字符串字面量影响）。
fn expression_references(sql: &str, column: &str) -> Result<bool> {
    for token in crate::lexer::lex(sql)? {
        match &token.kind {
            crate::lexer::TokenKind::Word(word) if word.eq_ignore_ascii_case(column) => {
                return Ok(true)
            }
            crate::lexer::TokenKind::QuotedIdent(word) if word == column => return Ok(true),
            _ => {}
        }
    }
    Ok(false)
}

fn drop_table(
    tx: &mut dyn WriteTransaction,
    ctx: &ExecContext,
    name: &str,
    if_exists: bool,
    cascade: bool,
) -> Result<QueryResult> {
    let Some(name) = resolve_relation_read(tx.as_read(), name)? else {
        if if_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42P01",
            format!("relation \"{name}\" does not exist"),
        ));
    };
    if let Some(table) = catalog::get_table(tx.as_read(), &name)? {
        require_owner(tx.as_read(), ctx, &table)?;
    }
    if catalog::get_table(tx.as_read(), &name)?.is_none() {
        if if_exists {
            return Ok(QueryResult::empty());
        }
        return Err(Error::sql(
            "42P01",
            format!("relation \"{name}\" does not exist"),
        ));
    }
    let partitions = catalog::list_partition_children(tx.as_read(), &name)?;
    if !partitions.is_empty() {
        if !cascade {
            return Err(Error::sql(
                "2BP01",
                format!(
                    "cannot drop table \"{name}\" because it has {} partitions; use DROP TABLE ... CASCADE",
                    partitions.len()
                ),
            ));
        }
        for partition in partitions {
            drop_table(tx, ctx, &partition.child, true, true)?;
        }
    }
    let inbound = inbound_foreign_keys(tx.as_read(), &name)?
        .into_iter()
        .filter(|(child, _)| child.name != name)
        .collect::<Vec<_>>();
    if !inbound.is_empty() {
        if !cascade {
            let names = inbound
                .iter()
                .map(|(child, fk)| format!("{} ({})", child.name, fk.name))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Error::sql(
                "2BP01",
                format!(
                    "cannot drop table \"{name}\" because other objects depend on it: {names}; use DROP TABLE ... CASCADE"
                ),
            ));
        }
        for (mut child, fk) in inbound {
            child.foreign_keys.retain(|item| item.name != fk.name);
            catalog::put_table(tx, &child)?;
        }
    }
    for index in catalog::list_indexes(tx.as_read(), Some(&name))? {
        delete_all_index_entries(tx, &index.name)?;
        catalog::drop_index(tx, &index.name)?;
    }
    let keys: Vec<Vec<u8>> = tx
        .scan_prefix(&catalog::row_prefix(&name))?
        .map(|item| item.map(|(key, _)| key))
        .collect::<std::result::Result<_, _>>()?;
    for key in keys {
        tx.delete(&key)?;
    }
    if let Some(table) = catalog::get_table(tx.as_read(), &name)? {
        for column in &table.columns {
            if let Some(sequence) = &column.sequence {
                catalog::drop_sequence(tx, &sequence.name)?;
            }
        }
    }
    if let Some(table) = catalog::get_table(tx.as_read(), &name)? {
        if table.primary_key.is_empty() {
            catalog::delete_rowid_counter(tx, &name)?;
        }
    }
    catalog::drop_table_triggers(tx, &name)?;
    catalog::drop_table(tx, &name)?;
    catalog::delete_table_grants(tx, &name)?;
    catalog::drop_partition_child(tx, &name)?;
    catalog::drop_partition_key(tx, &name)?;
    Ok(QueryResult::empty())
}

/// `LOCK TABLE`：表级锁，持有到事务结束。
pub(crate) fn lock_table(
    tx: &mut dyn WriteTransaction,
    name: &str,
    mode: crate::ast::TableLockMode,
    nowait: bool,
) -> Result<()> {
    load_table(tx.as_read(), name)?;
    let key = table_lock_key(name);
    let mode = table_lock_mode(mode);
    if nowait {
        if !tx.try_lock_mode(&key, mode)? {
            return Err(Error::sql(
                "55P03",
                format!("could not obtain lock on relation \"{name}\""),
            ));
        }
    } else {
        tx.lock_mode(&key, mode)?;
    }
    Ok(())
}

/// `LOCK TABLE` 的 AST 模式 → 存储层锁模式。
fn table_lock_mode(mode: crate::ast::TableLockMode) -> dayudb_storage::LockMode {
    use crate::ast::TableLockMode;
    match mode {
        TableLockMode::AccessShare => dayudb_storage::LockMode::AccessShare,
        TableLockMode::RowShare => dayudb_storage::LockMode::RowShare,
        TableLockMode::RowExclusive => dayudb_storage::LockMode::RowExclusive,
        TableLockMode::ShareUpdateExclusive => dayudb_storage::LockMode::ShareUpdateExclusive,
        TableLockMode::Share => dayudb_storage::LockMode::Share,
        TableLockMode::ShareRowExclusive => dayudb_storage::LockMode::ShareRowExclusive,
        TableLockMode::Exclusive => dayudb_storage::LockMode::Exclusive,
        TableLockMode::AccessExclusive => dayudb_storage::LockMode::AccessExclusive,
    }
}

// ---------------------------------------------------------------------------
// EXPLAIN
// ---------------------------------------------------------------------------

pub(crate) fn explain(
    statement: &Statement,
    tx: &dyn ReadTransaction,
    _ctx: &mut ExecContext,
    params: &[Value],
    costs: bool,
    verbose: bool,
) -> Result<QueryResult> {
    let mut lines = Vec::new();
    match statement {
        Statement::Select(query) => explain_query(tx, query, &mut lines, 0, params, verbose)?,
        Statement::Insert { table, .. } => lines.push(format!("Insert on {table}")),
        Statement::Update { table, .. } => lines.push(format!("Update on {table}")),
        Statement::Delete { table, .. } => lines.push(format!("Delete on {table}")),
        Statement::CreateTable { name, .. } => lines.push(format!("CreateTable {name}")),
        Statement::DropTable { name, .. } => lines.push(format!("DropTable {name}")),
        Statement::Truncate { tables } => lines.push(format!("Truncate {}", tables.join(", "))),
        Statement::AlterTable { table, .. } => lines.push(format!("AlterTable {table}")),
        Statement::CreateIndex { name, .. } => lines.push(format!("CreateIndex {name}")),
        Statement::DropIndex { name, .. } => lines.push(format!("DropIndex {name}")),
        Statement::CreateView { name, .. } => lines.push(format!("CreateView {name}")),
        Statement::DropView { name, .. } => lines.push(format!("DropView {name}")),
        Statement::CreateSequence { name, .. } => lines.push(format!("CreateSequence {name}")),
        Statement::DropSequence { name, .. } => lines.push(format!("DropSequence {name}")),
        _ => {
            return Err(Error::sql(
                "0A000",
                "EXPLAIN is not supported for this statement",
            ))
        }
    }
    if !costs {
        for line in &mut lines {
            if let Some(position) = line.find(" (rows=") {
                line.truncate(position);
            }
        }
    }
    Ok(QueryResult {
        columns: vec![ColumnInfo {
            name: "QUERY PLAN".into(),
            ty: ColumnType::Text,
            declared: DeclaredColumn::default(),
        }],
        rows: lines
            .into_iter()
            .map(|line| vec![Value::Text(line)])
            .collect(),
        affected: 0,
    })
}

fn explain_query(
    tx: &dyn ReadTransaction,
    query: &Query,
    lines: &mut Vec<String>,
    indent: usize,
    params: &[Value],
    verbose: bool,
) -> Result<()> {
    let pad = "  ".repeat(indent);
    if verbose {
        if let QueryBody::Select(select) = &query.body {
            let output = select
                .items
                .iter()
                .map(|item| match item {
                    SelectItem::Star => "*".to_string(),
                    SelectItem::QualifiedStar(name) => format!("{name}.*"),
                    SelectItem::Expr(expr, alias) => {
                        alias.clone().unwrap_or_else(|| expression_label(expr))
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            if !output.is_empty() {
                lines.push(format!("{pad}Output: {output}"));
            }
        }
    }
    match &query.body {
        QueryBody::Select(select) => {
            if select.distinct {
                lines.push(format!("{pad}Distinct"));
            }
            let aggregate = !select.group_by.is_empty()
                || select
                    .items
                    .iter()
                    .any(|item| matches!(item, SelectItem::Expr(expr, _) if has_aggregate(expr)));
            if aggregate {
                let keys = select
                    .group_by
                    .iter()
                    .map(expression_label)
                    .collect::<Vec<_>>()
                    .join(", ");
                if keys.is_empty() {
                    lines.push(format!("{pad}Aggregate"));
                } else {
                    lines.push(format!("{pad}HashAggregate"));
                    lines.push(format!("{pad}  Group Key: {keys}"));
                }
            }
            if let Some(FromItem::Table { name, .. }) = &select.from {
                let table = load_table(tx, name)?;
                let plan = estimate_access(tx, &table, select.filter.as_ref(), params)?;
                let stats = if plan.has_stats { "" } else { ", no stats" };
                match plan.path {
                    AccessPath::Index(index) => lines.push(format!(
                        "{pad}IndexScan using {} on {} (rows={:.0}, cost={:.2}{})",
                        index.name, name, plan.rows, plan.cost, stats
                    )),
                    AccessPath::Seq => lines.push(format!(
                        "{pad}SeqScan on {name} (rows={:.0}, cost={:.2}{})",
                        plan.rows, plan.cost, stats
                    )),
                }
            } else if let Some(from) = &select.from {
                explain_from(tx, from, lines, indent + 1)?;
            }
            if let Some(filter) = &select.filter {
                lines.push(format!("{pad}Filter: {}", expression_label(filter)));
            }
            lines.push(format!("{pad}Project"));
            if !query.order_by.is_empty() {
                lines.push(format!("{pad}Sort"));
                let keys = query
                    .order_by
                    .iter()
                    .map(|order| {
                        format!(
                            "{}{}",
                            expression_label(&order.expr),
                            if order.desc { " DESC" } else { "" }
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                lines.push(format!("{pad}  Sort Key: {keys}"));
            }
            if let Some(limit) = query.limit {
                lines.push(format!("{pad}Limit (rows={limit})"));
            }
        }
        QueryBody::Values(rows) => {
            lines.push(format!("{indent}Values ({} rows)", rows.len()));
        }
        QueryBody::Nested(inner) => explain_query(tx, inner, lines, indent, params, verbose)?,
        QueryBody::SetOp {
            op,
            all,
            left,
            right,
        } => {
            let name = match op {
                SetOp::Union => "Union",
                SetOp::Intersect => "Intersect",
                SetOp::Except => "Except",
            };
            lines.push(format!(
                "{pad}SetOp {name}{}",
                if *all { " ALL" } else { "" }
            ));
            explain_query(tx, left, lines, indent + 1, params, verbose)?;
            explain_query(tx, right, lines, indent + 1, params, verbose)?;
        }
    }
    Ok(())
}

/// `VACUUM ANALYZE` 复用 `ANALYZE` 的实现。
pub(crate) fn analyze_statement(
    tx: &mut dyn WriteTransaction,
    table: Option<&str>,
) -> Result<QueryResult> {
    analyze(tx, table)
}

fn analyze(tx: &mut dyn WriteTransaction, table: Option<&str>) -> Result<QueryResult> {
    const SAMPLE_LIMIT: usize = 3000;
    const MCV_SIZE: usize = 10;
    const HISTOGRAM_BUCKETS: usize = 16;

    let tables = match table {
        Some(name) => vec![load_table(tx.as_read(), name)?],
        None => catalog::list_tables(tx.as_read())?,
    };
    for table in tables {
        let all_rows = scan_rows(tx.as_read(), &table)?;
        // 采样：大步长时按固定间隔取样，保证「同一份数据、同一份统计」。
        let step = (all_rows.len() / SAMPLE_LIMIT).max(1);
        let sampled: Vec<&(Vec<u8>, Vec<Value>)> = all_rows.iter().step_by(step).collect();
        let row_count = sampled.len() as f64;
        let mut total_bytes = 0.0;
        let mut columns: Vec<catalog::ColumnStats> = table
            .columns
            .iter()
            .map(|_| catalog::ColumnStats {
                null_frac: 0.0,
                distinct: 0.0,
                min: None,
                max: None,
                avg_width: 0.0,
                mcv: Vec::new(),
                histogram: Vec::new(),
            })
            .collect();
        let mut frequencies: Vec<std::collections::HashMap<Vec<u8>, usize>> =
            (0..table.columns.len())
                .map(|_| std::collections::HashMap::new())
                .collect();
        let mut null_counts = vec![0usize; table.columns.len()];
        let mut widths = vec![0usize; table.columns.len()];
        for (_, row) in &sampled {
            for (index, value) in row.iter().enumerate() {
                total_bytes += value.encode_cell().map_or(1.0, |cell| cell.len() as f64);
                match value.encode_cell() {
                    None => null_counts[index] += 1,
                    Some(cell) => {
                        widths[index] += cell.len();
                        *frequencies[index].entry(cell.clone()).or_insert(0) += 1;
                        let less = match &columns[index].min {
                            None => true,
                            Some(min) => {
                                value.compare(
                                    &Value::decode_cell(table.columns[index].ty, min.as_slice())
                                        .unwrap_or(Value::Null),
                                ) == Some(Ordering::Less)
                            }
                        };
                        if less {
                            columns[index].min = value.encode_cell();
                        }
                        let greater = match &columns[index].max {
                            None => true,
                            Some(max) => {
                                value.compare(
                                    &Value::decode_cell(table.columns[index].ty, max.as_slice())
                                        .unwrap_or(Value::Null),
                                ) == Some(Ordering::Greater)
                            }
                        };
                        if greater {
                            columns[index].max = value.encode_cell();
                        }
                    }
                }
            }
        }
        for (index, stats) in columns.iter_mut().enumerate() {
            stats.null_frac = if row_count > 0.0 {
                null_counts[index] as f64 / row_count
            } else {
                0.0
            };
            stats.distinct = frequencies[index].len() as f64;
            stats.avg_width = if row_count > 0.0 {
                widths[index] as f64 / row_count
            } else {
                0.0
            };
            // MCV：频率最高的若干个值。
            let mut counts: Vec<(Vec<u8>, usize)> = frequencies[index]
                .iter()
                .map(|(cell, count)| (cell.clone(), *count))
                .collect();
            counts.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
            stats.mcv = counts
                .iter()
                .take(MCV_SIZE)
                .map(|(cell, count)| (cell.clone(), *count as f64 / row_count.max(1.0)))
                .collect();
            // 等深直方图：排序后按等距切分，取每个桶的右边界。
            let mut cells: Vec<Vec<u8>> = frequencies[index].keys().cloned().collect();
            cells.sort();
            if !cells.is_empty() {
                let bucket = (cells.len() / HISTOGRAM_BUCKETS).max(1);
                let mut position = bucket.saturating_sub(1);
                while position < cells.len() {
                    stats.histogram.push(cells[position].clone());
                    position += bucket;
                }
                if stats.histogram.last() != cells.last() {
                    stats.histogram.push(cells[cells.len() - 1].clone());
                }
            }
        }
        catalog::put_stats(
            tx,
            &table.name,
            &catalog::TableStats {
                row_count: all_rows.len() as f64,
                total_bytes: total_bytes.max(8192.0),
                columns,
            },
        )?;
    }
    Ok(QueryResult::empty())
}

fn explain_from(
    tx: &dyn ReadTransaction,
    item: &FromItem,
    lines: &mut Vec<String>,
    indent: usize,
) -> Result<()> {
    let pad = "  ".repeat(indent);
    match item {
        FromItem::Table { name, .. } => {
            let table = load_table(tx, name)?;
            let stats = catalog::get_stats(tx, name)?;
            let rows = stats.as_ref().map_or(1000.0, |stats| stats.row_count);
            let cost = estimate_seq_cost(&table, stats.as_ref(), rows);
            lines.push(format!(
                "{pad}SeqScan on {name} (rows={rows:.0}, cost={cost:.2}{})",
                if stats.is_some() { "" } else { ", no stats" }
            ));
        }
        FromItem::Derived { alias, .. } => {
            lines.push(format!("{pad}Subquery {alias}"));
        }
        FromItem::Function { name, alias, .. } => {
            lines.push(format!("{pad}Function {name} AS {alias}"));
        }
        FromItem::Join {
            left,
            right,
            kind,
            on,
            ..
        } => {
            let join = if on.is_some() && matches!(kind, JoinKind::Inner | JoinKind::Cross) {
                "HashJoin"
            } else {
                "NestedLoopJoin"
            };
            lines.push(format!("{pad}{join} (rows=?, cost=?)"));
            if let Some(on) = on {
                lines.push(format!("{pad}  Hash Cond: {}", expression_label(on)));
            }
            explain_from(tx, left, lines, indent + 1)?;
            explain_from(tx, right, lines, indent + 1)?;
        }
    }
    Ok(())
}

const DEFAULT_ROWS: f64 = 1000.0;
const DEFAULT_DISTINCT: f64 = 100.0;
const SEQ_PAGE_COST: f64 = 1.0;
const RANDOM_PAGE_COST: f64 = 4.0;
const CPU_TUPLE_COST: f64 = 0.01;
const CPU_INDEX_TUPLE_COST: f64 = 0.005;

#[derive(Clone)]
enum AccessPath {
    Seq,
    Index(Index),
}

struct AccessPlan {
    path: AccessPath,
    rows: f64,
    cost: f64,
    has_stats: bool,
}

fn estimate_seq_cost(_table: &Table, stats: Option<&catalog::TableStats>, rows: f64) -> f64 {
    let total_bytes = stats.map_or(rows * 64.0, |stats| stats.total_bytes.max(8192.0));
    let pages = (total_bytes / 8192.0).max(1.0);
    pages * SEQ_PAGE_COST + rows * CPU_TUPLE_COST
}

fn estimate_access(
    tx: &dyn ReadTransaction,
    table: &Table,
    filter: Option<&Expr>,
    params: &[Value],
) -> Result<AccessPlan> {
    let stats = catalog::get_stats(tx, &table.name)?;
    let row_count = stats
        .as_ref()
        .map_or(DEFAULT_ROWS, |stats| stats.row_count.max(1.0));
    let selectivity = filter.map_or(1.0, |filter| {
        estimate_selectivity(filter, table, stats.as_ref(), params)
    });
    let matched = (row_count * selectivity).max(1.0).min(row_count);
    // 顺序扫描要读整表：页数用表行数，CPU 成本也按全部行计。
    let seq_cost = estimate_seq_cost(table, stats.as_ref(), row_count);
    let mut best = AccessPlan {
        path: AccessPath::Seq,
        rows: matched,
        cost: seq_cost,
        has_stats: stats.is_some(),
    };

    let indexes = catalog::list_indexes(tx, Some(&table.name))?;
    for index in indexes {
        if !index_supports_predicate(&index, filter, params) {
            continue;
        }
        let index_cost = 0.2
            + 0.2 * row_count.log10().max(1.0)
            + matched * (CPU_INDEX_TUPLE_COST + RANDOM_PAGE_COST * 0.25);
        if index_cost < best.cost {
            best = AccessPlan {
                path: AccessPath::Index(index),
                rows: matched,
                cost: index_cost,
                has_stats: stats.is_some(),
            };
        }
    }
    Ok(best)
}

fn index_supports_predicate(index: &Index, filter: Option<&Expr>, params: &[Value]) -> bool {
    let Some(filter) = filter else {
        return false;
    };
    if let Some(predicate_text) = &index.predicate {
        let Ok(predicate) = crate::parser::parse_expression(predicate_text) else {
            return false;
        };
        let expected = format!("{predicate:?}");
        if !conjuncts(filter)
            .iter()
            .any(|expr| format!("{expr:?}") == expected)
        {
            return false;
        }
    }
    let Some(first) = index.columns.first() else {
        return false;
    };
    conjuncts(filter).iter().any(|expr| match expr {
        Expr::Binary(op, left, right) => {
            matches!(
                op,
                BinOp::Eq | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
            ) && ((column_name(left).is_some_and(|name| name == first.name)
                && const_value(right, params).is_some())
                || (column_name(right).is_some_and(|name| name == first.name)
                    && const_value(left, params).is_some()))
        }
        Expr::InList { expr, .. } => column_name(expr).is_some_and(|name| name == first.name),
        _ => false,
    })
}

fn estimate_selectivity(
    expr: &Expr,
    table: &Table,
    stats: Option<&catalog::TableStats>,
    params: &[Value],
) -> f64 {
    match expr {
        Expr::Binary(BinOp::And, left, right) => {
            estimate_selectivity(left, table, stats, params)
                * estimate_selectivity(right, table, stats, params)
        }
        Expr::Binary(BinOp::Or, left, right) => {
            let left = estimate_selectivity(left, table, stats, params);
            let right = estimate_selectivity(right, table, stats, params);
            1.0 - (1.0 - left) * (1.0 - right)
        }
        Expr::Unary(UnOp::Not, inner) => 1.0 - estimate_selectivity(inner, table, stats, params),
        Expr::Binary(op, left, right) => {
            if let Some((column, constant, swapped)) = column_constant(left, right, params) {
                let Some((index, column_meta)) = table.column(&column) else {
                    return 0.33;
                };
                let column_stats = stats.and_then(|stats| stats.columns.get(index));
                match op {
                    BinOp::Eq => {
                        if let Some(stats) = column_stats {
                            if let Some(cell) = constant.encode_cell() {
                                if let Some((_, frequency)) =
                                    stats.mcv.iter().find(|(candidate, _)| *candidate == cell)
                                {
                                    return *frequency;
                                }
                                // 不在 MCV 里：剩余概率平均分配给其它 distinct 值。
                                let mcv_mass: f64 =
                                    stats.mcv.iter().map(|(_, frequency)| frequency).sum();
                                let remaining_distinct =
                                    (stats.distinct - stats.mcv.len() as f64).max(1.0);
                                return ((1.0 - stats.null_frac - mcv_mass).max(0.0)
                                    / remaining_distinct)
                                    .clamp(0.0, 1.0);
                            }
                        }
                        1.0 / column_stats.map_or(DEFAULT_DISTINCT, |stats| stats.distinct.max(1.0))
                    }
                    BinOp::Ne => {
                        1.0 - 1.0
                            / column_stats.map_or(DEFAULT_DISTINCT, |stats| stats.distinct.max(1.0))
                    }
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        range_selectivity(*op, swapped, column_meta.ty, column_stats, &constant)
                    }
                    _ => 0.33,
                }
            } else {
                0.33
            }
        }
        Expr::IsNull(inner, negated) => {
            if let Some(name) = column_name(inner) {
                if let Some((index, _)) = table.column(&name) {
                    let null_frac = stats
                        .and_then(|stats| stats.columns.get(index))
                        .map_or(0.0, |stats| stats.null_frac);
                    return if *negated { 1.0 - null_frac } else { null_frac };
                }
            }
            0.33
        }
        Expr::InList {
            expr,
            list,
            negated,
        } => {
            if let Some(name) = column_name(expr) {
                if let Some((index, _)) = table.column(&name) {
                    let distinct = stats
                        .and_then(|stats| stats.columns.get(index))
                        .map_or(DEFAULT_DISTINCT, |stats| stats.distinct.max(1.0));
                    let fraction = (list.len() as f64 / distinct).min(1.0);
                    return if *negated { 1.0 - fraction } else { fraction };
                }
            }
            0.33
        }
        _ => 0.33,
    }
}

fn column_name(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Column(name) => Some(name.rsplit('.').next().unwrap_or(name).to_string()),
        Expr::Cast(inner, _) => column_name(inner),
        _ => None,
    }
}

fn column_constant(left: &Expr, right: &Expr, params: &[Value]) -> Option<(String, Value, bool)> {
    if let (Some(name), Some(value)) = (column_name(left), const_value(right, params)) {
        return Some((name, value, false));
    }
    if let (Some(name), Some(value)) = (column_name(right), const_value(left, params)) {
        return Some((name, value, true));
    }
    None
}

fn const_value(expr: &Expr, params: &[Value]) -> Option<Value> {
    match expr {
        Expr::Literal(value) => Some(value.clone()),
        Expr::Param(index) => params.get(index.saturating_sub(1)).cloned(),
        Expr::Cast(inner, target) => {
            const_value(inner, params).and_then(|value| cast_typed(value, target).ok())
        }
        Expr::Unary(UnOp::Neg, inner) => match const_value(inner, params)? {
            Value::BigInt(value) => value.checked_neg().map(Value::BigInt),
            Value::Double(value) => Some(Value::Double(-value)),
            Value::Numeric(value) => Some(Value::Numeric(-value)),
            _ => None,
        },
        _ => None,
    }
}

fn range_selectivity(
    op: BinOp,
    swapped: bool,
    ty: ColumnType,
    stats: Option<&catalog::ColumnStats>,
    value: &Value,
) -> f64 {
    let Some(stats) = stats else {
        return 0.33;
    };
    let (Some(min), Some(max)) = (&stats.min, &stats.max) else {
        return 0.33;
    };
    let (Ok(min), Ok(max)) = (Value::decode_cell(ty, min), Value::decode_cell(ty, max)) else {
        return 0.33;
    };
    // 优先用等深直方图估计「值落在第几个桶之前」。
    let bucket_fraction = |value: &Value| -> Option<f64> {
        if stats.histogram.is_empty() {
            return None;
        }
        if value.compare(&min) == Some(Ordering::Less) {
            return Some(0.0);
        }
        if value.compare(&max) == Some(Ordering::Greater) {
            return Some(1.0);
        }
        for (position, bound) in stats.histogram.iter().enumerate() {
            let Ok(bound) = Value::decode_cell(ty, bound) else {
                return None;
            };
            if value.compare(&bound) != Some(Ordering::Greater) {
                // 该值落在第 position 个桶内，取桶的平均覆盖率。
                let width = 1.0 / stats.histogram.len() as f64;
                return Some((position as f64 + 0.5) * width);
            }
        }
        Some(1.0)
    };
    let op = if swapped { swap_range_op(op) } else { op };
    if let Some(fraction) = bucket_fraction(value) {
        let estimate = match op {
            BinOp::Lt | BinOp::Le => fraction,
            BinOp::Gt | BinOp::Ge => 1.0 - fraction,
            _ => 0.33,
        };
        return estimate.clamp(0.0, 1.0);
    }
    let Some((min, max, value)) = numeric_triplet(&min, &max, value) else {
        return 0.33;
    };
    if (max - min).abs() < f64::EPSILON {
        return 0.33;
    }
    let fraction = match op {
        BinOp::Lt | BinOp::Le => (value - min) / (max - min),
        BinOp::Gt | BinOp::Ge => (max - value) / (max - min),
        _ => 0.33,
    };
    fraction.clamp(0.0, 1.0)
}

fn swap_range_op(op: BinOp) -> BinOp {
    match op {
        BinOp::Lt => BinOp::Gt,
        BinOp::Le => BinOp::Ge,
        BinOp::Gt => BinOp::Lt,
        BinOp::Ge => BinOp::Le,
        other => other,
    }
}

fn numeric_triplet(min: &Value, max: &Value, value: &Value) -> Option<(f64, f64, f64)> {
    let to_f64 = |value: &Value| match value {
        Value::BigInt(value) => Some(*value as f64),
        Value::Double(value) => Some(*value),
        Value::Numeric(value) => value.to_f64(),
        Value::Date(value) => Some(*value as f64),
        Value::Time(value) | Value::Timestamp(value) | Value::TimestampTz(value) => {
            Some(*value as f64)
        }
        _ => None,
    };
    Some((to_f64(min)?, to_f64(max)?, to_f64(value)?))
}

/// 首列等值条件对应的索引前缀；用于把索引扫描裁剪到单个前缀。
fn index_equality_prefix(
    index: &Index,
    filter: Option<&Expr>,
    params: &[Value],
) -> Option<Vec<u8>> {
    let first = index.columns.first()?;
    let filter = filter?;
    for expr in conjuncts(filter) {
        let Expr::Binary(BinOp::Eq, left, right) = expr else {
            continue;
        };
        let (column, value_expr) = match (column_name(left), column_name(right)) {
            (Some(name), _) if name == first.name => (name, right),
            (_, Some(name)) if name == first.name => (name, left),
            _ => continue,
        };
        let _ = column;
        if let Some(value) = const_value(value_expr, params) {
            let mut encoded = encode_key(&[key_part(&value).ok()?]);
            if first.desc {
                for byte in &mut encoded {
                    *byte ^= 0xFF;
                }
            }
            return Some(catalog::index_values_prefix(&index.name, &encoded));
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn scan_table_index(
    rt: &dyn ReadTransaction,
    ctx: &mut ExecContext,
    table: &Table,
    index: &Index,
    alias: &str,
    filter: Option<&Expr>,
    params: &[Value],
) -> Result<Relation> {
    let columns = table
        .columns
        .iter()
        .map(|column| ColumnMeta {
            qualifier: Some(alias.to_string()),
            name: column.name.clone(),
            ty: column.ty,
            declared: DeclaredColumn::default(),
        })
        .collect::<Vec<_>>();
    let policy = row_policy(rt, ctx, table, PolicyCommand::Select, false)?;
    let mut rows = Vec::new();
    let mut keys = Vec::new();
    let range = match index_equality_prefix(index, filter, params) {
        Some(prefix) => KeyRange::prefix(&prefix),
        None => KeyRange::prefix(&catalog::index_data_prefix(&index.name)),
    };
    for item in rt.scan(range)? {
        let (_, pk) = item?;
        ctx.scanned_rows = ctx.scanned_rows.saturating_add(1);
        let key = catalog::row_key(&table.name, &pk);
        if let Some(bytes) = rt.get(&key)? {
            let row = decode_stored_row(table, &bytes)?;
            if let Some(policy) = &policy {
                if !policy_allows(policy, &columns, &row, ctx, params)? {
                    continue;
                }
            }
            rows.push(row);
            keys.push(key);
        }
    }
    Ok(Relation {
        columns,
        rows,
        keys,
    })
}

fn conjuncts(expr: &Expr) -> Vec<&Expr> {
    match expr {
        Expr::Binary(BinOp::And, left, right) => {
            let mut out = conjuncts(left);
            out.extend(conjuncts(right));
            out
        }
        other => vec![other],
    }
}

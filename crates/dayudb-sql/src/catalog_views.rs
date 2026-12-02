//! 兼容 PostgreSQL 的 Catalog 虚拟视图。
//!
//! 这些视图不是磁盘上的表，而是在查询计划阶段按需从 Catalog 投影出来；
//! 目的是让 psql、JDBC 与 ORM 的元数据查询可以直接复用。

use dayudb_catalog::{self as catalog, ArrayKind, ColumnType};
use dayudb_storage::ReadTransaction;

use crate::exec::{ColumnMeta, Relation};
use crate::{DeclaredColumn, Result, Value};

pub(crate) const MAIN_NAMESPACE: i64 = 2200;
pub(crate) const PG_CATALOG_NAMESPACE: i64 = 11;
pub(crate) const INFORMATION_SCHEMA_NAMESPACE: i64 = 12;
pub(crate) const OWNER_OID: i64 = 10;

/// 角色 OID：内置 `dayudb` 固定为 `OWNER_OID`，其余按名字哈希。
pub(crate) fn role_oid(name: &str) -> i64 {
    if name == catalog::BOOTSTRAP_USER {
        OWNER_OID
    } else {
        object_oid("user", name)
    }
}

/// 规范名拆分：`public`/`main` 视作 `public`，裸名也属于 `public`。
pub(crate) fn split_relation_name(name: &str) -> (&str, &str) {
    if let Some((schema, base)) = name.split_once('.') {
        if matches!(schema, "public" | "main") {
            ("public", base)
        } else {
            (schema, base)
        }
    } else {
        ("public", name)
    }
}

pub(crate) fn schema_oid(name: &str) -> i64 {
    match name {
        "public" | "main" => MAIN_NAMESPACE,
        "pg_catalog" => PG_CATALOG_NAMESPACE,
        "information_schema" => INFORMATION_SCHEMA_NAMESPACE,
        other => object_oid("schema", other),
    }
}

/// 反查角色名，用于 `pg_get_userbyid`。
pub(crate) fn user_name_by_oid(rt: &dyn ReadTransaction, oid: i64) -> Result<String> {
    for role in catalog::list_roles(rt)? {
        if role_oid(&role.name) == oid {
            return Ok(role.name);
        }
    }
    Ok(format!("unknown (oid={oid})"))
}

#[derive(Debug, Clone)]
pub(crate) struct VirtualIndex {
    pub oid: i64,
    pub name: String,
    pub table: String,
    pub table_oid: i64,
    pub columns: Vec<String>,
    pub column_numbers: Vec<i64>,
    pub unique: bool,
    pub primary: bool,
    pub predicate: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct VirtualConstraint {
    pub oid: i64,
    pub name: String,
    pub table: String,
    pub table_oid: i64,
    pub kind: char,
    pub columns: Vec<String>,
    pub column_numbers: Vec<i64>,
    pub expression: Option<String>,
    pub index_oid: Option<i64>,
    pub referenced_table: Option<String>,
    pub referenced_columns: Vec<String>,
    pub on_delete: char,
    pub on_update: char,
    pub validated: bool,
}

pub(crate) fn relation(
    rt: &dyn ReadTransaction,
    name: &str,
    alias: Option<&str>,
) -> Result<Option<Relation>> {
    // `pg_catalog.pg_class` 与 `pg_class` 等价；`information_schema.*` 由下面的分支匹配。
    let name = name.strip_prefix("pg_catalog.").unwrap_or(name);
    let information_schema_name = matches!(
        name,
        "tables"
            | "columns"
            | "schemata"
            | "views"
            | "sequences"
            | "table_constraints"
            | "key_column_usage"
            | "referential_constraints"
    );
    if information_schema_name
        && (catalog::get_table(rt, name)?.is_some() || catalog::get_view(rt, name)?.is_some())
    {
        return Ok(None);
    }
    let relation = match name {
        "pg_class" => Some(pg_class(rt, alias)?),
        "pg_namespace" => Some(pg_namespace(rt, alias)?),
        "pg_am" => Some(pg_am(alias)),
        "pg_opclass" => Some(pg_opclass(alias)),
        "pg_attribute" => Some(pg_attribute(rt, alias)?),
        "pg_attrdef" => Some(pg_attrdef(rt, alias)?),
        "pg_type" => Some(pg_type(rt, alias)?),
        "pg_collation" => Some(pg_collation(alias)),
        "pg_index" => Some(pg_index(rt, alias)?),
        "pg_constraint" => Some(pg_constraint(rt, alias)?),
        "pg_policy" => Some(pg_policy(rt, alias)?),
        "pg_policies" => Some(pg_policies(rt, alias)?),
        "pg_matviews" => Some(pg_matviews(rt, alias)?),
        "pg_stat_activity" => Some(pg_stat_activity(alias)?),
        "pg_stat_user_tables" => Some(pg_stat_user_tables(rt, alias)?),
        "pg_roles" => Some(pg_roles(rt, alias)?),
        "pg_authid" => Some(pg_authid(rt, alias)?),
        "pg_shadow" => Some(pg_shadow(rt, alias)?),
        "pg_statistic_ext" => Some(pg_statistic_ext(alias)),
        "pg_range" => Some(relation_with(
            alias,
            "pg_range",
            PG_RANGE_COLUMNS,
            Vec::new(),
        )),
        "pg_publication" => Some(empty_relation(alias, "pg_publication")),
        "pg_publication_namespace" => Some(empty_relation(alias, "pg_publication_namespace")),
        "pg_publication_rel" => Some(empty_relation(alias, "pg_publication_rel")),
        "pg_inherits" => Some(pg_inherits(rt, alias)?),
        "pg_database" => Some(pg_database(alias)),
        "pg_proc" => Some(pg_proc(alias)),
        "pg_settings" => Some(pg_settings(alias)),
        "pg_tablespace" => Some(pg_tablespace(alias)),
        "pg_sequence" => Some(pg_sequence(alias)),
        "pg_description" => Some(pg_description(alias)),
        "pg_enum" => Some(pg_enum(rt, alias)?),
        "pg_shdescription" => Some(pg_shdescription(alias)),
        "pg_tables" => Some(pg_tables(rt, alias, name)?),
        "information_schema.tables" | "tables" => Some(information_schema_tables(rt, alias)?),
        "information_schema.columns" | "columns" => Some(information_schema_columns(rt, alias)?),
        "information_schema.schemata" | "schemata" => Some(information_schema_schemata(rt, alias)?),
        "information_schema.views" | "views" => Some(information_schema_views(rt, alias)?),
        "information_schema.sequences" | "sequences" => {
            Some(information_schema_sequences(rt, alias)?)
        }
        "information_schema.table_constraints" | "table_constraints" => {
            Some(information_schema_table_constraints(rt, alias)?)
        }
        "information_schema.key_column_usage" | "key_column_usage" => {
            Some(information_schema_key_column_usage(rt, alias)?)
        }
        "information_schema.referential_constraints" | "referential_constraints" => {
            Some(information_schema_referential_constraints(rt, alias)?)
        }
        "information_schema.table_privileges"
        | "table_privileges"
        | "information_schema.role_table_grants" => {
            Some(information_schema_table_privileges(rt, alias, name)?)
        }
        _ => None,
    };
    Ok(relation)
}

pub(crate) fn object_oid(kind: &str, name: &str) -> i64 {
    let mut hash = 2_166_136_261u32;
    for byte in kind.bytes().chain(b":".iter().copied()).chain(name.bytes()) {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    i64::from(hash.max(1))
}

pub(crate) fn table_oid(name: &str) -> i64 {
    object_oid("table", name)
}

pub(crate) fn index_oid(name: &str) -> i64 {
    object_oid("index", name)
}

pub(crate) fn view_oid(name: &str) -> i64 {
    object_oid("view", name)
}

pub(crate) fn sequence_oid(name: &str) -> i64 {
    object_oid("sequence", name)
}

fn text(value: impl Into<String>) -> Value {
    Value::Text(value.into())
}

fn boolean(value: bool) -> Value {
    Value::Boolean(value)
}

fn integer(value: impl Into<i64>) -> Value {
    Value::BigInt(value.into())
}

fn float(value: f64) -> Value {
    Value::Double(value)
}

fn relation_with(
    alias: Option<&str>,
    name: &str,
    columns: &[(&str, ColumnType)],
    rows: Vec<Vec<Value>>,
) -> Relation {
    let qualifier = Some(alias.unwrap_or(name).to_string());
    Relation {
        columns: columns
            .iter()
            .map(|(column, ty)| ColumnMeta {
                qualifier: qualifier.clone(),
                name: (*column).to_string(),
                ty: *ty,
                declared: DeclaredColumn::default(),
            })
            .collect(),
        rows,
        keys: Vec::new(),
    }
}

/// `e:<enum>` / `d:<domain>` → 裸类型名。
pub(crate) fn named_type_name(reference: &str) -> &str {
    reference
        .split_once(':')
        .map_or(reference, |(_, name)| name)
}

pub(crate) fn type_oid(ty: ColumnType) -> i64 {
    i64::from(match ty {
        ColumnType::BigInt => 20,
        ColumnType::Double => 701,
        ColumnType::Numeric { .. } => 1700,
        ColumnType::Text => 25,
        ColumnType::Boolean => 16,
        ColumnType::Date => 1082,
        ColumnType::Time => 1083,
        ColumnType::Timestamp => 1114,
        ColumnType::TimestampTz => 1184,
        ColumnType::Interval => 1186,
        ColumnType::Bytea => 17,
        ColumnType::Jsonb => 3802,
        ColumnType::Uuid => 2950,
        ColumnType::Array(kind) => match kind {
            ArrayKind::Text => 1009,
            ArrayKind::BigInt => 1016,
            ArrayKind::Int => 1007,
            ArrayKind::Boolean => 1000,
            ArrayKind::Double => 1022,
        },
    })
}

pub(crate) fn type_size(ty: ColumnType) -> i64 {
    match ty {
        ColumnType::BigInt | ColumnType::Double => 8,
        ColumnType::Numeric { .. } | ColumnType::Text | ColumnType::Bytea | ColumnType::Jsonb => -1,
        ColumnType::Uuid => 16,
        ColumnType::Boolean => 1,
        ColumnType::Date => 4,
        ColumnType::Time | ColumnType::Timestamp | ColumnType::TimestampTz => 8,
        ColumnType::Interval => 16,
        ColumnType::Array(_) => -1,
    }
}

/// 声明类型名 → PG 类型 OID；未知时回落到规范类型。
pub(crate) fn declared_oid(name: &str, canonical: ColumnType) -> i64 {
    match name {
        "bool" => 16,
        "bytea" => 17,
        "text[]" => 1009,
        "int8[]" => 1016,
        "int4[]" => 1007,
        "bool[]" => 1000,
        "float8[]" => 1022,
        "char" => 18,
        "name" => 19,
        "int8" => 20,
        "int2" => 21,
        "int4" => 23,
        "regproc" => 24,
        "text" => 25,
        "oid" => 26,
        "json" => 114,
        "float4" => 700,
        "float8" => 701,
        "bpchar" => 1042,
        "varchar" => 1043,
        "date" => 1082,
        "time" => 1083,
        "timestamp" => 1114,
        "timestamptz" => 1184,
        "interval" => 1186,
        "numeric" => 1700,
        "regclass" => 2205,
        "regtype" => 2206,
        "uuid" => 2950,
        "jsonb" => 3802,
        "regnamespace" => 4089,
        "regrole" => 4096,
        _ => type_oid(canonical),
    }
}

pub(crate) fn declared_size(name: &str, canonical: ColumnType) -> i64 {
    match name {
        "bool" | "char" => 1,
        "int2" => 2,
        "int4" | "float4" | "date" | "oid" | "regproc" | "regclass" | "regtype"
        | "regnamespace" | "regrole" => 4,
        "int8" | "float8" | "time" | "timestamp" | "timestamptz" | "interval" | "uuid" => 8,
        "name" => 64,
        _ => type_size(canonical),
    }
}

fn declared_byval(name: &str) -> bool {
    matches!(
        name,
        "bool"
            | "char"
            | "int2"
            | "int4"
            | "int8"
            | "float4"
            | "float8"
            | "date"
            | "time"
            | "timestamp"
            | "timestamptz"
            | "oid"
            | "regproc"
            | "regclass"
            | "regtype"
            | "regnamespace"
            | "regrole"
    )
}

/// `information_schema.columns.data_type`。
pub(crate) fn declared_data_type(name: &str) -> &str {
    match name {
        "int2" => "smallint",
        "int4" => "integer",
        "int8" => "bigint",
        "float4" => "real",
        "float8" => "double precision",
        "bool" => "boolean",
        "varchar" => "character varying",
        "bpchar" => "character",
        "timestamp" => "timestamp without time zone",
        "timestamptz" => "timestamp with time zone",
        "time" => "time without time zone",
        other => other,
    }
}

fn pg_class(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("oid", ColumnType::BigInt),
        ("relname", ColumnType::Text),
        ("relnamespace", ColumnType::BigInt),
        ("reltype", ColumnType::BigInt),
        ("reloftype", ColumnType::BigInt),
        ("relowner", ColumnType::BigInt),
        ("relam", ColumnType::BigInt),
        ("relfilenode", ColumnType::BigInt),
        ("reltablespace", ColumnType::BigInt),
        ("relpages", ColumnType::BigInt),
        ("reltuples", ColumnType::Double),
        ("relallvisible", ColumnType::BigInt),
        ("reltoastrelid", ColumnType::BigInt),
        ("relhasindex", ColumnType::Boolean),
        ("relisshared", ColumnType::Boolean),
        ("relpersistence", ColumnType::Text),
        ("relkind", ColumnType::Text),
        ("relnatts", ColumnType::BigInt),
        ("relchecks", ColumnType::BigInt),
        ("relhasrules", ColumnType::Boolean),
        ("relhastriggers", ColumnType::Boolean),
        ("relhassubclass", ColumnType::Boolean),
        ("relrowsecurity", ColumnType::Boolean),
        ("relforcerowsecurity", ColumnType::Boolean),
        ("relispopulated", ColumnType::Boolean),
        ("relreplident", ColumnType::Text),
        ("relispartition", ColumnType::Boolean),
        ("relrewrite", ColumnType::BigInt),
        ("relfrozenxid", ColumnType::BigInt),
        ("relminmxid", ColumnType::BigInt),
        ("relacl", ColumnType::Text),
        ("reloptions", ColumnType::Text),
        ("relpartbound", ColumnType::Text),
    ];
    let mut rows = Vec::new();
    for table in catalog::list_tables(rt)? {
        let oid = table_oid(&table.name);
        let has_indexes = !catalog::list_indexes(rt, Some(&table.name))?.is_empty()
            || !table.primary_key.is_empty()
            || !table.unique_constraints.is_empty();
        let partitioned = catalog::get_partition_key(rt, &table.name)?.is_some();
        let mut row = class_row(
            oid,
            table.name.clone(),
            if partitioned { "p" } else { "r" },
            table.columns.len(),
            table.checks.len(),
            has_indexes,
            0,
            role_oid(&table.owner),
            table.row_security,
            table.force_row_security,
        );
        if let Some(child) = catalog::get_partition_child(rt, &table.name)? {
            row[26] = boolean(true);
            row[32] = text(partition_bound_text(&child));
        }
        rows.push(row);
    }
    for view in catalog::list_views(rt)? {
        rows.push(class_row(
            view_oid(&view.name),
            view.name,
            "v",
            view.columns.len(),
            0,
            false,
            0,
            OWNER_OID,
            false,
            false,
        ));
    }
    for materialized in catalog::list_materialized_views(rt)? {
        rows.push(class_row(
            object_oid("materialized", &materialized.name),
            materialized.name.clone(),
            "m",
            materialized.columns.len(),
            0,
            false,
            0,
            OWNER_OID,
            false,
            false,
        ));
    }
    for sequence in catalog::list_sequences(rt)? {
        rows.push(class_row(
            sequence_oid(&sequence.name),
            sequence.name,
            "S",
            0,
            0,
            false,
            0,
            OWNER_OID,
            false,
            false,
        ));
    }
    for index in virtual_indexes(rt)? {
        rows.push(class_row(
            index.oid,
            index.name,
            "i",
            index.columns.len(),
            0,
            false,
            403,
            OWNER_OID,
            false,
            false,
        ));
    }
    Ok(relation_with(alias, "pg_class", columns, rows))
}

#[allow(clippy::too_many_arguments)]
fn class_row(
    oid: i64,
    name: String,
    kind: &str,
    natts: usize,
    checks: usize,
    has_indexes: bool,
    relam: i64,
    owner: i64,
    row_security: bool,
    force_row_security: bool,
) -> Vec<Value> {
    let (schema, relname) = split_relation_name(&name);
    vec![
        integer(oid),
        text(relname),
        integer(schema_oid(schema)),
        integer(0),
        integer(0),
        integer(owner),
        integer(relam),
        integer(oid),
        integer(0),
        integer(0),
        float(0.0),
        integer(0),
        integer(0),
        boolean(has_indexes),
        boolean(false),
        text("p"),
        text(kind),
        integer(natts as i64),
        integer(checks as i64),
        boolean(false),
        boolean(false),
        boolean(false),
        boolean(row_security),
        boolean(force_row_security),
        boolean(true),
        text("d"),
        boolean(false),
        integer(0),
        integer(0),
        integer(0),
        Value::Null,
        Value::Null,
        Value::Null,
    ]
}

fn pg_namespace(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("oid", ColumnType::BigInt),
        ("nspname", ColumnType::Text),
        ("nspowner", ColumnType::BigInt),
        ("nspacl", ColumnType::Text),
    ];
    let mut rows = vec![
        vec![
            integer(MAIN_NAMESPACE),
            text("public"),
            integer(OWNER_OID),
            Value::Null,
        ],
        vec![
            integer(PG_CATALOG_NAMESPACE),
            text("pg_catalog"),
            integer(OWNER_OID),
            Value::Null,
        ],
        vec![
            integer(INFORMATION_SCHEMA_NAMESPACE),
            text("information_schema"),
            integer(OWNER_OID),
            Value::Null,
        ],
    ];
    for schema in catalog::list_schemas(rt)? {
        if matches!(schema.name.as_str(), "main" | "public") {
            continue;
        }
        rows.push(vec![
            integer(schema_oid(&schema.name)),
            text(schema.name),
            integer(role_oid(&schema.owner)),
            Value::Null,
        ]);
    }
    Ok(relation_with(alias, "pg_namespace", columns, rows))
}

fn pg_am(alias: Option<&str>) -> Relation {
    let columns = &[
        ("oid", ColumnType::BigInt),
        ("amname", ColumnType::Text),
        ("amhandler", ColumnType::BigInt),
        ("amtype", ColumnType::Text),
    ];
    let rows = vec![
        vec![integer(2), text("heap"), integer(0), text("t")],
        vec![integer(403), text("btree"), integer(0), text("i")],
    ];
    relation_with(alias, "pg_am", columns, rows)
}

pub(crate) fn virtual_indexes(rt: &dyn ReadTransaction) -> Result<Vec<VirtualIndex>> {
    let mut indexes = Vec::new();
    for index in catalog::list_indexes(rt, None)? {
        let name = index.name;
        let table = index.table;
        let columns: Vec<String> = index
            .columns
            .into_iter()
            .map(|column| column.name)
            .collect();
        let column_numbers = index_columns(rt, &table, columns.iter().map(String::as_str))?;
        indexes.push(VirtualIndex {
            oid: index_oid(&name),
            name,
            table_oid: table_oid(&table),
            table,
            columns,
            column_numbers,
            unique: index.unique,
            primary: false,
            predicate: index.predicate,
        });
    }
    for table in catalog::list_tables(rt)? {
        if !table.primary_key.is_empty() {
            let name = format!("{}_pkey", table.name);
            let columns = table.primary_key.clone();
            let column_numbers =
                index_columns(rt, &table.name, columns.iter().map(String::as_str))?;
            indexes.push(VirtualIndex {
                oid: index_oid(&name),
                name,
                table: table.name.clone(),
                table_oid: table_oid(&table.name),
                columns,
                column_numbers,
                unique: true,
                primary: true,
                predicate: None,
            });
        }
        for constraint in &table.unique_constraints {
            let columns = constraint.columns.clone();
            let column_numbers =
                index_columns(rt, &table.name, columns.iter().map(String::as_str))?;
            indexes.push(VirtualIndex {
                oid: index_oid(&constraint.name),
                name: constraint.name.clone(),
                table: table.name.clone(),
                table_oid: table_oid(&table.name),
                columns,
                column_numbers,
                unique: true,
                primary: false,
                predicate: None,
            });
        }
    }
    Ok(indexes)
}

pub(crate) fn virtual_constraints(rt: &dyn ReadTransaction) -> Result<Vec<VirtualConstraint>> {
    let mut constraints = Vec::new();
    for table in catalog::list_tables(rt)? {
        if !table.primary_key.is_empty() {
            let name = format!("{}_pkey", table.name);
            let columns = table.primary_key.clone();
            let column_numbers =
                index_columns(rt, &table.name, columns.iter().map(String::as_str))?;
            constraints.push(VirtualConstraint {
                oid: object_oid("constraint", &format!("{}:{name}", table.name)),
                name: name.clone(),
                table: table.name.clone(),
                table_oid: table_oid(&table.name),
                kind: 'p',
                columns,
                column_numbers,
                expression: None,
                index_oid: Some(index_oid(&name)),
                referenced_table: None,
                referenced_columns: Vec::new(),
                on_delete: 'a',
                on_update: 'a',
                validated: true,
            });
        }
        for constraint in &table.unique_constraints {
            let columns = constraint.columns.clone();
            let column_numbers =
                index_columns(rt, &table.name, columns.iter().map(String::as_str))?;
            constraints.push(VirtualConstraint {
                oid: object_oid("constraint", &format!("{}:{}", table.name, constraint.name)),
                name: constraint.name.clone(),
                table: table.name.clone(),
                table_oid: table_oid(&table.name),
                kind: 'u',
                columns,
                column_numbers,
                expression: None,
                index_oid: Some(index_oid(&constraint.name)),
                referenced_table: None,
                referenced_columns: Vec::new(),
                on_delete: 'a',
                on_update: 'a',
                validated: true,
            });
        }
        for check in &table.checks {
            constraints.push(VirtualConstraint {
                oid: object_oid("constraint", &format!("{}:{}", table.name, check.name)),
                name: check.name.clone(),
                table: table.name.clone(),
                table_oid: table_oid(&table.name),
                kind: 'c',
                columns: Vec::new(),
                column_numbers: Vec::new(),
                expression: Some(check.expression.clone()),
                index_oid: None,
                referenced_table: None,
                referenced_columns: Vec::new(),
                on_delete: 'a',
                on_update: 'a',
                validated: check.validated,
            });
        }
        for foreign_key in &table.foreign_keys {
            let column_numbers = index_columns(
                rt,
                &table.name,
                foreign_key.columns.iter().map(String::as_str),
            )?;
            constraints.push(VirtualConstraint {
                oid: object_oid(
                    "constraint",
                    &format!("{}:{}", table.name, foreign_key.name),
                ),
                name: foreign_key.name.clone(),
                table: table.name.clone(),
                table_oid: table_oid(&table.name),
                kind: 'f',
                columns: foreign_key.columns.clone(),
                column_numbers,
                expression: None,
                index_oid: None,
                referenced_table: Some(foreign_key.referenced_table.clone()),
                referenced_columns: foreign_key.referenced_columns.clone(),
                on_delete: foreign_key.on_delete.tag(),
                on_update: foreign_key.on_update.tag(),
                validated: foreign_key.validated,
            });
        }
    }
    Ok(constraints)
}

fn index_columns<'a>(
    rt: &dyn ReadTransaction,
    table: &str,
    names: impl Iterator<Item = &'a str>,
) -> Result<Vec<i64>> {
    let names: Vec<String> = names.map(ToString::to_string).collect();
    let Some(table) = catalog::get_table(rt, table)? else {
        return Ok(Vec::new());
    };
    Ok(names
        .iter()
        .map(|name| table.column(name).map_or(0, |(index, _)| index as i64 + 1))
        .collect())
}

fn pg_index(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("indexrelid", ColumnType::BigInt),
        ("indrelid", ColumnType::BigInt),
        ("indnatts", ColumnType::BigInt),
        ("indnkeyatts", ColumnType::BigInt),
        ("indisunique", ColumnType::Boolean),
        ("indnullsnotdistinct", ColumnType::Boolean),
        ("indisprimary", ColumnType::Boolean),
        ("indisexclusion", ColumnType::Boolean),
        ("indimmediate", ColumnType::Boolean),
        ("indisclustered", ColumnType::Boolean),
        ("indisvalid", ColumnType::Boolean),
        ("indcheckxmin", ColumnType::Boolean),
        ("indisready", ColumnType::Boolean),
        ("indislive", ColumnType::Boolean),
        ("indisreplident", ColumnType::Boolean),
        ("indkey", ColumnType::Text),
        ("indcollation", ColumnType::Text),
        ("indclass", ColumnType::Text),
        ("indoption", ColumnType::Text),
        ("indexprs", ColumnType::Text),
        ("indpred", ColumnType::Text),
    ];
    let rows = virtual_indexes(rt)?
        .into_iter()
        .map(|index| {
            let attnums = index
                .column_numbers
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" ");
            let opclasses = vec!["0"; index.column_numbers.len()].join(" ");
            vec![
                integer(index.oid),
                integer(index.table_oid),
                integer(index.columns.len() as i64),
                integer(index.columns.len() as i64),
                boolean(index.unique),
                boolean(false),
                boolean(index.primary),
                boolean(false),
                boolean(true),
                boolean(false),
                boolean(true),
                boolean(false),
                boolean(true),
                boolean(true),
                boolean(false),
                text(attnums),
                text(opclasses),
                text("0"),
                text("0"),
                Value::Null,
                index.predicate.as_deref().map_or(Value::Null, text),
            ]
        })
        .collect();
    Ok(relation_with(alias, "pg_index", columns, rows))
}

fn pg_constraint(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("oid", ColumnType::BigInt),
        ("conname", ColumnType::Text),
        ("connamespace", ColumnType::BigInt),
        ("contype", ColumnType::Text),
        ("condeferrable", ColumnType::Boolean),
        ("condeferred", ColumnType::Boolean),
        ("convalidated", ColumnType::Boolean),
        ("conrelid", ColumnType::BigInt),
        ("contypid", ColumnType::BigInt),
        ("conindid", ColumnType::BigInt),
        ("conparentid", ColumnType::BigInt),
        ("confrelid", ColumnType::BigInt),
        ("confupdtype", ColumnType::Text),
        ("confdeltype", ColumnType::Text),
        ("confmatchtype", ColumnType::Text),
        ("conislocal", ColumnType::Boolean),
        ("coninhcount", ColumnType::BigInt),
        ("connoinherit", ColumnType::Boolean),
        ("conkey", ColumnType::Text),
        ("confkey", ColumnType::Text),
        ("conpfeqop", ColumnType::Text),
        ("conppeqop", ColumnType::Text),
        ("conffeqop", ColumnType::Text),
        ("conexclop", ColumnType::Text),
        ("conbin", ColumnType::Text),
        ("consrc", ColumnType::Text),
    ];
    let rows = virtual_constraints(rt)?
        .into_iter()
        .map(|constraint| {
            let keys = constraint
                .column_numbers
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" ");
            vec![
                integer(constraint.oid),
                text(constraint.name),
                integer(MAIN_NAMESPACE),
                text(constraint.kind.to_string()),
                boolean(false),
                boolean(false),
                boolean(constraint.validated),
                integer(constraint.table_oid),
                integer(0),
                integer(constraint.index_oid.unwrap_or(0)),
                integer(0),
                integer(constraint.referenced_table.as_deref().map_or(0, table_oid)),
                text(constraint.on_update.to_string()),
                text(constraint.on_delete.to_string()),
                text("s"),
                boolean(true),
                integer(0),
                boolean(false),
                text(keys),
                if constraint.referenced_columns.is_empty() {
                    Value::Null
                } else {
                    text(
                        constraint
                            .referenced_columns
                            .iter()
                            .map(|column| {
                                index_columns(
                                    rt,
                                    &constraint.table,
                                    std::iter::once(column.as_str()),
                                )
                                .map(|numbers| numbers[0].to_string())
                                .unwrap_or_default()
                            })
                            .collect::<Vec<_>>()
                            .join(" "),
                    )
                },
                Value::Null,
                Value::Null,
                Value::Null,
                Value::Null,
                constraint
                    .expression
                    .as_ref()
                    .map(|value| text(value.clone()))
                    .unwrap_or(Value::Null),
                constraint
                    .expression
                    .as_ref()
                    .map(|value| text(value.clone()))
                    .unwrap_or(Value::Null),
            ]
        })
        .collect();
    Ok(relation_with(alias, "pg_constraint", columns, rows))
}

fn pg_statistic_ext(alias: Option<&str>) -> Relation {
    let columns = &[
        ("oid", ColumnType::BigInt),
        ("stxrelid", ColumnType::BigInt),
        ("stxname", ColumnType::Text),
        ("stxnamespace", ColumnType::BigInt),
        ("stxowner", ColumnType::BigInt),
        ("stxkeys", ColumnType::Text),
        ("stxkind", ColumnType::Text),
        ("stxstattarget", ColumnType::BigInt),
        ("stxexprs", ColumnType::Text),
    ];
    relation_with(alias, "pg_statistic_ext", columns, Vec::new())
}

fn pg_settings(alias: Option<&str>) -> Relation {
    let columns = &[
        ("name", ColumnType::Text),
        ("setting", ColumnType::Text),
        ("unit", ColumnType::Text),
        ("category", ColumnType::Text),
        ("short_desc", ColumnType::Text),
        ("extra_desc", ColumnType::Text),
        ("context", ColumnType::Text),
        ("vartype", ColumnType::Text),
        ("source", ColumnType::Text),
        ("min_val", ColumnType::Text),
        ("max_val", ColumnType::Text),
        ("enumvals", ColumnType::Text),
        ("boot_val", ColumnType::Text),
        ("reset_val", ColumnType::Text),
        ("sourcefile", ColumnType::Text),
        ("sourceline", ColumnType::BigInt),
        ("pending_restart", ColumnType::Boolean),
    ];
    let settings = [
        ("application_name", ""),
        ("client_encoding", "UTF8"),
        ("DateStyle", "ISO, MDY"),
        ("integer_datetimes", "on"),
        ("IntervalStyle", "postgres"),
        ("is_superuser", "on"),
        ("max_identifier_length", "63"),
        ("search_path", "main"),
        ("server_version", "16.0"),
        ("server_version_num", "160000"),
        ("standard_conforming_strings", "on"),
        ("TimeZone", "UTC"),
        ("transaction isolation level", "read committed"),
    ];
    let rows = settings
        .iter()
        .map(|(name, value)| {
            vec![
                text(*name),
                text(*value),
                Value::Null,
                text("dayudb"),
                text("dayudb setting"),
                Value::Null,
                text("user"),
                text("string"),
                text("default"),
                Value::Null,
                Value::Null,
                Value::Null,
                text(*value),
                text(*value),
                Value::Null,
                integer(0),
                boolean(false),
            ]
        })
        .collect();
    relation_with(alias, "pg_settings", columns, rows)
}

fn pg_tablespace(alias: Option<&str>) -> Relation {
    let columns = &[
        ("oid", ColumnType::BigInt),
        ("spcname", ColumnType::Text),
        ("spcowner", ColumnType::BigInt),
        ("spcacl", ColumnType::Text),
        ("spcoptions", ColumnType::Text),
    ];
    let rows = vec![vec![
        integer(1663),
        text("pg_default"),
        integer(OWNER_OID),
        Value::Null,
        Value::Null,
    ]];
    relation_with(alias, "pg_tablespace", columns, rows)
}

fn pg_database(alias: Option<&str>) -> Relation {
    let columns = &[
        ("oid", ColumnType::BigInt),
        ("datname", ColumnType::Text),
        ("datdba", ColumnType::BigInt),
        ("encoding", ColumnType::BigInt),
        ("datlocprovider", ColumnType::Text),
        ("datistemplate", ColumnType::Boolean),
        ("datallowconn", ColumnType::Boolean),
        ("datconnlimit", ColumnType::BigInt),
        ("datfrozenxid", ColumnType::BigInt),
        ("datminmxid", ColumnType::BigInt),
        ("dattablespace", ColumnType::BigInt),
        ("datcollate", ColumnType::Text),
        ("datctype", ColumnType::Text),
        ("daticulocale", ColumnType::Text),
        ("daticurules", ColumnType::Text),
        ("datcollversion", ColumnType::Text),
        ("datacl", ColumnType::Text),
    ];
    let rows = vec![vec![
        integer(1),
        text("main"),
        integer(OWNER_OID),
        integer(6),
        text("b"),
        boolean(false),
        boolean(true),
        integer(-1),
        integer(0),
        integer(0),
        integer(1663),
        text("C.UTF-8"),
        text("C.UTF-8"),
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
    ]];
    relation_with(alias, "pg_database", columns, rows)
}

fn pg_proc(alias: Option<&str>) -> Relation {
    let columns = &[
        ("oid", ColumnType::BigInt),
        ("proname", ColumnType::Text),
        ("pronamespace", ColumnType::BigInt),
        ("proowner", ColumnType::BigInt),
        ("prokind", ColumnType::Text),
        ("prorettype", ColumnType::BigInt),
        ("proargtypes", ColumnType::Text),
    ];
    relation_with(alias, "pg_proc", columns, Vec::new())
}

fn pg_sequence(alias: Option<&str>) -> Relation {
    let columns = &[
        ("seqrelid", ColumnType::BigInt),
        ("seqtypid", ColumnType::BigInt),
        ("seqstart", ColumnType::BigInt),
        ("seqincrement", ColumnType::BigInt),
        ("seqmax", ColumnType::BigInt),
        ("seqmin", ColumnType::BigInt),
        ("seqcache", ColumnType::BigInt),
        ("seqcycle", ColumnType::Boolean),
    ];
    relation_with(alias, "pg_sequence", columns, Vec::new())
}

fn pg_enum(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("oid", ColumnType::BigInt),
        ("enumtypid", ColumnType::BigInt),
        ("enumsortorder", ColumnType::Double),
        ("enumlabel", ColumnType::Text),
    ];
    let mut rows = Vec::new();
    for value in catalog::list_enums(rt)? {
        let type_oid = object_oid("type", &value.name);
        for (index, label) in value.labels.iter().enumerate() {
            rows.push(vec![
                integer(object_oid("enum", &format!("{}:{}", value.name, label))),
                integer(type_oid),
                float(index as f64 + 1.0),
                text(label),
            ]);
        }
    }
    Ok(relation_with(alias, "pg_enum", columns, rows))
}

fn pg_description(alias: Option<&str>) -> Relation {
    let columns = &[
        ("objoid", ColumnType::BigInt),
        ("classoid", ColumnType::BigInt),
        ("objsubid", ColumnType::BigInt),
        ("description", ColumnType::Text),
    ];
    relation_with(alias, "pg_description", columns, Vec::new())
}

fn pg_shdescription(alias: Option<&str>) -> Relation {
    let columns = &[
        ("objoid", ColumnType::BigInt),
        ("classoid", ColumnType::BigInt),
        ("description", ColumnType::Text),
    ];
    relation_with(alias, "pg_shdescription", columns, Vec::new())
}

fn pg_inherits(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("inhrelid", ColumnType::BigInt),
        ("inhparent", ColumnType::BigInt),
        ("inhseqno", ColumnType::BigInt),
        ("inhdetachpending", ColumnType::Boolean),
    ];
    let rows = catalog::list_all_partition_children(rt)?
        .into_iter()
        .map(|child| {
            vec![
                integer(table_oid(&child.child)),
                integer(table_oid(&child.parent)),
                integer(1),
                boolean(false),
            ]
        })
        .collect();
    Ok(relation_with(alias, "pg_inherits", columns, rows))
}

/// `pg_range`：没有 range/multirange 类型，恒为空集（客户端会 `LEFT JOIN` 它）。
const PG_RANGE_COLUMNS: &[(&str, ColumnType)] = &[
    ("rngtypid", ColumnType::BigInt),
    ("rngsubtype", ColumnType::BigInt),
    ("rngmultitypid", ColumnType::BigInt),
    ("rngcollation", ColumnType::BigInt),
    ("rngsubopc", ColumnType::BigInt),
    ("rngcanonical", ColumnType::Text),
    ("rngsubdiff", ColumnType::Text),
];

fn empty_relation(alias: Option<&str>, name: &str) -> Relation {
    let columns = &[
        ("oid", ColumnType::BigInt),
        ("pubname", ColumnType::Text),
        ("puballtables", ColumnType::Boolean),
        ("pnpubid", ColumnType::BigInt),
        ("pnnspid", ColumnType::BigInt),
        ("prpubid", ColumnType::BigInt),
        ("prrelid", ColumnType::BigInt),
        ("prqual", ColumnType::Text),
        ("prattrs", ColumnType::Text),
    ];
    relation_with(alias, name, columns, Vec::new())
}

fn partition_bound_text(child: &catalog::PartitionChild) -> String {
    if child.is_default {
        return "DEFAULT".to_string();
    }
    match child.kind {
        catalog::PartitionKind::Range => format!(
            "FOR VALUES FROM ({}) TO ({})",
            child.from.as_deref().unwrap_or("MINVALUE"),
            child.to.as_deref().unwrap_or("MAXVALUE")
        ),
        catalog::PartitionKind::List => {
            format!("FOR VALUES IN ({})", child.values.join(", "))
        }
        catalog::PartitionKind::Hash => format!(
            "FOR VALUES WITH (MODULUS {}, REMAINDER {})",
            child.modulus.unwrap_or(0),
            child.remainder.unwrap_or(0)
        ),
    }
}

fn pg_matviews(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("schemaname", ColumnType::Text),
        ("matviewname", ColumnType::Text),
        ("matviewowner", ColumnType::Text),
        ("ispopulated", ColumnType::Boolean),
        ("definition", ColumnType::Text),
    ];
    let rows = catalog::list_materialized_views(rt)?
        .into_iter()
        .map(|view| {
            let (schema, relname) = split_relation_name(&view.name);
            vec![
                text(schema),
                text(relname),
                text(catalog::BOOTSTRAP_USER),
                boolean(true),
                text(view.sql),
            ]
        })
        .collect();
    Ok(relation_with(alias, "pg_matviews", columns, rows))
}

fn pg_stat_activity(alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("datid", ColumnType::BigInt),
        ("datname", ColumnType::Text),
        ("pid", ColumnType::BigInt),
        ("usesysid", ColumnType::BigInt),
        ("usename", ColumnType::Text),
        ("application_name", ColumnType::Text),
        ("client_addr", ColumnType::Text),
        ("backend_start", ColumnType::Timestamp),
        ("state", ColumnType::Text),
        ("query", ColumnType::Text),
    ];
    let rows = crate::activity::snapshot()
        .into_iter()
        .map(|activity| {
            vec![
                integer(1),
                text("main"),
                integer(activity.pid),
                integer(role_oid(&activity.user)),
                text(activity.user),
                Value::Null,
                Value::Null,
                Value::Timestamp(activity.backend_start),
                text(activity.state),
                text(activity.query),
            ]
        })
        .collect();
    Ok(relation_with(alias, "pg_stat_activity", columns, rows))
}

fn pg_stat_user_tables(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("relid", ColumnType::BigInt),
        ("schemaname", ColumnType::Text),
        ("relname", ColumnType::Text),
        ("n_live_tup", ColumnType::BigInt),
        ("n_tup_ins", ColumnType::BigInt),
        ("n_tup_upd", ColumnType::BigInt),
        ("n_tup_del", ColumnType::BigInt),
    ];
    let mut rows = Vec::new();
    for table in catalog::list_tables(rt)? {
        let live = rt.scan_prefix(&catalog::row_prefix(&table.name))?.count() as i64;
        let (schema, relname) = split_relation_name(&table.name);
        rows.push(vec![
            integer(table_oid(&table.name)),
            text(schema),
            text(relname),
            integer(live),
            integer(0),
            integer(0),
            integer(0),
        ]);
    }
    Ok(relation_with(alias, "pg_stat_user_tables", columns, rows))
}

fn pg_policy(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("oid", ColumnType::BigInt),
        ("polname", ColumnType::Text),
        ("polrelid", ColumnType::BigInt),
        ("polcmd", ColumnType::Text),
        ("polpermissive", ColumnType::Boolean),
        ("polroles", ColumnType::Text),
        ("polqual", ColumnType::Text),
        ("polwithcheck", ColumnType::Text),
    ];
    let mut rows = Vec::new();
    for table in catalog::list_tables(rt)? {
        for policy in &table.policies {
            let roles = if policy.roles.is_empty() {
                "0".to_string()
            } else {
                policy
                    .roles
                    .iter()
                    .map(|role| role_oid(role).to_string())
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            rows.push(vec![
                integer(object_oid(
                    "policy",
                    &format!("{}:{}", table.name, policy.name),
                )),
                text(&policy.name),
                integer(table_oid(&table.name)),
                text(policy.command.tag().to_string()),
                boolean(policy.permissive),
                text(roles),
                policy
                    .using
                    .as_ref()
                    .map(|value| text(value.clone()))
                    .unwrap_or(Value::Null),
                policy
                    .check
                    .as_ref()
                    .map(|value| text(value.clone()))
                    .unwrap_or(Value::Null),
            ]);
        }
    }
    Ok(relation_with(alias, "pg_policy", columns, rows))
}

fn pg_policies(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("schemaname", ColumnType::Text),
        ("tablename", ColumnType::Text),
        ("policyname", ColumnType::Text),
        ("permissive", ColumnType::Text),
        ("roles", ColumnType::Text),
        ("cmd", ColumnType::Text),
        ("qual", ColumnType::Text),
        ("with_check", ColumnType::Text),
    ];
    let mut rows = Vec::new();
    for table in catalog::list_tables(rt)? {
        for policy in &table.policies {
            let (schema, relname) = split_relation_name(&table.name);
            rows.push(vec![
                text(schema),
                text(relname),
                text(&policy.name),
                text(if policy.permissive {
                    "PERMISSIVE"
                } else {
                    "RESTRICTIVE"
                }),
                text(if policy.roles.is_empty() {
                    "{public}".to_string()
                } else {
                    format!("{{{}}}", policy.roles.join(","))
                }),
                text(policy.command.name()),
                policy
                    .using
                    .as_ref()
                    .map(|value| text(value.clone()))
                    .unwrap_or(Value::Null),
                policy
                    .check
                    .as_ref()
                    .map(|value| text(value.clone()))
                    .unwrap_or(Value::Null),
            ]);
        }
    }
    Ok(relation_with(alias, "pg_policies", columns, rows))
}

/// `pg_authid`：角色与 SCRAM 校验子（`rolpassword`）。只对超级用户有意义——
/// 我们的视图没有会话身份，因此对所有会话可见（文档标注）。
fn pg_authid(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("oid", ColumnType::BigInt),
        ("rolname", ColumnType::Text),
        ("rolsuper", ColumnType::Boolean),
        ("rolinherit", ColumnType::Boolean),
        ("rolcreaterole", ColumnType::Boolean),
        ("rolcreatedb", ColumnType::Boolean),
        ("rolcanlogin", ColumnType::Boolean),
        ("rolreplication", ColumnType::Boolean),
        ("rolbypassrls", ColumnType::Boolean),
        ("rolconnlimit", ColumnType::BigInt),
        ("rolpassword", ColumnType::Text),
        ("rolvaliduntil", ColumnType::Text),
    ];
    let mut rows = Vec::new();
    for role in catalog::list_roles(rt)? {
        rows.push(vec![
            integer(role_oid(&role.name)),
            text(role.name),
            boolean(role.superuser),
            boolean(true),
            boolean(role.createrole),
            boolean(role.createdb),
            boolean(role.login),
            boolean(false),
            boolean(false),
            integer(-1),
            role.password
                .as_ref()
                .map_or(Value::Null, |verifier| text(verifier.to_pg_string())),
            Value::Null,
        ]);
    }
    Ok(relation_with(alias, "pg_authid", columns, rows))
}

/// `pg_shadow`：`pg_authid` 的兼容视图（`passwd` 即 `rolpassword`）。
fn pg_shadow(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("usename", ColumnType::Text),
        ("usesysid", ColumnType::BigInt),
        ("usecreatedb", ColumnType::Boolean),
        ("usesuper", ColumnType::Boolean),
        ("userepl", ColumnType::Boolean),
        ("usebypassrls", ColumnType::Boolean),
        ("passwd", ColumnType::Text),
        ("valuntil", ColumnType::Text),
        ("useconfig", ColumnType::Text),
    ];
    let mut rows = Vec::new();
    for role in catalog::list_roles(rt)? {
        let oid = role_oid(&role.name);
        rows.push(vec![
            text(role.name),
            integer(oid),
            boolean(role.createdb),
            boolean(role.superuser),
            boolean(false),
            boolean(false),
            role.password
                .as_ref()
                .map_or(Value::Null, |verifier| text(verifier.to_pg_string())),
            Value::Null,
            Value::Null,
        ]);
    }
    Ok(relation_with(alias, "pg_shadow", columns, rows))
}

fn pg_roles(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("oid", ColumnType::BigInt),
        ("rolname", ColumnType::Text),
        ("rolsuper", ColumnType::Boolean),
        ("rolinherit", ColumnType::Boolean),
        ("rolcreaterole", ColumnType::Boolean),
        ("rolcreatedb", ColumnType::Boolean),
        ("rolcanlogin", ColumnType::Boolean),
        ("rolreplication", ColumnType::Boolean),
        ("rolconnlimit", ColumnType::BigInt),
        ("rolpassword", ColumnType::Text),
        ("rolvaliduntil", ColumnType::Text),
        ("rolbypassrls", ColumnType::Boolean),
        ("rolconfig", ColumnType::Text),
    ];
    let mut rows = Vec::new();
    for role in catalog::list_roles(rt)? {
        rows.push(vec![
            integer(role_oid(&role.name)),
            text(role.name),
            boolean(role.superuser),
            boolean(true),
            boolean(role.superuser),
            boolean(role.superuser),
            boolean(role.login),
            boolean(false),
            integer(-1),
            text("********"),
            Value::Null,
            boolean(false),
            Value::Null,
        ]);
    }
    Ok(relation_with(alias, "pg_roles", columns, rows))
}

fn pg_opclass(alias: Option<&str>) -> Relation {
    let columns = &[
        ("oid", ColumnType::BigInt),
        ("opcmethod", ColumnType::BigInt),
        ("opcname", ColumnType::Text),
        ("opcnamespace", ColumnType::BigInt),
        ("opcowner", ColumnType::BigInt),
        ("opcfamily", ColumnType::BigInt),
        ("opcintype", ColumnType::BigInt),
        ("opcdefault", ColumnType::Boolean),
        ("opckeytype", ColumnType::BigInt),
    ];
    // dayudb 只有默认 btree 操作符类；`indclass` 里的 0 指向它。
    let rows = vec![vec![
        integer(0),
        integer(403),
        text("default"),
        integer(PG_CATALOG_NAMESPACE),
        integer(OWNER_OID),
        integer(0),
        integer(25),
        boolean(true),
        integer(0),
    ]];
    relation_with(alias, "pg_opclass", columns, rows)
}

fn pg_attribute(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("attrelid", ColumnType::BigInt),
        ("attname", ColumnType::Text),
        ("atttypid", ColumnType::BigInt),
        ("attstattarget", ColumnType::BigInt),
        ("attlen", ColumnType::BigInt),
        ("attnum", ColumnType::BigInt),
        ("attndims", ColumnType::BigInt),
        ("attcacheoff", ColumnType::BigInt),
        ("atttypmod", ColumnType::BigInt),
        ("attbyval", ColumnType::Boolean),
        ("attalign", ColumnType::Text),
        ("attstorage", ColumnType::Text),
        ("attcompression", ColumnType::Text),
        ("attnotnull", ColumnType::Boolean),
        ("atthasdef", ColumnType::Boolean),
        ("attidentity", ColumnType::Text),
        ("attgenerated", ColumnType::Text),
        ("attisdropped", ColumnType::Boolean),
        ("attislocal", ColumnType::Boolean),
        ("attinhcount", ColumnType::BigInt),
        ("attcollation", ColumnType::BigInt),
        ("attacl", ColumnType::Text),
        ("attoptions", ColumnType::Text),
        ("attfdwoptions", ColumnType::Text),
        ("attmissingval", ColumnType::Text),
    ];
    let mut rows = Vec::new();
    for table in catalog::list_tables(rt)? {
        let relid = table_oid(&table.name);
        for (index, column) in table.columns.iter().enumerate() {
            rows.push(vec![
                integer(relid),
                text(&column.name),
                integer(if let Some(reference) = &column.type_ref {
                    object_oid("type", named_type_name(reference))
                } else {
                    declared_oid(column.declared_name(), column.ty)
                }),
                integer(-1),
                integer(if column.type_ref.is_some() {
                    -1
                } else {
                    declared_size(column.declared_name(), column.ty)
                }),
                integer(index as i64 + 1),
                integer(0),
                integer(-1),
                integer(if column.type_ref.is_some() {
                    -1
                } else {
                    i64::from(column.type_modifier)
                }),
                boolean(column.type_ref.is_none() && declared_byval(column.declared_name())),
                text("i"),
                text("p"),
                Value::Null,
                boolean(column.not_null),
                boolean(column.default.is_some()),
                text(match &column.sequence {
                    Some(sequence) if sequence.identity && sequence.always => "a",
                    Some(sequence) if sequence.identity => "d",
                    _ => "",
                }),
                text(if column.generated.is_some() { "s" } else { "" }),
                boolean(false),
                boolean(true),
                integer(0),
                integer(0),
                Value::Null,
                Value::Null,
                Value::Null,
                Value::Null,
            ]);
        }
    }
    for view in catalog::list_views(rt)? {
        let relid = view_oid(&view.name);
        for (index, column) in view.columns.iter().enumerate() {
            rows.push(vec![
                integer(relid),
                text(column),
                integer(25),
                integer(-1),
                integer(-1),
                integer(index as i64 + 1),
                integer(0),
                integer(-1),
                integer(-1),
                boolean(false),
                text("i"),
                text("x"),
                Value::Null,
                boolean(false),
                boolean(false),
                text(""),
                text(""),
                boolean(false),
                boolean(true),
                integer(0),
                integer(0),
                Value::Null,
                Value::Null,
                Value::Null,
                Value::Null,
            ]);
        }
    }
    Ok(relation_with(alias, "pg_attribute", columns, rows))
}

fn pg_attrdef(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("adrelid", ColumnType::BigInt),
        ("adnum", ColumnType::BigInt),
        ("adbin", ColumnType::Text),
    ];
    let mut rows = Vec::new();
    for table in catalog::list_tables(rt)? {
        let relid = table_oid(&table.name);
        for (index, column) in table.columns.iter().enumerate() {
            if let Some(default) = &column.default {
                rows.push(vec![
                    integer(relid),
                    integer(index as i64 + 1),
                    text(default),
                ]);
            }
        }
    }
    Ok(relation_with(alias, "pg_attrdef", columns, rows))
}

fn pg_type(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("oid", ColumnType::BigInt),
        ("typname", ColumnType::Text),
        ("typnamespace", ColumnType::BigInt),
        ("typowner", ColumnType::BigInt),
        ("typlen", ColumnType::BigInt),
        ("typbyval", ColumnType::Boolean),
        ("typtype", ColumnType::Text),
        ("typcategory", ColumnType::Text),
        ("typispreferred", ColumnType::Boolean),
        ("typisdefined", ColumnType::Boolean),
        ("typdelim", ColumnType::Text),
        ("typrelid", ColumnType::BigInt),
        ("typelem", ColumnType::BigInt),
        ("typarray", ColumnType::BigInt),
        ("typinput", ColumnType::BigInt),
        ("typoutput", ColumnType::BigInt),
        ("typreceive", ColumnType::BigInt),
        ("typsend", ColumnType::BigInt),
        ("typmodin", ColumnType::BigInt),
        ("typmodout", ColumnType::BigInt),
        ("typanalyze", ColumnType::BigInt),
        ("typalign", ColumnType::Text),
        ("typstorage", ColumnType::Text),
        ("typnotnull", ColumnType::Boolean),
        ("typbasetype", ColumnType::BigInt),
        ("typtypmod", ColumnType::BigInt),
        ("typndims", ColumnType::BigInt),
        ("typcollation", ColumnType::BigInt),
        ("typdefaultbin", ColumnType::Text),
        ("typdefault", ColumnType::Text),
        ("typacl", ColumnType::Text),
    ];
    // (oid, typname, typlen, typbyval, typcategory, typelem, typarray)
    let types = [
        (16, "bool", 1, true, "B", 0, 1000),
        (17, "bytea", -1, false, "U", 0, 0),
        (18, "char", 1, true, "S", 0, 0),
        (19, "name", 64, false, "S", 0, 0),
        (20, "int8", 8, true, "N", 0, 1016),
        (21, "int2", 2, true, "N", 0, 0),
        (23, "int4", 4, true, "N", 0, 1007),
        (24, "regproc", 4, true, "N", 0, 0),
        (25, "text", -1, false, "S", 0, 1009),
        (26, "oid", 4, true, "N", 0, 0),
        (114, "json", -1, false, "U", 0, 0),
        (700, "float4", 4, true, "N", 0, 0),
        (701, "float8", 8, true, "N", 0, 1022),
        (1042, "bpchar", -1, false, "S", 0, 0),
        (1043, "varchar", -1, false, "S", 0, 0),
        (1082, "date", 4, true, "D", 0, 0),
        (1083, "time", 8, true, "D", 0, 0),
        (1114, "timestamp", 8, true, "D", 0, 0),
        (1184, "timestamptz", 8, true, "D", 0, 0),
        (1186, "interval", 16, false, "T", 0, 0),
        (1700, "numeric", -1, false, "N", 0, 0),
        (2205, "regclass", 4, true, "N", 0, 0),
        (2206, "regtype", 4, true, "N", 0, 0),
        (2950, "uuid", 16, false, "U", 0, 0),
        (3802, "jsonb", -1, false, "U", 0, 0),
        (4089, "regnamespace", 4, true, "N", 0, 0),
        (4096, "regrole", 4, true, "N", 0, 0),
        // 数组类型：`typelem` 指元素类型，`typarray` 为 0（PG 同）。
        (1000, "_bool", -1, false, "A", 16, 0),
        (1007, "_int4", -1, false, "A", 23, 0),
        (1009, "_text", -1, false, "A", 25, 0),
        (1016, "_int8", -1, false, "A", 20, 0),
        (1022, "_float8", -1, false, "A", 701, 0),
    ];
    let mut rows: Vec<Vec<Value>> = types
        .iter()
        .map(|(oid, name, len, byval, category, elem, array)| {
            vec![
                integer(*oid),
                text(*name),
                integer(PG_CATALOG_NAMESPACE),
                integer(OWNER_OID),
                integer(*len),
                boolean(*byval),
                text("b"),
                text(*category),
                boolean(false),
                boolean(true),
                text(","),
                integer(0),
                integer(*elem),
                integer(*array),
                integer(0),
                integer(0),
                integer(0),
                integer(0),
                integer(0),
                integer(0),
                integer(0),
                text("i"),
                text("p"),
                boolean(false),
                integer(0),
                integer(-1),
                integer(0),
                integer(0),
                Value::Null,
                Value::Null,
                Value::Null,
            ]
        })
        .collect();
    for value in catalog::list_enums(rt)? {
        rows.push(vec![
            integer(object_oid("type", &value.name)),
            text(value.name),
            integer(MAIN_NAMESPACE),
            integer(OWNER_OID),
            integer(-1),
            boolean(false),
            text("e"),
            text("E"),
            boolean(false),
            boolean(true),
            text(","),
            integer(0),
            integer(0),
            integer(0),
            integer(0),
            integer(0),
            integer(0),
            integer(0),
            integer(0),
            integer(0),
            integer(0),
            text("i"),
            text("p"),
            boolean(false),
            integer(0),
            integer(-1),
            integer(0),
            integer(0),
            Value::Null,
            Value::Null,
            Value::Null,
        ]);
    }
    for domain in catalog::list_domains(rt)? {
        rows.push(vec![
            integer(object_oid("type", &domain.name)),
            text(domain.name),
            integer(MAIN_NAMESPACE),
            integer(OWNER_OID),
            integer(-1),
            boolean(false),
            text("d"),
            text("N"),
            boolean(false),
            boolean(true),
            text(","),
            integer(0),
            integer(0),
            integer(0),
            integer(0),
            integer(0),
            integer(0),
            integer(0),
            integer(0),
            integer(0),
            integer(0),
            text("i"),
            text("p"),
            boolean(domain.not_null),
            integer(type_oid(domain.base)),
            integer(-1),
            integer(0),
            integer(0),
            domain
                .default
                .as_ref()
                .map(|value| text(value.clone()))
                .unwrap_or(Value::Null),
            Value::Null,
            Value::Null,
        ]);
    }
    Ok(relation_with(alias, "pg_type", columns, rows))
}

fn pg_collation(alias: Option<&str>) -> Relation {
    let columns = &[
        ("oid", ColumnType::BigInt),
        ("collname", ColumnType::Text),
        ("collnamespace", ColumnType::BigInt),
        ("collowner", ColumnType::BigInt),
        ("collprovider", ColumnType::Text),
        ("collisdeterministic", ColumnType::Boolean),
        ("collencoding", ColumnType::BigInt),
        ("collcollate", ColumnType::Text),
        ("collctype", ColumnType::Text),
        ("collversion", ColumnType::Text),
    ];
    relation_with(alias, "pg_collation", columns, Vec::new())
}

fn information_schema_tables(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("table_catalog", ColumnType::Text),
        ("table_schema", ColumnType::Text),
        ("table_name", ColumnType::Text),
        ("table_type", ColumnType::Text),
        ("self_referencing_column_name", ColumnType::Text),
        ("reference_generation", ColumnType::Text),
        ("user_defined_type_catalog", ColumnType::Text),
        ("user_defined_type_schema", ColumnType::Text),
        ("user_defined_type_name", ColumnType::Text),
        ("is_insertable_into", ColumnType::Text),
        ("is_typed", ColumnType::Text),
        ("commit_action", ColumnType::Text),
    ];
    let mut rows = Vec::new();
    for table in catalog::list_tables(rt)? {
        let (schema, relname) = split_relation_name(&table.name);
        rows.push(vec![
            text("main"),
            text(schema),
            text(relname),
            text("BASE TABLE"),
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            text("YES"),
            text("NO"),
            Value::Null,
        ]);
    }
    for view in catalog::list_views(rt)? {
        let (schema, relname) = split_relation_name(&view.name);
        rows.push(vec![
            text("main"),
            text(schema),
            text(relname),
            text("VIEW"),
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            text("YES"),
            text("NO"),
            Value::Null,
        ]);
    }
    Ok(relation_with(
        alias,
        "information_schema.tables",
        columns,
        rows,
    ))
}

fn information_schema_columns(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("table_catalog", ColumnType::Text),
        ("table_schema", ColumnType::Text),
        ("table_name", ColumnType::Text),
        ("column_name", ColumnType::Text),
        ("ordinal_position", ColumnType::BigInt),
        ("column_default", ColumnType::Text),
        ("is_nullable", ColumnType::Text),
        ("data_type", ColumnType::Text),
        ("character_maximum_length", ColumnType::BigInt),
        ("character_octet_length", ColumnType::BigInt),
        ("numeric_precision", ColumnType::BigInt),
        ("numeric_precision_radix", ColumnType::BigInt),
        ("numeric_scale", ColumnType::BigInt),
        ("datetime_precision", ColumnType::BigInt),
        ("interval_type", ColumnType::Text),
        ("interval_precision", ColumnType::BigInt),
        ("character_set_catalog", ColumnType::Text),
        ("character_set_schema", ColumnType::Text),
        ("character_set_name", ColumnType::Text),
        ("collation_catalog", ColumnType::Text),
        ("collation_schema", ColumnType::Text),
        ("collation_name", ColumnType::Text),
        ("domain_catalog", ColumnType::Text),
        ("domain_schema", ColumnType::Text),
        ("domain_name", ColumnType::Text),
        ("udt_catalog", ColumnType::Text),
        ("udt_schema", ColumnType::Text),
        ("udt_name", ColumnType::Text),
        ("scope_catalog", ColumnType::Text),
        ("scope_schema", ColumnType::Text),
        ("scope_name", ColumnType::Text),
        ("maximum_cardinality", ColumnType::BigInt),
        ("dtd_identifier", ColumnType::Text),
        ("is_self_referencing", ColumnType::Text),
        ("is_identity", ColumnType::Text),
        ("identity_generation", ColumnType::Text),
        ("identity_start", ColumnType::Text),
        ("identity_increment", ColumnType::Text),
        ("identity_maximum", ColumnType::Text),
        ("identity_minimum", ColumnType::Text),
        ("identity_cycle", ColumnType::Text),
        ("is_generated", ColumnType::Text),
        ("generation_expression", ColumnType::Text),
        ("is_updatable", ColumnType::Text),
    ];
    let mut rows = Vec::new();
    for table in catalog::list_tables(rt)? {
        for (index, column) in table.columns.iter().enumerate() {
            rows.push(information_schema_column_row(
                &table.name,
                &column.name,
                index + 1,
                column.declared_name(),
                column.type_modifier,
                column.type_ref.as_deref().map(named_type_name),
                column.not_null,
                column.default.as_deref(),
                column.sequence.as_ref(),
                "YES",
            ));
        }
    }
    for view in catalog::list_views(rt)? {
        for (index, column) in view.columns.iter().enumerate() {
            rows.push(information_schema_column_row(
                &view.name,
                column,
                index + 1,
                "text",
                -1,
                None,
                false,
                None,
                None,
                "YES",
            ));
        }
    }
    Ok(relation_with(
        alias,
        "information_schema.columns",
        columns,
        rows,
    ))
}

#[allow(clippy::too_many_arguments)]
fn information_schema_column_row(
    table: &str,
    column: &str,
    position: usize,
    declared: &str,
    modifier: i32,
    named_type: Option<&str>,
    not_null: bool,
    default: Option<&str>,
    sequence: Option<&catalog::OwnedSequence>,
    updatable: &str,
) -> Vec<Value> {
    let data_type = if named_type.is_some() {
        "USER-DEFINED".to_string()
    } else {
        declared_data_type(declared).to_string()
    };
    let character_length = if matches!(declared, "varchar" | "bpchar") && modifier > 4 {
        Some(i64::from(modifier - 4))
    } else {
        None
    };
    let (precision, scale) = match declared {
        "int2" => (Some(16), Some(0)),
        "int4" => (Some(32), Some(0)),
        "int8" => (Some(64), Some(0)),
        "float4" => (Some(24), Some(0)),
        "float8" => (Some(53), Some(0)),
        "numeric" if modifier > 4 => {
            let value = i64::from(modifier - 4);
            (Some(value >> 16), Some(value & 0xffff))
        }
        _ => (None, None),
    };
    let (schema, relname) = split_relation_name(table);
    vec![
        text("main"),
        text(schema),
        text(relname),
        text(column),
        integer(position as i64),
        default.map_or(Value::Null, text),
        text(if not_null { "NO" } else { "YES" }),
        text(&data_type),
        character_length.map_or(Value::Null, integer),
        Value::Null,
        precision.map_or(Value::Null, integer),
        precision.map_or(Value::Null, |_| integer(2)),
        scale.map_or(Value::Null, integer),
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        text(named_type.unwrap_or(declared)),
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        integer(position as i64),
        text("NO"),
        text(if sequence.is_some_and(|sequence| sequence.identity) {
            "YES"
        } else {
            "NO"
        }),
        text(match sequence {
            Some(sequence) if sequence.identity && sequence.always => "ALWAYS",
            Some(sequence) if sequence.identity => "BY DEFAULT",
            _ => "",
        }),
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
        text("NEVER"),
        Value::Null,
        text(updatable),
    ]
}

fn information_schema_schemata(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("catalog_name", ColumnType::Text),
        ("schema_name", ColumnType::Text),
        ("schema_owner", ColumnType::Text),
        ("default_character_set_catalog", ColumnType::Text),
        ("default_character_set_schema", ColumnType::Text),
        ("default_character_set_name", ColumnType::Text),
        ("sql_path", ColumnType::Text),
    ];
    let mut rows = Vec::new();
    for schema in catalog::list_schemas(rt)? {
        if schema.name == "main" {
            continue;
        }
        let name = if schema.name == "public" {
            "public".to_string()
        } else {
            schema.name.clone()
        };
        rows.push(vec![
            text("main"),
            text(name),
            text(schema.owner),
            Value::Null,
            Value::Null,
            text("UTF8"),
            Value::Null,
        ]);
    }
    Ok(relation_with(
        alias,
        "information_schema.schemata",
        columns,
        rows,
    ))
}

fn information_schema_views(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("table_catalog", ColumnType::Text),
        ("table_schema", ColumnType::Text),
        ("table_name", ColumnType::Text),
        ("view_definition", ColumnType::Text),
        ("check_option", ColumnType::Text),
        ("is_updatable", ColumnType::Text),
        ("is_insertable_into", ColumnType::Text),
        ("is_trigger_updatable", ColumnType::Text),
        ("is_trigger_deletable", ColumnType::Text),
        ("is_trigger_insertable_into", ColumnType::Text),
    ];
    let rows = catalog::list_views(rt)?
        .into_iter()
        .map(|view| {
            vec![
                text("main"),
                text("main"),
                text(view.name),
                text(view.sql),
                text("NONE"),
                text("NO"),
                text("NO"),
                text("NO"),
                text("NO"),
                text("NO"),
            ]
        })
        .collect();
    Ok(relation_with(
        alias,
        "information_schema.views",
        columns,
        rows,
    ))
}

fn information_schema_sequences(rt: &dyn ReadTransaction, alias: Option<&str>) -> Result<Relation> {
    let columns = &[
        ("sequence_catalog", ColumnType::Text),
        ("sequence_schema", ColumnType::Text),
        ("sequence_name", ColumnType::Text),
        ("data_type", ColumnType::Text),
        ("numeric_precision", ColumnType::BigInt),
        ("numeric_precision_radix", ColumnType::BigInt),
        ("numeric_scale", ColumnType::BigInt),
        ("start_value", ColumnType::Text),
        ("minimum_value", ColumnType::Text),
        ("maximum_value", ColumnType::Text),
        ("increment", ColumnType::Text),
        ("cycle_option", ColumnType::Text),
    ];
    let rows = catalog::list_sequences(rt)?
        .into_iter()
        .map(|sequence| {
            vec![
                text("main"),
                text("main"),
                text(sequence.name),
                text("bigint"),
                integer(64),
                integer(2),
                integer(0),
                text(sequence.start.to_string()),
                text(sequence.min.to_string()),
                text(sequence.max.to_string()),
                text(sequence.increment.to_string()),
                text(if sequence.cycle { "YES" } else { "NO" }),
            ]
        })
        .collect();
    Ok(relation_with(
        alias,
        "information_schema.sequences",
        columns,
        rows,
    ))
}

fn information_schema_table_constraints(
    rt: &dyn ReadTransaction,
    alias: Option<&str>,
) -> Result<Relation> {
    let columns = &[
        ("constraint_catalog", ColumnType::Text),
        ("constraint_schema", ColumnType::Text),
        ("constraint_name", ColumnType::Text),
        ("table_catalog", ColumnType::Text),
        ("table_schema", ColumnType::Text),
        ("table_name", ColumnType::Text),
        ("constraint_type", ColumnType::Text),
        ("is_deferrable", ColumnType::Text),
        ("initially_deferred", ColumnType::Text),
        ("enforced", ColumnType::Text),
    ];
    let rows = virtual_constraints(rt)?
        .into_iter()
        .map(|constraint| {
            let kind = match constraint.kind {
                'p' => "PRIMARY KEY",
                'u' => "UNIQUE",
                'c' => "CHECK",
                'f' => "FOREIGN KEY",
                _ => "CHECK",
            };
            vec![
                text("main"),
                text("main"),
                text(constraint.name),
                text("main"),
                text("main"),
                text(constraint.table),
                text(kind),
                text("NO"),
                text("NO"),
                text("YES"),
            ]
        })
        .collect();
    Ok(relation_with(
        alias,
        "information_schema.table_constraints",
        columns,
        rows,
    ))
}

fn information_schema_table_privileges(
    rt: &dyn ReadTransaction,
    alias: Option<&str>,
    name: &str,
) -> Result<Relation> {
    let columns = &[
        ("grantor", ColumnType::Text),
        ("grantee", ColumnType::Text),
        ("table_catalog", ColumnType::Text),
        ("table_schema", ColumnType::Text),
        ("table_name", ColumnType::Text),
        ("privilege_type", ColumnType::Text),
        ("is_grantable", ColumnType::Text),
        ("with_hierarchy", ColumnType::Text),
    ];
    let mut rows = Vec::new();
    for grant in catalog::list_grants(rt, None)? {
        let owner = catalog::get_table(rt, &grant.table)?
            .map_or_else(|| catalog::BOOTSTRAP_USER.to_string(), |table| table.owner);
        for privilege in &grant.privileges {
            rows.push(vec![
                text(owner.clone()),
                text(&grant.grantee),
                text("main"),
                text("main"),
                text(&grant.table),
                text(privilege.name()),
                text(if grant.grant_option { "YES" } else { "NO" }),
                text(if *privilege == catalog::Privilege::Select {
                    "YES"
                } else {
                    "NO"
                }),
            ]);
        }
    }
    let _ = name;
    Ok(relation_with(
        alias,
        "information_schema.table_privileges",
        columns,
        rows,
    ))
}

fn information_schema_referential_constraints(
    rt: &dyn ReadTransaction,
    alias: Option<&str>,
) -> Result<Relation> {
    let columns = &[
        ("constraint_catalog", ColumnType::Text),
        ("constraint_schema", ColumnType::Text),
        ("constraint_name", ColumnType::Text),
        ("unique_constraint_catalog", ColumnType::Text),
        ("unique_constraint_schema", ColumnType::Text),
        ("unique_constraint_name", ColumnType::Text),
        ("match_option", ColumnType::Text),
        ("update_rule", ColumnType::Text),
        ("delete_rule", ColumnType::Text),
    ];
    let mut rows = Vec::new();
    for constraint in virtual_constraints(rt)?
        .into_iter()
        .filter(|constraint| constraint.kind == 'f')
    {
        let unique_name = constraint
            .referenced_table
            .as_deref()
            .map_or_else(String::new, |table| {
                unique_constraint_name(rt, table, &constraint.referenced_columns)
            });
        rows.push(vec![
            text("main"),
            text("main"),
            text(&constraint.name),
            text("main"),
            text("main"),
            text(unique_name),
            text("NONE"),
            text(rule_name(constraint.on_update)),
            text(rule_name(constraint.on_delete)),
        ]);
    }
    Ok(relation_with(
        alias,
        "information_schema.referential_constraints",
        columns,
        rows,
    ))
}

fn rule_name(tag: char) -> &'static str {
    match tag {
        'r' => "RESTRICT",
        'c' => "CASCADE",
        'n' => "SET NULL",
        'd' => "SET DEFAULT",
        _ => "NO ACTION",
    }
}

/// 父表上与被引用列匹配的唯一约束名（主键或唯一约束）。
fn unique_constraint_name(rt: &dyn ReadTransaction, table: &str, columns: &[String]) -> String {
    let Ok(Some(parent)) = catalog::get_table(rt, table) else {
        return String::new();
    };
    let matches = |candidate: &[String]| {
        candidate.len() == columns.len() && columns.iter().all(|item| candidate.contains(item))
    };
    if matches(&parent.primary_key) {
        return parent.primary_key_constraint_name();
    }
    parent
        .unique_constraints
        .iter()
        .find(|constraint| matches(&constraint.columns))
        .map(|constraint| constraint.name.clone())
        .unwrap_or_default()
}

fn information_schema_key_column_usage(
    rt: &dyn ReadTransaction,
    alias: Option<&str>,
) -> Result<Relation> {
    let columns = &[
        ("constraint_catalog", ColumnType::Text),
        ("constraint_schema", ColumnType::Text),
        ("constraint_name", ColumnType::Text),
        ("table_catalog", ColumnType::Text),
        ("table_schema", ColumnType::Text),
        ("table_name", ColumnType::Text),
        ("column_name", ColumnType::Text),
        ("ordinal_position", ColumnType::BigInt),
        ("position_in_unique_constraint", ColumnType::BigInt),
    ];
    let mut rows = Vec::new();
    for constraint in virtual_constraints(rt)? {
        if constraint.kind == 'f' {
            for (index, column) in constraint.columns.iter().enumerate() {
                rows.push(vec![
                    text("main"),
                    text("main"),
                    text(&constraint.name),
                    text("main"),
                    text("main"),
                    text(&constraint.table),
                    text(column),
                    integer(index as i64 + 1),
                    integer(index as i64 + 1),
                ]);
            }
            continue;
        }
        if constraint.kind != 'p' && constraint.kind != 'u' {
            continue;
        }
        for (index, column) in constraint.columns.iter().enumerate() {
            rows.push(vec![
                text("main"),
                text("main"),
                text(&constraint.name),
                text("main"),
                text("main"),
                text(&constraint.table),
                text(column),
                integer(index as i64 + 1),
                Value::Null,
            ]);
        }
    }
    Ok(relation_with(
        alias,
        "information_schema.key_column_usage",
        columns,
        rows,
    ))
}

fn pg_tables(rt: &dyn ReadTransaction, alias: Option<&str>, name: &str) -> Result<Relation> {
    let columns = &[
        ("schemaname", ColumnType::Text),
        ("tablename", ColumnType::Text),
        ("tableowner", ColumnType::Text),
        ("hasindexes", ColumnType::Boolean),
    ];
    let mut rows = Vec::new();
    for table in catalog::list_tables(rt)? {
        let has_indexes = !catalog::list_indexes(rt, Some(&table.name))?.is_empty();
        let (schema, relname) = split_relation_name(&table.name);
        rows.push(vec![
            text(schema),
            text(relname),
            text(table.owner),
            boolean(has_indexes),
        ]);
    }
    Ok(relation_with(alias, name, columns, rows))
}

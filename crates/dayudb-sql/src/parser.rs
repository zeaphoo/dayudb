use dayudb_catalog::{
    ArrayKind, ColumnType, PartitionKind, PolicyCommand, ReferentialAction, TriggerEvent,
    TriggerTiming,
};

use crate::ast::*;
use crate::copy::CopyOptions;
use crate::lexer::{lex, Token, TokenKind};
use crate::value::{parse_bytea, parse_date, parse_interval, parse_time, parse_timestamp};
use crate::{Error, Result, Value};

pub fn parse(sql: &str) -> Result<Statement> {
    let tokens = lex(sql)?;
    let mut parser = Parser {
        sql,
        tokens,
        pos: 0,
        depth: 0,
        last_type_array: false,
    };
    let statement = parser.parse_statement()?;
    parser.eat_symbol(";");
    if !matches!(parser.peek(), TokenKind::Eof) {
        return Err(Error::at(
            "42601",
            "only a single SQL statement is supported",
            parser.pos(),
        ));
    }
    Ok(statement)
}

/// 解析一个独立的表达式（用于 Catalog 中保存的 CHECK / DEFAULT）。
pub fn parse_expression(sql: &str) -> Result<Expr> {
    let tokens = lex(sql)?;
    let mut parser = Parser {
        sql,
        tokens,
        pos: 0,
        depth: 0,
        last_type_array: false,
    };
    let expr = parser.parse_expr()?;
    if !matches!(parser.peek(), TokenKind::Eof) {
        return Err(Error::at(
            "42601",
            "unexpected token after expression",
            parser.pos(),
        ));
    }
    Ok(expr)
}

struct Parser<'a> {
    sql: &'a str,
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
    last_type_array: bool,
}

impl Parser<'_> {
    fn peek(&self) -> &TokenKind {
        &self.tokens[self.pos].kind
    }

    fn peek_at(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().expect("lexer always emits EOF"))
    }

    fn pos(&self) -> usize {
        self.tokens[self.pos].pos
    }

    fn next(&mut self) -> TokenKind {
        let kind = self.tokens[self.pos].kind.clone();
        if !matches!(kind, TokenKind::Eof) {
            self.pos += 1;
        }
        kind
    }

    fn eat_word(&mut self, keyword: &str) -> bool {
        if self.tokens[self.pos].is_word(keyword) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn eat_symbol(&mut self, symbol: &str) -> bool {
        if self.tokens[self.pos].is_symbol(symbol) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_word(&mut self, keyword: &str) -> Result<()> {
        if self.eat_word(keyword) {
            Ok(())
        } else {
            Err(Error::at(
                "42601",
                format!("expected `{}`", keyword.to_uppercase()),
                self.pos(),
            ))
        }
    }

    fn expect_symbol(&mut self, symbol: &str) -> Result<()> {
        if self.eat_symbol(symbol) {
            Ok(())
        } else {
            Err(Error::at(
                "42601",
                format!("expected `{symbol}`"),
                self.pos(),
            ))
        }
    }

    fn ident(&mut self) -> Result<String> {
        let pos = self.pos();
        match self.next() {
            TokenKind::Word(word) => Ok(word.to_ascii_lowercase()),
            TokenKind::QuotedIdent(word) => Ok(word),
            _ => Err(Error::at("42601", "expected identifier", pos)),
        }
    }

    /// 解析对象名并校验 schema 前缀；返回裸对象名（`main`/`public` 归一）。
    fn object_name(&mut self) -> Result<String> {
        self.qualified_name(false)
    }

    /// `FROM` 中的对象名：额外允许 `pg_catalog` / `information_schema`，保留限定名。
    fn read_object_name(&mut self) -> Result<String> {
        self.qualified_name(true)
    }

    fn qualified_name(&mut self, allow_catalog: bool) -> Result<String> {
        let pos = self.pos();
        let first = self.ident()?;
        if !self.eat_symbol(".") {
            return Ok(first);
        }
        let second = self.ident()?;
        if matches!(self.peek(), TokenKind::Symbol(".")) {
            return Err(Error::at(
                "42601",
                "too many dotted names in object reference",
                pos,
            ));
        }
        match first.as_str() {
            // 保留限定符，由执行层规范化为裸名；否则 `public.t` 会错误地走 search_path。
            "main" | "public" => Ok(format!("{first}.{second}")),
            "pg_catalog" | "information_schema" => {
                if allow_catalog {
                    Ok(format!("{first}.{second}"))
                } else {
                    Err(Error::at(
                        "42501",
                        format!("permission denied: schema \"{first}\" is read-only"),
                        pos,
                    ))
                }
            }
            _ => Ok(format!("{first}.{second}")),
        }
    }

    fn text_between(&self, start_index: usize, end_index: usize) -> String {
        let start = self
            .tokens
            .get(start_index)
            .map_or(self.sql.len(), |token| token.pos);
        let end = self
            .tokens
            .get(end_index)
            .map_or(self.sql.len(), |token| token.pos);
        self.sql
            .get(start..end)
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    fn parse_statement(&mut self) -> Result<Statement> {
        if self.eat_word("backup") {
            self.expect_word("snapshot")?;
            self.expect_word("to")?;
            let path = match self.next() {
                TokenKind::String(value) => value,
                _ => {
                    return Err(Error::at(
                        "42601",
                        "BACKUP SNAPSHOT requires a string path",
                        self.pos(),
                    ))
                }
            };
            return Ok(Statement::BackupSnapshot { path });
        }
        if self.eat_word("comment") {
            self.expect_word("on")?;
            let kind = self.ident()?.to_ascii_lowercase();
            let name = self.object_name()?;
            self.expect_word("is")?;
            let comment = if self.eat_word("null") {
                None
            } else {
                match self.next() {
                    TokenKind::String(value) if value.is_empty() => None,
                    TokenKind::String(value) => Some(value),
                    _ => {
                        return Err(Error::at(
                            "42601",
                            "expected a comment string or NULL",
                            self.pos(),
                        ))
                    }
                }
            };
            return Ok(Statement::Comment {
                object: format!("{kind}:{name}"),
                comment,
            });
        }
        if self.eat_word("create") {
            return self.parse_create();
        }
        if self.eat_word("drop") {
            return self.parse_drop();
        }
        if self.eat_word("truncate") {
            self.eat_word("table");
            self.eat_word("only");
            let mut tables = Vec::new();
            loop {
                tables.push(self.object_name()?);
                if !self.eat_symbol(",") {
                    break;
                }
            }
            return Ok(Statement::Truncate { tables });
        }
        if self.eat_word("alter") {
            return self.parse_alter();
        }
        if self.eat_word("refresh") {
            self.expect_word("materialized")?;
            self.expect_word("view")?;
            if self.eat_word("concurrently") {
                return Err(Error::at(
                    "0A000",
                    "REFRESH MATERIALIZED VIEW CONCURRENTLY is not supported",
                    self.pos(),
                ));
            }
            return Ok(Statement::RefreshMaterializedView {
                name: self.object_name()?,
            });
        }
        if self.eat_word("merge") {
            return self.parse_merge();
        }
        if self.eat_word("grant") {
            return self.parse_grant();
        }
        if self.eat_word("revoke") {
            return self.parse_revoke();
        }
        if self.eat_word("insert") {
            return self.parse_insert();
        }
        if self.eat_word("with") {
            self.pos -= 1;
            return Ok(Statement::Select(self.parse_query()?));
        }
        if self.eat_word("select") {
            // `select` 已被消费，回退一格交给 parse_query。
            self.pos -= 1;
            return Ok(Statement::Select(self.parse_query()?));
        }
        if self.eat_word("update") {
            return self.parse_update();
        }
        if self.eat_word("delete") {
            return self.parse_delete();
        }
        if self.eat_word("explain") {
            let mut analyze = false;
            let mut costs = true;
            let mut verbose = false;
            if self.eat_symbol("(") {
                loop {
                    let option = self.ident()?;
                    let bare = matches!(
                        self.peek(),
                        TokenKind::Word(word)
                            if matches!(word.to_ascii_lowercase().as_str(), "on" | "off" | "true" | "false" | "1" | "0")
                    );
                    let value = if bare {
                        let word = self.ident()?;
                        matches!(word.as_str(), "on" | "true" | "1")
                    } else {
                        true
                    };
                    match option.as_str() {
                        "analyze" => analyze = value,
                        "costs" => costs = value,
                        "verbose" => verbose = value,
                        "format" => {
                            let format = self.ident()?;
                            if format != "text" {
                                return Err(Error::at(
                                    "0A000",
                                    "only EXPLAIN FORMAT TEXT is supported",
                                    self.pos(),
                                ));
                            }
                        }
                        // 只影响输出细节的选项：接受但不额外渲染。
                        "buffers" | "timing" | "summary" | "settings" | "wal" | "generic_plan" => {}
                        other => {
                            return Err(Error::at(
                                "0A000",
                                format!("EXPLAIN option \"{other}\" is not supported"),
                                self.pos(),
                            ));
                        }
                    }
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
                self.expect_symbol(")")?;
            } else {
                analyze = self.eat_word("analyze");
                if self.eat_word("verbose") {
                    return Err(Error::at(
                        "0A000",
                        "EXPLAIN VERBOSE is not supported",
                        self.pos(),
                    ));
                }
            }
            let inner = self.parse_statement()?;
            return Ok(Statement::Explain {
                analyze,
                costs,
                verbose,
                statement: Box::new(inner),
            });
        }
        if self.eat_word("vacuum") {
            let (analyze, table) = self.parse_vacuum_options()?;
            return Ok(Statement::Vacuum { analyze, table });
        }
        if self.eat_word("analyze") {
            if self.eat_word("verbose") {
                return Err(Error::at(
                    "0A000",
                    "ANALYZE VERBOSE is not supported",
                    self.pos(),
                ));
            }
            let table =
                if matches!(self.peek(), TokenKind::Eof) || self.tokens[self.pos].is_symbol(";") {
                    None
                } else {
                    Some(self.ident()?)
                };
            return Ok(Statement::Analyze { table });
        }
        if self.eat_word("begin") {
            self.eat_word("transaction");
            self.eat_word("work");
            let isolation = self.parse_isolation_clause()?;
            return Ok(Statement::Begin { isolation });
        }
        if self.eat_word("start") {
            self.expect_word("transaction")?;
            let isolation = self.parse_isolation_clause()?;
            return Ok(Statement::Begin { isolation });
        }
        if self.eat_word("set") {
            if self.eat_word("session") {
                if self.eat_word("authorization") {
                    let role = if self.eat_word("default") {
                        None
                    } else if matches!(self.peek(), TokenKind::String(_)) {
                        match self.next() {
                            TokenKind::String(value) => Some(value),
                            _ => unreachable!(),
                        }
                    } else {
                        Some(self.ident()?)
                    };
                    return Ok(Statement::SetSessionAuthorization { role });
                }
                self.pos -= 1;
            }
            if self.eat_word("transaction") {
                self.expect_word("isolation")?;
                self.expect_word("level")?;
                let isolation = self.parse_isolation_level()?;
                return Ok(Statement::SetTransaction { isolation });
            }
            if self.eat_word("role") {
                // `SET ROLE <name>` / `SET ROLE NONE`
                let role = if self.eat_word("none") {
                    None
                } else {
                    Some(self.ident()?)
                };
                return Ok(Statement::SetRole { role });
            }
            self.eat_word("session");
            let local = self.eat_word("local");
            let name = self.ident()?;
            if !self.eat_word("to") {
                self.expect_symbol("=")?;
            }
            let start = self.pos;
            while !matches!(self.peek(), TokenKind::Eof | TokenKind::Symbol(";")) {
                self.next();
            }
            let value = self.text_between(start, self.pos);
            return Ok(Statement::SetVariable { name, value, local });
        }
        if self.eat_word("show") {
            if self.eat_word("all") {
                return Ok(Statement::Show { name: "all".into() });
            }
            // PG 的 `SHOW TRANSACTION ISOLATION LEVEL` / `SHOW TRANSACTION READ ONLY`
            if self.tokens[self.pos].is_word("transaction") {
                self.next();
                if self.eat_word("isolation") {
                    self.expect_word("level")?;
                    return Ok(Statement::Show {
                        name: "transaction_isolation".into(),
                    });
                }
                if self.eat_word("read") {
                    self.expect_word("only")?;
                    return Ok(Statement::Show {
                        name: "transaction_read_only".into(),
                    });
                }
                return Err(Error::at(
                    "42601",
                    "expected ISOLATION LEVEL or READ ONLY after SHOW TRANSACTION",
                    self.pos(),
                ));
            }
            let start = self.pos;
            while !matches!(self.peek(), TokenKind::Eof | TokenKind::Symbol(";")) {
                self.next();
            }
            let name = self.text_between(start, self.pos).to_ascii_lowercase();
            return Ok(Statement::Show { name });
        }
        if self.eat_word("reset") {
            if self.eat_word("all") {
                return Ok(Statement::ResetVariable { name: None });
            }
            if self.eat_word("role") {
                return Ok(Statement::SetRole { role: None });
            }
            if self.eat_word("session") {
                self.expect_word("authorization")?;
                return Ok(Statement::SetSessionAuthorization { role: None });
            }
            return Ok(Statement::ResetVariable {
                name: Some(self.ident()?),
            });
        }
        if self.eat_word("prepare") {
            let name = self.ident()?;
            if self.eat_symbol("(") && !self.eat_symbol(")") {
                return Err(Error::at(
                    "0A000",
                    "PREPARE with a parameter type list is not supported; use $n inference",
                    self.pos(),
                ));
            }
            self.expect_word("as")?;
            let statement = self.parse_statement()?;
            return Ok(Statement::Prepare {
                name,
                statement: Box::new(statement),
            });
        }
        if self.eat_word("execute") {
            let name = self.ident()?;
            let mut params = Vec::new();
            if self.eat_symbol("(") && !self.eat_symbol(")") {
                loop {
                    params.push(self.parse_expr()?);
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
                self.expect_symbol(")")?;
            }
            return Ok(Statement::ExecutePrepared { name, params });
        }
        if self.eat_word("deallocate") {
            self.eat_word("prepare");
            let name = if self.eat_word("all") {
                None
            } else {
                Some(self.ident()?)
            };
            return Ok(Statement::Deallocate { name });
        }
        if self.eat_word("declare") {
            let name = self.ident()?;
            if self.eat_word("binary") {
                return Err(Error::at(
                    "0A000",
                    "BINARY cursors are not supported",
                    self.pos(),
                ));
            }
            self.eat_word("no");
            self.eat_word("scroll");
            self.expect_word("cursor")?;
            let mut hold = false;
            if self.eat_word("with") {
                self.expect_word("hold")?;
                hold = true;
            } else if self.eat_word("without") {
                self.expect_word("hold")?;
            }
            self.expect_word("for")?;
            let query = self.parse_query()?;
            return Ok(Statement::DeclareCursor {
                name,
                query: Box::new(query),
                hold,
            });
        }
        if self.eat_word("fetch") || self.eat_word("move") {
            let is_move = self.tokens[self.pos - 1].is_word("move");
            let (direction, count, all) = self.parse_fetch_direction()?;
            self.eat_word("from");
            self.eat_word("in");
            let name = self.ident()?;
            return if is_move {
                Ok(Statement::Move {
                    name,
                    direction,
                    count,
                    all,
                })
            } else {
                Ok(Statement::Fetch {
                    name,
                    direction,
                    count,
                    all,
                })
            };
        }
        if self.eat_word("copy") {
            let table = self.object_name()?;
            let columns = if matches!(self.peek(), TokenKind::Symbol("(")) {
                self.parse_column_list()?
            } else {
                Vec::new()
            };
            let to = if self.eat_word("to") {
                true
            } else if self.eat_word("from") {
                false
            } else {
                return Err(Error::at("42601", "expected FROM or TO", self.pos()));
            };
            let path = if self.eat_word("stdin") {
                if to {
                    return Err(Error::at("42601", "COPY TO STDIN is not valid", self.pos()));
                }
                None
            } else if self.eat_word("stdout") {
                if !to {
                    return Err(Error::at(
                        "42601",
                        "COPY FROM STDOUT is not valid",
                        self.pos(),
                    ));
                }
                None
            } else {
                match self.next() {
                    TokenKind::String(path) => Some(path),
                    _ => return Err(Error::at("42601", "expected a file path", self.pos())),
                }
            };
            let options = self.parse_copy_options()?;
            return Ok(Statement::Copy(CopyStatement {
                table,
                columns,
                to,
                path,
                options,
            }));
        }
        if self.eat_word("lock") {
            self.eat_word("table");
            let mut tables = Vec::new();
            loop {
                tables.push(self.object_name()?);
                if !self.eat_symbol(",") {
                    break;
                }
            }
            self.expect_word("in")?;
            let mode = self.parse_table_lock_mode()?;
            self.expect_word("mode")?;
            let nowait = self.eat_word("nowait");
            return Ok(Statement::LockTable {
                tables,
                mode,
                nowait,
            });
        }
        if self.eat_word("listen") {
            return Ok(Statement::Listen {
                channel: self.ident()?,
            });
        }
        if self.eat_word("unlisten") {
            let channel = if self.eat_symbol("*") {
                None
            } else {
                Some(self.ident()?)
            };
            return Ok(Statement::Unlisten { channel });
        }
        if self.eat_word("notify") {
            let channel = self.ident()?;
            let payload = if self.eat_symbol(",") {
                match self.next() {
                    TokenKind::String(value) => value,
                    _ => String::new(),
                }
            } else {
                String::new()
            };
            return Ok(Statement::Notify { channel, payload });
        }
        if self.eat_word("close") {
            let name = if self.eat_word("all") {
                None
            } else {
                Some(self.ident()?)
            };
            return Ok(Statement::CloseCursor { name });
        }
        if self.eat_word("commit") {
            self.eat_word("transaction");
            self.eat_word("work");
            return Ok(Statement::Commit);
        }
        if self.eat_word("rollback") {
            self.eat_word("transaction");
            self.eat_word("work");
            if self.eat_word("to") {
                self.eat_word("savepoint");
                return Ok(Statement::RollbackTo(self.ident()?));
            }
            return Ok(Statement::Rollback);
        }
        if self.eat_word("savepoint") {
            return Ok(Statement::Savepoint(self.ident()?));
        }
        if self.eat_word("release") {
            self.eat_word("savepoint");
            return Ok(Statement::ReleaseSavepoint(self.ident()?));
        }
        Err(Error::at("42601", "expected a SQL statement", self.pos()))
    }

    /// 聚合函数内部的 `ORDER BY`（`array_agg(x ORDER BY y DESC)`）。
    fn parse_in_function_order_by(&mut self) -> Result<Vec<OrderBy>> {
        let mut order_by = Vec::new();
        if self.eat_word("order") {
            self.expect_word("by")?;
            loop {
                let expr = self.parse_expr()?;
                let (desc, nulls_first) = self.parse_sort_direction()?;
                order_by.push(OrderBy {
                    expr,
                    desc,
                    nulls_first,
                });
                if !self.eat_symbol(",") {
                    break;
                }
            }
        }
        Ok(order_by)
    }

    /// `[ASC|DESC] [NULLS FIRST|LAST]`。
    fn parse_sort_direction(&mut self) -> Result<(bool, Option<bool>)> {
        let desc = if self.eat_word("desc") {
            true
        } else {
            self.eat_word("asc");
            false
        };
        let nulls_first = if self.eat_word("nulls") {
            if self.eat_word("first") {
                Some(true)
            } else {
                self.expect_word("last")?;
                Some(false)
            }
        } else {
            None
        };
        Ok((desc, nulls_first))
    }

    /// `[OVER ( [PARTITION BY ...] [ORDER BY ...] )]`；无 `OVER` 时返回普通函数调用。
    fn parse_window_clause(
        &mut self,
        name: String,
        args: Vec<Expr>,
        star: bool,
        order_by: Vec<OrderBy>,
    ) -> Result<Expr> {
        if !self.eat_word("over") {
            return Ok(Expr::Func {
                name,
                args,
                star,
                order_by,
            });
        }
        if !order_by.is_empty() {
            return Err(Error::at(
                "0A000",
                "ORDER BY inside aggregate arguments of a window function is not supported",
                self.pos(),
            ));
        }
        if !self.eat_symbol("(") {
            return Err(Error::at(
                "0A000",
                "named windows (WINDOW w AS ...) are not supported",
                self.pos(),
            ));
        }
        let mut partition_by = Vec::new();
        if self.eat_word("partition") {
            self.expect_word("by")?;
            loop {
                partition_by.push(self.parse_expr()?);
                if !self.eat_symbol(",") {
                    break;
                }
            }
        }
        let mut window_order = Vec::new();
        if self.eat_word("order") {
            self.expect_word("by")?;
            loop {
                let expr = self.parse_expr()?;
                let (desc, nulls_first) = self.parse_sort_direction()?;
                window_order.push(OrderBy {
                    expr,
                    desc,
                    nulls_first,
                });
                if !self.eat_symbol(",") {
                    break;
                }
            }
        }
        let frame = if self.eat_word("rows") {
            Some(self.parse_window_frame(FrameUnits::Rows)?)
        } else if self.eat_word("range") {
            Some(self.parse_window_frame(FrameUnits::Range)?)
        } else if self.eat_word("groups") {
            Some(self.parse_window_frame(FrameUnits::Groups)?)
        } else {
            None
        };
        if self.eat_word("filter") {
            return Err(Error::at(
                "0A000",
                "FILTER on window functions is not supported",
                self.pos(),
            ));
        }
        self.expect_symbol(")")?;
        Ok(Expr::Window(Box::new(WindowSpec {
            name,
            args,
            star,
            partition_by,
            order_by: window_order,
            frame,
        })))
    }

    /// `ROWS/RANGE/GROUPS { bound | BETWEEN bound AND bound }`。
    fn parse_window_frame(&mut self, units: FrameUnits) -> Result<WindowFrame> {
        let (start, end) = if self.eat_word("between") {
            let start = self.parse_frame_bound()?;
            self.expect_word("and")?;
            (start, self.parse_frame_bound()?)
        } else {
            (self.parse_frame_bound()?, FrameBound::CurrentRow)
        };
        if start == FrameBound::UnboundedFollowing {
            return Err(Error::at(
                "42P20",
                "frame start cannot be UNBOUNDED FOLLOWING",
                self.pos(),
            ));
        }
        if end == FrameBound::UnboundedPreceding {
            return Err(Error::at(
                "42P20",
                "frame end cannot be UNBOUNDED PRECEDING",
                self.pos(),
            ));
        }
        if matches!(start, FrameBound::Following(_) | FrameBound::CurrentRow)
            && matches!(end, FrameBound::Preceding(_))
        {
            return Err(Error::at(
                "42P20",
                "frame starting from following row cannot end with preceding row",
                self.pos(),
            ));
        }
        if matches!(start, FrameBound::Following(_)) && end == FrameBound::CurrentRow {
            return Err(Error::at(
                "42P20",
                "frame starting from following row cannot end with current row",
                self.pos(),
            ));
        }
        // 同方向的偏移倒置（如 `BETWEEN 2 FOLLOWING AND 1 FOLLOWING`）。
        match (start, end) {
            (FrameBound::Following(start), FrameBound::Following(end)) if start > end => {
                return Err(Error::at(
                    "22013",
                    "frame starting offset must not be greater than frame ending offset",
                    self.pos(),
                ));
            }
            (FrameBound::Preceding(start), FrameBound::Preceding(end)) if start < end => {
                return Err(Error::at(
                    "22013",
                    "frame starting offset must not be less than frame ending offset",
                    self.pos(),
                ));
            }
            _ => {}
        }
        Ok(WindowFrame { units, start, end })
    }

    fn parse_frame_bound(&mut self) -> Result<FrameBound> {
        if self.eat_word("unbounded") {
            if self.eat_word("preceding") {
                return Ok(FrameBound::UnboundedPreceding);
            }
            self.expect_word("following")?;
            return Ok(FrameBound::UnboundedFollowing);
        }
        if self.eat_word("current") {
            self.expect_word("row")?;
            return Ok(FrameBound::CurrentRow);
        }
        let offset = i64::try_from(self.parse_integer_literal()?)
            .map_err(|_| Error::at("22003", "frame offset out of range", self.pos()))?;
        if self.eat_word("preceding") {
            Ok(FrameBound::Preceding(offset))
        } else {
            self.expect_word("following")?;
            Ok(FrameBound::Following(offset))
        }
    }

    fn parse_fetch_direction(&mut self) -> Result<(FetchDirection, Option<u64>, bool)> {
        let direction = if self.eat_word("backward") || self.eat_word("prior") {
            FetchDirection::Backward
        } else {
            self.eat_word("forward");
            self.eat_word("next");
            FetchDirection::Forward
        };
        if self.eat_word("all") {
            return Ok((direction, None, true));
        }
        if let TokenKind::Number(text) = self.peek().clone() {
            if let Ok(count) = text.parse::<u64>() {
                self.next();
                return Ok((direction, Some(count), false));
            }
        }
        Ok((direction, None, false))
    }

    fn parse_isolation_clause(&mut self) -> Result<Option<Isolation>> {
        if self.eat_word("isolation") {
            self.expect_word("level")?;
            return self.parse_isolation_level().map(Some);
        }
        Ok(None)
    }

    fn parse_isolation_level(&mut self) -> Result<Isolation> {
        if self.eat_word("read") {
            if self.eat_word("committed") {
                return Ok(Isolation::ReadCommitted);
            }
            self.expect_word("uncommitted")?;
            return Err(Error::sql("0A000", "READ UNCOMMITTED is not supported"));
        }
        if self.eat_word("repeatable") {
            self.expect_word("read")?;
            return Ok(Isolation::RepeatableRead);
        }
        if self.eat_word("serializable") {
            return Ok(Isolation::Serializable);
        }
        Err(Error::at(
            "42601",
            "expected an isolation level",
            self.pos(),
        ))
    }

    fn parse_create(&mut self) -> Result<Statement> {
        if self.eat_word("schema") {
            let if_not_exists = self.parse_if_not_exists()?;
            let (name, owner) = if self.eat_word("authorization") {
                let role = self.ident()?;
                (role.clone(), Some(role))
            } else {
                let name = self.object_name()?;
                let owner = if self.eat_word("authorization") {
                    Some(self.ident()?)
                } else {
                    None
                };
                (name, owner)
            };
            return Ok(Statement::CreateSchema {
                name,
                owner,
                if_not_exists,
            });
        }
        if self.eat_word("database") {
            let name = self.object_name()?;
            while !matches!(self.peek(), TokenKind::Eof | TokenKind::Symbol(";")) {
                self.next();
            }
            return Ok(Statement::CreateDatabase { name });
        }
        if self.eat_word("role") {
            return self.parse_create_role(false);
        }
        if self.eat_word("group") {
            return self.parse_create_role(false);
        }
        if self.eat_word("user") {
            return self.parse_create_role(true);
        }
        if self.eat_word("tablespace") {
            // Fjall 只有一个数据目录，没有物理位置分离；明确报错而不是假装接受。
            return Err(Error::at(
                "0A000",
                "TABLESPACE is not supported: the data directory is the only storage location",
                self.pos(),
            ));
        }
        if self.eat_word("tablespace_disabled") {
            let name = self.object_name()?;
            if self.eat_word("with") {
                // WITH (option = value, ...)
                self.expect_symbol("(")?;
                loop {
                    let _ = self.ident()?;
                    self.eat_symbol("=");
                    let _ = self.next();
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
                self.expect_symbol(")")?;
            }
            self.expect_word("location")?;
            if !matches!(self.next(), TokenKind::String(_)) {
                return Err(Error::at("42601", "expected a location", self.pos()));
            }
            return Ok(Statement::CreateTablespace { name });
        }
        if self.eat_word("type") {
            let name = self.object_name()?;
            self.expect_word("as")?;
            self.expect_word("enum")?;
            self.expect_symbol("(")?;
            let mut labels = Vec::new();
            loop {
                match self.next() {
                    TokenKind::String(label) => labels.push(label),
                    _ => return Err(Error::at("42601", "expected a string label", self.pos())),
                }
                if !self.eat_symbol(",") {
                    break;
                }
            }
            self.expect_symbol(")")?;
            return Ok(Statement::CreateEnum { name, labels });
        }
        if self.eat_word("domain") {
            let name = self.object_name()?;
            self.eat_word("as");
            let base = self.parse_type()?;
            let mut not_null = false;
            let mut default = None;
            let mut checks = Vec::new();
            loop {
                if self.eat_word("not") {
                    self.expect_word("null")?;
                    not_null = true;
                } else if self.eat_word("default") {
                    default = Some(self.parse_expression_text()?);
                } else if self.eat_word("check") {
                    checks.push(self.parse_parenthesized_expression_text()?);
                } else if self.eat_word("collate") {
                    self.parse_collation_name()?;
                } else if self.eat_word("constraint") {
                    let _ = self.ident()?;
                } else {
                    break;
                }
            }
            return Ok(Statement::CreateDomain {
                name,
                base,
                not_null,
                default,
                checks,
            });
        }
        if self.eat_word("materialized") {
            self.expect_word("view")?;
            return self.parse_create_materialized_view();
        }
        if self.eat_word("trigger") {
            return self.parse_create_trigger();
        }
        if self.eat_word("function") {
            return self.parse_create_function(false);
        }
        if self.eat_word("or") {
            self.expect_word("replace")?;
            if self.eat_word("function") {
                return self.parse_create_function(true);
            }
            self.expect_word("view")?;
            return self.parse_create_view(true);
        }
        if self.eat_word("policy") {
            return self.parse_create_policy();
        }
        // TEMP 建在会话私有 schema；UNLOGGED 仍按普通表处理（文档标注）。
        let temp = self.eat_word("temp") || self.eat_word("temporary");
        let _unlogged = self.eat_word("unlogged");
        if self.eat_word("table") {
            return self.parse_create_table(temp);
        }
        if self.eat_word("view") {
            return self.parse_create_view(false);
        }
        if self.eat_word("sequence") {
            return self.parse_create_sequence();
        }
        if self.eat_word("or") {
            self.expect_word("replace")?;
            self.expect_word("view")?;
            return self.parse_create_view(true);
        }
        let unique = self.eat_word("unique");
        if self.eat_word("index") {
            return self.parse_create_index(unique);
        }
        Err(Error::at(
            "42601",
            "expected TABLE, INDEX, VIEW or SEQUENCE after CREATE",
            self.pos(),
        ))
    }

    fn parse_create_table(&mut self, temp: bool) -> Result<Statement> {
        let if_not_exists = self.parse_if_not_exists()?;
        let name = self.object_name()?;
        let mut columns = None;
        if self.eat_symbol("(") {
            let saved = self.pos;
            let mut names = Vec::new();
            let mut ok = true;
            loop {
                match self.peek() {
                    TokenKind::Word(_) | TokenKind::QuotedIdent(_) => match self.ident() {
                        Ok(name) => names.push(name),
                        Err(_) => {
                            ok = false;
                            break;
                        }
                    },
                    _ => {
                        ok = false;
                        break;
                    }
                }
                if self.eat_symbol(",") {
                    continue;
                }
                if self.eat_symbol(")") && self.eat_word("as") {
                    columns = Some(names);
                } else {
                    ok = false;
                }
                break;
            }
            if columns.is_some() {
                let query = self.parse_query()?;
                return Ok(Statement::CreateTableAs {
                    name,
                    columns,
                    query: Box::new(query),
                    if_not_exists,
                });
            }
            // 回退到 `(` 之前，让普通列定义路径继续。
            self.pos = saved - 1;
            let _ = ok;
        }
        if self.eat_word("as") {
            let query = self.parse_query()?;
            return Ok(Statement::CreateTableAs {
                name,
                columns,
                query: Box::new(query),
                if_not_exists,
            });
        }
        if self.eat_word("partition") {
            self.expect_word("of")?;
            let parent = self.object_name()?;
            // `PARTITION OF p DEFAULT`（没有 FOR VALUES）或 `FOR VALUES ...`。
            let bounds = if self.eat_word("default") {
                PartitionBounds {
                    kind: PartitionKind::List,
                    from: None,
                    to: None,
                    values: Vec::new(),
                    modulus: None,
                    remainder: None,
                    is_default: true,
                }
            } else {
                self.expect_word("for")?;
                self.expect_word("values")?;
                self.parse_partition_bounds()?
            };
            return Ok(Statement::CreatePartition {
                name,
                parent,
                bounds,
                if_not_exists,
            });
        }
        self.expect_symbol("(")?;

        let mut columns = Vec::new();
        let mut like = Vec::new();
        let mut primary_key = Vec::new();
        let mut unique_constraints = Vec::new();
        let mut checks = Vec::new();
        let mut foreign_keys = Vec::new();

        loop {
            if self.eat_word("like") {
                let source = self.object_name()?;
                let mut clause = crate::ast::LikeClause {
                    source,
                    include_defaults: false,
                    include_constraints: false,
                    include_indexes: false,
                    include_identity: false,
                    include_generated: false,
                    include_comments: false,
                };
                loop {
                    let including = if self.eat_word("including") {
                        true
                    } else if self.eat_word("excluding") {
                        false
                    } else {
                        break;
                    };
                    let option = self.ident()?.to_ascii_lowercase();
                    match option.as_str() {
                        "defaults" => clause.include_defaults = including,
                        "constraints" => clause.include_constraints = including,
                        "indexes" => clause.include_indexes = including,
                        "identity" => clause.include_identity = including,
                        "generated" => clause.include_generated = including,
                        "comments" => clause.include_comments = including,
                        // 项目没有扩展统计/列存储属性；这些选项没有可复制的内容。
                        "statistics" | "storage" => {}
                        "all" if including => {
                            clause.include_defaults = true;
                            clause.include_constraints = true;
                            clause.include_indexes = true;
                            clause.include_identity = true;
                            clause.include_generated = true;
                            clause.include_comments = true;
                        }
                        "all" => {
                            clause.include_defaults = false;
                            clause.include_constraints = false;
                            clause.include_indexes = false;
                            clause.include_identity = false;
                            clause.include_generated = false;
                            clause.include_comments = false;
                        }
                        _ => {
                            return Err(Error::at(
                                "0A000",
                                format!("CREATE TABLE ... LIKE {option} is not supported"),
                                self.pos(),
                            ))
                        }
                    }
                }
                like.push(clause);
                if !self.eat_symbol(",") {
                    break;
                }
                continue;
            }
            let mut constraint_name = None;
            if self.eat_word("constraint") {
                constraint_name = Some(self.ident()?);
            }
            if self.eat_word("primary") {
                self.expect_word("key")?;
                self.expect_symbol("(")?;
                loop {
                    primary_key.push(self.ident()?);
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
                self.expect_symbol(")")?;
            } else if self.eat_word("unique") {
                self.expect_symbol("(")?;
                let mut columns = Vec::new();
                loop {
                    columns.push(self.ident()?);
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
                self.expect_symbol(")")?;
                unique_constraints.push(UniqueDef {
                    name: constraint_name,
                    columns,
                });
            } else if self.eat_word("check") {
                let expression = self.parse_parenthesized_expression_text()?;
                checks.push(CheckDef {
                    name: constraint_name,
                    expression,
                });
            } else if self.eat_word("foreign") {
                self.expect_word("key")?;
                let columns = self.parse_column_list()?;
                let reference = self.parse_reference_clause()?;
                foreign_keys.push(ForeignDef {
                    name: constraint_name,
                    columns,
                    reference,
                });
            } else {
                let column = self.parse_column_def()?;
                if column.primary {
                    primary_key.push(column.name.clone());
                }
                columns.push(column);
            }
            if self.eat_symbol(",") {
                continue;
            }
            break;
        }
        self.expect_symbol(")")?;
        if self.eat_word("inherits") {
            return Err(Error::at(
                "0A000",
                "table inheritance is not supported",
                self.pos(),
            ));
        }
        loop {
            if self.eat_word("with") {
                self.expect_symbol("(")?;
                self.skip_option_list()?;
            } else if self.eat_word("tablespace") {
                return Err(Error::at(
                    "0A000",
                    "TABLESPACE is not supported: the data directory is the only storage location",
                    self.pos(),
                ));
            } else if self.eat_word("on") {
                self.expect_word("commit")?;
                if self.eat_word("preserve") || self.eat_word("delete") {
                    self.expect_word("rows")?;
                } else {
                    self.eat_word("drop");
                }
            } else {
                break;
            }
        }
        let partition_by = if self.eat_word("partition") {
            self.expect_word("by")?;
            let kind = if self.eat_word("range") {
                PartitionKind::Range
            } else if self.eat_word("list") {
                PartitionKind::List
            } else if self.eat_word("hash") {
                PartitionKind::Hash
            } else {
                return Err(Error::at(
                    "0A000",
                    "only PARTITION BY RANGE / LIST / HASH is supported",
                    self.pos(),
                ));
            };
            self.expect_symbol("(")?;
            let column = self.ident()?;
            self.expect_symbol(")")?;
            Some((column, kind))
        } else {
            None
        };
        Ok(Statement::CreateTable {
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
        })
    }

    fn parse_column_def(&mut self) -> Result<ColumnDef> {
        let name = self.ident()?;
        let declared = self.parse_declared_type()?;
        let mut column = ColumnDef {
            name,
            ty: declared.canonical,
            not_null: false,
            unique: false,
            primary: false,
            default: None,
            references: None,
            generated: None,
            type_name: declared.named,
            declared_type: declared.declared.clone(),
            type_modifier: declared.modifier,
            serial: declared.serial,
            identity: None,
        };
        loop {
            if self.eat_word("primary") {
                self.expect_word("key")?;
                column.primary = true;
            } else if self.eat_word("not") {
                self.expect_word("null")?;
                column.not_null = true;
            } else if self.eat_word("unique") {
                column.unique = true;
            } else if self.eat_word("default") {
                column.default = Some(self.parse_expression_text()?);
            } else if self.eat_word("generated") {
                let always = if self.eat_word("always") {
                    true
                } else if self.eat_word("by") {
                    self.expect_word("default")?;
                    false
                } else {
                    return Err(Error::at(
                        "42601",
                        "expected ALWAYS or BY DEFAULT after GENERATED",
                        self.pos(),
                    ));
                };
                self.expect_word("as")?;
                if self.eat_word("identity") {
                    column.identity = Some(self.parse_identity_clause(always)?);
                } else {
                    let expression = self.parse_parenthesized_expression_text()?;
                    self.expect_word("stored")?;
                    column.generated = Some(expression);
                }
            } else if self.eat_word("references") {
                column.references = Some(self.parse_reference_tail()?);
            } else if self.eat_word("constraint") {
                // 列级命名约束（如 `CONSTRAINT c CHECK (...)`）在 `CREATE TABLE`
                // 中才有关联的约束对象；`ALTER TABLE ADD COLUMN` 不支持，交给调用方拒绝。
                return Err(Error::at(
                    "0A000",
                    "named column constraints are not supported",
                    self.pos(),
                ));
            } else {
                break;
            }
        }
        Ok(column)
    }

    fn parse_drop_behavior(&mut self) -> bool {
        if self.eat_word("cascade") {
            return true;
        }
        self.eat_word("restrict");
        false
    }

    fn parse_create_materialized_view(&mut self) -> Result<Statement> {
        let if_not_exists = self.parse_if_not_exists()?;
        let name = self.object_name()?;
        let columns = if matches!(self.peek(), TokenKind::Symbol("(")) {
            self.parse_column_list()?
        } else {
            Vec::new()
        };
        self.expect_word("as")?;
        let start = self.pos;
        let _ = self.parse_query()?;
        let end = self.pos;
        let sql = self.text_between(start, end);
        Ok(Statement::CreateMaterializedView {
            name,
            columns,
            sql,
            if_not_exists,
        })
    }

    fn parse_create_trigger(&mut self) -> Result<Statement> {
        let name = self.ident()?;
        let timing = if self.eat_word("before") {
            TriggerTiming::Before
        } else if self.eat_word("after") {
            TriggerTiming::After
        } else if self.eat_word("instead") {
            self.expect_word("of")?;
            return Err(Error::at(
                "0A000",
                "INSTEAD OF triggers are not supported",
                self.pos(),
            ));
        } else {
            return Err(Error::at("42601", "expected BEFORE or AFTER", self.pos()));
        };
        let mut events = Vec::new();
        loop {
            if self.eat_word("insert") {
                events.push(TriggerEvent::Insert);
            } else if self.eat_word("update") {
                events.push(TriggerEvent::Update);
            } else if self.eat_word("delete") {
                events.push(TriggerEvent::Delete);
            } else {
                return Err(Error::at(
                    "42601",
                    "expected INSERT, UPDATE or DELETE",
                    self.pos(),
                ));
            }
            if !self.eat_word("or") {
                break;
            }
        }
        self.expect_word("on")?;
        let table = self.object_name()?;
        if self.eat_word("for") {
            self.expect_word("each")?;
            if !self.eat_word("row") {
                return Err(Error::at(
                    "0A000",
                    "only FOR EACH ROW triggers are supported",
                    self.pos(),
                ));
            }
        }
        let when = if self.eat_word("when") {
            Some(self.parse_parenthesized_expression_text()?)
        } else {
            None
        };
        self.expect_word("execute")?;
        self.eat_word("procedure");
        self.eat_word("function");
        let function = self.ident()?;
        self.expect_symbol("(")?;
        self.expect_symbol(")")?;
        Ok(Statement::CreateTrigger {
            name,
            table,
            timing,
            events,
            when,
            function,
        })
    }

    fn parse_create_function(&mut self, or_replace: bool) -> Result<Statement> {
        let name = self.object_name()?;
        self.expect_symbol("(")?;
        let mut args = Vec::new();
        if !self.eat_symbol(")") {
            loop {
                // 参数名可选：`CREATE FUNCTION f(a BIGINT)` 与 `f(BIGINT)` 都接受。
                let first = self.ident()?;
                let (arg_name, ty) = match self.peek() {
                    TokenKind::Symbol(",") | TokenKind::Symbol(")") => (
                        format!("${}", args.len() + 1),
                        self.parse_type_from_word(&first)?,
                    ),
                    _ => (first, self.parse_type()?),
                };
                args.push((arg_name, ty));
                if !self.eat_symbol(",") {
                    break;
                }
            }
            self.expect_symbol(")")?;
        }
        self.expect_word("returns")?;
        let mut returns_trigger = false;
        let returns = if self.eat_word("trigger") {
            returns_trigger = true;
            None
        } else {
            self.eat_word("setof");
            Some(self.parse_type()?)
        };
        let mut language = "sql".to_string();
        let mut body = None;
        loop {
            if self.eat_word("language") {
                language = self.ident()?;
            } else if self.eat_word("as") {
                let pos = self.pos();
                match self.next() {
                    TokenKind::String(value) => body = Some(value),
                    _ => return Err(Error::at("42601", "expected a function body", pos)),
                }
            } else if self.eat_word("return") {
                // SQL 标准写法：`RETURN expression`，等价于 `AS 'SELECT expression'`。
                let expression = self.parse_expression_text()?;
                body = Some(format!("SELECT {expression}"));
            } else if self.eat_word("parallel") {
                // PARALLEL { SAFE | UNSAFE | RESTRICTED }：接受但不并行执行。
                let _ = self.ident()?;
            } else if self.eat_word("leakproof") {
                // LEAKPROOF：无执行语义。
            } else if self.eat_word("not") {
                self.expect_word("leakproof")?;
            } else if self.eat_word("cost") || self.eat_word("rows") {
                let _ = self.next();
            } else if self.eat_word("window") {
                // WINDOW：无执行语义。
            } else if self.eat_word("immutable")
                || self.eat_word("stable")
                || self.eat_word("volatile")
            {
                // 波动性声明不影响语义，接受即可。
            } else if self.eat_word("strict") || self.eat_word("called") {
                if self.tokens[self.pos - 1].is_word("called") {
                    let _ = self.eat_word("on");
                    let _ = self.eat_word("null");
                    let _ = self.eat_word("input");
                }
            } else {
                break;
            }
        }
        let Some(body) = body else {
            return Err(Error::at(
                "42601",
                "function body is required (AS '...')",
                self.pos(),
            ));
        };
        if !matches!(language.as_str(), "sql" | "plpgsql") {
            return Err(Error::at(
                "0A000",
                format!("language \"{language}\" is not supported"),
                self.pos(),
            ));
        }
        Ok(Statement::CreateFunction {
            name,
            args,
            returns,
            returns_trigger,
            language,
            body,
            or_replace,
        })
    }

    /// 当参数只有类型没有名字时，把已经读到的标识符当作类型继续解析。
    fn parse_type_from_word(&mut self, word: &str) -> Result<ColumnType> {
        let mut sql = String::from(word);
        if self.eat_symbol("(") {
            sql.push('(');
            let precision = self.parse_u8_literal()?;
            sql.push_str(&precision.to_string());
            if self.eat_symbol(",") {
                let scale = self.parse_u8_literal()?;
                sql.push(',');
                sql.push_str(&scale.to_string());
            }
            self.expect_symbol(")")?;
            sql.push(')');
        }
        if self.eat_word("precision") {
            sql.push_str(" precision");
        }
        self.parse_type_text(&sql)
    }

    fn parse_type_text(&mut self, text: &str) -> Result<ColumnType> {
        // 复用类型解析：构造一个只有类型的子解析器。
        let tokens = crate::lexer::lex(text)?;
        let mut parser = Parser {
            sql: text,
            tokens,
            pos: 0,
            depth: 0,
            last_type_array: false,
        };
        parser.parse_type()
    }

    fn parse_create_policy(&mut self) -> Result<Statement> {
        let name = self.ident()?;
        self.expect_word("on")?;
        let table = self.object_name()?;
        let mut permissive = true;
        let mut command = PolicyCommand::All;
        let mut roles = Vec::new();
        let mut using = None;
        let mut check = None;
        loop {
            if self.eat_word("as") {
                if self.eat_word("permissive") {
                    permissive = true;
                } else if self.eat_word("restrictive") {
                    permissive = false;
                } else {
                    return Err(Error::at(
                        "42601",
                        "expected PERMISSIVE or RESTRICTIVE",
                        self.pos(),
                    ));
                }
                continue;
            }
            if self.eat_word("for") {
                command = if self.eat_word("all") {
                    PolicyCommand::All
                } else if self.eat_word("select") {
                    PolicyCommand::Select
                } else if self.eat_word("insert") {
                    PolicyCommand::Insert
                } else if self.eat_word("update") {
                    PolicyCommand::Update
                } else if self.eat_word("delete") {
                    PolicyCommand::Delete
                } else {
                    return Err(Error::at(
                        "42601",
                        "expected ALL, SELECT, INSERT, UPDATE or DELETE",
                        self.pos(),
                    ));
                };
                continue;
            }
            if self.eat_word("to") {
                loop {
                    if self.eat_word("public") {
                        roles.push("public".to_string());
                    } else {
                        roles.push(self.ident()?);
                    }
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
                continue;
            }
            if self.eat_word("using") {
                using = Some(self.parse_parenthesized_expression_text()?);
                continue;
            }
            if self.eat_word("with") {
                self.expect_word("check")?;
                check = Some(self.parse_parenthesized_expression_text()?);
                continue;
            }
            break;
        }
        Ok(Statement::CreatePolicy {
            name,
            table,
            command,
            permissive,
            roles,
            using,
            check,
        })
    }

    fn parse_create_role(&mut self, user_alias: bool) -> Result<Statement> {
        let name = self.ident()?;
        let mut superuser = false;
        let mut login = user_alias;
        let mut createrole = false;
        let mut createdb = false;
        let mut password: Option<Option<String>> = None;
        loop {
            if self.eat_word("superuser") {
                superuser = true;
            } else if self.eat_word("nosuperuser") {
                superuser = false;
            } else if self.eat_word("login") {
                login = true;
            } else if self.eat_word("nologin") {
                login = false;
            } else if self.eat_word("password") || self.eat_word("encrypted") {
                // `PASSWORD 'x'` / `PASSWORD NULL`（`ENCRYPTED PASSWORD` 同义）。
                if !self.tokens[self.pos - 1].is_word("password") {
                    self.expect_word("password")?;
                }
                password = match self.next() {
                    TokenKind::String(value) => Some(Some(value)),
                    TokenKind::Word(word) if word.eq_ignore_ascii_case("null") => Some(None),
                    _ => {
                        return Err(Error::at("42601", "expected a password", self.pos()));
                    }
                };
            } else if self.eat_word("createdb") {
                createdb = true;
            } else if self.eat_word("nocreatedb") {
                createdb = false;
            } else if self.eat_word("createrole") {
                createrole = true;
            } else if self.eat_word("nocreaterole") {
                createrole = false;
            } else if self.eat_word("inherit")
                || self.eat_word("noinherit")
                || self.eat_word("replication")
                || self.eat_word("noreplication")
                || self.eat_word("bypassrls")
                || self.eat_word("nobypassrls")
            {
                // 暂不支持的属性：接受并忽略，避免迁移脚本直接失败。
            } else if self.eat_word("connection") {
                self.expect_word("limit")?;
                let _ = self.next();
            } else if self.eat_word("valid") {
                self.expect_word("until")?;
                let _ = self.next();
            } else if self.eat_word("in") {
                self.expect_word("role")?;
                loop {
                    let _ = self.ident()?;
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
            } else if self.eat_word("role") || self.eat_word("admin") {
                loop {
                    let _ = self.ident()?;
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
            } else if self.eat_word("sysid") {
                let _ = self.next();
            } else if self.eat_word("encrypted") || self.eat_word("unencrypted") {
                // 后跟 PASSWORD
            } else {
                break;
            }
        }
        Ok(Statement::CreateRole {
            name,
            superuser,
            login,
            createrole,
            createdb,
            password,
        })
    }

    /// 解析 `GRANT/REVOKE ... ON` 的目标：表或 schema（单 schema 下 schema 为空操作）。
    fn parse_grant_target(&mut self) -> Result<(bool, bool, Vec<String>, bool)> {
        if !self.eat_word("on") {
            return Err(Error::at("42601", "expected ON", self.pos()));
        }
        if self.eat_word("database") {
            let mut names = Vec::new();
            loop {
                names.push(self.object_name()?);
                if !self.eat_symbol(",") {
                    break;
                }
            }
            // `ON DATABASE`：单库模式下的空操作（权限模型不区分数据库）。
            return Ok((false, true, names, false));
        }
        if self.eat_word("schema") {
            let mut names = Vec::new();
            loop {
                names.push(self.object_name()?);
                if !self.eat_symbol(",") {
                    break;
                }
            }
            return Ok((true, false, names, false));
        }
        if self.eat_word("all") {
            self.expect_word("tables")?;
            self.expect_word("in")?;
            self.expect_word("schema")?;
            return Ok((true, false, vec![self.object_name()?], true));
        }
        self.eat_word("table");
        let mut tables = Vec::new();
        loop {
            tables.push(self.ident()?);
            if !self.eat_symbol(",") {
                break;
            }
        }
        Ok((false, false, tables, false))
    }

    fn parse_privilege_list(&mut self) -> Result<Vec<String>> {
        let mut privileges = Vec::new();
        loop {
            let pos = self.pos();
            let name = match self.next() {
                TokenKind::Word(word) => word.to_ascii_uppercase(),
                _ => return Err(Error::at("42601", "expected a privilege name", pos)),
            };
            if name == "ALL" {
                self.eat_word("privileges");
                privileges.push("ALL".to_string());
            } else if matches!(
                name.as_str(),
                "SELECT"
                    | "INSERT"
                    | "UPDATE"
                    | "DELETE"
                    | "TRUNCATE"
                    | "REFERENCES"
                    | "TRIGGER"
                    | "MAINTAIN"
                    | "CREATE"
                    | "CONNECT"
                    | "TEMPORARY"
                    | "TEMP"
                    | "USAGE"
                    | "EXECUTE"
            ) {
                if matches!(self.peek(), TokenKind::Symbol("(")) {
                    return Err(Error::at(
                        "0A000",
                        "column-level privileges are not supported",
                        self.pos(),
                    ));
                }
                privileges.push(name);
            } else {
                return Err(Error::at(
                    "42601",
                    format!("unrecognized privilege type: \"{}\"", name.to_lowercase()),
                    pos,
                ));
            }
            if !self.eat_symbol(",") {
                break;
            }
        }
        Ok(privileges)
    }

    fn parse_grant(&mut self) -> Result<Statement> {
        let privileges = self.parse_privilege_list()?;
        let (schema, database, tables, all_tables_in_schema) = self.parse_grant_target()?;
        self.expect_word("to")?;
        let mut grantees = Vec::new();
        loop {
            self.eat_word("group");
            if self.eat_word("public") {
                grantees.push("public".to_string());
            } else {
                grantees.push(self.ident()?);
            }
            if !self.eat_symbol(",") {
                break;
            }
        }
        let grant_option = if self.eat_word("with") {
            self.expect_word("grant")?;
            self.expect_word("option")?;
            true
        } else {
            false
        };
        Ok(Statement::Grant {
            privileges,
            tables,
            grantees,
            schema,
            database,
            all_tables_in_schema,
            grant_option,
        })
    }

    fn parse_revoke(&mut self) -> Result<Statement> {
        if self.eat_word("grant") {
            self.expect_word("option")?;
            self.expect_word("for")?;
            return Err(Error::at(
                "0A000",
                "REVOKE GRANT OPTION FOR is not supported",
                self.pos(),
            ));
        }
        let privileges = self.parse_privilege_list()?;
        let (schema, database, tables, all_tables_in_schema) = self.parse_grant_target()?;
        self.expect_word("from")?;
        let mut grantees = Vec::new();
        loop {
            self.eat_word("group");
            if self.eat_word("public") {
                grantees.push("public".to_string());
            } else {
                grantees.push(self.ident()?);
            }
            if !self.eat_symbol(",") {
                break;
            }
        }
        self.parse_drop_behavior();
        Ok(Statement::Revoke {
            privileges,
            tables,
            grantees,
            schema,
            database,
            all_tables_in_schema,
        })
    }

    /// 已知类型按内建类型解析；未知标识符当成命名类型（ENUM / DOMAIN），由执行阶段解析。
    fn parse_identity_clause(&mut self, always: bool) -> Result<IdentityClause> {
        let mut clause = IdentityClause {
            always,
            start: None,
            increment: None,
        };
        if !self.eat_symbol("(") {
            return Ok(clause);
        }
        loop {
            if self.eat_word("start") {
                self.eat_word("with");
                clause.start = Some(self.parse_i64_literal()?);
            } else if self.eat_word("increment") {
                self.eat_word("by");
                clause.increment = Some(self.parse_i64_literal()?);
            } else if self.eat_word("minvalue")
                || self.eat_word("maxvalue")
                || self.eat_word("cycle")
                || self.eat_word("cache")
                || self.eat_word("sequence")
                || self.eat_word("no")
            {
                return Err(Error::at(
                    "0A000",
                    "identity sequence option is not supported",
                    self.pos(),
                ));
            } else {
                break;
            }
            // 选项之间允许用空格或逗号分隔。
            self.eat_symbol(",");
        }
        self.expect_symbol(")")?;
        Ok(clause)
    }

    fn parse_declared_type(&mut self) -> Result<DeclaredColumnType> {
        let word = match self.peek() {
            TokenKind::Word(word) => word.to_ascii_lowercase(),
            _ => String::new(),
        };
        if let Some((declared, canonical)) = match word.as_str() {
            "smallserial" => Some(("int2", ColumnType::BigInt)),
            "serial" => Some(("int4", ColumnType::BigInt)),
            "bigserial" => Some(("int8", ColumnType::BigInt)),
            _ => None,
        } {
            self.next();
            return Ok(DeclaredColumnType {
                canonical,
                named: None,
                declared: declared.to_string(),
                modifier: -1,
                serial: true,
            });
        }
        if word.is_empty() || is_builtin_type(&word) {
            let spec = self.parse_type_spec()?;
            return Ok(DeclaredColumnType {
                canonical: spec.ty,
                named: None,
                declared: spec.declared.to_string(),
                modifier: spec.modifier,
                serial: false,
            });
        }
        let name = self.object_name()?;
        // 命名类型（ENUM/DOMAIN）：声明名就是类型名本身（目录投影与枚举排序依赖它）；
        // `named` 用于 DDL 时解析基类型。
        Ok(DeclaredColumnType {
            canonical: ColumnType::Text,
            declared: name.clone(),
            named: Some(name),
            modifier: -1,
            serial: false,
        })
    }

    fn parse_reference_clause(&mut self) -> Result<ReferenceClause> {
        self.expect_word("references")?;
        self.parse_reference_tail()
    }

    fn parse_reference_tail(&mut self) -> Result<ReferenceClause> {
        let table = self.object_name()?;
        let columns = if matches!(self.peek(), TokenKind::Symbol("(")) {
            self.parse_column_list()?
        } else {
            Vec::new()
        };
        let mut on_delete = ReferentialAction::NoAction;
        let mut on_update = ReferentialAction::NoAction;
        loop {
            if self.eat_word("match") {
                let pos = self.pos();
                if self.eat_word("simple") {
                    continue;
                }
                if self.eat_word("full") || self.eat_word("partial") {
                    return Err(Error::at(
                        "0A000",
                        "MATCH FULL/PARTIAL is not supported",
                        pos,
                    ));
                }
                return Err(Error::at(
                    "42601",
                    "expected SIMPLE, FULL or PARTIAL after MATCH",
                    pos,
                ));
            }
            if self.eat_word("on") {
                if self.eat_word("delete") {
                    on_delete = self.parse_referential_action()?;
                } else if self.eat_word("update") {
                    on_update = self.parse_referential_action()?;
                } else {
                    return Err(Error::at(
                        "42601",
                        "expected DELETE or UPDATE after ON",
                        self.pos(),
                    ));
                }
                continue;
            }
            break;
        }
        Ok(ReferenceClause {
            table,
            columns,
            on_delete,
            on_update,
        })
    }

    fn parse_referential_action(&mut self) -> Result<ReferentialAction> {
        if self.eat_word("no") {
            self.expect_word("action")?;
            return Ok(ReferentialAction::NoAction);
        }
        if self.eat_word("restrict") {
            return Ok(ReferentialAction::Restrict);
        }
        if self.eat_word("cascade") {
            return Ok(ReferentialAction::Cascade);
        }
        if self.eat_word("set") {
            if self.eat_word("null") {
                return Ok(ReferentialAction::SetNull);
            }
            if self.eat_word("default") {
                return Ok(ReferentialAction::SetDefault);
            }
            return Err(Error::at(
                "42601",
                "expected NULL or DEFAULT after SET",
                self.pos(),
            ));
        }
        Err(Error::at(
            "42601",
            "expected NO ACTION, RESTRICT, CASCADE, SET NULL or SET DEFAULT",
            self.pos(),
        ))
    }

    fn parse_column_list(&mut self) -> Result<Vec<String>> {
        self.expect_symbol("(")?;
        let mut columns = Vec::new();
        loop {
            columns.push(self.ident()?);
            if !self.eat_symbol(",") {
                break;
            }
        }
        self.expect_symbol(")")?;
        Ok(columns)
    }

    fn parse_alter(&mut self) -> Result<Statement> {
        if self.eat_word("schema") {
            let name = self.object_name()?;
            if self.eat_word("owner") {
                self.expect_word("to")?;
                return Ok(Statement::AlterSchema {
                    name,
                    owner: Some(self.ident()?),
                    rename: None,
                });
            }
            if self.eat_word("rename") {
                self.expect_word("to")?;
                return Ok(Statement::AlterSchema {
                    name,
                    owner: None,
                    rename: Some(self.ident()?),
                });
            }
            return Err(Error::at(
                "42601",
                "expected OWNER TO after ALTER SCHEMA",
                self.pos(),
            ));
        }
        if self.eat_word("role") {
            self.eat_word("user");
            let name = self.object_name()?;
            if self.eat_word("rename") {
                self.expect_word("to")?;
                return Ok(Statement::RenameRole {
                    name,
                    new_name: self.object_name()?,
                });
            }
            self.eat_word("with");
            let mut superuser = None;
            let mut login = None;
            let mut createrole = None;
            let mut createdb = None;
            let mut password: Option<Option<String>> = None;
            loop {
                if self.eat_word("superuser") {
                    superuser = Some(true);
                } else if self.eat_word("nosuperuser") {
                    superuser = Some(false);
                } else if self.eat_word("login") {
                    login = Some(true);
                } else if self.eat_word("nologin") {
                    login = Some(false);
                } else if self.eat_word("createdb") {
                    createdb = Some(true);
                } else if self.eat_word("nocreatedb") {
                    createdb = Some(false);
                } else if self.eat_word("createrole") {
                    createrole = Some(true);
                } else if self.eat_word("nocreaterole") {
                    createrole = Some(false);
                } else if self.eat_word("inherit")
                    || self.eat_word("noinherit")
                    || self.eat_word("replication")
                    || self.eat_word("noreplication")
                    || self.eat_word("bypassrls")
                    || self.eat_word("nobypassrls")
                {
                    // 只持久化 superuser/login；其余属性接受并忽略。
                } else if self.eat_word("password") || self.eat_word("encrypted") {
                    if !self.tokens[self.pos - 1].is_word("password") {
                        self.expect_word("password")?;
                    }
                    password = match self.next() {
                        TokenKind::String(value) => Some(Some(value)),
                        TokenKind::Word(word) if word.eq_ignore_ascii_case("null") => Some(None),
                        _ => {
                            return Err(Error::at("42601", "expected a password", self.pos()));
                        }
                    };
                } else if self.eat_word("connection") {
                    self.expect_word("limit")?;
                    let _ = self.next();
                } else if self.eat_word("valid") {
                    self.expect_word("until")?;
                    let _ = self.next();
                } else if self.eat_word("in") {
                    self.expect_word("role")?;
                    loop {
                        let _ = self.ident()?;
                        if !self.eat_symbol(",") {
                            break;
                        }
                    }
                } else if self.eat_word("role") || self.eat_word("admin") {
                    loop {
                        let _ = self.ident()?;
                        if !self.eat_symbol(",") {
                            break;
                        }
                    }
                } else {
                    break;
                }
            }
            return Ok(Statement::AlterRole {
                name,
                superuser,
                login,
                createrole,
                createdb,
                password,
            });
        }
        if self.eat_word("table") {
            self.eat_word("only");
            let table = self.object_name()?;
            let action = self.parse_alter_table_action()?;
            return Ok(Statement::AlterTable { table, action });
        }
        if self.eat_word("domain") {
            let name = self.object_name()?;
            let action = self.parse_alter_domain_action()?;
            return Ok(Statement::AlterDomain { name, action });
        }
        if self.eat_word("type") {
            let name = self.object_name()?;
            if self.eat_word("add") {
                self.expect_word("value")?;
                let if_not_exists = if self.eat_word("if") {
                    self.expect_word("not")?;
                    self.expect_word("exists")?;
                    true
                } else {
                    false
                };
                let label = self.copy_string_option("VALUE")?;
                let position = if self.eat_word("before") {
                    Some((true, self.copy_string_option("VALUE")?))
                } else if self.eat_word("after") {
                    Some((false, self.copy_string_option("VALUE")?))
                } else {
                    None
                };
                return Ok(Statement::AlterTypeAddValue {
                    name,
                    label,
                    if_not_exists,
                    position,
                });
            }
            if self.eat_word("rename") {
                self.expect_word("value")?;
                let old = self.copy_string_option("VALUE")?;
                self.expect_word("to")?;
                let new = self.copy_string_option("VALUE")?;
                return Ok(Statement::AlterTypeRenameValue { name, old, new });
            }
            return Err(Error::at(
                "42601",
                "expected ADD VALUE or RENAME VALUE after ALTER TYPE",
                self.pos(),
            ));
        }
        Err(Error::at("42601", "expected TABLE after ALTER", self.pos()))
    }

    fn skip_option_list(&mut self) -> Result<()> {
        loop {
            if self.eat_symbol(")") {
                return Ok(());
            }
            if matches!(self.peek(), TokenKind::Eof) {
                return Err(Error::at("42601", "unterminated option list", self.pos()));
            }
            self.next();
        }
    }

    fn parse_not_valid(&mut self) -> Result<bool> {
        if self.tokens[self.pos].is_word("not") && self.peek_at(1).is_word("valid") {
            self.eat_word("not");
            self.eat_word("valid");
            return Ok(true);
        }
        Ok(false)
    }

    fn parse_constraint_timing(&mut self) -> Result<()> {
        let mut deferrable = false;
        if self.eat_word("not") {
            self.expect_word("deferrable")?;
        } else if self.eat_word("deferrable") {
            deferrable = true;
        }
        let mut deferred = false;
        if self.eat_word("initially") {
            if self.eat_word("deferred") {
                deferred = true;
            } else {
                self.expect_word("immediate")?;
            }
        }
        if deferrable || deferred {
            return Err(Error::at(
                "0A000",
                "DEFERRABLE constraints are not supported",
                self.pos(),
            ));
        }
        Ok(())
    }

    fn parse_partition_bounds(&mut self) -> Result<PartitionBounds> {
        if self.eat_word("default") {
            return Ok(PartitionBounds {
                kind: PartitionKind::List,
                from: None,
                to: None,
                values: Vec::new(),
                modulus: None,
                remainder: None,
                is_default: true,
            });
        }
        if self.eat_word("with") {
            self.expect_symbol("(")?;
            let mut modulus = None;
            let mut remainder = None;
            loop {
                let option = self.ident()?;
                match option.as_str() {
                    "modulus" => modulus = Some(self.parse_i64_literal()?),
                    "remainder" => remainder = Some(self.parse_i64_literal()?),
                    other => {
                        return Err(Error::at(
                            "0A000",
                            format!("partition bound option \"{other}\" is not supported"),
                            self.pos(),
                        ))
                    }
                }
                if !self.eat_symbol(",") {
                    break;
                }
            }
            self.expect_symbol(")")?;
            return Ok(PartitionBounds {
                kind: PartitionKind::Hash,
                from: None,
                to: None,
                values: Vec::new(),
                modulus,
                remainder,
                is_default: false,
            });
        }
        if self.eat_word("from") {
            self.expect_symbol("(")?;
            let from = self.parse_expression_text()?;
            self.expect_symbol(")")?;
            self.expect_word("to")?;
            self.expect_symbol("(")?;
            let to = self.parse_expression_text()?;
            self.expect_symbol(")")?;
            return Ok(PartitionBounds {
                kind: PartitionKind::Range,
                from: Some(from),
                to: Some(to),
                values: Vec::new(),
                modulus: None,
                remainder: None,
                is_default: false,
            });
        }
        if self.eat_word("in") {
            self.expect_symbol("(")?;
            let mut values = Vec::new();
            loop {
                values.push(self.parse_expression_text()?);
                if !self.eat_symbol(",") {
                    break;
                }
            }
            self.expect_symbol(")")?;
            return Ok(PartitionBounds {
                kind: PartitionKind::List,
                from: None,
                to: None,
                values,
                modulus: None,
                remainder: None,
                is_default: false,
            });
        }
        Err(Error::at(
            "42601",
            "expected FROM or IN after FOR VALUES",
            self.pos(),
        ))
    }

    fn parse_alter_table_action(&mut self) -> Result<AlterTableAction> {
        if self.eat_word("rename") {
            if self.eat_word("to") {
                return Ok(AlterTableAction::RenameTable(self.ident()?));
            }
            if self.eat_word("constraint") {
                let old = self.ident()?;
                self.expect_word("to")?;
                return Ok(AlterTableAction::RenameConstraint {
                    old,
                    new: self.ident()?,
                });
            }
            self.eat_word("column");
            let old = self.ident()?;
            self.expect_word("to")?;
            return Ok(AlterTableAction::RenameColumn {
                old,
                new: self.ident()?,
            });
        }
        if self.eat_word("attach") {
            self.expect_word("partition")?;
            let child = self.object_name()?;
            self.expect_word("for")?;
            self.expect_word("values")?;
            let bounds = self.parse_partition_bounds()?;
            return Ok(AlterTableAction::AttachPartition { child, bounds });
        }
        if self.eat_word("detach") {
            self.expect_word("partition")?;
            let child = self.object_name()?;
            if self.eat_word("concurrently") || self.eat_word("finalize") {
                return Err(Error::at(
                    "0A000",
                    "DETACH PARTITION CONCURRENTLY/FINALIZE is not supported",
                    self.pos(),
                ));
            }
            return Ok(AlterTableAction::DetachPartition { child });
        }
        if self.eat_word("add") {
            if self.eat_word("primary") {
                self.expect_word("key")?;
                let columns = self.parse_column_list()?;
                return Ok(AlterTableAction::AddPrimaryKey {
                    name: None,
                    columns,
                });
            }
            if self.eat_word("constraint") {
                let name = Some(self.ident()?);
                if self.eat_word("unique") {
                    let columns = self.parse_column_list()?;
                    return Ok(AlterTableAction::AddUnique { name, columns });
                }
                if self.eat_word("check") {
                    let expression = self.parse_parenthesized_expression_text()?;
                    let not_valid = self.parse_not_valid()?;
                    self.parse_constraint_timing()?;
                    return Ok(AlterTableAction::AddCheck {
                        name,
                        expression,
                        not_valid,
                    });
                }
                if self.eat_word("foreign") {
                    self.expect_word("key")?;
                    let columns = self.parse_column_list()?;
                    let reference = self.parse_reference_clause()?;
                    let not_valid = self.parse_not_valid()?;
                    self.parse_constraint_timing()?;
                    return Ok(AlterTableAction::AddForeignKey {
                        def: ForeignDef {
                            name,
                            columns,
                            reference,
                        },
                        not_valid,
                    });
                }
                if self.eat_word("primary") {
                    self.expect_word("key")?;
                    let columns = self.parse_column_list()?;
                    return Ok(AlterTableAction::AddPrimaryKey { name, columns });
                }
                return Err(Error::at(
                    "0A000",
                    "only UNIQUE and CHECK constraints can be added to an existing table",
                    self.pos(),
                ));
            }
            self.eat_word("column");
            let if_not_exists = self.parse_if_not_exists()?;
            return Ok(AlterTableAction::AddColumn {
                def: self.parse_column_def()?,
                if_not_exists,
            });
        }
        if self.eat_word("drop") {
            if self.eat_word("constraint") {
                let if_exists = self.parse_if_exists()?;
                let name = self.ident()?;
                let cascade = self.parse_drop_behavior();
                return Ok(AlterTableAction::DropConstraint {
                    name,
                    if_exists,
                    cascade,
                });
            }
            if self.eat_word("primary") && self.eat_word("key") {
                let cascade = self.parse_drop_behavior();
                return Ok(AlterTableAction::DropPrimaryKey { cascade });
            }
            self.eat_word("column");
            let if_exists = self.parse_if_exists()?;
            let name = self.object_name()?;
            let cascade = self.parse_drop_behavior();
            return Ok(AlterTableAction::DropColumn {
                name,
                cascade,
                if_exists,
            });
        }
        if self.eat_word("validate") {
            self.expect_word("constraint")?;
            return Ok(AlterTableAction::ValidateConstraint(self.ident()?));
        }
        if self.eat_word("enable") {
            self.expect_word("row")?;
            self.expect_word("level")?;
            self.expect_word("security")?;
            return Ok(AlterTableAction::RowSecurity { enable: true });
        }
        if self.eat_word("disable") {
            self.expect_word("row")?;
            self.expect_word("level")?;
            self.expect_word("security")?;
            return Ok(AlterTableAction::RowSecurity { enable: false });
        }
        if self.eat_word("force") {
            self.expect_word("row")?;
            self.expect_word("level")?;
            self.expect_word("security")?;
            return Ok(AlterTableAction::ForceRowSecurity { force: true });
        }
        if self.eat_word("no") {
            if self.eat_word("force") {
                self.expect_word("row")?;
                self.expect_word("level")?;
                self.expect_word("security")?;
                return Ok(AlterTableAction::ForceRowSecurity { force: false });
            }
            return Err(Error::at("42601", "expected FORCE after NO", self.pos()));
        }
        if self.eat_word("owner") {
            self.expect_word("to")?;
            let role = if self.eat_word("current_user") || self.eat_word("session_user") {
                String::new()
            } else {
                self.ident()?
            };
            return Ok(AlterTableAction::OwnerTo(role));
        }
        if self.eat_word("set") {
            if self.eat_symbol("(") {
                return Err(Error::at(
                    "0A000",
                    "storage parameters (WITH/SET (...)) are not supported by the LSM engine",
                    self.pos(),
                ));
            }
            if self.eat_word("schema") {
                return Ok(AlterTableAction::SetSchema(self.object_name()?));
            }
            if self.eat_word("tablespace") {
                return Err(Error::at(
                    "0A000",
                    "TABLESPACE is not supported: the data directory is the only storage location",
                    self.pos(),
                ));
            }
            if self.eat_word("logged") || self.eat_word("unlogged") {
                return Ok(AlterTableAction::Noop("ALTER TABLE SET LOGGED".into()));
            }
            return Err(Error::at(
                "42601",
                "expected (options), TABLESPACE or LOGGED after SET",
                self.pos(),
            ));
        }
        if self.eat_word("reset") {
            if self.eat_symbol("(") {
                return Err(Error::at(
                    "0A000",
                    "storage parameters (WITH/SET (...)) are not supported by the LSM engine",
                    self.pos(),
                ));
            }
            return Err(Error::at(
                "42601",
                "expected (options) after RESET",
                self.pos(),
            ));
        }
        if self.eat_word("cluster") {
            // `CLUSTER` 需要按索引物理重排；Fjall 下没有对应机制。
            return Err(Error::at(
                "0A000",
                "CLUSTER / CLUSTER ON is not supported by the LSM engine",
                self.pos(),
            ));
        }
        if self.eat_word("alter") {
            self.eat_word("column");
            let column = self.ident()?;
            if self.eat_word("type") {
                let target = self.cast_type()?;
                let using = if self.eat_word("using") {
                    Some(self.parse_expression_text()?)
                } else {
                    None
                };
                return Ok(AlterTableAction::AlterColumnType {
                    column,
                    target,
                    using,
                });
            }
            if self.eat_word("set") {
                if self.eat_word("data") {
                    self.expect_word("type")?;
                    let target = self.cast_type()?;
                    let using = if self.eat_word("using") {
                        Some(self.parse_expression_text()?)
                    } else {
                        None
                    };
                    return Ok(AlterTableAction::AlterColumnType {
                        column,
                        target,
                        using,
                    });
                }
                if self.eat_word("default") {
                    let default = self.parse_expression_text()?;
                    return Ok(AlterTableAction::SetDefault {
                        column,
                        default: Some(default),
                    });
                }
                if self.eat_word("not") {
                    self.expect_word("null")?;
                    return Ok(AlterTableAction::SetNotNull {
                        column,
                        not_null: true,
                    });
                }
                return Err(Error::at(
                    "0A000",
                    "changing a column type is not supported",
                    self.pos(),
                ));
            }
            if self.eat_word("drop") {
                if self.eat_word("default") {
                    return Ok(AlterTableAction::SetDefault {
                        column,
                        default: None,
                    });
                }
                if self.eat_word("not") {
                    self.expect_word("null")?;
                    return Ok(AlterTableAction::SetNotNull {
                        column,
                        not_null: false,
                    });
                }
                return Err(Error::at(
                    "42601",
                    "expected DEFAULT or NOT NULL after ALTER COLUMN ... DROP",
                    self.pos(),
                ));
            }
            return Err(Error::at(
                "42601",
                "expected SET or DROP after ALTER COLUMN",
                self.pos(),
            ));
        }
        Err(Error::at(
            "42601",
            "expected RENAME, ADD, DROP or ALTER after ALTER TABLE",
            self.pos(),
        ))
    }

    fn parse_parenthesized_expression_text(&mut self) -> Result<String> {
        self.expect_symbol("(")?;
        let start = self.pos;
        let _ = self.parse_expr()?;
        let end = self.pos;
        let text = self.text_between(start, end);
        if text.is_empty() {
            return Err(Error::at("42601", "empty expression", self.pos()));
        }
        self.expect_symbol(")")?;
        Ok(text)
    }

    fn parse_expression_text(&mut self) -> Result<String> {
        let start = self.pos;
        let _ = self.parse_expr()?;
        let end = self.pos;
        let text = self.text_between(start, end);
        if text.is_empty() {
            return Err(Error::at("42601", "empty expression", self.pos()));
        }
        Ok(text)
    }

    fn parse_if_not_exists(&mut self) -> Result<bool> {
        if self.eat_word("if") {
            self.expect_word("not")?;
            self.expect_word("exists")?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn parse_if_exists(&mut self) -> Result<bool> {
        if self.eat_word("if") {
            self.expect_word("exists")?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn parse_create_view(&mut self, or_replace: bool) -> Result<Statement> {
        let name = self.object_name()?;
        let columns = if self.eat_symbol("(") {
            let mut columns = Vec::new();
            loop {
                columns.push(self.ident()?);
                if !self.eat_symbol(",") {
                    break;
                }
            }
            self.expect_symbol(")")?;
            columns
        } else {
            Vec::new()
        };
        self.expect_word("as")?;
        let start = self.pos;
        let _ = self.parse_query()?;
        let end = self.pos;
        let sql = self.text_between(start, end);
        Ok(Statement::CreateView {
            name,
            columns,
            sql,
            or_replace,
        })
    }

    fn parse_create_sequence(&mut self) -> Result<Statement> {
        let if_not_exists = self.parse_if_not_exists()?;
        let name = self.object_name()?;
        let mut start = 1i64;
        let mut increment = 1i64;
        let mut min = None;
        let mut max = None;
        let mut cycle = false;
        loop {
            if self.eat_word("as") {
                return Err(Error::at(
                    "0A000",
                    "CREATE SEQUENCE AS <type> is not supported",
                    self.pos(),
                ));
            } else if self.eat_word("start") {
                self.eat_word("with");
                start = self.parse_i64_literal()?;
            } else if self.eat_word("increment") {
                self.eat_word("by");
                increment = self.parse_i64_literal()?;
            } else if self.eat_word("minvalue") {
                min = Some(self.parse_i64_literal()?);
            } else if self.eat_word("maxvalue") {
                max = Some(self.parse_i64_literal()?);
            } else if self.eat_word("cycle") {
                cycle = true;
            } else if self.eat_word("no") {
                if self.eat_word("cycle") {
                    cycle = false;
                } else if self.eat_word("minvalue") {
                    min = None;
                } else if self.eat_word("maxvalue") {
                    max = None;
                } else {
                    return Err(Error::at(
                        "42601",
                        "expected CYCLE/MINVALUE/MAXVALUE",
                        self.pos(),
                    ));
                }
            } else {
                break;
            }
        }
        Ok(Statement::CreateSequence {
            name,
            if_not_exists,
            start,
            increment,
            min,
            max,
            cycle,
        })
    }

    fn parse_i64_literal(&mut self) -> Result<i64> {
        let negative = self.eat_symbol("-");
        let pos = self.pos();
        let value = match self.next() {
            TokenKind::Number(text) => text
                .parse::<i64>()
                .map_err(|_| Error::at("22023", "expected an integer", pos))?,
            _ => return Err(Error::at("22023", "expected an integer", pos)),
        };
        Ok(if negative { -value } else { value })
    }

    fn parse_create_index(&mut self, unique: bool) -> Result<Statement> {
        let if_not_exists = self.parse_if_not_exists()?;
        let name = self.object_name()?;
        self.expect_word("on")?;
        let table = self.object_name()?;
        self.expect_symbol("(")?;
        let mut columns = Vec::new();
        loop {
            let column = self.ident()?;
            let (desc, nulls_first) = self.parse_sort_direction()?;
            if nulls_first.is_some() {
                return Err(Error::at(
                    "0A000",
                    "CREATE INDEX ... NULLS FIRST/LAST is not supported",
                    self.pos(),
                ));
            }
            columns.push(IndexColumnDef { name: column, desc });
            if !self.eat_symbol(",") {
                break;
            }
        }
        self.expect_symbol(")")?;
        loop {
            if self.eat_word("include") || self.eat_word("with") {
                self.expect_symbol("(")?;
                self.skip_option_list()?;
            } else if self.eat_word("tablespace") {
                return Err(Error::at(
                    "0A000",
                    "TABLESPACE is not supported: the data directory is the only storage location",
                    self.pos(),
                ));
            } else {
                break;
            }
        }
        let predicate = if self.eat_word("where") {
            Some(self.parse_expression_text()?)
        } else {
            None
        };
        Ok(Statement::CreateIndex {
            name,
            table,
            columns,
            unique,
            if_not_exists,
            predicate,
        })
    }

    fn parse_type(&mut self) -> Result<ColumnType> {
        Ok(self.parse_type_spec()?.ty)
    }

    fn cast_type(&mut self) -> Result<CastType> {
        // 显式 CAST 允许数组后缀（psql 等客户端会写 `x::int2[]`）；仅丢弃后缀。
        let spec = self.parse_type_spec_impl(true)?;
        Ok(CastType {
            ty: spec.ty,
            declared: spec.declared.to_string(),
            modifier: spec.modifier,
            array: self.last_type_array,
        })
    }

    /// 解析类型并保留 PostgreSQL 声明名与 typmod（供列元数据使用）。
    fn parse_type_spec(&mut self) -> Result<TypeSpec> {
        self.parse_type_spec_impl(false)
    }

    fn parse_type_spec_impl(&mut self, allow_array_suffix: bool) -> Result<TypeSpec> {
        self.last_type_array = false;
        let pos = self.pos();
        let mut word = match self.next() {
            TokenKind::Word(word) => word.to_ascii_lowercase(),
            _ => return Err(Error::at("42601", "expected a type name", pos)),
        };
        if self.eat_symbol(".") {
            if !matches!(word.as_str(), "main" | "public" | "pg_catalog") {
                return Err(Error::at(
                    "3F000",
                    format!("schema \"{word}\" does not exist"),
                    pos,
                ));
            }
            word = match self.next() {
                TokenKind::Word(word) => word.to_ascii_lowercase(),
                _ => return Err(Error::at("42601", "expected a type name", pos)),
            };
        }
        let spec = match word.as_str() {
            "bigint" | "int8" => TypeSpec::new(ColumnType::BigInt, "int8"),
            "int" | "integer" | "int4" => TypeSpec::new(ColumnType::BigInt, "int4"),
            "smallint" | "int2" => TypeSpec::new(ColumnType::BigInt, "int2"),
            "double" => {
                self.eat_word("precision");
                TypeSpec::new(ColumnType::Double, "float8")
            }
            "float8" => TypeSpec::new(ColumnType::Double, "float8"),
            "real" | "float4" => TypeSpec::new(ColumnType::Double, "float4"),
            "float" => {
                let wide = if self.eat_symbol("(") {
                    let precision = self.parse_u8_literal()?;
                    self.expect_symbol(")")?;
                    precision > 24
                } else {
                    true
                };
                TypeSpec::new(ColumnType::Double, if wide { "float8" } else { "float4" })
            }
            "numeric" | "decimal" => {
                let (precision, scale, explicit) = if self.eat_symbol("(") {
                    let precision = self.parse_u8_literal()?;
                    let scale = if self.eat_symbol(",") {
                        self.parse_u8_literal()?
                    } else {
                        0
                    };
                    self.expect_symbol(")")?;
                    (precision, scale, true)
                } else {
                    (38, 9, false)
                };
                if precision == 0 || scale > precision {
                    return Err(Error::at(
                        "22023",
                        "NUMERIC precision/scale is invalid",
                        pos,
                    ));
                }
                let modifier = if explicit {
                    ((i32::from(precision) << 16) | i32::from(scale)) + 4
                } else {
                    -1
                };
                TypeSpec {
                    ty: ColumnType::Numeric { precision, scale },
                    declared: "numeric",
                    modifier,
                }
            }
            "text" | "string" => TypeSpec::new(ColumnType::Text, "text"),
            "varchar" => self.parse_length_spec("varchar")?,
            "char" => self.parse_length_spec("bpchar")?,
            "bpchar" => self.parse_length_spec("bpchar")?,
            "character" => {
                if self.eat_word("varying") {
                    self.parse_length_spec("varchar")?
                } else {
                    self.parse_length_spec("bpchar")?
                }
            }
            "name" => TypeSpec::new(ColumnType::Text, "name"),
            "regclass" => TypeSpec::new(ColumnType::Text, "regclass"),
            "regtype" => TypeSpec::new(ColumnType::Text, "regtype"),
            "regproc" => TypeSpec::new(ColumnType::Text, "regproc"),
            "regnamespace" => TypeSpec::new(ColumnType::Text, "regnamespace"),
            "regrole" => TypeSpec::new(ColumnType::Text, "regrole"),
            "oid" | "xid" | "cid" => TypeSpec::new(ColumnType::BigInt, "oid"),
            "boolean" | "bool" => TypeSpec::new(ColumnType::Boolean, "bool"),
            "date" => TypeSpec::new(ColumnType::Date, "date"),
            "time" => {
                let modifier = self.parse_precision_modifier()?;
                self.eat_word("without");
                self.eat_word("time");
                self.eat_word("zone");
                TypeSpec {
                    ty: ColumnType::Time,
                    declared: "time",
                    modifier,
                }
            }
            "timestamp" | "datetime" => {
                let modifier = self.parse_precision_modifier()?;
                if self.eat_word("with") {
                    self.expect_word("time")?;
                    self.expect_word("zone")?;
                    TypeSpec {
                        ty: ColumnType::TimestampTz,
                        declared: "timestamptz",
                        modifier,
                    }
                } else {
                    self.eat_word("without");
                    self.eat_word("time");
                    self.eat_word("zone");
                    TypeSpec {
                        ty: ColumnType::Timestamp,
                        declared: "timestamp",
                        modifier,
                    }
                }
            }
            "timestamptz" => {
                let modifier = self.parse_precision_modifier()?;
                TypeSpec {
                    ty: ColumnType::TimestampTz,
                    declared: "timestamptz",
                    modifier,
                }
            }
            "interval" => TypeSpec::new(ColumnType::Interval, "interval"),
            "bytea" | "blob" => TypeSpec::new(ColumnType::Bytea, "bytea"),
            "jsonb" => TypeSpec::new(ColumnType::Jsonb, "jsonb"),
            "json" => TypeSpec::new(ColumnType::Jsonb, "json"),
            "uuid" => TypeSpec::new(ColumnType::Uuid, "uuid"),
            other => {
                return Err(Error::at(
                    "0A000",
                    format!("type `{other}` is not supported"),
                    pos,
                ))
            }
        };
        if self.eat_symbol("[") {
            self.expect_symbol("]")?;
            if self.eat_symbol("[") {
                return Err(Error::at(
                    "0A000",
                    "multi-dimensional arrays are not supported",
                    pos,
                ));
            }
            if allow_array_suffix {
                // CAST 目标（`::int[]`）：保持文本数组表示，由赋值/写入路径规范化。
                self.last_type_array = true;
                return Ok(spec);
            }
            let Some(kind) = array_element_kind(spec.ty, spec.declared) else {
                return Err(Error::at(
                    "0A000",
                    format!(
                        "ARRAY element type `{}` is not supported (text[], int4[], int8[], bool[], float8[])",
                        spec.declared
                    ),
                    pos,
                ));
            };
            return Ok(TypeSpec {
                ty: ColumnType::Array(kind),
                declared: array_declared_name(kind),
                modifier: -1,
            });
        }
        Ok(spec)
    }

    /// `varchar(n)` / `bpchar(n)`：typmod = n + 4；`character` 默认长度为 1。
    fn parse_length_spec(&mut self, declared: &'static str) -> Result<TypeSpec> {
        let modifier = if self.eat_symbol("(") {
            let length = self.parse_u8_literal()?;
            self.expect_symbol(")")?;
            i32::from(length) + 4
        } else if declared == "bpchar" {
            5
        } else {
            -1
        };
        Ok(TypeSpec {
            ty: ColumnType::Text,
            declared,
            modifier,
        })
    }

    /// `timestamp(p)` / `time(p)`：PG 直接用 p 作为 typmod。
    fn parse_precision_modifier(&mut self) -> Result<i32> {
        if self.eat_symbol("(") {
            let precision = self.parse_u8_literal()?;
            self.expect_symbol(")")?;
            Ok(i32::from(precision))
        } else {
            Ok(-1)
        }
    }

    fn parse_u8_literal(&mut self) -> Result<u8> {
        let pos = self.pos();
        match self.next() {
            TokenKind::Number(text) => text
                .parse()
                .map_err(|_| Error::at("22023", "expected an integer", pos)),
            _ => Err(Error::at("22023", "expected an integer", pos)),
        }
    }

    /// `ALTER DOMAIN` 的动作。
    fn parse_alter_domain_action(&mut self) -> Result<AlterDomainAction> {
        if self.eat_word("set") {
            if self.eat_word("not") {
                self.expect_word("null")?;
                return Ok(AlterDomainAction::SetNotNull);
            }
            self.expect_word("default")?;
            // `ALTER DOMAIN ... SET DEFAULT <expr>`：expr 可以不带括号。
            let start = self.pos;
            while !matches!(self.peek(), TokenKind::Eof | TokenKind::Symbol(";")) {
                self.next();
            }
            let expression = self.text_between(start, self.pos);
            crate::parser::parse_expression(&expression)?;
            return Ok(AlterDomainAction::SetDefault(expression));
        }
        if self.eat_word("drop") {
            if self.eat_word("not") {
                self.expect_word("null")?;
                return Ok(AlterDomainAction::DropNotNull);
            }
            if self.eat_word("default") {
                return Ok(AlterDomainAction::DropDefault);
            }
            self.expect_word("constraint")?;
            let if_exists = self.parse_if_exists()?;
            let name = self.ident()?;
            self.parse_drop_behavior();
            return Ok(AlterDomainAction::DropConstraint { name, if_exists });
        }
        if self.eat_word("add") {
            let name = if self.eat_word("constraint") {
                Some(self.ident()?)
            } else {
                None
            };
            self.expect_word("check")?;
            let expression = self.parse_parenthesized_expression_text()?;
            crate::parser::parse_expression(&expression)?;
            let not_valid = if self.eat_word("not") {
                self.expect_word("valid")?;
                true
            } else {
                self.eat_word("valid");
                false
            };
            return Ok(AlterDomainAction::AddConstraint {
                name,
                expression,
                not_valid,
            });
        }
        if self.eat_word("validate") {
            self.expect_word("constraint")?;
            return Ok(AlterDomainAction::ValidateConstraint(self.ident()?));
        }
        if self.eat_word("rename") {
            self.expect_word("to")?;
            return Ok(AlterDomainAction::RenameTo(self.ident()?));
        }
        if self.eat_word("owner") {
            self.expect_word("to")?;
            return Ok(AlterDomainAction::OwnerTo(self.ident()?));
        }
        Err(Error::at(
            "42601",
            "expected SET/DROP/ADD/VALIDATE/RENAME/OWNER after ALTER DOMAIN",
            self.pos(),
        ))
    }

    /// `VACUUM [FULL] [FREEZE] [VERBOSE] [ANALYZE] [(...)] [table]`。
    ///
    /// `FULL`/`FREEZE` 需要重写文件/冻结事务号，Fjall 下无法实现 → `0A000`；
    /// 未知选项也报错，避免静默无操作。
    fn parse_vacuum_options(&mut self) -> Result<(bool, Option<String>)> {
        let mut analyze = false;
        loop {
            if self.eat_word("full") || self.eat_word("freeze") || self.eat_word("off") {
                return Err(Error::at(
                    "0A000",
                    "VACUUM FULL/FREEZE is not supported",
                    self.pos(),
                ));
            }
            if self.eat_word("analyze") || self.eat_word("analyse") {
                analyze = true;
                continue;
            }
            if self.eat_word("verbose") {
                continue;
            }
            if self.eat_symbol("(") {
                loop {
                    let option = self.ident()?;
                    match option.as_str() {
                        "analyze" | "analyse" => analyze = true,
                        "verbose" => {}
                        other => {
                            return Err(Error::at(
                                "0A000",
                                format!("VACUUM option \"{other}\" is not supported"),
                                self.pos(),
                            ))
                        }
                    }
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
                self.expect_symbol(")")?;
                continue;
            }
            break;
        }
        let table = if matches!(self.peek(), TokenKind::Eof) || self.tokens[self.pos].is_symbol(";")
        {
            None
        } else {
            Some(self.object_name()?)
        };
        Ok((analyze, table))
    }

    fn parse_drop(&mut self) -> Result<Statement> {
        if self.eat_word("type") {
            let if_exists = self.parse_if_exists()?;
            return Ok(Statement::DropType {
                name: self.ident()?,
                if_exists,
            });
        }
        if self.eat_word("domain") {
            let if_exists = self.parse_if_exists()?;
            return Ok(Statement::DropDomain {
                name: self.ident()?,
                if_exists,
            });
        }
        if self.eat_word("function") {
            let if_exists = self.parse_if_exists()?;
            let name = self.ident()?;
            // 可选的参数类型列表；dayudb 不支持函数重载，名字即可唯一确定。
            if self.eat_symbol("(") && !self.eat_symbol(")") {
                loop {
                    let _ = self.parse_type()?; // silent-ok: 无重载，签名不参与解析。
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
                self.expect_symbol(")")?;
            }
            return Ok(Statement::DropFunction { name, if_exists });
        }
        if self.eat_word("type") {
            let name = self.ident()?;
            self.expect_word("as")?;
            self.expect_word("enum")?;
            self.expect_symbol("(")?;
            let mut labels = Vec::new();
            loop {
                match self.next() {
                    TokenKind::String(label) => labels.push(label),
                    _ => return Err(Error::at("42601", "expected a string label", self.pos())),
                }
                if !self.eat_symbol(",") {
                    break;
                }
            }
            self.expect_symbol(")")?;
            return Ok(Statement::CreateEnum { name, labels });
        }
        if self.eat_word("domain") {
            let name = self.ident()?;
            self.eat_word("as");
            let base = self.parse_type()?;
            let mut not_null = false;
            let mut default = None;
            let mut checks = Vec::new();
            loop {
                if self.eat_word("not") {
                    self.expect_word("null")?;
                    not_null = true;
                } else if self.eat_word("default") {
                    default = Some(self.parse_expression_text()?);
                } else if self.eat_word("check") {
                    checks.push(self.parse_parenthesized_expression_text()?);
                } else if self.eat_word("collate") {
                    self.parse_collation_name()?;
                } else if self.eat_word("constraint") {
                    let _ = self.ident()?;
                } else {
                    break;
                }
            }
            return Ok(Statement::CreateDomain {
                name,
                base,
                not_null,
                default,
                checks,
            });
        }
        if self.eat_word("materialized") {
            self.expect_word("view")?;
            let if_exists = self.parse_if_exists()?;
            return Ok(Statement::DropMaterializedView {
                name: self.object_name()?,
                if_exists,
            });
        }
        if self.eat_word("trigger") {
            let if_exists = self.parse_if_exists()?;
            let name = self.ident()?;
            self.expect_word("on")?;
            return Ok(Statement::DropTrigger {
                name,
                table: self.object_name()?,
                if_exists,
            });
        }
        if self.eat_word("policy") {
            let if_exists = self.parse_if_exists()?;
            let name = self.ident()?;
            self.expect_word("on")?;
            return Ok(Statement::DropPolicy {
                name,
                table: self.object_name()?,
                if_exists,
            });
        }
        if self.eat_word("schema") {
            let if_exists = self.parse_if_exists()?;
            let name = self.object_name()?;
            return Ok(Statement::DropSchema {
                name,
                if_exists,
                cascade: self.parse_drop_behavior(),
            });
        }
        if self.eat_word("database") {
            let if_exists = self.parse_if_exists()?;
            return Ok(Statement::DropDatabase {
                name: self.object_name()?,
                if_exists,
            });
        }
        if self.eat_word("role") || self.eat_word("user") || self.eat_word("group") {
            let if_exists = self.parse_if_exists()?;
            return Ok(Statement::DropRole {
                name: self.ident()?,
                if_exists,
            });
        }
        if self.eat_word("tablespace") {
            return Err(Error::at(
                "0A000",
                "TABLESPACE is not supported: the data directory is the only storage location",
                self.pos(),
            ));
        }
        if self.eat_word("table") {
            let if_exists = self.parse_if_exists()?;
            let name = self.object_name()?;
            let cascade = self.parse_drop_behavior();
            return Ok(Statement::DropTable {
                name,
                if_exists,
                cascade,
            });
        }
        if self.eat_word("index") {
            let if_exists = self.parse_if_exists()?;
            return Ok(Statement::DropIndex {
                name: self.object_name()?,
                if_exists,
            });
        }
        if self.eat_word("view") {
            let if_exists = self.parse_if_exists()?;
            return Ok(Statement::DropView {
                name: self.object_name()?,
                if_exists,
            });
        }
        if self.eat_word("sequence") {
            let if_exists = self.parse_if_exists()?;
            return Ok(Statement::DropSequence {
                name: self.object_name()?,
                if_exists,
            });
        }
        Err(Error::at(
            "42601",
            "expected TABLE, INDEX, VIEW or SEQUENCE",
            self.pos(),
        ))
    }

    fn parse_insert(&mut self) -> Result<Statement> {
        self.expect_word("into")?;
        let table = self.object_name()?;
        let columns = if self.eat_symbol("(") {
            let mut columns = Vec::new();
            loop {
                columns.push(self.ident()?);
                if !self.eat_symbol(",") {
                    break;
                }
            }
            self.expect_symbol(")")?;
            Some(columns)
        } else {
            None
        };
        let overriding = self.parse_overriding()?;
        if self.eat_word("default") {
            self.expect_word("values")?;
            let on_conflict = self.parse_on_conflict()?;
            let returning = self.parse_returning()?;
            return Ok(Statement::Insert {
                table,
                columns,
                rows: vec![Vec::new()],
                on_conflict,
                returning,
                overriding,
                query: None,
            });
        }
        if self.eat_word("select") {
            self.pos -= 1;
            let query = self.parse_query()?;
            let on_conflict = self.parse_on_conflict()?;
            let returning = self.parse_returning()?;
            return Ok(Statement::Insert {
                table,
                columns,
                rows: Vec::new(),
                on_conflict,
                returning,
                overriding,
                query: Some(Box::new(query)),
            });
        }
        self.expect_word("values")?;
        let mut rows = Vec::new();
        loop {
            self.expect_symbol("(")?;
            let mut row = Vec::new();
            if !self.eat_symbol(")") {
                loop {
                    row.push(self.parse_expr()?);
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
                self.expect_symbol(")")?;
            }
            rows.push(row);
            if !self.eat_symbol(",") {
                break;
            }
        }
        let on_conflict = self.parse_on_conflict()?;
        let returning = self.parse_returning()?;
        Ok(Statement::Insert {
            table,
            columns,
            rows,
            on_conflict,
            returning,
            overriding,
            query: None,
        })
    }

    fn parse_table_lock_mode(&mut self) -> Result<TableLockMode> {
        if self.eat_word("access") {
            if self.eat_word("share") {
                return Ok(TableLockMode::AccessShare);
            }
            if self.eat_word("exclusive") {
                return Ok(TableLockMode::AccessExclusive);
            }
        } else if self.eat_word("row") {
            if self.eat_word("share") {
                return Ok(TableLockMode::RowShare);
            }
            if self.eat_word("exclusive") {
                return Ok(TableLockMode::RowExclusive);
            }
        } else if self.eat_word("share") {
            if self.eat_word("update") {
                self.expect_word("exclusive")?;
                return Ok(TableLockMode::ShareUpdateExclusive);
            }
            if self.eat_word("row") {
                self.expect_word("exclusive")?;
                return Ok(TableLockMode::ShareRowExclusive);
            }
            return Ok(TableLockMode::Share);
        } else if self.eat_word("exclusive") {
            return Ok(TableLockMode::Exclusive);
        }
        Err(Error::at("42601", "expected a table lock mode", self.pos()))
    }

    fn parse_overriding(&mut self) -> Result<Option<Overriding>> {
        if !self.eat_word("overriding") {
            return Ok(None);
        }
        let kind = if self.eat_word("system") {
            Overriding::System
        } else if self.eat_word("user") {
            Overriding::User
        } else {
            return Err(Error::at(
                "42601",
                "expected SYSTEM or USER after OVERRIDING",
                self.pos(),
            ));
        };
        self.expect_word("value")?;
        Ok(Some(kind))
    }

    fn parse_query(&mut self) -> Result<Query> {
        self.depth += 1;
        if self.depth > 64 {
            self.depth -= 1;
            return Err(Error::at("54001", "stack depth limit exceeded", self.pos()));
        }
        let result = self.parse_query_inner();
        self.depth -= 1;
        result
    }

    fn parse_query_inner(&mut self) -> Result<Query> {
        let with = if self.eat_word("with") {
            self.parse_cte_list()?
        } else {
            Vec::new()
        };
        let mut body = self.parse_query_body()?;
        loop {
            let op = if self.eat_word("union") {
                Some(SetOp::Union)
            } else if self.eat_word("intersect") {
                Some(SetOp::Intersect)
            } else if self.eat_word("except") {
                Some(SetOp::Except)
            } else {
                None
            };
            let Some(op) = op else { break };
            let all = self.eat_word("all");
            let right = self.parse_query_body()?;
            body = QueryBody::SetOp {
                op,
                all,
                left: Box::new(Query {
                    with: Vec::new(),
                    body,
                    order_by: Vec::new(),
                    limit: None,
                    offset: None,
                    lock: None,
                    lock_wait: LockWait::Block,
                    lock_of: Vec::new(),
                }),
                right: Box::new(Query {
                    with: Vec::new(),
                    body: right,
                    order_by: Vec::new(),
                    limit: None,
                    offset: None,
                    lock: None,
                    lock_wait: LockWait::Block,
                    lock_of: Vec::new(),
                }),
            };
        }
        let order_by = if self.eat_word("order") {
            self.expect_word("by")?;
            let mut order = Vec::new();
            loop {
                let expr = self.parse_expr()?;
                let (desc, nulls_first) = self.parse_sort_direction()?;
                order.push(OrderBy {
                    expr,
                    desc,
                    nulls_first,
                });
                if !self.eat_symbol(",") {
                    break;
                }
            }
            order
        } else {
            Vec::new()
        };
        let mut limit = None;
        let mut offset = None;
        loop {
            if limit.is_none() && self.eat_word("limit") {
                if self.eat_word("all") {
                    limit = None;
                } else {
                    limit = Some(self.parse_integer_literal()?);
                }
                continue;
            }
            if offset.is_none() && self.eat_word("offset") {
                offset = Some(self.parse_integer_literal()?);
                continue;
            }
            if limit.is_none() && self.eat_word("fetch") {
                self.expect_word("first")?;
                limit = Some(self.parse_integer_literal()?);
                self.eat_word("row");
                self.eat_word("rows");
                if self.eat_word("with") {
                    self.expect_word("ties")?;
                    return Err(Error::at(
                        "0A000",
                        "FETCH FIRST ... WITH TIES is not supported",
                        self.pos(),
                    ));
                }
                self.eat_word("only");
                continue;
            }
            break;
        }
        let mut lock_wait = LockWait::Block;
        let mut lock_of = Vec::new();
        let lock = if self.eat_word("for") {
            let mode = if self.eat_word("update") {
                LockMode::Update
            } else if self.eat_word("share") {
                LockMode::Share
            } else {
                return Err(Error::at("42601", "expected UPDATE or SHARE", self.pos()));
            };
            if self.eat_word("of") {
                loop {
                    lock_of.push(self.ident()?);
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
            }
            if self.eat_word("nowait") {
                lock_wait = LockWait::NoWait;
            } else if self.eat_word("skip") {
                self.expect_word("locked")?;
                lock_wait = LockWait::SkipLocked;
            }
            Some(mode)
        } else {
            None
        };
        Ok(Query {
            with,
            body,
            order_by,
            limit,
            offset,
            lock,
            lock_wait,
            lock_of,
        })
    }

    /// `COPY` 选项：`WITH (FORMAT csv, HEADER, DELIMITER ',', NULL '', QUOTE '"')`
    /// 或旧式 `CSV HEADER DELIMITER ','`。
    fn parse_copy_options(&mut self) -> Result<CopyOptions> {
        use crate::copy::CopyFormat;
        let mut format = CopyFormat::Text;
        let mut delimiter: Option<char> = None;
        let mut null: Option<String> = None;
        let mut quote = '"';
        let mut header = false;

        if self.eat_word("with") && self.eat_symbol("(") {
            loop {
                self.parse_copy_option(
                    &mut format,
                    &mut delimiter,
                    &mut null,
                    &mut quote,
                    &mut header,
                )?;
                if !self.eat_symbol(",") {
                    break;
                }
            }
            self.expect_symbol(")")?;
        } else {
            // 旧式：`COPY t FROM STDIN CSV HEADER DELIMITER ',' ...`
            loop {
                if self.eat_word("with") {
                    continue;
                }
                let before = self.pos();
                self.parse_copy_option(
                    &mut format,
                    &mut delimiter,
                    &mut null,
                    &mut quote,
                    &mut header,
                )?;
                if self.pos() == before {
                    break;
                }
            }
        }

        let csv = format == CopyFormat::Csv;
        Ok(CopyOptions {
            format,
            delimiter: delimiter.unwrap_or(if csv { ',' } else { '\t' }),
            null: null.unwrap_or_else(|| {
                if csv {
                    String::new()
                } else {
                    "\\N".to_string()
                }
            }),
            header,
            quote,
        })
    }

    fn parse_copy_option(
        &mut self,
        format: &mut crate::copy::CopyFormat,
        delimiter: &mut Option<char>,
        null: &mut Option<String>,
        quote: &mut char,
        header: &mut bool,
    ) -> Result<()> {
        use crate::copy::CopyFormat;
        if self.eat_word("with") {
            return Ok(());
        }
        if self.eat_word("csv") {
            *format = CopyFormat::Csv;
            return Ok(());
        }
        if self.eat_word("binary") {
            return Err(Error::at(
                "0A000",
                "COPY BINARY format is not supported",
                self.pos(),
            ));
        }
        if self.eat_word("header") {
            // `HEADER [true|false|match]`
            *header = if self.eat_word("false") {
                false
            } else {
                self.eat_word("true");
                self.eat_word("match");
                true
            };
            return Ok(());
        }
        if self.eat_word("format") {
            let name = self.ident()?;
            *format = match name.to_ascii_lowercase().as_str() {
                "text" => CopyFormat::Text,
                "csv" => CopyFormat::Csv,
                other => {
                    return Err(Error::at(
                        "0A000",
                        format!("COPY FORMAT {other} is not supported"),
                        self.pos(),
                    ))
                }
            };
            return Ok(());
        }
        if self.eat_word("delimiter") {
            self.eat_word("as");
            *delimiter = Some(self.copy_char_option("DELIMITER")?);
            return Ok(());
        }
        if self.eat_word("null") {
            self.eat_word("as");
            *null = Some(self.copy_string_option("NULL")?);
            return Ok(());
        }
        if self.eat_word("quote") {
            self.eat_word("as");
            *quote = self.copy_char_option("QUOTE")?;
            return Ok(());
        }
        if self.eat_word("escape") {
            self.eat_word("as");
            let escape = self.copy_char_option("ESCAPE")?;
            if escape != *quote {
                return Err(Error::at(
                    "0A000",
                    "COPY ESCAPE must equal QUOTE",
                    self.pos(),
                ));
            }
            return Ok(());
        }
        let option = match self.peek().clone() {
            TokenKind::Word(word) => word,
            TokenKind::QuotedIdent(word) => word,
            _ => return Ok(()),
        };
        Err(Error::at(
            "0A000",
            format!("COPY option \"{option}\" is not supported"),
            self.pos(),
        ))
    }

    fn copy_char_option(&mut self, name: &str) -> Result<char> {
        let value = self.copy_string_option(name)?;
        let mut chars = value.chars();
        let Some(first) = chars.next() else {
            return Err(Error::at(
                "42601",
                format!("COPY {name} must be a single character"),
                self.pos(),
            ));
        };
        if chars.next().is_some() {
            return Err(Error::at(
                "42601",
                format!("COPY {name} must be a single character"),
                self.pos(),
            ));
        }
        Ok(first)
    }

    fn copy_string_option(&mut self, name: &str) -> Result<String> {
        match self.next() {
            TokenKind::String(value) => Ok(value),
            _ => Err(Error::at(
                "42601",
                format!("expected a string for COPY {name}"),
                self.pos(),
            )),
        }
    }

    fn parse_cte_list(&mut self) -> Result<Vec<Cte>> {
        let recursive = self.eat_word("recursive");
        let mut ctes = Vec::new();
        loop {
            let name = self.ident()?;
            let columns = if matches!(self.peek(), TokenKind::Symbol("(")) {
                Some(self.parse_column_list()?)
            } else {
                None
            };
            self.expect_word("as")?;
            if self.eat_word("materialized") {
                return Err(Error::at(
                    "0A000",
                    "MATERIALIZED CTE is not supported",
                    self.pos(),
                ));
            }
            if self.eat_word("not") {
                self.expect_word("materialized")?;
            }
            self.expect_symbol("(")?;
            let query = self.parse_query()?;
            self.expect_symbol(")")?;
            ctes.push(Cte {
                name,
                columns,
                query: Box::new(query),
                recursive,
            });
            if !self.eat_symbol(",") {
                break;
            }
        }
        Ok(ctes)
    }

    fn parse_query_body(&mut self) -> Result<QueryBody> {
        if self.eat_symbol("(") {
            let query = self.parse_query()?;
            self.expect_symbol(")")?;
            return Ok(QueryBody::Nested(Box::new(query)));
        }
        if self.eat_word("values") {
            let mut rows = Vec::new();
            loop {
                self.expect_symbol("(")?;
                let mut row = Vec::new();
                if !self.eat_symbol(")") {
                    loop {
                        row.push(self.parse_expr()?);
                        if !self.eat_symbol(",") {
                            break;
                        }
                    }
                    self.expect_symbol(")")?;
                }
                rows.push(row);
                if !self.eat_symbol(",") {
                    break;
                }
            }
            return Ok(QueryBody::Values(rows));
        }
        self.expect_word("select")?;
        Ok(QueryBody::Select(Box::new(self.parse_select_core()?)))
    }

    fn parse_select_core(&mut self) -> Result<Select> {
        let distinct = self.eat_word("distinct");
        let distinct_on = if distinct && self.eat_word("on") {
            self.expect_symbol("(")?;
            let mut exprs = Vec::new();
            loop {
                exprs.push(self.parse_expr()?);
                if !self.eat_symbol(",") {
                    break;
                }
            }
            self.expect_symbol(")")?;
            Some(exprs)
        } else {
            None
        };
        let mut items = Vec::new();
        loop {
            if self.tokens[self.pos].is_symbol("*") && !self.peek_at(1).is_symbol(".") {
                self.next();
                items.push(SelectItem::Star);
            } else if matches!(self.peek(), TokenKind::Word(_) | TokenKind::QuotedIdent(_))
                && self.peek_at(1).is_symbol(".")
                && self.peek_at(2).is_symbol("*")
            {
                let qualifier = self.ident()?;
                self.expect_symbol(".")?;
                self.expect_symbol("*")?;
                items.push(SelectItem::QualifiedStar(qualifier));
            } else {
                let expr = self.parse_expr()?;
                let alias = if self.eat_word("as") {
                    Some(self.ident()?)
                } else {
                    None
                };
                items.push(SelectItem::Expr(expr, alias));
            }
            if !self.eat_symbol(",") {
                break;
            }
        }
        let from = if self.eat_word("from") {
            Some(self.parse_from()?)
        } else {
            None
        };
        let filter = if self.eat_word("where") {
            Some(self.parse_expr()?)
        } else {
            None
        };
        let group_by = if self.eat_word("group") {
            self.expect_word("by")?;
            let mut exprs = Vec::new();
            loop {
                exprs.push(self.parse_expr()?);
                if !self.eat_symbol(",") {
                    break;
                }
            }
            exprs
        } else {
            Vec::new()
        };
        let having = if self.eat_word("having") {
            Some(self.parse_expr()?)
        } else {
            None
        };
        Ok(Select {
            distinct,
            distinct_on,
            items,
            from,
            filter,
            group_by,
            having,
        })
    }

    fn parse_from(&mut self) -> Result<FromItem> {
        let mut left = self.parse_from_item()?;
        loop {
            if self.eat_symbol(",") {
                let right = self.parse_from_item()?;
                left = FromItem::Join {
                    left: Box::new(left),
                    right: Box::new(right),
                    kind: JoinKind::Cross,
                    on: None,
                    using: Vec::new(),
                };
                continue;
            }
            let kind = if self.eat_word("join") {
                Some(JoinKind::Inner)
            } else if self.eat_word("inner") {
                self.expect_word("join")?;
                Some(JoinKind::Inner)
            } else if self.eat_word("left") {
                self.eat_word("outer");
                self.expect_word("join")?;
                Some(JoinKind::Left)
            } else if self.eat_word("right") {
                self.eat_word("outer");
                self.expect_word("join")?;
                Some(JoinKind::Right)
            } else if self.eat_word("full") {
                self.eat_word("outer");
                self.expect_word("join")?;
                Some(JoinKind::Full)
            } else if self.eat_word("cross") {
                self.expect_word("join")?;
                Some(JoinKind::Cross)
            } else {
                None
            };
            let Some(kind) = kind else { break };
            let right = self.parse_from_item()?;
            let (on, using) = if kind == JoinKind::Cross {
                (None, Vec::new())
            } else if self.eat_word("on") {
                (Some(self.parse_expr()?), Vec::new())
            } else if self.eat_word("using") {
                self.expect_symbol("(")?;
                let mut columns = Vec::new();
                loop {
                    columns.push(self.ident()?);
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
                self.expect_symbol(")")?;
                (None, columns)
            } else {
                return Err(Error::at("42601", "JOIN requires ON or USING", self.pos()));
            };
            left = FromItem::Join {
                left: Box::new(left),
                right: Box::new(right),
                kind,
                on,
                using,
            };
        }
        Ok(left)
    }

    fn parse_from_item(&mut self) -> Result<FromItem> {
        let lateral = self.eat_word("lateral");
        if self.eat_symbol("(") {
            let query = self.parse_query()?;
            self.expect_symbol(")")?;
            let alias = self.parse_required_alias()?;
            let columns = self.parse_alias_columns()?;
            return Ok(FromItem::Derived {
                query: Box::new(query),
                alias,
                columns,
                lateral,
            });
        }
        let name = self.read_object_name()?;
        if self.eat_symbol("(") {
            let mut args = Vec::new();
            if !self.eat_symbol(")") {
                loop {
                    let arg = if self.eat_word("variadic") {
                        Expr::Variadic(Box::new(self.parse_expr()?))
                    } else {
                        self.parse_expr()?
                    };
                    args.push(arg);
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
                self.expect_symbol(")")?;
            }
            let alias = self.parse_optional_alias()?.unwrap_or_else(|| name.clone());
            let columns = self.parse_alias_columns()?;
            return Ok(FromItem::Function {
                name,
                args,
                alias,
                columns,
                lateral,
            });
        }
        if lateral {
            return Err(Error::at(
                "42601",
                "LATERAL must be followed by a subquery or function call",
                self.pos(),
            ));
        }
        let alias = self.parse_optional_alias()?;
        let columns = self.parse_alias_columns()?;
        Ok(FromItem::Table {
            name,
            alias,
            columns,
        })
    }

    fn parse_alias_columns(&mut self) -> Result<Option<Vec<String>>> {
        if matches!(self.peek(), TokenKind::Symbol("(")) {
            Ok(Some(self.parse_column_list()?))
        } else {
            Ok(None)
        }
    }

    fn parse_required_alias(&mut self) -> Result<String> {
        self.eat_word("as");
        self.ident()
    }

    fn parse_optional_alias(&mut self) -> Result<Option<String>> {
        if self.eat_word("as") {
            return Ok(Some(self.ident()?));
        }
        let reserved = [
            "where",
            "group",
            "having",
            "order",
            "limit",
            "offset",
            "for",
            "join",
            "inner",
            "left",
            "right",
            "full",
            "cross",
            "on",
            "using",
            "union",
            "intersect",
            "except",
            "from",
            "when",
            "then",
            "set",
            "values",
            "returning",
            "to",
        ];
        match self.peek() {
            TokenKind::Word(word) if !reserved.iter().any(|kw| word.eq_ignore_ascii_case(kw)) => {
                Ok(Some(self.ident()?))
            }
            TokenKind::QuotedIdent(_) => Ok(Some(self.ident()?)),
            _ => Ok(None),
        }
    }

    fn parse_update(&mut self) -> Result<Statement> {
        let table = self.object_name()?;
        self.expect_word("set")?;
        let mut assignments = Vec::new();
        loop {
            let column = self.ident()?;
            self.expect_symbol("=")?;
            assignments.push((column, self.parse_expr()?));
            if !self.eat_symbol(",") {
                break;
            }
        }
        let filter = if self.eat_word("where") {
            Some(self.parse_expr()?)
        } else {
            None
        };
        let returning = self.parse_returning()?;
        Ok(Statement::Update {
            table,
            assignments,
            filter,
            returning,
        })
    }

    fn parse_delete(&mut self) -> Result<Statement> {
        self.expect_word("from")?;
        let table = self.object_name()?;
        let alias = self.parse_optional_alias()?;
        let filter = if self.eat_word("where") {
            Some(self.parse_expr()?)
        } else {
            None
        };
        let returning = self.parse_returning()?;
        Ok(Statement::Delete {
            table,
            alias,
            filter,
            returning,
        })
    }

    fn parse_merge(&mut self) -> Result<Statement> {
        self.expect_word("into")?;
        let target = self.object_name()?;
        let target_alias = self.parse_optional_alias()?;
        self.expect_word("using")?;
        let source = if self.eat_symbol("(") {
            let query = self.parse_query()?;
            self.expect_symbol(")")?;
            let alias = self
                .parse_optional_alias()?
                .unwrap_or_else(|| "source".into());
            let columns = self.parse_alias_columns()?;
            FromItem::Derived {
                query: Box::new(query),
                alias,
                columns,
                lateral: false,
            }
        } else {
            let name = self.read_object_name()?;
            let alias = self.parse_optional_alias()?;
            let columns = self.parse_alias_columns()?;
            FromItem::Table {
                name,
                alias,
                columns,
            }
        };
        self.expect_word("on")?;
        let on = self.parse_expr()?;
        let mut whens = Vec::new();
        while self.eat_word("when") {
            if self.eat_word("matched") {
                self.expect_word("then")?;
                self.expect_word("update")?;
                self.expect_word("set")?;
                let mut assignments = Vec::new();
                loop {
                    let column = self.ident()?;
                    self.expect_symbol("=")?;
                    assignments.push((column, self.parse_expr()?));
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
                whens.push(MergeWhen::MatchedUpdate { assignments });
                continue;
            }
            self.expect_word("not")?;
            self.expect_word("matched")?;
            self.expect_word("then")?;
            self.expect_word("insert")?;
            let columns = if matches!(self.peek(), TokenKind::Symbol("(")) {
                self.parse_column_list()?
            } else {
                Vec::new()
            };
            self.expect_word("values")?;
            self.expect_symbol("(")?;
            let mut values = Vec::new();
            if !self.eat_symbol(")") {
                loop {
                    values.push(self.parse_expr()?);
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
                self.expect_symbol(")")?;
            }
            whens.push(MergeWhen::NotMatchedInsert { columns, values });
        }
        if whens.is_empty() {
            return Err(Error::at(
                "42601",
                "MERGE requires at least one WHEN clause",
                self.pos(),
            ));
        }
        Ok(Statement::Merge {
            target,
            target_alias,
            source,
            on,
            whens,
        })
    }

    fn parse_returning(&mut self) -> Result<Vec<SelectItem>> {
        if !self.eat_word("returning") {
            return Ok(Vec::new());
        }
        let mut items = Vec::new();
        loop {
            if self.eat_symbol("*") {
                items.push(SelectItem::Star);
            } else if matches!(self.peek(), TokenKind::Word(_) | TokenKind::QuotedIdent(_))
                && self.peek_at(1).is_symbol(".")
                && self.peek_at(2).is_symbol("*")
            {
                let qualifier = self.ident()?;
                self.expect_symbol(".")?;
                self.expect_symbol("*")?;
                items.push(SelectItem::QualifiedStar(qualifier));
            } else {
                let expression = self.parse_expr()?;
                let alias = if self.eat_word("as") {
                    Some(self.ident()?)
                } else {
                    None
                };
                items.push(SelectItem::Expr(expression, alias));
            }
            if !self.eat_symbol(",") {
                break;
            }
        }
        Ok(items)
    }

    fn parse_on_conflict(&mut self) -> Result<Option<OnConflict>> {
        if !self.eat_word("on") {
            return Ok(None);
        }
        self.expect_word("conflict")?;
        let columns = if matches!(self.peek(), TokenKind::Symbol("(")) {
            self.parse_column_list()?
        } else {
            Vec::new()
        };
        self.expect_word("do")?;
        if self.eat_word("nothing") {
            return Ok(Some(OnConflict::Nothing { columns }));
        }
        self.expect_word("update")?;
        self.expect_word("set")?;
        let mut assignments = Vec::new();
        loop {
            let column = self.ident()?;
            self.expect_symbol("=")?;
            assignments.push((column, self.parse_expr()?));
            if !self.eat_symbol(",") {
                break;
            }
        }
        let filter = if self.eat_word("where") {
            Some(self.parse_expr()?)
        } else {
            None
        };
        Ok(Some(OnConflict::Update {
            columns,
            assignments,
            filter,
        }))
    }

    fn parse_integer_literal(&mut self) -> Result<u64> {
        let pos = self.pos();
        match self.next() {
            TokenKind::Number(text) => text
                .parse()
                .map_err(|_| Error::at("42601", "expected a non-negative integer", pos)),
            _ => Err(Error::at("42601", "expected a non-negative integer", pos)),
        }
    }

    #[inline(never)]
    fn parse_expr(&mut self) -> Result<Expr> {
        self.depth += 1;
        if self.depth > 32 {
            self.depth -= 1;
            return Err(Error::at("54001", "stack depth limit exceeded", self.pos()));
        }
        let result = self.parse_expr_inner();
        self.depth -= 1;
        result
    }

    #[inline(never)]
    fn parse_expr_inner(&mut self) -> Result<Expr> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<Expr> {
        let mut left = self.parse_and()?;
        while self.eat_word("or") {
            let right = self.parse_and()?;
            left = Expr::Binary(BinOp::Or, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr> {
        let mut left = self.parse_not()?;
        while self.eat_word("and") {
            let right = self.parse_not()?;
            left = Expr::Binary(BinOp::And, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_not(&mut self) -> Result<Expr> {
        if self.eat_word("not") {
            return Ok(Expr::Unary(UnOp::Not, Box::new(self.parse_not()?)));
        }
        self.parse_comparison()
    }

    fn parse_comparison(&mut self) -> Result<Expr> {
        let left = self.parse_concat()?;
        let left = self.parse_collate(left)?;
        let op = if self.eat_word("operator") {
            Some(self.parse_operator_name()?)
        } else if self.eat_symbol("@>") {
            Some(BinOp::Contains)
        } else if self.eat_symbol("?") {
            Some(BinOp::Exists)
        } else if self.eat_symbol("=") {
            Some(BinOp::Eq)
        } else if self.eat_symbol("<>") || self.eat_symbol("!=") {
            Some(BinOp::Ne)
        } else if self.eat_symbol("<=") {
            Some(BinOp::Le)
        } else if self.eat_symbol(">=") {
            Some(BinOp::Ge)
        } else if self.eat_symbol("<") {
            Some(BinOp::Lt)
        } else if self.eat_symbol(">") {
            Some(BinOp::Gt)
        } else if self.eat_symbol("~") || self.eat_symbol("~*") {
            Some(BinOp::Match)
        } else if self.eat_symbol("!~") {
            Some(BinOp::NotMatch)
        } else {
            None
        };
        if op == Some(BinOp::Eq) && self.eat_word("any") {
            self.expect_symbol("(")?;
            if self.eat_word("array") && self.eat_symbol("[") {
                let mut list = Vec::new();
                if !self.eat_symbol("]") {
                    loop {
                        list.push(self.parse_expr()?);
                        if !self.eat_symbol(",") {
                            break;
                        }
                    }
                    self.expect_symbol("]")?;
                }
                self.expect_symbol(")")?;
                return Ok(Expr::InList {
                    expr: Box::new(left),
                    list,
                    negated: false,
                });
            }
            if self.tokens[self.pos].is_word("select") {
                let query = self.parse_query()?;
                self.expect_symbol(")")?;
                return Ok(Expr::InSubquery {
                    expr: Box::new(left),
                    query: Box::new(query),
                    negated: false,
                });
            }
            // 非 ARRAY[...] / 子查询形式：`x = ANY(<数组表达式>)`，保留量化语义，
            // 不能降级成只有一项的 IN 列表（否则数组列会被当成字符串比较）。
            let expr = self.parse_expr()?;
            self.expect_symbol(")")?;
            return Ok(Expr::Binary(
                op.expect("comparison operator"),
                Box::new(left),
                Box::new(Expr::At(
                    Box::new(Expr::Func {
                        name: "any".into(),
                        args: vec![expr],
                        star: false,
                        order_by: Vec::new(),
                    }),
                    0,
                )),
            ));
        }
        if let Some(op) = op {
            let right = self.parse_concat()?;
            let right = self.parse_collate(right)?;
            return Ok(Expr::Binary(op, Box::new(left), Box::new(right)));
        }
        if self.eat_word("is") {
            let negated = self.eat_word("not");
            if self.eat_word("null") || self.eat_word("unknown") {
                return Ok(Expr::IsNull(Box::new(left), negated));
            }
            if self.eat_word("true") {
                return Ok(Expr::IsTruth(Box::new(left), Some(true), negated));
            }
            if self.eat_word("false") {
                return Ok(Expr::IsTruth(Box::new(left), Some(false), negated));
            }
            if self.eat_word("distinct") {
                return Err(Error::at(
                    "0A000",
                    "IS [NOT] DISTINCT FROM is not supported",
                    self.pos(),
                ));
            }
            return Err(Error::at(
                "42601",
                "expected NULL, TRUE, FALSE or UNKNOWN after IS",
                self.pos(),
            ));
        }
        if self.eat_word("between") {
            return self.parse_between(left, false);
        }
        if self.eat_word("not") {
            if self.eat_word("between") {
                return self.parse_between(left, true);
            }
            if self.eat_word("like") {
                let right = self.parse_like_pattern()?;
                return Ok(Expr::Binary(
                    BinOp::NotLike,
                    Box::new(left),
                    Box::new(right),
                ));
            }
            if self.eat_word("ilike") {
                let right = self.parse_like_pattern()?;
                return Ok(Expr::Binary(
                    BinOp::NotILike,
                    Box::new(left),
                    Box::new(right),
                ));
            }
            self.expect_word("in")?;
            self.expect_symbol("(")?;
            if self.tokens[self.pos].is_word("select") {
                let query = self.parse_query()?;
                self.expect_symbol(")")?;
                return Ok(Expr::InSubquery {
                    expr: Box::new(left),
                    query: Box::new(query),
                    negated: true,
                });
            }
            let mut list = Vec::new();
            loop {
                list.push(self.parse_expr()?);
                if !self.eat_symbol(",") {
                    break;
                }
            }
            self.expect_symbol(")")?;
            return Ok(Expr::InList {
                expr: Box::new(left),
                list,
                negated: true,
            });
        }
        if self.eat_word("like") {
            let right = self.parse_like_pattern()?;
            return Ok(Expr::Binary(BinOp::Like, Box::new(left), Box::new(right)));
        }
        if self.eat_word("ilike") {
            let right = self.parse_like_pattern()?;
            return Ok(Expr::Binary(BinOp::ILike, Box::new(left), Box::new(right)));
        }
        let negated = if self.eat_word("in") {
            false
        } else {
            return Ok(left);
        };
        self.expect_symbol("(")?;
        if self.tokens[self.pos].is_word("select") {
            let query = self.parse_query()?;
            self.expect_symbol(")")?;
            return Ok(Expr::InSubquery {
                expr: Box::new(left),
                query: Box::new(query),
                negated,
            });
        }
        let mut list = Vec::new();
        loop {
            list.push(self.parse_expr()?);
            if !self.eat_symbol(",") {
                break;
            }
        }
        self.expect_symbol(")")?;
        Ok(Expr::InList {
            expr: Box::new(left),
            list,
            negated,
        })
    }

    fn parse_like_pattern(&mut self) -> Result<Expr> {
        let pattern = self.parse_concat()?;
        if self.eat_word("escape") {
            return Err(Error::at(
                "0A000",
                "LIKE ... ESCAPE is not supported",
                self.pos(),
            ));
        }
        Ok(pattern)
    }

    fn parse_between(&mut self, left: Expr, negated: bool) -> Result<Expr> {
        let symmetric = self.eat_word("symmetric");
        let low = self.parse_concat()?;
        self.expect_word("and")?;
        let high = self.parse_concat()?;
        let (low, high) = if symmetric {
            let least = Expr::Func {
                name: "least".into(),
                args: vec![low.clone(), high.clone()],
                star: false,
                order_by: Vec::new(),
            };
            let greatest = Expr::Func {
                name: "greatest".into(),
                args: vec![low, high],
                star: false,
                order_by: Vec::new(),
            };
            (least, greatest)
        } else {
            (low, high)
        };
        Ok(if negated {
            Expr::Binary(
                BinOp::Or,
                Box::new(Expr::Binary(
                    BinOp::Lt,
                    Box::new(left.clone()),
                    Box::new(low),
                )),
                Box::new(Expr::Binary(BinOp::Gt, Box::new(left), Box::new(high))),
            )
        } else {
            Expr::Binary(
                BinOp::And,
                Box::new(Expr::Binary(
                    BinOp::Ge,
                    Box::new(left.clone()),
                    Box::new(low),
                )),
                Box::new(Expr::Binary(BinOp::Le, Box::new(left), Box::new(high))),
            )
        })
    }

    fn parse_collate(&mut self, expr: Expr) -> Result<Expr> {
        if self.eat_word("collate") {
            self.parse_collation_name()?;
        }
        Ok(expr)
    }

    /// 只接受与 dayudb 行为一致的排序规则（字节序）：`default`、`C`、`POSIX`。
    fn parse_collation_name(&mut self) -> Result<()> {
        let pos = self.pos();
        let mut parts = vec![self.ident()?];
        while self.eat_symbol(".") {
            parts.push(self.ident()?);
        }
        let name = parts.join(".").to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "default" | "c" | "posix" | "pg_catalog.default"
        ) {
            return Ok(());
        }
        Err(Error::at(
            "0A000",
            format!("collation \"{name}\" is not supported"),
            pos,
        ))
    }

    fn parse_operator_name(&mut self) -> Result<BinOp> {
        self.expect_symbol("(")?;
        let mut name = String::new();
        while !self.eat_symbol(")") {
            match self.next() {
                TokenKind::Word(word) => name.push_str(&word),
                TokenKind::QuotedIdent(word) => name.push_str(&word),
                TokenKind::Symbol(symbol) => name.push_str(symbol),
                _ => return Err(Error::at("42601", "invalid OPERATOR() name", self.pos())),
            }
        }
        let symbol = name.rsplit('.').next().unwrap_or(&name);
        match symbol {
            "=" => Ok(BinOp::Eq),
            "<>" | "!=" => Ok(BinOp::Ne),
            "<" => Ok(BinOp::Lt),
            "<=" => Ok(BinOp::Le),
            ">" => Ok(BinOp::Gt),
            ">=" => Ok(BinOp::Ge),
            "~" | "~*" => Ok(BinOp::Match),
            "!~" | "!~*" => Ok(BinOp::NotMatch),
            other => Err(Error::at(
                "0A000",
                format!("operator `{other}` is not supported"),
                self.pos(),
            )),
        }
    }

    fn parse_concat(&mut self) -> Result<Expr> {
        let mut left = self.parse_additive()?;
        loop {
            let op_pos = self.pos();
            if !self.eat_symbol("||") {
                break;
            }
            let right = self.parse_additive()?;
            left = Expr::At(
                Box::new(Expr::Binary(BinOp::Concat, Box::new(left), Box::new(right))),
                op_pos,
            );
        }
        Ok(left)
    }

    fn parse_additive(&mut self) -> Result<Expr> {
        let mut left = self.parse_multiplicative()?;
        loop {
            let json_op = if self.eat_symbol("->>") {
                Some(BinOp::DoubleArrow)
            } else if self.eat_symbol("->") {
                Some(BinOp::Arrow)
            } else {
                None
            };
            if let Some(op) = json_op {
                let right = self.parse_multiplicative()?;
                left = Expr::Binary(op, Box::new(left), Box::new(right));
                continue;
            }
            let op = if self.eat_symbol("+") {
                Some(BinOp::Add)
            } else if self.eat_symbol("-") {
                Some(BinOp::Sub)
            } else {
                None
            };
            let Some(op) = op else { break };
            let right = self.parse_multiplicative()?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr> {
        let mut left = self.parse_unary()?;
        loop {
            let op = if self.eat_symbol("*") {
                Some(BinOp::Mul)
            } else if self.eat_symbol("/") {
                Some(BinOp::Div)
            } else if self.eat_symbol("%") {
                Some(BinOp::Mod)
            } else {
                None
            };
            let Some(op) = op else { break };
            let right = self.parse_unary()?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr> {
        if self.eat_symbol("-") {
            return Ok(Expr::Unary(UnOp::Neg, Box::new(self.parse_unary()?)));
        }
        if self.eat_symbol("+") {
            return self.parse_unary();
        }
        let mut expr = self.parse_primary()?;
        while self.eat_symbol("::") {
            let target = self.cast_type()?;
            expr = Expr::Cast(Box::new(expr), target);
        }
        // 下标：数组列按 `arr[i]` 取值；非数组基值的下标在求值期保持宽松
        // （客户端 introspection 的 `int2vector` 查询依赖这些语法能被接受）。
        while self.eat_symbol("[") {
            let index = self.parse_expr()?;
            self.expect_symbol("]")?;
            expr = Expr::Index(Box::new(expr), Box::new(index));
        }
        while self.eat_symbol(".") {
            let _ = self.ident()?;
        }
        Ok(expr)
    }

    #[inline(never)]
    fn parse_word_primary(&mut self, word: String, pos: usize) -> Result<Expr> {
        let lower = word.to_ascii_lowercase();
        if lower == "e" {
            if let TokenKind::String(text) = self.peek().clone() {
                self.next();
                return Ok(Expr::Literal(Value::Text(unescape_string(&text))));
            }
        }
        if matches!(
            lower.as_str(),
            "current_timestamp"
                | "current_date"
                | "current_time"
                | "localtimestamp"
                | "current_user"
                | "session_user"
                | "current_role"
                | "current_schema"
                | "current_database"
                | "current_catalog"
                | "user"
        ) && !matches!(self.peek(), TokenKind::Symbol("("))
        {
            return Ok(Expr::Func {
                name: lower,
                args: Vec::new(),
                star: false,
                order_by: Vec::new(),
            });
        }
        if lower == "extract" && self.eat_symbol("(") {
            let field = match self.next() {
                TokenKind::Word(word) => word.to_ascii_lowercase(),
                TokenKind::QuotedIdent(word) => word,
                _ => {
                    return Err(Error::at("42601", "expected a field name", self.pos()));
                }
            };
            self.expect_word("from")?;
            let value = self.parse_expr()?;
            self.expect_symbol(")")?;
            return Ok(Expr::Func {
                name: "extract".into(),
                args: vec![Expr::Literal(Value::Text(field)), value],
                star: false,
                order_by: Vec::new(),
            });
        }
        if lower == "position" && self.eat_symbol("(") {
            // SQL 标准 `POSITION(needle IN haystack)`；内部统一成
            // `position(haystack, needle)`。
            let needle = self.parse_additive()?;
            self.expect_word("in")?;
            let haystack = self.parse_expr()?;
            self.expect_symbol(")")?;
            return Ok(Expr::Func {
                name: "position".into(),
                args: vec![haystack, needle],
                star: false,
                order_by: Vec::new(),
            });
        }
        let literal_pos = self.pos();
        if let Some(expr) = self.try_typed_literal(&lower)? {
            return Ok(Expr::At(Box::new(expr), literal_pos));
        }
        if lower == "cast" && self.eat_symbol("(") {
            let inner = self.parse_expr()?;
            self.expect_word("as")?;
            let target = self.cast_type()?;
            self.expect_symbol(")")?;
            return Ok(Expr::Cast(Box::new(inner), target));
        }
        if lower == "exists" {
            self.expect_symbol("(")?;
            let query = self.parse_query()?;
            self.expect_symbol(")")?;
            return Ok(Expr::Exists(Box::new(query)));
        }
        if lower == "case" {
            let operand = if self.tokens[self.pos].is_word("when") {
                None
            } else {
                Some(Box::new(self.parse_expr()?))
            };
            let mut branches = Vec::new();
            while self.eat_word("when") {
                let condition = self.parse_expr()?;
                self.expect_word("then")?;
                let value = self.parse_expr()?;
                branches.push((condition, value));
            }
            let else_expr = if self.eat_word("else") {
                Some(Box::new(self.parse_expr()?))
            } else {
                None
            };
            self.expect_word("end")?;
            return Ok(Expr::Case {
                operand,
                branches,
                else_expr,
            });
        }
        if lower == "default" {
            return Ok(Expr::Default);
        }
        if lower == "array" && self.eat_symbol("[") {
            let mut list = Vec::new();
            if !self.eat_symbol("]") {
                loop {
                    list.push(self.parse_expr()?);
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
                self.expect_symbol("]")?;
            }
            return Ok(Expr::Func {
                name: "array".into(),
                args: list,
                star: false,
                order_by: Vec::new(),
            });
        }
        if self.eat_symbol(".") {
            let mut parts = vec![self.ident()?];
            while self.eat_symbol(".") {
                parts.push(self.ident()?);
            }
            if parts.len() == 1 && self.eat_symbol("(") {
                let arg_pos = self.pos();
                let mut args = Vec::new();
                let mut star = false;
                let mut order_by = Vec::new();
                if self.eat_symbol("*") {
                    star = true;
                    self.expect_symbol(")")?;
                } else if self.eat_symbol(")") {
                    // 无参数函数
                } else {
                    loop {
                        let arg = if self.eat_word("variadic") {
                            Expr::Variadic(Box::new(self.parse_expr()?))
                        } else {
                            self.parse_expr()?
                        };
                        args.push(arg);
                        if !self.eat_symbol(",") {
                            break;
                        }
                    }
                    order_by = self.parse_in_function_order_by()?;
                    self.expect_symbol(")")?;
                }
                let call = self.parse_window_clause(parts[0].clone(), args, star, order_by)?;
                return Ok(Expr::At(Box::new(call), arg_pos));
            }
            let column = if parts.len() >= 2 {
                format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1])
            } else {
                format!("{lower}.{}", parts[0])
            };
            return Ok(Expr::Column(column));
        }
        if self.eat_symbol("(") {
            let name = lower;
            let arg_pos = pos;
            if name == "array" && self.tokens[self.pos].is_word("select") {
                let query = self.parse_query()?;
                self.expect_symbol(")")?;
                return Ok(Expr::Subquery(Box::new(query)));
            }
            let mut args = Vec::new();
            let mut star = false;
            let mut order_by = Vec::new();
            if self.eat_symbol("*") {
                star = true;
                self.expect_symbol(")")?;
            } else if self.eat_symbol(")") {
                // 无参数函数
            } else {
                loop {
                    let arg = if self.eat_word("variadic") {
                        Expr::Variadic(Box::new(self.parse_expr()?))
                    } else {
                        self.parse_expr()?
                    };
                    args.push(arg);
                    if !self.eat_symbol(",") {
                        break;
                    }
                }
                order_by = self.parse_in_function_order_by()?;
                self.expect_symbol(")")?;
            }
            let call = self.parse_window_clause(name, args, star, order_by)?;
            return Ok(Expr::At(Box::new(call), arg_pos));
        }
        const RESERVED: &[&str] = &[
            "from",
            "where",
            "group",
            "order",
            "having",
            "limit",
            "offset",
            "join",
            "on",
            "union",
            "intersect",
            "except",
            "values",
            "set",
            "into",
            "as",
            "then",
            "else",
            "end",
            "when",
            "collate",
        ];
        if RESERVED.iter().any(|kw| lower == *kw) {
            return Err(Error::at(
                "42601",
                format!("expected an expression, found `{word}`"),
                pos,
            ));
        }
        if lower == "select" {
            return Err(Error::at("0A000", "subqueries are not supported here", pos));
        }
        if lower == "null" {
            Ok(Expr::Literal(Value::Null))
        } else if lower == "true" {
            Ok(Expr::Literal(Value::Boolean(true)))
        } else if lower == "false" {
            Ok(Expr::Literal(Value::Boolean(false)))
        } else {
            Ok(Expr::Column(lower))
        }
    }

    #[inline(never)]
    fn parse_primary(&mut self) -> Result<Expr> {
        let pos = self.pos();
        match self.next() {
            TokenKind::Number(text) => {
                let radix = if text.starts_with("0b") || text.starts_with("0B") {
                    Some((2, &text[2..]))
                } else if text.starts_with("0o") || text.starts_with("0O") {
                    Some((8, &text[2..]))
                } else if text.starts_with("0x") || text.starts_with("0X") {
                    Some((16, &text[2..]))
                } else {
                    None
                };
                let value = if let Some((radix, digits)) = radix {
                    i64::from_str_radix(digits, radix)
                        .map(Value::BigInt)
                        .map_err(|_| Error::at("22003", "integer literal out of range", pos))?
                } else if text.contains('.') || text.contains('e') || text.contains('E') {
                    text.parse::<f64>()
                        .map(Value::Double)
                        .map_err(|_| Error::at("22P02", "invalid numeric literal", pos))?
                } else {
                    match text.parse::<i64>() {
                        Ok(value) => Value::BigInt(value),
                        Err(_) => Value::Numeric(crate::value::parse_numeric(&text)?),
                    }
                };
                Ok(Expr::Literal(value))
            }
            TokenKind::String(value) => Ok(Expr::Literal(Value::Text(value))),
            TokenKind::Param(index) => Ok(Expr::Param(index)),
            TokenKind::QuotedIdent(name) => {
                if self.eat_symbol(".") {
                    let mut parts = vec![self.ident()?];
                    while self.eat_symbol(".") {
                        parts.push(self.ident()?);
                    }
                    let column = if parts.len() >= 2 {
                        format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1])
                    } else {
                        format!("{name}.{}", parts[0])
                    };
                    Ok(Expr::Column(column))
                } else {
                    Ok(Expr::Column(name))
                }
            }
            TokenKind::Word(word) => self.parse_word_primary(word, pos),
            TokenKind::Symbol("(") => {
                // 括号子查询：`(SELECT ...)`、`(VALUES ...)`、`(WITH ... SELECT ...)`。
                if self.tokens[self.pos].is_word("select")
                    || self.tokens[self.pos].is_word("values")
                    || self.tokens[self.pos].is_word("with")
                {
                    let query = self.parse_query()?;
                    self.expect_symbol(")")?;
                    return Ok(Expr::Subquery(Box::new(query)));
                }
                let expr = self.parse_expr()?;
                self.expect_symbol(")")?;
                Ok(expr)
            }
            _ => Err(Error::at("42601", "expected an expression", pos)),
        }
    }

    fn try_typed_literal(&mut self, word: &str) -> Result<Option<Expr>> {
        // `type 'literal'` / `type(n) 'literal'`：先按类型名解析，再走显式 CAST。
        let word = if word == "double" {
            self.eat_word("precision");
            "float8"
        } else if word == "character" {
            if self.eat_word("varying") {
                "varchar"
            } else {
                "bpchar"
            }
        } else {
            word
        };
        let simple = match word {
            "bool" | "boolean" => Some(("bool", ColumnType::Boolean, -1)),
            "int2" | "smallint" => Some(("int2", ColumnType::BigInt, -1)),
            "int4" | "int" | "integer" => Some(("int4", ColumnType::BigInt, -1)),
            "int8" | "bigint" => Some(("int8", ColumnType::BigInt, -1)),
            "float4" | "real" => Some(("float4", ColumnType::Double, -1)),
            "float8" => Some(("float8", ColumnType::Double, -1)),
            "numeric" | "decimal" => Some((
                "numeric",
                ColumnType::Numeric {
                    precision: 38,
                    scale: 9,
                },
                -1,
            )),
            "text" | "name" => Some(("text", ColumnType::Text, -1)),
            "varchar" => Some(("varchar", ColumnType::Text, -1)),
            "char" | "bpchar" => Some(("bpchar", ColumnType::Text, 5)),
            "uuid" => Some(("uuid", ColumnType::Uuid, -1)),
            "json" | "jsonb" => Some(("jsonb", ColumnType::Jsonb, -1)),
            "date" | "time" | "timestamp" | "timestamptz" | "interval" | "bytea" => {
                // 这些类型保留直接解析，错误信息更贴近 PG。
                let TokenKind::String(text) = self.peek() else {
                    return Ok(None);
                };
                let text = text.clone();
                self.next();
                let value = match word {
                    "date" => Value::Date(parse_date(&text)?),
                    "time" => Value::Time(parse_time(&text)?),
                    "timestamp" => Value::Timestamp(parse_timestamp(&text)?),
                    "timestamptz" => Value::TimestampTz(parse_timestamp(&text)?),
                    "interval" => parse_interval(&text)?,
                    "bytea" => Value::Bytea(parse_bytea(&text)?),
                    _ => unreachable!(),
                };
                return Ok(Some(Expr::Literal(value)));
            }
            _ => None,
        };
        let Some((declared, ty, modifier)) = simple else {
            return Ok(None);
        };
        // 无修饰符的 numeric 保留字面量 scale（PG 行为：numeric '1.50' → 1.50）。
        if word == "numeric" {
            let TokenKind::String(text) = self.peek() else {
                return Ok(None);
            };
            let text = text.clone();
            self.next();
            return Ok(Some(Expr::Literal(Value::Numeric(
                crate::value::parse_numeric(&text)?,
            ))));
        }
        // 带修饰符：回退一个 token，交给 cast_type 解析。
        if matches!(self.peek(), TokenKind::Symbol("(")) {
            self.pos -= 1;
            let target = self.cast_type()?;
            let TokenKind::String(text) = self.next() else {
                return Err(Error::at("42601", "expected a string literal", self.pos()));
            };
            return Ok(Some(Expr::Cast(
                Box::new(Expr::Literal(Value::Text(text))),
                target,
            )));
        }
        let TokenKind::String(text) = self.peek() else {
            return Ok(None);
        };
        let text = text.clone();
        self.next();
        Ok(Some(Expr::Cast(
            Box::new(Expr::Literal(Value::Text(text))),
            crate::ast::CastType {
                ty,
                declared: declared.to_string(),
                modifier,
                array: false,
            },
        )))
    }
}

fn unescape_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some('\\') => out.push('\\'),
            Some('\'') => out.push('\''),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// 列定义里的元素声明类型 → [`ArrayKind`]；不支持的元素类型返回 `None`。
fn array_element_kind(ty: ColumnType, declared: &str) -> Option<ArrayKind> {
    match (ty, declared) {
        (ColumnType::Text, "text" | "varchar") => Some(ArrayKind::Text),
        (ColumnType::BigInt, "int4") => Some(ArrayKind::Int),
        (ColumnType::BigInt, "int8") => Some(ArrayKind::BigInt),
        (ColumnType::Boolean, "bool") => Some(ArrayKind::Boolean),
        (ColumnType::Double, "float8") => Some(ArrayKind::Double),
        _ => None,
    }
}

/// 数组列的声明类型名（与 `pg_attribute`/`format_type` 一致的 PG 内部名）。
fn array_declared_name(kind: ArrayKind) -> &'static str {
    match kind {
        ArrayKind::Text => "text[]",
        ArrayKind::BigInt => "int8[]",
        ArrayKind::Int => "int4[]",
        ArrayKind::Boolean => "bool[]",
        ArrayKind::Double => "float8[]",
    }
}

/// `parse_type` 认识的关键字集合：其余标识符按命名类型处理。
#[derive(Debug, Clone, Copy)]
struct TypeSpec {
    ty: ColumnType,
    declared: &'static str,
    modifier: i32,
}

impl TypeSpec {
    fn new(ty: ColumnType, declared: &'static str) -> Self {
        Self {
            ty,
            declared,
            modifier: -1,
        }
    }
}

struct DeclaredColumnType {
    canonical: ColumnType,
    named: Option<String>,
    declared: String,
    modifier: i32,
    serial: bool,
}

fn is_builtin_type(word: &str) -> bool {
    matches!(
        word,
        "bigint"
            | "int"
            | "integer"
            | "int2"
            | "int4"
            | "int8"
            | "smallint"
            | "double"
            | "float"
            | "float8"
            | "real"
            | "float4"
            | "numeric"
            | "decimal"
            | "text"
            | "varchar"
            | "char"
            | "character"
            | "bpchar"
            | "string"
            | "name"
            | "regclass"
            | "regtype"
            | "regproc"
            | "regnamespace"
            | "regrole"
            | "oid"
            | "xid"
            | "cid"
            | "boolean"
            | "bool"
            | "date"
            | "time"
            | "timestamp"
            | "datetime"
            | "timestamptz"
            | "interval"
            | "bytea"
            | "blob"
            | "json"
            | "jsonb"
            | "uuid"
    )
}

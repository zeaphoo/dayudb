//! 数字 `to_char` 子集。

use std::sync::Arc;

use dayudb::Session;
use dayudb_storage::{Engine, MemoryEngine};

fn session() -> Session {
    Session::new(Arc::new(MemoryEngine::new()) as Arc<dyn Engine>)
}

fn text(session: &mut Session, sql: &str) -> String {
    session.query(sql, &[]).unwrap().rows[0][0].format()
}

#[test]
fn numeric_to_char_common_patterns() {
    let mut session = session();
    assert_eq!(
        text(&mut session, "SELECT to_char(1234.5, '9999.99')"),
        " 1234.50"
    );
    assert_eq!(
        text(&mut session, "SELECT to_char(1234, '9,999')"),
        " 1,234"
    );
    assert_eq!(text(&mut session, "SELECT to_char(12, '000')"), " 012");
    assert_eq!(text(&mut session, "SELECT to_char(-123, '999')"), "-123");
    assert_eq!(
        text(&mut session, "SELECT to_char(1234.5, 'FM9999.99')"),
        "1234.50"
    );
    assert_eq!(text(&mut session, "SELECT to_char(0.5, '9.99')"), " 0.50");
    assert_eq!(text(&mut session, "SELECT to_char(123, '999')"), " 123");
}

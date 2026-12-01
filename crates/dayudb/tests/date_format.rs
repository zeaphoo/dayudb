//! `to_date` / `to_timestamp` 常用掩码。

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
fn to_date_common_masks() {
    let mut session = session();
    assert_eq!(
        text(&mut session, "SELECT to_date('09-Mar-2010', 'DD-Mon-YYYY')"),
        "2010-03-09"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT to_date('Mar 09, 2010', 'Mon DD, YYYY')"
        ),
        "2010-03-09"
    );
    assert_eq!(
        text(&mut session, "SELECT to_date('2010/03/09', 'YYYY/MM/DD')"),
        "2010-03-09"
    );
    assert_eq!(
        text(&mut session, "SELECT to_date('03/09/2010', 'MM/DD/YYYY')"),
        "2010-03-09"
    );
}

#[test]
fn to_timestamp_common_masks() {
    let mut session = session();
    assert_eq!(
        text(
            &mut session,
            "SELECT to_timestamp('2010-03-09 12:34:56', 'YYYY-MM-DD HH24:MI:SS')"
        ),
        "2010-03-09 12:34:56"
    );
    assert_eq!(
        text(
            &mut session,
            "SELECT to_timestamp('09-Mar-2010 05:06', 'DD-Mon-YYYY HH24:MI')"
        ),
        "2010-03-09 05:06:00"
    );
}

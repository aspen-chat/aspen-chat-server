//! A transaction a test holds open across its awaits, while another connection runs beside it.
//!
//! It is begun through diesel-async's transaction manager, never with a bare `BEGIN`: the
//! manager would not know of one, so a `conn.transaction(…)` inside the code under test would
//! begin and commit at the top level, committing the test's transaction halfway, and
//! `publish_event` would not see the transaction it publishes from.

use diesel_async::{AsyncConnection, AsyncPgConnection, TransactionManager};

type Manager = <AsyncPgConnection as AsyncConnection>::TransactionManager;

pub(crate) async fn begin(conn: &mut AsyncPgConnection) {
    Manager::begin_transaction(conn).await.unwrap();
}

pub(crate) async fn commit(conn: &mut AsyncPgConnection) {
    Manager::commit_transaction(conn).await.unwrap();
}

pub(crate) async fn rollback(conn: &mut AsyncPgConnection) {
    Manager::rollback_transaction(conn).await.unwrap();
}

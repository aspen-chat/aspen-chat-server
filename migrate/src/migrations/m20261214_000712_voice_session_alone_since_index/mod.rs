use crate::SqlMigration;

pub static M: SqlMigration = SqlMigration {
    id: "20261214_000712_voice_session_alone_since_index",
    up: include_str!("up.sql"),
    down: include_str!("down.sql"),
};

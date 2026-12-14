use crate::SqlMigration;

pub static M: SqlMigration = SqlMigration {
    id: "20261213_230109_voice_server_lost",
    up: include_str!("up.sql"),
    down: include_str!("down.sql"),
};

use crate::SqlMigration;

pub static M: SqlMigration = SqlMigration {
    id: "20261207_033233_bulk_bans",
    up: include_str!("up.sql"),
    down: include_str!("down.sql"),
};

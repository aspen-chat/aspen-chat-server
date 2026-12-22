use crate::SqlMigration;

pub static M: SqlMigration = SqlMigration {
    id: "20261222_025746_job_key_collation",
    up: include_str!("up.sql"),
    down: include_str!("down.sql"),
};

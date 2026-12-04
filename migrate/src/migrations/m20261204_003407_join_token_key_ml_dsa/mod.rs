use crate::SqlMigration;

pub static M: SqlMigration = SqlMigration {
    id: "20261204_003407_join_token_key_ml_dsa",
    up: include_str!("up.sql"),
    down: include_str!("down.sql"),
};

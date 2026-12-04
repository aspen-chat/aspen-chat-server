use crate::SqlMigration;

pub static M: SqlMigration = SqlMigration {
    id: "20261213_201125_composite_federation_keys",
    up: include_str!("up.sql"),
    down: include_str!("down.sql"),
};

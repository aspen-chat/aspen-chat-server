use crate::SqlMigration;

pub static M: SqlMigration = SqlMigration {
    id: "20261213_225522_user_foreign_deployment_refused",
    up: include_str!("up.sql"),
    down: include_str!("down.sql"),
};

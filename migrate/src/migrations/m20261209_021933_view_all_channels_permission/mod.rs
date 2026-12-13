use crate::SqlMigration;

pub static M: SqlMigration = SqlMigration {
    id: "20261209_021933_view_all_channels_permission",
    up: include_str!("up.sql"),
    down: include_str!("down.sql"),
};

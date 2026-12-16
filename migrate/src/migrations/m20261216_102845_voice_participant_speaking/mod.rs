use crate::SqlMigration;

pub static M: SqlMigration = SqlMigration {
    id: "20261216_102845_voice_participant_speaking",
    up: include_str!("up.sql"),
    down: include_str!("down.sql"),
};

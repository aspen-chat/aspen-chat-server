//! The parts of federation (`app::federation`) that need nothing of the server: a deployment's
//! signing key (`composite`), what one deployment signs for another with it (`jws`), and the gates
//! and shared list deciding who may come and go (`policy`).

pub mod composite;
pub mod jws;
pub mod policy;

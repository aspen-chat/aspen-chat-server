#[message_gen::sent]
#[derive(serde::Serialize)]
pub struct Answer {
    pub nothing_yet: Option<u32>,
}

fn main() {}

#[message_gen::sent(always)]
#[derive(serde::Serialize, utoipa::ToSchema)]
pub struct Answer {
    pub nothing_yet: Option<u32>,
}

fn main() {}

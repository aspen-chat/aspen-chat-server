#[message_gen::merge_patch(events)]
pub struct Knobs {
    pub on: bool,
}

fn main() {}

#[message_gen::merge_patch(own_clients)]
pub struct Knobs {
    pub on: bool,
}

fn main() {}

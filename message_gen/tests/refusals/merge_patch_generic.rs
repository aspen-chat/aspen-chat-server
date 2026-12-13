#[message_gen::merge_patch]
pub struct Knobs<T> {
    pub on: T,
}

fn main() {}

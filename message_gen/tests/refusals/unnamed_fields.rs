use message_gen::message_enum_source;

#[message_enum_source]
enum MessageEnumSource {
    Thing(u32),
}

fn main() {}

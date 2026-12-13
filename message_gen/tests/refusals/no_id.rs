use message_gen::message_enum_source;

#[message_enum_source]
enum MessageEnumSource {
    Thing {
        name: String,
    },
}

fn main() {}

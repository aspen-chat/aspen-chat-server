use message_gen::message_enum_source;

#[message_enum_source]
enum MessageEnumSource {
    Thing {
        #[message_gen(id = "server")]
        id: u32,
    },
}

fn main() {}

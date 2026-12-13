use message_gen::message_enum_source;

#[message_enum_source]
enum MessageEnumSource {
    Thing {
        #[message_gen(id)]
        id: u32,
        #[message_gen(server_authoritative, default = "create")]
        x: u32,
    },
}

fn main() {}

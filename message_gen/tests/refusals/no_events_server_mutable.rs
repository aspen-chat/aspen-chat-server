use message_gen::message_enum_source;

#[message_enum_source]
enum MessageEnumSource {
    #[message_gen(no_events)]
    Thing {
        #[message_gen(id)]
        id: u32,
        #[message_gen(server_authoritative = "mutable")]
        x: u32,
    },
}

fn main() {}

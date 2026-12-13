use message_gen::message_enum_source;

#[message_enum_source]
enum MessageEnumSource {
    #[message_gen(no::events)]
    Thing {
        #[message_gen(id)]
        id: u32,
    },
}

fn main() {}

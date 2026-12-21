use message_gen::message_enum_source;

#[message_enum_source]
enum MessageEnumSource {
    #[message_gen(create_included = "Not a type")]
    Thing {
        #[message_gen(id)]
        id: u32,
    },
}

fn main() {}

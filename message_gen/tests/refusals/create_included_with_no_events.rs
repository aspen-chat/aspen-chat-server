use message_gen::message_enum_source;

#[message_enum_source]
enum MessageEnumSource {
    #[message_gen(no_events, create_included = "Included")]
    Thing {
        #[message_gen(id)]
        id: u32,
    },
}

fn main() {}

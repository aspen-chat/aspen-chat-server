use message_gen::message_enum_source;

#[message_enum_source]
enum MessageEnumSource {
    #[message_gen(custom_event, no_events)]
    Thing {
        x: u32,
    },
}

fn main() {}

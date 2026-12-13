use message_gen::message_enum_source;

#[message_enum_source]
enum MessageEnumSource {
    #[message_gen(no_create)]
    Thing {
        #[message_gen(id)]
        id: u32,
        #[message_gen(permanent)]
        x: String,
    },
}

fn main() {}

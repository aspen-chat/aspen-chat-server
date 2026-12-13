//! Every annotation `message_gen` refuses, one case each in `refusals/`, with the error it
//! gives beside it. `TRYBUILD=overwrite cargo test -p message_gen --test refusals` writes the
//! errors afresh once a change to them is meant.

#[test]
fn refusals() {
    trybuild::TestCases::new().compile_fail("tests/refusals/*.rs");
}

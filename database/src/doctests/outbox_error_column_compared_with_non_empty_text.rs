use database::{prelude::*, schema::outbox, types::NonEmptyText};

let text = NonEmptyText::try_from("refused".to_owned()).unwrap();
let _ = outbox::last_error.eq(text);

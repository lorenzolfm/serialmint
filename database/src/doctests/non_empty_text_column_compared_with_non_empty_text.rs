use database::{prelude::*, schema::samples, types::NonEmptyText};

let text = NonEmptyText::try_from("typed".to_owned()).unwrap();
let _ = samples::non_empty_text.eq(text);

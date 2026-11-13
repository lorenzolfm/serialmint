use database::{prelude::*, schema::cron_runs, types::NonEmptyText};

let text = NonEmptyText::try_from("refused".to_owned()).unwrap();
let _ = cron_runs::error.eq(text);

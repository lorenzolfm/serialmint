use database::{Database, Error, prelude::*};

diesel::table! {
    notes (id) {
        id -> Int4,
        body -> Text,
    }
}

async fn rename(database: &Database, id: i32, body: &str) -> Result<(), Error> {
    let body = body.to_owned();
    database.write(async move |connection| {
        let rename = diesel::update(notes::table.find(id)).set(notes::body.eq(&body));
        rename.execute_one(connection).await
    })
    .await
}

fn serve(database: Database) {
    tokio::spawn(async move { rename(&database, 1, "renamed").await });
}

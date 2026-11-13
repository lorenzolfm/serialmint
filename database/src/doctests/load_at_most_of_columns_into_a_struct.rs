use database::prelude::*;

diesel::table! {
    notes (id) {
        id -> Int4,
        body -> Text,
    }
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = notes, check_for_backend(diesel::pg::Pg))]
pub struct Note {
    pub id: i32,
    pub body: String,
}

async fn notes(
    connection: &mut database::ReadConnection<'_>,
) -> Result<Vec<Note>, database::Error> {
    notes::table.select((notes::id, notes::body)).load_at_most(connection, 100).await
}

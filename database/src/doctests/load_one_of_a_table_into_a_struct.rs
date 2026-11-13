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

async fn note(
    connection: &mut database::ReadConnection<'_>,
    id: i32,
) -> Result<Note, database::Error> {
    notes::table.find(id).load_one(connection).await
}

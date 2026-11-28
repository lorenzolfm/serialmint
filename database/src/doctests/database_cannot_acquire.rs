async fn acquire(database: &database::Database) {
    let _ = database.acquire(database::lock::Lock::Leader).await;
}

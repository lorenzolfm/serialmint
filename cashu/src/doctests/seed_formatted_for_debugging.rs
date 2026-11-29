fn main() {
    let text = "l9BvuFecQ4IKFtWhl9vPXIGeL21mLNy31YzwxnbNQOInDDZCxeeH0avPXIVyfZXX\
                nmFlIq7So5h8i0Volfc3NQ==";
    let seed: cashu::Seed = text.parse().unwrap();
    let _ = format!("{seed:?}");
}

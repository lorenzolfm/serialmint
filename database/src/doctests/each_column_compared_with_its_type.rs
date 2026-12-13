use diesel::expression_methods::ExpressionMethods as _;

let v7 = uuid::Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000);
let sealed = |id: u8| [vec![0, id], vec![0; 29]].concat();
let _ =
    (
        database::schema::mint_quotes::description
            .eq(database::types::NonEmptyText::try_from("a".to_owned()).unwrap()),
        database::schema::key_checks::sensitive
            .eq(database::types::SealedBytea::<seal::Sensitive>::try_from(sealed(1)).unwrap()),
        database::schema::key_checks::regular
            .eq(database::types::SealedBytea::<seal::Regular>::try_from(sealed(2)).unwrap()),
        database::schema::key_checks::blind_index
            .eq(database::types::BlindIndex::try_from(vec![0; 32]).unwrap()),
        database::schema::outbox::tries_max
            .eq(database::types::PositiveSmallint::try_from(1).unwrap()),
        database::schema::outbox::pause_first_ms
            .eq(database::types::PositiveInteger::try_from(1).unwrap()),
        database::schema::mint_quotes::amount
            .eq(database::types::PositiveBigint::try_from(1).unwrap()),
        database::schema::outbox::attempts
            .eq(database::types::NonNegativeSmallint::try_from(0).unwrap()),
        database::schema::outbox::revivals
            .eq(database::types::NonNegativeInteger::try_from(0).unwrap()),
        database::schema::mint_quotes::amount_paid
            .eq(database::types::NonNegativeBigint::try_from(0).unwrap()),
        database::schema::key_checks::id.eq(database::types::Tautology),
        database::schema::admin_users::public_id.eq(database::types::Uuidv7::try_from(v7).unwrap()),
    );

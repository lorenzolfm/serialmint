use database::{prelude::*, schema::samples, types::*};

let v7 = uuid::Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000);
let sealed = |id: u8| [vec![0, id], vec![0; 29]].concat();
let _ = (
    samples::non_empty_text.eq(NonEmptyText::try_from("a".to_owned()).unwrap()),
    samples::non_empty_bytea.eq(NonEmptyBytea::try_from(vec![0]).unwrap()),
    samples::secret.eq(SealedBytea::<seal::Sensitive>::try_from(sealed(1)).unwrap()),
    samples::note.eq(SealedBytea::<seal::Regular>::try_from(sealed(2)).unwrap()),
    samples::secret_blind_index.eq(BlindIndex::try_from(vec![0; 32]).unwrap()),
    samples::positive_smallint.eq(PositiveSmallint::try_from(1).unwrap()),
    samples::positive_integer.eq(PositiveInteger::try_from(1).unwrap()),
    samples::positive_bigint.eq(PositiveBigint::try_from(1).unwrap()),
    samples::non_negative_smallint.eq(NonNegativeSmallint::try_from(0).unwrap()),
    samples::non_negative_integer.eq(NonNegativeInteger::try_from(0).unwrap()),
    samples::non_negative_bigint.eq(NonNegativeBigint::try_from(0).unwrap()),
    samples::tautology.eq(Tautology),
    samples::uuidv7.eq(Uuidv7::try_from(v7).unwrap()),
);

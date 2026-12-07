let seed: cashu::Seed =
    "EBESExQVFhcYGRobHB0eHyAhIiMkJSYnKCkqKywtLi8wMTIzNDU2Nzg5Ojs8PT4/QEFCQ0RFRkdISUpLTE1OTw=="
        .parse()
        .unwrap();
let keys = features::keysets::MintKeys::new(seed).unwrap();
let unit = database::queries::keysets::MintUnit::Sat;
let index = database::queries::keysets::DerivationIndex::INITIAL;
let fee = database::queries::keysets::InputFeePartsPerThousand::ZERO;
let (_, derived) = keys.derive_keyset(unit, index, fee).unwrap();
drop(format!("{derived:?}"));

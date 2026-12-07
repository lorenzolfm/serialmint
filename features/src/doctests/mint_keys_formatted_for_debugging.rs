let seed: cashu::Seed =
    "EBESExQVFhcYGRobHB0eHyAhIiMkJSYnKCkqKywtLi8wMTIzNDU2Nzg5Ojs8PT4/QEFCQ0RFRkdISUpLTE1OTw=="
        .parse()
        .unwrap();
let keys = features::keysets::MintKeys::new(seed).unwrap();
drop(format!("{keys:?}"));

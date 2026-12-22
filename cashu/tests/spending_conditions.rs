#[cfg(test)]
mod tests {
    use std::hash::Hash as _;
    use std::hash::Hasher as _;

    use sha2::Digest as _;

    fn keypair(byte: u8) -> (cashu::SecretKey, cashu::Point) {
        let secret = cashu::SecretKey::from_bytes(&[byte; 32]).unwrap();
        let public = secret.public_key();
        (secret, public)
    }

    fn witness_json(signatures: &[cashu::SchnorrSignature]) -> String {
        let list: Vec<String> = signatures.iter().map(cashu::SchnorrSignature::to_hex).collect();
        serde_json::json!({ "signatures": list }).to_string()
    }

    fn htlc_witness_json(preimage_hex: &str, signatures: &[cashu::SchnorrSignature]) -> String {
        let list: Vec<String> = signatures.iter().map(cashu::SchnorrSignature::to_hex).collect();
        serde_json::json!({ "preimage": preimage_hex, "signatures": list }).to_string()
    }

    fn hex_encode(bytes: &[u8]) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(bytes.len() * 2);
        for &byte in bytes {
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
        out
    }

    #[test]
    fn schnorr_verification_matches_libsecp256k1_bip340() {
        let secp = bitcoin::secp256k1::Secp256k1::new();
        let raw_secret = [0x2a; 32];
        let secp_secret = bitcoin::secp256k1::SecretKey::from_slice(&raw_secret).unwrap();
        let secp_keypair = bitcoin::secp256k1::Keypair::from_secret_key(&secp, &secp_secret);
        let secp_pubkey = bitcoin::secp256k1::PublicKey::from_keypair(&secp_keypair);
        let cashu_pubkey = cashu::Point::from_compressed_bytes(&secp_pubkey.serialize()).unwrap();

        let message = b"Cashu NUT-11 and NUT-20 BIP-340 interop check";
        let digest: [u8; 32] = sha2::Sha256::digest(message).into();
        let secp_message = bitcoin::secp256k1::Message::from_digest(digest);
        let secp_sig = secp.sign_schnorr_no_aux_rand(&secp_message, &secp_keypair);
        let cashu_sig = cashu::SchnorrSignature::from_bytes(&secp_sig.serialize()).unwrap();

        cashu::verify_schnorr_message(&cashu_pubkey, message, &cashu_sig).unwrap();
        assert_eq!(
            cashu::verify_schnorr_message(&cashu_pubkey, b"tampered", &cashu_sig),
            Err(cashu::SchnorrError::VerificationFailed)
        );

        let cashu_secret = cashu::SecretKey::from_bytes(&raw_secret).unwrap();
        let produced = cashu::sign_schnorr_message(&cashu_secret, message);
        cashu::verify_schnorr_message(&cashu_pubkey, message, &produced).unwrap();
        let secp_produced =
            bitcoin::secp256k1::schnorr::Signature::from_slice(&produced.to_bytes()).unwrap();
        let (xonly, _) = secp_pubkey.x_only_public_key();
        secp.verify_schnorr(&secp_produced, &secp_message, &xonly).unwrap();

        assert!(cashu::SchnorrError::InvalidHex.to_string().contains("128"));

        let (_, other_pubkey) = keypair(0x2b);
        let mut hasher_a = std::hash::DefaultHasher::new();
        cashu_pubkey.hash(&mut hasher_a);
        let mut hasher_b = std::hash::DefaultHasher::new();
        other_pubkey.hash(&mut hasher_b);
        assert_ne!(hasher_a.finish(), hasher_b.finish());
    }

    #[test]
    fn p2pk_basic_multisig_locktime_refund_and_canonicalization() {
        let (secret_a, public_a) = keypair(0x11);
        let (secret_b, public_b) = keypair(0x22);
        let (_secret_c, public_c) = keypair(0x33);
        let (secret_refund, public_refund) = keypair(0x44);
        let proof_c = cashu::hash_to_curve(b"proof-c").unwrap();
        let now: i64 = 1_900_000_000;

        let basic_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "nonce-1",
                "data": public_a.to_hex(),
                "tags": [["sigflag", "SIG_INPUTS"]],
            }
        ])
        .to_string();
        let valid_signature_a = cashu::sign_schnorr_message(&secret_a, basic_secret.as_bytes());
        let valid_witness = witness_json(&[valid_signature_a]);
        let wrong_signature_b = cashu::sign_schnorr_message(&secret_b, basic_secret.as_bytes());
        let wrong_witness = witness_json(&[wrong_signature_b]);
        let extra_signatures_witness = witness_json(&[wrong_signature_b, valid_signature_a]);

        let proof_input = cashu::SpendingConditionProofInput {
            secret: &basic_secret,
            signature: proof_c,
            witness: Some(&valid_witness),
        };
        let formatted_debug = format!("{proof_input:?}");
        assert!(formatted_debug.contains("SpendingConditionProofInput"));
        assert!(formatted_debug.contains(".."));
        assert!(!formatted_debug.contains("nonce-1"));
        assert!(!formatted_debug.contains(&valid_signature_a.to_hex()));

        cashu::verify_spending_conditions(
            &[proof_input],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &basic_secret,
                signature: proof_c,
                witness: Some(&extra_signatures_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &basic_secret,
                    signature: proof_c,
                    witness: None
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::InsufficientSignatures)
        );
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &basic_secret,
                    signature: proof_c,
                    witness: Some(&wrong_witness),
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::InsufficientSignatures)
        );

        let multisig_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "nonce-2",
                "data": public_a.to_hex().to_uppercase(),
                "tags": [
                    ["pubkeys", public_b.to_hex(), public_c.to_hex()],
                    ["n_sigs", "2"],
                    ["locktime", (now + 60).to_string()],
                    ["refund", public_refund.to_hex()],
                ],
            }
        ])
        .to_string();
        let signature_a = cashu::sign_schnorr_message(&secret_a, multisig_secret.as_bytes());
        let signature_b = cashu::sign_schnorr_message(&secret_b, multisig_secret.as_bytes());
        let signature_refund =
            cashu::sign_schnorr_message(&secret_refund, multisig_secret.as_bytes());

        let duplicate_a_witness = witness_json(&[signature_a, signature_a]);
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &multisig_secret,
                    signature: proof_c,
                    witness: Some(&duplicate_a_witness),
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::InsufficientSignatures)
        );

        let two_of_three = witness_json(&[signature_a, signature_b]);
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &multisig_secret,
                signature: proof_c,
                witness: Some(&two_of_three),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        let refund_witness = witness_json(&[signature_refund]);
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &multisig_secret,
                    signature: proof_c,
                    witness: Some(&refund_witness),
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now + 60,
            ),
            Err(cashu::SpendingConditionError::InsufficientSignatures)
        );
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &multisig_secret,
                signature: proof_c,
                witness: Some(&refund_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now + 61,
        )
        .unwrap();

        let expired_no_refund = serde_json::json!([
            "P2PK",
            {
                "nonce": "nonce-3",
                "data": public_a.to_hex(),
                "tags": [["locktime", (now - 1).to_string()]],
            }
        ])
        .to_string();
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &expired_no_refund,
                signature: proof_c,
                witness: None,
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        let mut flipped_prefix = public_a.to_compressed_bytes();
        flipped_prefix[0] = if flipped_prefix[0] == 0x02 { 0x03 } else { 0x02 };
        let same_x_pubkey = cashu::Point::from_compressed_bytes(&flipped_prefix).unwrap();
        let duplicate_x_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "nonce-4",
                "data": public_a.to_hex(),
                "tags": [["pubkeys", same_x_pubkey.to_hex()]],
            }
        ])
        .to_string();
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &duplicate_x_secret,
                    signature: proof_c,
                    witness: None
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::MalformedSecret)
        );

        let duplicate_tag_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "nonce-5",
                "data": public_a.to_hex(),
                "tags": [["n_sigs", "1"], ["n_sigs", "1"]],
            }
        ])
        .to_string();
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &duplicate_tag_secret,
                    signature: proof_c,
                    witness: None
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::MalformedSecret)
        );

        let leading_plus_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "nonce-6",
                "data": public_a.to_hex(),
                "tags": [["n_sigs", "+1"]],
            }
        ])
        .to_string();
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &leading_plus_secret,
                    signature: proof_c,
                    witness: None
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::MalformedSecret)
        );

        let (secret_refund_b, public_refund_b) = keypair(0x45);
        let refund_two_of_two = serde_json::json!([
            "P2PK",
            {
                "nonce": "nonce-7",
                "data": public_a.to_hex(),
                "tags": [
                    ["locktime", (now - 10).to_string()],
                    ["refund", public_refund.to_hex(), public_refund_b.to_hex()],
                    ["n_sigs_refund", "2"],
                ],
            }
        ])
        .to_string();
        let refund_sig_1 =
            cashu::sign_schnorr_message(&secret_refund, refund_two_of_two.as_bytes());
        let refund_sig_2 =
            cashu::sign_schnorr_message(&secret_refund_b, refund_two_of_two.as_bytes());
        let one_refund_witness = witness_json(&[refund_sig_1]);
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &refund_two_of_two,
                    signature: proof_c,
                    witness: Some(&one_refund_witness),
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::InsufficientSignatures)
        );
        let two_refund_witness = witness_json(&[refund_sig_1, refund_sig_2]);
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &refund_two_of_two,
                signature: proof_c,
                witness: Some(&two_refund_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        let refund_one_of_two = serde_json::json!([
            "P2PK",
            {
                "nonce": "nonce-8",
                "data": public_a.to_hex(),
                "tags": [
                    ["locktime", (now - 10).to_string()],
                    ["refund", public_refund.to_hex(), public_refund_b.to_hex()],
                    ["n_sigs_refund", "1"],
                ],
            }
        ])
        .to_string();
        let refund_one_sig = witness_json(&[cashu::sign_schnorr_message(
            &secret_refund,
            refund_one_of_two.as_bytes(),
        )]);
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &refund_one_of_two,
                signature: proof_c,
                witness: Some(&refund_one_sig),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        let exact_main_n_sigs = serde_json::json!([
            "P2PK",
            {
                "nonce": "nonce-9",
                "data": public_a.to_hex(),
                "tags": [["pubkeys", public_b.to_hex()], ["n_sigs", "2"]],
            }
        ])
        .to_string();
        let exact_main_witness = witness_json(&[
            cashu::sign_schnorr_message(&secret_a, exact_main_n_sigs.as_bytes()),
            cashu::sign_schnorr_message(&secret_b, exact_main_n_sigs.as_bytes()),
        ]);
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &exact_main_n_sigs,
                signature: proof_c,
                witness: Some(&exact_main_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        for invalid_secret in [
            serde_json::json!([
                "P2PK",
                {
                    "nonce": "dup-sigflag",
                    "data": public_a.to_hex(),
                    "tags": [["sigflag", "SIG_INPUTS"], ["sigflag", "SIG_INPUTS"]],
                }
            ])
            .to_string(),
            serde_json::json!([
                "P2PK",
                {
                    "nonce": "arity-sigflag",
                    "data": public_a.to_hex(),
                    "tags": [["sigflag", "SIG_INPUTS", "extra"]],
                }
            ])
            .to_string(),
            serde_json::json!([
                "P2PK",
                {
                    "nonce": "key-only-pubkeys",
                    "data": public_a.to_hex(),
                    "tags": [["pubkeys"]],
                }
            ])
            .to_string(),
            serde_json::json!([
                "P2PK",
                {
                    "nonce": "key-only-refund",
                    "data": public_a.to_hex(),
                    "tags": [["refund"]],
                }
            ])
            .to_string(),
            serde_json::json!([
                "P2PK",
                {
                    "nonce": "key-only-locktime",
                    "data": public_a.to_hex(),
                    "tags": [["locktime"]],
                }
            ])
            .to_string(),
            serde_json::json!([
                "P2PK",
                {
                    "nonce": "dup-n-sigs-refund",
                    "data": public_a.to_hex(),
                    "tags": [
                        ["refund", public_refund.to_hex()],
                        ["n_sigs_refund", "1"],
                        ["n_sigs_refund", "1"],
                    ],
                }
            ])
            .to_string(),
            serde_json::json!([
                "P2PK",
                {
                    "nonce": "arity-n-sigs-refund",
                    "data": public_a.to_hex(),
                    "tags": [
                        ["refund", public_refund.to_hex()],
                        ["n_sigs_refund", "1", "2"],
                    ],
                }
            ])
            .to_string(),
            serde_json::json!([
                "P2PK",
                {
                    "nonce": "too-many-n-sigs",
                    "data": public_a.to_hex(),
                    "tags": [["n_sigs", "2"]],
                }
            ])
            .to_string(),
            serde_json::json!([
                "P2PK",
                {
                    "nonce": "too-many-n-sigs-refund",
                    "data": public_a.to_hex(),
                    "tags": [
                        ["refund", public_refund.to_hex(), public_refund_b.to_hex()],
                        ["n_sigs_refund", "3"],
                    ],
                }
            ])
            .to_string(),
            serde_json::json!([
                "P2PK",
                {
                    "nonce": "n-sigs-refund-without-refund",
                    "data": public_a.to_hex(),
                    "tags": [["n_sigs_refund", "1"]],
                }
            ])
            .to_string(),
        ] {
            assert_eq!(
                cashu::verify_spending_conditions(
                    &[cashu::SpendingConditionProofInput {
                        secret: &invalid_secret,
                        signature: proof_c,
                        witness: None,
                    }],
                    cashu::SpendingConditionOperation::Swap { outputs: &[] },
                    now,
                ),
                Err(cashu::SpendingConditionError::MalformedSecret),
                "{invalid_secret}"
            );
        }

        let max_tags: Vec<Vec<&str>> =
            (0..cashu::SPENDING_CONDITION_TAGS_MAX).map(|_| vec!["unknown", "v"]).collect();
        let max_tags_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "max-tags",
                "data": public_a.to_hex(),
                "tags": max_tags,
            }
        ])
        .to_string();
        let max_tags_witness =
            witness_json(&[cashu::sign_schnorr_message(&secret_a, max_tags_secret.as_bytes())]);
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &max_tags_secret,
                signature: proof_c,
                witness: Some(&max_tags_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        let over_max_tags: Vec<Vec<&str>> =
            (0..=cashu::SPENDING_CONDITION_TAGS_MAX).map(|_| vec!["unknown", "v"]).collect();
        let over_max_tags_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "over-max-tags",
                "data": public_a.to_hex(),
                "tags": over_max_tags,
            }
        ])
        .to_string();
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &over_max_tags_secret,
                    signature: proof_c,
                    witness: None,
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::MalformedSecret)
        );

        let mut max_tag_values = vec!["unknown"];
        max_tag_values.extend(std::iter::repeat_n("v", cashu::SPENDING_CONDITION_KEYS_MAX));
        let max_tag_values_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "max-tag-values",
                "data": public_a.to_hex(),
                "tags": [max_tag_values],
            }
        ])
        .to_string();
        let max_tag_values_witness = witness_json(&[cashu::sign_schnorr_message(
            &secret_a,
            max_tag_values_secret.as_bytes(),
        )]);
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &max_tag_values_secret,
                signature: proof_c,
                witness: Some(&max_tag_values_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        let mut over_max_tag_values = vec!["unknown"];
        over_max_tag_values
            .extend(std::iter::repeat_n("v", cashu::SPENDING_CONDITION_KEYS_MAX + 1));
        let over_max_tag_values_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "over-max-tag-values",
                "data": public_a.to_hex(),
                "tags": [over_max_tag_values],
            }
        ])
        .to_string();
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &over_max_tag_values_secret,
                    signature: proof_c,
                    witness: None,
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::MalformedSecret)
        );

        let mut max_basic_signatures =
            vec![valid_signature_a; cashu::SPENDING_CONDITION_WITNESS_SIGNATURE_MULTIPLIER];
        let max_basic_witness = witness_json(&max_basic_signatures);
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &basic_secret,
                signature: proof_c,
                witness: Some(&max_basic_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        max_basic_signatures.push(valid_signature_a);
        let over_basic_witness = witness_json(&max_basic_signatures);
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &basic_secret,
                    signature: proof_c,
                    witness: Some(&over_basic_witness),
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::TooManySignatures)
        );

        let full_keypairs: Vec<(cashu::SecretKey, cashu::Point)> =
            (1_u8..=u8::try_from(cashu::SPENDING_CONDITION_KEYS_MAX).unwrap())
                .map(keypair)
                .collect();
        let mut full_pubkeys_tag = vec!["pubkeys".to_owned()];
        full_pubkeys_tag.extend(full_keypairs[1..].iter().map(|(_, point)| point.to_hex()));
        let full_multisig_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "max-multisig-signatures",
                "data": full_keypairs[0].1.to_hex(),
                "tags": [
                    full_pubkeys_tag.clone(),
                    ["n_sigs", cashu::SPENDING_CONDITION_KEYS_MAX.to_string()],
                ],
            }
        ])
        .to_string();
        let mut full_signatures: Vec<cashu::SchnorrSignature> = full_keypairs
            .iter()
            .map(|(secret, _)| cashu::sign_schnorr_message(secret, full_multisig_secret.as_bytes()))
            .collect();
        let full_witness = witness_json(&full_signatures);
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &full_multisig_secret,
                signature: proof_c,
                witness: Some(&full_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        full_signatures.push(full_signatures[0]);
        let over_full_witness = witness_json(&full_signatures);
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &full_multisig_secret,
                    signature: proof_c,
                    witness: Some(&over_full_witness),
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::TooManySignatures)
        );

        let mut over_p2pk_pubkeys_tag = full_pubkeys_tag;
        over_p2pk_pubkeys_tag.push(
            keypair(u8::try_from(cashu::SPENDING_CONDITION_KEYS_MAX + 1).unwrap()).1.to_hex(),
        );
        let over_p2pk_keys_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "over-max-p2pk-keys",
                "data": full_keypairs[0].1.to_hex(),
                "tags": [over_p2pk_pubkeys_tag],
            }
        ])
        .to_string();
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &over_p2pk_keys_secret,
                    signature: proof_c,
                    witness: None,
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::MalformedSecret)
        );

        let plus_locktime_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "plus-locktime",
                "data": public_a.to_hex(),
                "tags": [["locktime", "+1"]],
            }
        ])
        .to_string();
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &plus_locktime_secret,
                    signature: proof_c,
                    witness: None,
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::InsufficientSignatures)
        );
    }

    #[test]
    fn p2pk_sig_all_verifies_swap_and_melt_aggregation_and_rejects_mixed_inputs() {
        let (secret_a, public_a) = keypair(0x55);
        let proof_c1 = cashu::hash_to_curve(b"c1").unwrap();
        let proof_c2 = cashu::hash_to_curve(b"c2").unwrap();
        let output_b1 = cashu::hash_to_curve(b"b1").unwrap();
        let now: i64 = 1_900_000_000;

        let secret_1 = serde_json::json!([
            "P2PK",
            {
                "nonce": "n1",
                "data": public_a.to_hex(),
                "tags": [["sigflag", "SIG_ALL"]],
            }
        ])
        .to_string();
        let secret_2 = serde_json::json!([
            "P2PK",
            {
                "nonce": "n2",
                "data": public_a.to_hex(),
                "tags": [["sigflag", "SIG_ALL"]],
            }
        ])
        .to_string();

        let outputs =
            [cashu::SpendingConditionOutputInput { amount: 8, blinded_message: output_b1 }];
        let swap_message = format!(
            "{secret_1}{}{secret_2}{}8{}",
            proof_c1.to_hex(),
            proof_c2.to_hex(),
            output_b1.to_hex()
        );
        let swap_witness =
            witness_json(&[cashu::sign_schnorr_message(&secret_a, swap_message.as_bytes())]);
        cashu::verify_spending_conditions(
            &[
                cashu::SpendingConditionProofInput {
                    secret: &secret_1,
                    signature: proof_c1,
                    witness: Some(&swap_witness),
                },
                cashu::SpendingConditionProofInput {
                    secret: &secret_2,
                    signature: proof_c2,
                    witness: None,
                },
            ],
            cashu::SpendingConditionOperation::Swap { outputs: &outputs },
            now,
        )
        .unwrap();

        assert_eq!(
            cashu::verify_spending_conditions(
                &[
                    cashu::SpendingConditionProofInput {
                        secret: &secret_1,
                        signature: proof_c1,
                        witness: Some(&swap_witness),
                    },
                    cashu::SpendingConditionProofInput {
                        secret: "plain-secret",
                        signature: proof_c2,
                        witness: None
                    },
                ],
                cashu::SpendingConditionOperation::Swap { outputs: &outputs },
                now,
            ),
            Err(cashu::SpendingConditionError::SignatureFlagMismatch)
        );

        let (_, public_b) = keypair(0x56);
        let different_data_sig_all = serde_json::json!([
            "P2PK",
            {
                "nonce": "n3",
                "data": public_b.to_hex(),
                "tags": [["sigflag", "SIG_ALL"]],
            }
        ])
        .to_string();
        assert_eq!(
            cashu::verify_spending_conditions(
                &[
                    cashu::SpendingConditionProofInput {
                        secret: &secret_1,
                        signature: proof_c1,
                        witness: Some(&swap_witness),
                    },
                    cashu::SpendingConditionProofInput {
                        secret: &different_data_sig_all,
                        signature: proof_c2,
                        witness: None,
                    },
                ],
                cashu::SpendingConditionOperation::Swap { outputs: &outputs },
                now,
            ),
            Err(cashu::SpendingConditionError::SignatureFlagMismatch)
        );

        let different_tags_sig_all = serde_json::json!([
            "P2PK",
            {
                "nonce": "n4",
                "data": public_a.to_hex(),
                "tags": [["sigflag", "SIG_ALL"], ["extra", "1"]],
            }
        ])
        .to_string();
        assert_eq!(
            cashu::verify_spending_conditions(
                &[
                    cashu::SpendingConditionProofInput {
                        secret: &secret_1,
                        signature: proof_c1,
                        witness: Some(&swap_witness),
                    },
                    cashu::SpendingConditionProofInput {
                        secret: &different_tags_sig_all,
                        signature: proof_c2,
                        witness: None,
                    },
                ],
                cashu::SpendingConditionOperation::Swap { outputs: &outputs },
                now,
            ),
            Err(cashu::SpendingConditionError::SignatureFlagMismatch)
        );

        let quote_id = "019e6d5a-2347-7000-8afa-051ae571f334";
        let melt_outputs =
            [cashu::SpendingConditionOutputInput { amount: 0, blinded_message: output_b1 }];
        let melt_message =
            format!("{secret_1}{}0{}{quote_id}", proof_c1.to_hex(), output_b1.to_hex());
        let melt_witness =
            witness_json(&[cashu::sign_schnorr_message(&secret_a, melt_message.as_bytes())]);
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &secret_1,
                signature: proof_c1,
                witness: Some(&melt_witness),
            }],
            cashu::SpendingConditionOperation::Melt { outputs: &melt_outputs, quote_id },
            now,
        )
        .unwrap();
    }

    #[test]
    fn nut10_unknown_kinds_fail_closed_and_non_nut10_secrets_stay_plain() {
        let proof_c = cashu::hash_to_curve(b"nut10-proof-c").unwrap();
        let now: i64 = 1_900_000_000;

        let (p2pk_secret_key, p2pk_public_key) = keypair(71);
        let p2pk_pubkey_hex = p2pk_public_key.to_hex();
        let leading_ws_p2pk =
            format!(" \t\r\n[\"P2PK\",{{\"nonce\":\"ws-p2pk\",\"data\":\"{p2pk_pubkey_hex}\"}}]");
        let leading_ws_p2pk_witness = witness_json(&[cashu::sign_schnorr_message(
            &p2pk_secret_key,
            leading_ws_p2pk.as_bytes(),
        )]);
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &leading_ws_p2pk,
                signature: proof_c,
                witness: Some(&leading_ws_p2pk_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &leading_ws_p2pk,
                    signature: proof_c,
                    witness: None,
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::InsufficientSignatures),
        );

        let null_tags_p2pk = format!(
            "[\"P2PK\",{{\"nonce\":\"null-tags\",\"data\":\"{p2pk_pubkey_hex}\",\"tags\":null}}]"
        );
        let null_tags_witness = witness_json(&[cashu::sign_schnorr_message(
            &p2pk_secret_key,
            null_tags_p2pk.as_bytes(),
        )]);
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &null_tags_p2pk,
                signature: proof_c,
                witness: Some(&null_tags_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        for unknown_kind_secret in [
            serde_json::json!(["UNKNOWN", { "nonce": "n1", "data": "d1" }]).to_string(),
            serde_json::json!([
                "P2SH",
                { "nonce": "n2", "data": "d2", "tags": [["a", "b"]] }
            ])
            .to_string(),
            serde_json::json!(["p2pk", { "nonce": "n3", "data": "d3" }]).to_string(),
            serde_json::json!(["htlc", { "nonce": "n4", "data": "d4" }]).to_string(),
            serde_json::json!(["", { "nonce": "n5", "data": "d5" }]).to_string(),
            serde_json::json!(["FUTURE", { "nonce": "n6", "data": "d6", "tags": null }])
                .to_string(),
            " \t\r\n[\"UNKNOWN\",{\"nonce\":\"n7\",\"data\":\"d7\"}]".to_owned(),
            r#"["UNKNOWN",{"nonce":123,"nonce":"n8","data":"d8"}]"#.to_owned(),
        ] {
            assert_eq!(
                cashu::verify_spending_conditions(
                    &[cashu::SpendingConditionProofInput {
                        secret: &unknown_kind_secret,
                        signature: proof_c,
                        witness: None,
                    }],
                    cashu::SpendingConditionOperation::Swap { outputs: &[] },
                    now,
                ),
                Err(cashu::SpendingConditionError::UnsupportedKind),
                "{unknown_kind_secret}"
            );
        }

        for malformed_secret in [
            r#"["P2PK",123]"#.to_owned(),
            r#"["P2PK",{"nonce":123,"data":"d"}]"#.to_owned(),
            r#"["P2PK",{"nonce":"n"}]"#.to_owned(),
            r#"["P2PK",{"data":"d"}]"#.to_owned(),
            format!(r#"["P2PK",{{"nonce":"n","data":"{p2pk_pubkey_hex}","tags":"not-an-array"}}]"#),
            format!(r#"["P2PK",{{"nonce":"n","data":"{p2pk_pubkey_hex}","tags":[[123]]}}]"#),
            r#"["HTLC",null]"#.to_owned(),
            r#"["HTLC",{"nonce":"n","data":true}]"#.to_owned(),
        ] {
            assert_eq!(
                cashu::verify_spending_conditions(
                    &[cashu::SpendingConditionProofInput {
                        secret: &malformed_secret,
                        signature: proof_c,
                        witness: None,
                    }],
                    cashu::SpendingConditionOperation::Swap { outputs: &[] },
                    now,
                ),
                Err(cashu::SpendingConditionError::MalformedSecret),
                "{malformed_secret}"
            );
        }

        let nested_past_value_limit = format!("{}{}", "[".repeat(200), "]".repeat(200));
        for extra in ["1e999", r#""\ud800""#, &nested_past_value_limit] {
            for (secret, expected) in [
                (
                    format!(
                        r#"["P2PK",{{"nonce":"n","data":"{p2pk_pubkey_hex}","extra":{extra}}}]"#
                    ),
                    cashu::SpendingConditionError::InsufficientSignatures,
                ),
                (
                    format!(r#"["P2PK",{{"nonce":"n","data":{extra}}}]"#),
                    cashu::SpendingConditionError::MalformedSecret,
                ),
                (
                    format!(r#"["UNKNOWN",{{"nonce":"n","data":"d","extra":{extra}}}]"#),
                    cashu::SpendingConditionError::UnsupportedKind,
                ),
            ] {
                assert_eq!(
                    cashu::verify_spending_conditions(
                        &[cashu::SpendingConditionProofInput {
                            secret: &secret,
                            signature: proof_c,
                            witness: None,
                        }],
                        cashu::SpendingConditionOperation::Swap { outputs: &[] },
                        now,
                    ),
                    Err(expected),
                    "{secret}"
                );
            }
        }

        let unicode_ws_p2pk =
            format!("\u{00A0}[\"P2PK\",{{\"nonce\":\"nbsp\",\"data\":\"{p2pk_pubkey_hex}\"}}]");
        let bom_ws_p2pk =
            format!("\u{FEFF}[\"P2PK\",{{\"nonce\":\"bom\",\"data\":\"{p2pk_pubkey_hex}\"}}]");
        let three_elem_valid_p2pk =
            format!("[\"P2PK\",{{\"nonce\":\"three\",\"data\":\"{p2pk_pubkey_hex}\"}},\"x\"]");
        let trailing_valid_p2pk =
            format!("[\"P2PK\",{{\"nonce\":\"trail\",\"data\":\"{p2pk_pubkey_hex}\"}}] trailing");
        let truncated_valid_p2pk =
            format!("[\"P2PK\",{{\"nonce\":\"trunc\",\"data\":\"{p2pk_pubkey_hex}\"}}");

        for plain_secret in [
            "plain-secret",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "42",
            r#"{"nonce":"n","data":"d"}"#,
            "[]",
            "[1, 2]",
            r#"["only-one"]"#,
            r#"["P2PK"]"#,
            r#"["UNKNOWN"]"#,
            r#"["a", "b", "c"]"#,
            r#"["hello", "world"]"#,
            r#"["UNKNOWN", {"other": "value"}]"#,
            r#"["UNKNOWN", {"nonce": "n", "data": 123}]"#,
            r#"["UNKNOWN", {"nonce": "n", "data": -1}]"#,
            r#"["UNKNOWN", {"nonce": "n", "data": 1.5}]"#,
            r#"["UNKNOWN", {"nonce": "n", "data": true}]"#,
            r#"["UNKNOWN", {"nonce": "n", "data": null}]"#,
            r#"["UNKNOWN", {"nonce": "n", "data": [1]}]"#,
            r#"["UNKNOWN", {"nonce": "n", "data": {"k": "v"}}]"#,
            r#"["UNKNOWN", {"nonce": "n", "data": "d"}, "x"]"#,
            r#"["UNKNOWN", {"nonce": "n", "data": "d"}] trailing"#,
            r#"["P2PK", {"nonce": 123}, "x"]"#,
            r#"["P2PK", {"nonce": 123}] trailing"#,
            r#"["P2PK", {"nonce": 123}"#,
            r#"["P2PK","#,
            r#"["P2PK",]"#,
            &unicode_ws_p2pk,
            &bom_ws_p2pk,
            &three_elem_valid_p2pk,
            &trailing_valid_p2pk,
            &truncated_valid_p2pk,
        ] {
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: plain_secret,
                    signature: proof_c,
                    witness: None,
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            )
            .unwrap();
        }

        for error in [
            cashu::SpendingConditionError::UnsupportedKind,
            cashu::SpendingConditionError::MalformedSecret,
            cashu::SpendingConditionError::MalformedWitness,
            cashu::SpendingConditionError::TooManySignatures,
            cashu::SpendingConditionError::VerificationLimitExceeded,
            cashu::SpendingConditionError::SignatureFlagMismatch,
            cashu::SpendingConditionError::InvalidPreimage,
            cashu::SpendingConditionError::InsufficientSignatures,
        ] {
            assert_ne!(error.to_string(), "");
        }
    }

    #[test]
    fn nut14_spec_test_vectors() {
        let now: i64 = 1_900_000_000;

        let spec_preimage_hex = "0000000000000000000000000000000000000000000000000000000000000001";
        let spec_hash_hex = "ec4916dd28fc4c10d78e287ca5d9cc51ee1ae73cbfde08c6b37324cbfaac8bc5";
        let proof_c = cashu::hash_to_curve(b"spec-hash-pair").unwrap();
        let hash_only_secret = serde_json::json!([
            "HTLC",
            {
                "nonce": "da62796403af76c80cd6ce9153ed3746",
                "data": spec_hash_hex,
            }
        ])
        .to_string();
        let hash_only_witness = serde_json::json!({ "preimage": spec_preimage_hex }).to_string();
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &hash_only_secret,
                signature: proof_c,
                witness: Some(&hash_only_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        let vector_1_secret = concat!(
            r#"["HTLC",{"nonce":"#,
            r#""d730dd70cd7ec6e687829857de8e70aab2b970712f4dbe288343eca20e63c28c","#,
            r#""data":"ec4916dd28fc4c10d78e287ca5d9cc51ee1ae73cbfde08c6b37324cbfaac8bc5","#,
            r#""tags":[["pubkeys","#,
            r#""0350cda8a1d5257dbd6ba8401a9a27384b9ab699e636e986101172167799469b14"],"#,
            r#"["sigflag","SIG_ALL"]]}]"#,
        );
        let vector_1_c = cashu::Point::from_hex(
            "03ff6567e2e6c31db5cb7189dab2b5121930086791c93899e4eff3dda61cb57273",
        )
        .unwrap();
        let vector_1_b = cashu::Point::from_hex(
            "038ec853d65ae1b79b5cdbc2774150b2cb288d6d26e12958a16fb33c32d9a86c39",
        )
        .unwrap();
        let vector_1_witness = concat!(
            r#"{"preimage":"0000000000000000000000000000000000000000000000000000000000000001","#,
            r#""signatures":["a4c00a9ad07f9936e404494fda99a9b935c82d7c053173b304b8663124c81d4b"#,
            r#"00f64a225f5acf41043ca52b06382722bd04ded0fbeb0fcc404eed3b24778b88"]}"#,
        );
        let vector_1_outputs =
            [cashu::SpendingConditionOutputInput { amount: 2, blinded_message: vector_1_b }];
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: vector_1_secret,
                signature: vector_1_c,
                witness: Some(vector_1_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &vector_1_outputs },
            now,
        )
        .unwrap();

        let vector_2_secret = concat!(
            r#"["HTLC",{"nonce":"#,
            r#""512c4045f12fdfd6f55059669c189e040c37c1ce2f8be104ed6aec296acce4e9","#,
            r#""data":"ec4916dd28fc4c10d78e287ca5d9cc51ee1ae73cbfde08c6b37324cbfaac8bc5","#,
            r#""tags":[["pubkeys","#,
            r#""03ba83defd31c63f8841d188f0d41b5bb3af1bb3c08d0ba46f8f1d26a4d45e8cad"],"#,
            r#"["locktime","4854185133"],"#,
            r#"["refund","#,
            r#""032f1008a79c722e93a1b4b853f85f38283f9ef74ee4c5c91293eb1cc3c5e46e34"],"#,
            r#"["sigflag","SIG_ALL"]]}]"#,
        );
        let vector_2_c = cashu::Point::from_hex(
            "02207abeff828146f1fc3909c74613d5605bd057f16791994b3c91f045b39a6939",
        )
        .unwrap();
        let vector_2_b1 = cashu::Point::from_hex(
            "038ec853d65ae1b79b5cdbc2774150b2cb288d6d26e12958a16fb33c32d9a86c39",
        )
        .unwrap();
        let vector_2_b2 = cashu::Point::from_hex(
            "03afe7c87e32d436f0957f1d70a2bca025822a84a8623e3a33aed0a167016e0ca5",
        )
        .unwrap();
        let vector_2_witness = concat!(
            r#"{"preimage":"0000000000000000000000000000000000000000000000000000000000000001","#,
            r#""signatures":["7816d57871bde5be2e4281065dbe5b15f641d8f1ed9437a3ae556464d6f9b8a0"#,
            r#"a2e6660337a915f2c26dce1453a416daf682b8fb593b67a0750fce071e0759b9"]}"#,
        );
        let vector_2_outputs = [
            cashu::SpendingConditionOutputInput { amount: 1, blinded_message: vector_2_b1 },
            cashu::SpendingConditionOutputInput { amount: 1, blinded_message: vector_2_b2 },
        ];
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: vector_2_secret,
                    signature: vector_2_c,
                    witness: Some(vector_2_witness),
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &vector_2_outputs },
                now,
            ),
            Err(cashu::SpendingConditionError::InsufficientSignatures)
        );
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: vector_2_secret,
                    signature: vector_2_c,
                    witness: Some(vector_2_witness),
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &vector_2_outputs },
                4_854_185_133,
            ),
            Err(cashu::SpendingConditionError::InsufficientSignatures)
        );
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: vector_2_secret,
                signature: vector_2_c,
                witness: Some(vector_2_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &vector_2_outputs },
            4_854_185_134,
        )
        .unwrap();

        let vector_3_secret = concat!(
            r#"["HTLC",{"nonce":"#,
            r#""c9b0fabb8007c0db4bef64d5d128cdcf3c79e8bb780c3294adf4c88e96c32647","#,
            r#""data":"ec4916dd28fc4c10d78e287ca5d9cc51ee1ae73cbfde08c6b37324cbfaac8bc5","#,
            r#""tags":[["pubkeys","#,
            r#""039e6ec7e922abb4162235b3a42965eb11510b07b7461f6b1a17478b1c9c64d100"],"#,
            r#"["locktime","1"],"#,
            r#"["refund","#,
            r#""02ce1bbd2c9a4be8029c9a6435ad601c45677f5cde81f8a7f0ed535e0039d0eb6c","#,
            r#""03c43c00ff57f63cfa9e732f0520c342123e21331d0121139f1b636921eeec095f"],"#,
            r#"["n_sigs_refund","2"],"#,
            r#"["sigflag","SIG_ALL"]]}]"#,
        );
        let vector_3_c = cashu::Point::from_hex(
            "0344b6f1471cf18a8cbae0e624018c816be5e3a9b04dcb7689f64173c1ae90a3a5",
        )
        .unwrap();
        let vector_3_b = cashu::Point::from_hex(
            "038ec853d65ae1b79b5cdbc2774150b2cb288d6d26e12958a16fb33c32d9a86c39",
        )
        .unwrap();
        let vector_3_witness = concat!(
            r#"{"preimage":"0000000000000000000000000000000000000000000000000000000000000001","#,
            r#""signatures":["98e21672d409cc782c720f203d8284f0af0c8713f18167499f9f101b7050c3e6"#,
            r#"57fb0e57478ebd8bd561c31aa6c30f4cd20ec38c73f5755b7b4ddee693bca5a5","#,
            r#""693f40129dbf905ed9c8008081c694f72a36de354f9f4fa7a61b389cf781f62a"#,
            r#"0ae0586612fb2eb504faaf897fefb6742309186117f4743bcebcb8e350e975e2"]}"#,
        );
        let vector_3_outputs =
            [cashu::SpendingConditionOutputInput { amount: 2, blinded_message: vector_3_b }];
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: vector_3_secret,
                signature: vector_3_c,
                witness: Some(vector_3_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &vector_3_outputs },
            now,
        )
        .unwrap();
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: vector_3_secret,
                    signature: vector_3_c,
                    witness: Some(vector_3_witness),
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &vector_3_outputs },
                1,
            ),
            Err(cashu::SpendingConditionError::InsufficientSignatures)
        );
    }

    #[test]
    fn htlc_pathways_sig_all_and_bounds() {
        let (alice_secret, alice_public) = keypair(0x61);
        let (bob_secret, bob_public) = keypair(0x62);
        let (_carol_secret, carol_public) = keypair(0x63);
        let (sender_one_secret, sender_one_public) = keypair(0x64);
        let (sender_two_secret, sender_two_public) = keypair(0x65);
        let proof_c1 = cashu::hash_to_curve(b"htlc-c1").unwrap();
        let proof_c2 = cashu::hash_to_curve(b"htlc-c2").unwrap();
        let output_b1 = cashu::hash_to_curve(b"htlc-b1").unwrap();
        let now: i64 = 1_900_000_000;

        let preimage_bytes = [0x42_u8; cashu::HTLC_PREIMAGE_BYTES];
        let preimage_hex = hex_encode(&preimage_bytes);
        let wrong_preimage_hex = hex_encode(&[0x43_u8; cashu::HTLC_PREIMAGE_BYTES]);
        let hash_bytes: [u8; cashu::HTLC_HASH_BYTES] = sha2::Sha256::digest(preimage_bytes).into();
        let hash_hex = hex_encode(&hash_bytes);

        let preimage_only_secret = serde_json::json!([
            "HTLC",
            {
                "nonce": "htlc-preimage-only",
                "data": hash_hex,
            }
        ])
        .to_string();
        for accepted_witness in [
            serde_json::json!({ "preimage": preimage_hex }).to_string(),
            serde_json::json!({ "preimage": preimage_hex, "signatures": null }).to_string(),
            serde_json::json!({ "preimage": preimage_hex, "signatures": [] }).to_string(),
            serde_json::json!({ "preimage": preimage_hex.to_uppercase() }).to_string(),
        ] {
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &preimage_only_secret,
                    signature: proof_c1,
                    witness: Some(&accepted_witness),
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            )
            .unwrap();
        }
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &preimage_only_secret,
                    signature: proof_c1,
                    witness: None,
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::InvalidPreimage)
        );
        let wrong_preimage_only_witness =
            serde_json::json!({ "preimage": wrong_preimage_hex }).to_string();
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &preimage_only_secret,
                    signature: proof_c1,
                    witness: Some(&wrong_preimage_only_witness),
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::InvalidPreimage)
        );
        let max_witness_prefix = format!(r#"{{"preimage":"{preimage_hex}","pad":""#);
        let max_witness_pad = 16_384 - max_witness_prefix.len() - 2;
        let exact_max_witness =
            format!(r#"{max_witness_prefix}{}"}}"#, "a".repeat(max_witness_pad));
        assert_eq!(exact_max_witness.len(), 16_384);
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &preimage_only_secret,
                signature: proof_c1,
                witness: Some(&exact_max_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        for malformed_witness in [
            serde_json::json!({ "preimage": "" }).to_string(),
            serde_json::json!({ "preimage": "0001" }).to_string(),
            serde_json::json!({ "preimage": format!("{preimage_hex}00") }).to_string(),
            serde_json::json!({ "preimage": "z".repeat(64) }).to_string(),
            format!(r#"{max_witness_prefix}{}"}}"#, "a".repeat(max_witness_pad + 1)),
        ] {
            assert_eq!(
                cashu::verify_spending_conditions(
                    &[cashu::SpendingConditionProofInput {
                        secret: &preimage_only_secret,
                        signature: proof_c1,
                        witness: Some(&malformed_witness),
                    }],
                    cashu::SpendingConditionOperation::Swap { outputs: &[] },
                    now,
                ),
                Err(cashu::SpendingConditionError::MalformedWitness)
            );
        }

        let locked_htlc_secret = serde_json::json!([
            "HTLC",
            {
                "nonce": "htlc-locked",
                "data": hash_hex,
                "tags": [
                    [
                        "pubkeys",
                        alice_public.to_hex(),
                        bob_public.to_hex(),
                        carol_public.to_hex(),
                    ],
                    ["n_sigs", "2"],
                    ["locktime", (now + 60).to_string()],
                    ["refund", sender_one_public.to_hex(), sender_two_public.to_hex()],
                    ["n_sigs_refund", "2"],
                ],
            }
        ])
        .to_string();
        let recv_sig_a = cashu::sign_schnorr_message(&alice_secret, locked_htlc_secret.as_bytes());
        let recv_sig_b = cashu::sign_schnorr_message(&bob_secret, locked_htlc_secret.as_bytes());
        let refund_sig_a =
            cashu::sign_schnorr_message(&sender_one_secret, locked_htlc_secret.as_bytes());
        let refund_sig_b =
            cashu::sign_schnorr_message(&sender_two_secret, locked_htlc_secret.as_bytes());

        let preimage_no_sig = serde_json::json!({ "preimage": preimage_hex }).to_string();
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &locked_htlc_secret,
                    signature: proof_c1,
                    witness: Some(&preimage_no_sig),
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::InsufficientSignatures)
        );

        let preimage_one_sig = htlc_witness_json(&preimage_hex, &[recv_sig_a]);
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &locked_htlc_secret,
                    signature: proof_c1,
                    witness: Some(&preimage_one_sig),
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::InsufficientSignatures)
        );

        let wrong_preimage_two_sigs =
            htlc_witness_json(&wrong_preimage_hex, &[recv_sig_a, recv_sig_b]);
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &locked_htlc_secret,
                    signature: proof_c1,
                    witness: Some(&wrong_preimage_two_sigs),
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::InvalidPreimage)
        );

        let right_preimage_two_sigs = htlc_witness_json(&preimage_hex, &[recv_sig_a, recv_sig_b]);
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &locked_htlc_secret,
                signature: proof_c1,
                witness: Some(&right_preimage_two_sigs),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &locked_htlc_secret,
                signature: proof_c1,
                witness: Some(&right_preimage_two_sigs),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now + 61,
        )
        .unwrap();

        let refund_only_witness = witness_json(&[refund_sig_a, refund_sig_b]);
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &locked_htlc_secret,
                    signature: proof_c1,
                    witness: Some(&refund_only_witness),
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now + 60,
            ),
            Err(cashu::SpendingConditionError::InvalidPreimage)
        );
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &locked_htlc_secret,
                signature: proof_c1,
                witness: Some(&refund_only_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now + 61,
        )
        .unwrap();
        let refund_null_preimage = serde_json::json!({
            "preimage": null,
            "signatures": [refund_sig_a.to_hex(), refund_sig_b.to_hex()],
        })
        .to_string();
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &locked_htlc_secret,
                signature: proof_c1,
                witness: Some(&refund_null_preimage),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now + 61,
        )
        .unwrap();
        let refund_one_sig = witness_json(&[refund_sig_a]);
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &locked_htlc_secret,
                    signature: proof_c1,
                    witness: Some(&refund_one_sig),
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now + 61,
            ),
            Err(cashu::SpendingConditionError::InsufficientSignatures)
        );

        let expired_htlc_no_refund = serde_json::json!([
            "HTLC",
            {
                "nonce": "htlc-expired-no-refund",
                "data": hash_hex,
                "tags": [
                    ["pubkeys", alice_public.to_hex()],
                    ["locktime", (now - 1).to_string()],
                ],
            }
        ])
        .to_string();
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &expired_htlc_no_refund,
                signature: proof_c1,
                witness: None,
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        let htlc_all_1 = serde_json::json!([
            "HTLC",
            {
                "nonce": "htlc-all-1",
                "data": hash_hex,
                "tags": [
                    ["pubkeys", alice_public.to_hex()],
                    ["sigflag", "SIG_ALL"],
                ],
            }
        ])
        .to_string();
        let htlc_all_2 = serde_json::json!([
            "HTLC",
            {
                "nonce": "htlc-all-2",
                "data": hash_hex,
                "tags": [
                    ["pubkeys", alice_public.to_hex()],
                    ["sigflag", "SIG_ALL"],
                ],
            }
        ])
        .to_string();
        let swap_outputs =
            [cashu::SpendingConditionOutputInput { amount: 8, blinded_message: output_b1 }];
        let swap_message = format!(
            "{htlc_all_1}{}{htlc_all_2}{}8{}",
            proof_c1.to_hex(),
            proof_c2.to_hex(),
            output_b1.to_hex(),
        );
        let htlc_swap_sig = cashu::sign_schnorr_message(&alice_secret, swap_message.as_bytes());
        let htlc_swap_witness = htlc_witness_json(&preimage_hex, &[htlc_swap_sig]);
        cashu::verify_spending_conditions(
            &[
                cashu::SpendingConditionProofInput {
                    secret: &htlc_all_1,
                    signature: proof_c1,
                    witness: Some(&htlc_swap_witness),
                },
                cashu::SpendingConditionProofInput {
                    secret: &htlc_all_2,
                    signature: proof_c2,
                    witness: None,
                },
            ],
            cashu::SpendingConditionOperation::Swap { outputs: &swap_outputs },
            now,
        )
        .unwrap();

        let p2pk_all = serde_json::json!([
            "P2PK",
            {
                "nonce": "p2pk-all-mixed",
                "data": alice_public.to_hex(),
                "tags": [["sigflag", "SIG_ALL"]],
            }
        ])
        .to_string();
        assert_eq!(
            cashu::verify_spending_conditions(
                &[
                    cashu::SpendingConditionProofInput {
                        secret: &htlc_all_1,
                        signature: proof_c1,
                        witness: Some(&htlc_swap_witness),
                    },
                    cashu::SpendingConditionProofInput {
                        secret: &p2pk_all,
                        signature: proof_c2,
                        witness: None,
                    },
                ],
                cashu::SpendingConditionOperation::Swap { outputs: &swap_outputs },
                now,
            ),
            Err(cashu::SpendingConditionError::SignatureFlagMismatch)
        );

        let quote_id = "019e6d5a-2347-7000-8afa-051ae571f334";
        let melt_outputs =
            [cashu::SpendingConditionOutputInput { amount: 0, blinded_message: output_b1 }];
        let melt_message =
            format!("{htlc_all_1}{}0{}{quote_id}", proof_c1.to_hex(), output_b1.to_hex());
        let htlc_melt_sig = cashu::sign_schnorr_message(&alice_secret, melt_message.as_bytes());
        let htlc_melt_witness = htlc_witness_json(&preimage_hex, &[htlc_melt_sig]);
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &htlc_all_1,
                signature: proof_c1,
                witness: Some(&htlc_melt_witness),
            }],
            cashu::SpendingConditionOperation::Melt { outputs: &melt_outputs, quote_id },
            now,
        )
        .unwrap();
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &htlc_all_1,
                    signature: proof_c1,
                    witness: Some(&htlc_melt_witness),
                }],
                cashu::SpendingConditionOperation::Melt {
                    outputs: &melt_outputs,
                    quote_id: "different-quote-id",
                },
                now,
            ),
            Err(cashu::SpendingConditionError::InsufficientSignatures)
        );

        let max_item_tag = "x".repeat(cashu::SPENDING_CONDITION_TAG_ITEM_BYTES_MAX);
        let max_item_secret = serde_json::json!([
            "HTLC",
            {
                "nonce": "a".repeat(256),
                "data": hash_hex,
                "tags": [["unknown", max_item_tag]],
            }
        ])
        .to_string();
        let valid_preimage_witness = serde_json::json!({ "preimage": preimage_hex }).to_string();
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &max_item_secret,
                signature: proof_c1,
                witness: Some(&valid_preimage_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        let max_key_count = u8::try_from(cashu::SPENDING_CONDITION_KEYS_MAX).unwrap();
        let max_keys: Vec<String> =
            (1_u8..=max_key_count).map(|byte| keypair(byte).1.to_hex()).collect();
        let mut max_pubkeys_tag = vec!["pubkeys".to_owned()];
        max_pubkeys_tag.extend(max_keys.iter().cloned());
        let max_pubkeys_htlc = serde_json::json!([
            "HTLC",
            {
                "nonce": "htlc-max-keys",
                "data": hash_hex,
                "tags": [max_pubkeys_tag],
            }
        ])
        .to_string();
        let first_key_sig = cashu::sign_schnorr_message(&keypair(1).0, max_pubkeys_htlc.as_bytes());
        let first_key_witness = htlc_witness_json(&preimage_hex, &[first_key_sig]);
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &max_pubkeys_htlc,
                signature: proof_c1,
                witness: Some(&first_key_witness),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        let mut over_max_pubkeys_tag = vec!["pubkeys".to_owned()];
        over_max_pubkeys_tag.extend(max_keys);
        over_max_pubkeys_tag.push(keypair(max_key_count + 1).1.to_hex());

        for malformed_htlc in [
            serde_json::json!(["HTLC", { "nonce": "bad-hash-short", "data": "abcd" }]).to_string(),
            serde_json::json!([
                "HTLC",
                { "nonce": "bad-hash-pubkey", "data": alice_public.to_hex() }
            ])
            .to_string(),
            serde_json::json!([
                "HTLC",
                { "nonce": "n-sigs-no-pubkeys", "data": hash_hex, "tags": [["n_sigs", "1"]] }
            ])
            .to_string(),
            serde_json::json!([
                "HTLC",
                { "nonce": "key-only-pubkeys", "data": hash_hex, "tags": [["pubkeys"]] }
            ])
            .to_string(),
            serde_json::json!([
                "HTLC",
                { "nonce": "a".repeat(257), "data": hash_hex }
            ])
            .to_string(),
            serde_json::json!([
                "HTLC",
                {
                    "nonce": "over-max-tag-item",
                    "data": hash_hex,
                    "tags": [[
                        "unknown",
                        "x".repeat(cashu::SPENDING_CONDITION_TAG_ITEM_BYTES_MAX + 1),
                    ]],
                }
            ])
            .to_string(),
            serde_json::json!([
                "HTLC",
                {
                    "nonce": "htlc-over-max-keys",
                    "data": hash_hex,
                    "tags": [over_max_pubkeys_tag],
                }
            ])
            .to_string(),
            serde_json::json!([
                "HTLC",
                {
                    "nonce": "dup-htlc-pubkey",
                    "data": hash_hex,
                    "tags": [["pubkeys", alice_public.to_hex(), alice_public.to_hex()]],
                }
            ])
            .to_string(),
            serde_json::json!([
                "HTLC",
                {
                    "nonce": "dup-locktime-after-invalid",
                    "data": hash_hex,
                    "tags": [["locktime", "not-a-timestamp"], ["locktime", "1"]],
                }
            ])
            .to_string(),
            format!(
                r#"["P2PK",{{"nonce":"dup-data","data":"{}","data":"{}"}}]"#,
                alice_public.to_hex(),
                bob_public.to_hex(),
            ),
            format!(
                concat!(
                    r#"["HTLC",{{"nonce":"dup-tags","data":"{hash}","tags":"#,
                    r#"[["pubkeys","{pk}"]],"tags":[]}}]"#,
                ),
                hash = hash_hex,
                pk = alice_public.to_hex(),
            ),
            format!(
                r#"["HTLC",{{"nonce":"dup-nonce-1","nonce":"dup-nonce-2","data":"{hash_hex}"}}]"#
            ),
        ] {
            assert_eq!(
                cashu::verify_spending_conditions(
                    &[cashu::SpendingConditionProofInput {
                        secret: &malformed_htlc,
                        signature: proof_c1,
                        witness: None,
                    }],
                    cashu::SpendingConditionOperation::Swap { outputs: &[] },
                    now,
                ),
                Err(cashu::SpendingConditionError::MalformedSecret),
                "{malformed_htlc}"
            );
        }

        let dup_unknown_kind = r#"["FUTURE",{"nonce":"n1","data":"d1","data":"d2"}]"#;
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: dup_unknown_kind,
                    signature: proof_c1,
                    witness: None,
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::UnsupportedKind)
        );

        let p2pk_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "p2pk-ignores-preimage-field",
                "data": alice_public.to_hex(),
                "tags": [["refund", sender_one_public.to_hex()]],
            }
        ])
        .to_string();
        let p2pk_sig = cashu::sign_schnorr_message(&alice_secret, p2pk_secret.as_bytes());
        let p2pk_witness_with_unrelated_preimage = serde_json::json!({
            "preimage": 123,
            "signatures": [p2pk_sig.to_hex()],
        })
        .to_string();
        cashu::verify_spending_conditions(
            &[cashu::SpendingConditionProofInput {
                secret: &p2pk_secret,
                signature: proof_c1,
                witness: Some(&p2pk_witness_with_unrelated_preimage),
            }],
            cashu::SpendingConditionOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();
        let p2pk_refund_without_locktime = witness_json(&[cashu::sign_schnorr_message(
            &sender_one_secret,
            p2pk_secret.as_bytes(),
        )]);
        assert_eq!(
            cashu::verify_spending_conditions(
                &[cashu::SpendingConditionProofInput {
                    secret: &p2pk_secret,
                    signature: proof_c1,
                    witness: Some(&p2pk_refund_without_locktime),
                }],
                cashu::SpendingConditionOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::SpendingConditionError::InsufficientSignatures)
        );
    }

    #[test]
    fn nut20_mint_quote_signature_encodes_domain_and_minimal_amounts() {
        let (secret, public) = keypair(0x77);
        let quote_id = "9d745270-1405-46de-b5c5-e2762b4f5e00";
        let output_1 = cashu::hash_to_curve(b"mint-out-1").unwrap();
        let output_2 = cashu::hash_to_curve(b"mint-out-2").unwrap();
        let outputs = [
            cashu::MintQuoteOutput { amount: 8, blinded_message: output_1 },
            cashu::MintQuoteOutput { amount: 256, blinded_message: output_2 },
        ];
        let message = cashu::mint_quote_signature_message(quote_id, &outputs);
        assert!(message.starts_with(b"Cashu_MintQuoteSig_v1"));
        let expected_length = b"Cashu_MintQuoteSig_v1".len()
            + 4
            + quote_id.len()
            + (4 + 1 + 4 + 33)
            + (4 + 2 + 4 + 33);
        assert_eq!(message.len(), expected_length);

        let signature = cashu::sign_schnorr_message(&secret, &message);
        cashu::verify_mint_quote_signature(&public, quote_id, &outputs, &signature).unwrap();
        assert_eq!(
            cashu::verify_mint_quote_signature(&public, "other-quote", &outputs, &signature),
            Err(cashu::SchnorrError::VerificationFailed)
        );
    }

    #[test]
    fn parse_once_schnorr_types_and_verification_probe() {
        let (secret, public) = keypair(0x88);
        let mut flipped = public.to_compressed_bytes();
        flipped[0] = if flipped[0] == 0x02 { 0x03 } else { 0x02 };
        let flipped_public = cashu::Point::from_compressed_bytes(&flipped).unwrap();

        let key = cashu::SchnorrVerifyingKey::from_point(&public);
        let flipped_key = cashu::SchnorrVerifyingKey::from_point(&flipped_public);
        assert_eq!(key, flipped_key);
        assert_eq!(key.x_bytes(), flipped_key.x_bytes());
        assert_eq!(key.x_bytes(), &public.to_compressed_bytes()[1..]);

        let message = b"parse-once-schnorr-probe-message";
        let other_message = b"parse-once-schnorr-other-message";
        let digest: [u8; 32] = sha2::Sha256::digest(message).into();
        let other_digest: [u8; 32] = sha2::Sha256::digest(other_message).into();

        let signature = cashu::sign_schnorr_message(&secret, message);
        let round_tripped = cashu::SchnorrSignature::from_bytes(&signature.to_bytes()).unwrap();
        assert_eq!(round_tripped, signature);
        assert_eq!(cashu::SchnorrSignature::from_hex(&signature.to_hex()).unwrap(), signature);

        assert_eq!(
            cashu::SchnorrSignature::from_bytes(&[0_u8; cashu::SCHNORR_SIGNATURE_BYTES]),
            Err(cashu::SchnorrError::InvalidSignature)
        );
        assert_eq!(
            cashu::SchnorrSignature::from_bytes(&[0xff_u8; cashu::SCHNORR_SIGNATURE_BYTES]),
            Err(cashu::SchnorrError::InvalidSignature)
        );
        assert_eq!(
            cashu::SchnorrSignature::from_hex(&"00".repeat(cashu::SCHNORR_SIGNATURE_BYTES)),
            Err(cashu::SchnorrError::InvalidSignature)
        );
        assert_eq!(
            cashu::SchnorrSignature::from_hex("not-hex"),
            Err(cashu::SchnorrError::InvalidHex)
        );

        assert_eq!(cashu::testing::SchnorrVerificationProbe::watcher_count_for_message(message), 0);
        let probe = cashu::testing::SchnorrVerificationProbe::for_message(message);
        assert_eq!(cashu::testing::SchnorrVerificationProbe::watcher_count_for_message(message), 1);
        assert_eq!(
            cashu::testing::SchnorrVerificationProbe::watcher_count_for_message(other_message),
            0
        );
        assert_eq!(probe.count(), 0);
        key.verify_digest(&digest, &signature).unwrap();
        assert_eq!(probe.count(), 1);
        flipped_key.verify_digest(&digest, &signature).unwrap();
        assert_eq!(probe.count(), 2);
        assert_eq!(
            key.verify_digest(&other_digest, &signature),
            Err(cashu::SchnorrError::VerificationFailed)
        );
        assert_eq!(probe.count(), 2);
        drop(probe);
        assert_eq!(cashu::testing::SchnorrVerificationProbe::watcher_count_for_message(message), 0);
    }
}

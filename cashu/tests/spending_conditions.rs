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
        let cashu_sig = cashu::SchnorrSignature::from_bytes(secp_sig.serialize());

        cashu::verify_schnorr_message(&cashu_pubkey, message, &cashu_sig).unwrap();
        assert_eq!(
            cashu::verify_schnorr_message(&cashu_pubkey, b"tampered", &cashu_sig),
            Err(cashu::SchnorrError::VerificationFailed)
        );

        let cashu_secret = cashu::SecretKey::from_bytes(&raw_secret).unwrap();
        let produced = cashu::sign_schnorr_message(&cashu_secret, message);
        cashu::verify_schnorr_message(&cashu_pubkey, message, &produced).unwrap();
        let secp_produced =
            bitcoin::secp256k1::schnorr::Signature::from_slice(produced.as_bytes()).unwrap();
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

        let proof_input = cashu::P2pkProofInput {
            secret: &basic_secret,
            signature: proof_c,
            witness: Some(&valid_witness),
        };
        let formatted_debug = format!("{proof_input:?}");
        assert!(formatted_debug.contains("P2pkProofInput"));
        assert!(formatted_debug.contains(".."));
        assert!(!formatted_debug.contains("nonce-1"));
        assert!(!formatted_debug.contains(&valid_signature_a.to_hex()));

        cashu::verify_p2pk_inputs(&[proof_input], cashu::P2pkOperation::Swap { outputs: &[] }, now)
            .unwrap();
        cashu::verify_p2pk_inputs(
            &[cashu::P2pkProofInput {
                secret: &basic_secret,
                signature: proof_c,
                witness: Some(&extra_signatures_witness),
            }],
            cashu::P2pkOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();
        assert_eq!(
            cashu::verify_p2pk_inputs(
                &[cashu::P2pkProofInput {
                    secret: &basic_secret,
                    signature: proof_c,
                    witness: None
                }],
                cashu::P2pkOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::P2pkError::InsufficientSignatures)
        );
        assert_eq!(
            cashu::verify_p2pk_inputs(
                &[cashu::P2pkProofInput {
                    secret: &basic_secret,
                    signature: proof_c,
                    witness: Some(&wrong_witness),
                }],
                cashu::P2pkOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::P2pkError::InsufficientSignatures)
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
            cashu::verify_p2pk_inputs(
                &[cashu::P2pkProofInput {
                    secret: &multisig_secret,
                    signature: proof_c,
                    witness: Some(&duplicate_a_witness),
                }],
                cashu::P2pkOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::P2pkError::InsufficientSignatures)
        );

        let two_of_three = witness_json(&[signature_a, signature_b]);
        cashu::verify_p2pk_inputs(
            &[cashu::P2pkProofInput {
                secret: &multisig_secret,
                signature: proof_c,
                witness: Some(&two_of_three),
            }],
            cashu::P2pkOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        let refund_witness = witness_json(&[signature_refund]);
        assert_eq!(
            cashu::verify_p2pk_inputs(
                &[cashu::P2pkProofInput {
                    secret: &multisig_secret,
                    signature: proof_c,
                    witness: Some(&refund_witness),
                }],
                cashu::P2pkOperation::Swap { outputs: &[] },
                now + 60,
            ),
            Err(cashu::P2pkError::InsufficientSignatures)
        );
        cashu::verify_p2pk_inputs(
            &[cashu::P2pkProofInput {
                secret: &multisig_secret,
                signature: proof_c,
                witness: Some(&refund_witness),
            }],
            cashu::P2pkOperation::Swap { outputs: &[] },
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
        cashu::verify_p2pk_inputs(
            &[cashu::P2pkProofInput {
                secret: &expired_no_refund,
                signature: proof_c,
                witness: None,
            }],
            cashu::P2pkOperation::Swap { outputs: &[] },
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
            cashu::verify_p2pk_inputs(
                &[cashu::P2pkProofInput {
                    secret: &duplicate_x_secret,
                    signature: proof_c,
                    witness: None
                }],
                cashu::P2pkOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::P2pkError::MalformedSecret)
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
            cashu::verify_p2pk_inputs(
                &[cashu::P2pkProofInput {
                    secret: &duplicate_tag_secret,
                    signature: proof_c,
                    witness: None
                }],
                cashu::P2pkOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::P2pkError::MalformedSecret)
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
            cashu::verify_p2pk_inputs(
                &[cashu::P2pkProofInput {
                    secret: &leading_plus_secret,
                    signature: proof_c,
                    witness: None
                }],
                cashu::P2pkOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::P2pkError::MalformedSecret)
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
            cashu::verify_p2pk_inputs(
                &[cashu::P2pkProofInput {
                    secret: &refund_two_of_two,
                    signature: proof_c,
                    witness: Some(&one_refund_witness),
                }],
                cashu::P2pkOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::P2pkError::InsufficientSignatures)
        );
        let two_refund_witness = witness_json(&[refund_sig_1, refund_sig_2]);
        cashu::verify_p2pk_inputs(
            &[cashu::P2pkProofInput {
                secret: &refund_two_of_two,
                signature: proof_c,
                witness: Some(&two_refund_witness),
            }],
            cashu::P2pkOperation::Swap { outputs: &[] },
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
        cashu::verify_p2pk_inputs(
            &[cashu::P2pkProofInput {
                secret: &refund_one_of_two,
                signature: proof_c,
                witness: Some(&refund_one_sig),
            }],
            cashu::P2pkOperation::Swap { outputs: &[] },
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
        cashu::verify_p2pk_inputs(
            &[cashu::P2pkProofInput {
                secret: &exact_main_n_sigs,
                signature: proof_c,
                witness: Some(&exact_main_witness),
            }],
            cashu::P2pkOperation::Swap { outputs: &[] },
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
        ] {
            assert_eq!(
                cashu::verify_p2pk_inputs(
                    &[cashu::P2pkProofInput {
                        secret: &invalid_secret,
                        signature: proof_c,
                        witness: None,
                    }],
                    cashu::P2pkOperation::Swap { outputs: &[] },
                    now,
                ),
                Err(cashu::P2pkError::MalformedSecret),
                "{invalid_secret}"
            );
        }

        let max_tags: Vec<Vec<&str>> = (0..64).map(|_| vec!["unknown", "v"]).collect();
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
        cashu::verify_p2pk_inputs(
            &[cashu::P2pkProofInput {
                secret: &max_tags_secret,
                signature: proof_c,
                witness: Some(&max_tags_witness),
            }],
            cashu::P2pkOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        let over_max_tags: Vec<Vec<&str>> = (0..65).map(|_| vec!["unknown", "v"]).collect();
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
            cashu::verify_p2pk_inputs(
                &[cashu::P2pkProofInput {
                    secret: &over_max_tags_secret,
                    signature: proof_c,
                    witness: None,
                }],
                cashu::P2pkOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::P2pkError::MalformedSecret)
        );

        let mut max_tag_values = vec!["unknown"];
        max_tag_values.extend(std::iter::repeat_n("v", cashu::P2PK_KEYS_MAX));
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
        cashu::verify_p2pk_inputs(
            &[cashu::P2pkProofInput {
                secret: &max_tag_values_secret,
                signature: proof_c,
                witness: Some(&max_tag_values_witness),
            }],
            cashu::P2pkOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        let mut over_max_tag_values = vec!["unknown"];
        over_max_tag_values.extend(std::iter::repeat_n("v", cashu::P2PK_KEYS_MAX + 1));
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
            cashu::verify_p2pk_inputs(
                &[cashu::P2pkProofInput {
                    secret: &over_max_tag_values_secret,
                    signature: proof_c,
                    witness: None,
                }],
                cashu::P2pkOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::P2pkError::MalformedSecret)
        );

        let mut max_signatures = vec![valid_signature_a; cashu::P2PK_SIGNATURES_MAX];
        let max_witness = witness_json(&max_signatures);
        cashu::verify_p2pk_inputs(
            &[cashu::P2pkProofInput {
                secret: &basic_secret,
                signature: proof_c,
                witness: Some(&max_witness),
            }],
            cashu::P2pkOperation::Swap { outputs: &[] },
            now,
        )
        .unwrap();

        max_signatures.push(valid_signature_a);
        let over_max_witness = witness_json(&max_signatures);
        assert_eq!(
            cashu::verify_p2pk_inputs(
                &[cashu::P2pkProofInput {
                    secret: &basic_secret,
                    signature: proof_c,
                    witness: Some(&over_max_witness),
                }],
                cashu::P2pkOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::P2pkError::MalformedWitness)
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
            cashu::verify_p2pk_inputs(
                &[cashu::P2pkProofInput {
                    secret: &plus_locktime_secret,
                    signature: proof_c,
                    witness: None,
                }],
                cashu::P2pkOperation::Swap { outputs: &[] },
                now,
            ),
            Err(cashu::P2pkError::InsufficientSignatures)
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

        let outputs = [cashu::P2pkOutputInput { amount: 8, blinded_message: output_b1 }];
        let swap_message = format!(
            "{secret_1}{}{secret_2}{}8{}",
            proof_c1.to_hex(),
            proof_c2.to_hex(),
            output_b1.to_hex()
        );
        let swap_witness =
            witness_json(&[cashu::sign_schnorr_message(&secret_a, swap_message.as_bytes())]);
        cashu::verify_p2pk_inputs(
            &[
                cashu::P2pkProofInput {
                    secret: &secret_1,
                    signature: proof_c1,
                    witness: Some(&swap_witness),
                },
                cashu::P2pkProofInput { secret: &secret_2, signature: proof_c2, witness: None },
            ],
            cashu::P2pkOperation::Swap { outputs: &outputs },
            now,
        )
        .unwrap();

        assert_eq!(
            cashu::verify_p2pk_inputs(
                &[
                    cashu::P2pkProofInput {
                        secret: &secret_1,
                        signature: proof_c1,
                        witness: Some(&swap_witness),
                    },
                    cashu::P2pkProofInput {
                        secret: "plain-secret",
                        signature: proof_c2,
                        witness: None
                    },
                ],
                cashu::P2pkOperation::Swap { outputs: &outputs },
                now,
            ),
            Err(cashu::P2pkError::SignatureFlagMismatch)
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
            cashu::verify_p2pk_inputs(
                &[
                    cashu::P2pkProofInput {
                        secret: &secret_1,
                        signature: proof_c1,
                        witness: Some(&swap_witness),
                    },
                    cashu::P2pkProofInput {
                        secret: &different_data_sig_all,
                        signature: proof_c2,
                        witness: None,
                    },
                ],
                cashu::P2pkOperation::Swap { outputs: &outputs },
                now,
            ),
            Err(cashu::P2pkError::SignatureFlagMismatch)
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
            cashu::verify_p2pk_inputs(
                &[
                    cashu::P2pkProofInput {
                        secret: &secret_1,
                        signature: proof_c1,
                        witness: Some(&swap_witness),
                    },
                    cashu::P2pkProofInput {
                        secret: &different_tags_sig_all,
                        signature: proof_c2,
                        witness: None,
                    },
                ],
                cashu::P2pkOperation::Swap { outputs: &outputs },
                now,
            ),
            Err(cashu::P2pkError::SignatureFlagMismatch)
        );

        let quote_id = "019e6d5a-2347-7000-8afa-051ae571f334";
        let melt_outputs = [cashu::P2pkOutputInput { amount: 0, blinded_message: output_b1 }];
        let melt_message =
            format!("{secret_1}{}0{}{quote_id}", proof_c1.to_hex(), output_b1.to_hex());
        let melt_witness =
            witness_json(&[cashu::sign_schnorr_message(&secret_a, melt_message.as_bytes())]);
        cashu::verify_p2pk_inputs(
            &[cashu::P2pkProofInput {
                secret: &secret_1,
                signature: proof_c1,
                witness: Some(&melt_witness),
            }],
            cashu::P2pkOperation::Melt { outputs: &melt_outputs, quote_id },
            now,
        )
        .unwrap();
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
}

let code = totp::RecoveryCode::generate().unwrap();
drop(format!("{code:?}"));

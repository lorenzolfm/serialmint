use seal::{Ciphertext, Regular, Seal, SealError, Sensitive};

fn seal(cipher: &impl Seal) -> Result<(Ciphertext<Sensitive>, Ciphertext<Regular>), SealError> {
    let (secret, note): (Ciphertext<Sensitive>, Ciphertext<Regular>) =
        cipher.seal(&("a secret", "a note"))?;
    Ok((note, secret))
}

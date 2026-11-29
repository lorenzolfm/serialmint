#[cfg(doctest)]
mod doctests;
#[cfg(feature = "testing")]
pub mod testing;

use ctutils::CtSelect as _;
use hmac::Mac as _;

pub const SECRET_BYTES: usize = 20;
pub const DIGITS: usize = 6;
pub const STEP_SECONDS: u64 = 30;
pub const RECOVERY_CODES: usize = 10;
pub const RECOVERY_CODE_BYTES: usize = 10;
pub const RECOVERY_CODE_CHARACTERS: usize = 16;
pub const RECOVERY_CODE_GROUP: usize = 4;
pub const RECOVERY_CODE_TEXT_BYTES: usize =
    RECOVERY_CODE_CHARACTERS + RECOVERY_CODE_CHARACTERS / RECOVERY_CODE_GROUP - 1;

const MODULUS: u32 = 1_000_000;
const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const CHARACTER_BITS: u32 = 5;
const GROUP_BYTES: usize = 5;
const GROUP_CHARACTERS: usize = 8;
const SECRET_CHARACTERS: usize = SECRET_BYTES / GROUP_BYTES * GROUP_CHARACTERS;
const MAC_BYTES: usize = 20;

const _: () = assert!(MODULUS == 10_u32.pow(6));
const _: () = assert!(DIGITS == 6);
const _: () = assert!(ALPHABET.len() == 1 << CHARACTER_BITS);
const _: () = assert!(GROUP_BYTES * 8 == GROUP_CHARACTERS * 5);
const _: () = assert!(SECRET_BYTES.is_multiple_of(GROUP_BYTES));
const _: () = assert!(RECOVERY_CODE_BYTES.is_multiple_of(GROUP_BYTES));
const _: () =
    assert!(RECOVERY_CODE_CHARACTERS == RECOVERY_CODE_BYTES / GROUP_BYTES * GROUP_CHARACTERS);
const _: () = assert!(RECOVERY_CODE_CHARACTERS.is_multiple_of(RECOVERY_CODE_GROUP));
const _: () = assert!(RECOVERY_CODE_BYTES * 8 == 80);
const _: () = assert!(RECOVERY_CODE_TEXT_BYTES == 19);
const _: () = assert!(SECRET_CHARACTERS == 32);

const fn wipes<T: zeroize::ZeroizeOnDrop>(_: &T) {}

#[derive(Debug)]
pub struct GenerateError(pub getrandom::Error);

impl std::fmt::Display for GenerateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "the OS's RNG gave no TOTP secret or recovery code: {}", self.0)
    }
}

impl std::error::Error for GenerateError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotASecret(pub usize);

impl std::fmt::Display for NotASecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "a TOTP secret is {SECRET_BYTES} bytes, where {} were given", self.0)
    }
}

impl std::error::Error for NotASecret {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Step(u64);

impl Step {
    #[must_use]
    pub const fn new(step: u64) -> Self {
        Self(step)
    }

    #[must_use]
    pub fn at(unix_seconds: i64) -> Option<Self> {
        let Ok(seconds) = u64::try_from(unix_seconds) else {
            return None;
        };
        Some(Self(seconds / STEP_SECONDS))
    }

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

pub struct Secret(Box<zeroize::Zeroizing<[u8; SECRET_BYTES]>>);

impl zeroize::ZeroizeOnDrop for Secret {}

const _: fn(&Secret) = |secret| wipes(&*secret.0);
const _: () = assert!(size_of::<Secret>() == size_of::<usize>());

impl Secret {
    pub fn generate() -> Result<Self, GenerateError> {
        let mut bytes = Box::new(zeroize::Zeroizing::new([0; SECRET_BYTES]));
        getrandom::fill(&mut **bytes).map_err(GenerateError)?;
        Ok(Self(bytes))
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, NotASecret> {
        if bytes.len() != SECRET_BYTES {
            return Err(NotASecret(bytes.len()));
        }
        let mut secret = Box::new(zeroize::Zeroizing::new([0; SECRET_BYTES]));
        secret.copy_from_slice(bytes);
        Ok(Self(secret))
    }

    #[must_use]
    pub fn expose(&self) -> &[u8; SECRET_BYTES] {
        &self.0
    }

    #[must_use]
    pub fn uri(&self, issuer: &str, account: &str) -> zeroize::Zeroizing<String> {
        assert!(!issuer.is_empty(), "an issuer is named");
        assert!(!issuer.contains(':'), "{issuer}: an issuer has no ':', which splits a label");
        let capacity = URI_FIXED_BYTES
            + 2 * percent_encoded_bytes(issuer)
            + percent_encoded_bytes(account)
            + SECRET_CHARACTERS;
        let mut uri = zeroize::Zeroizing::new(String::with_capacity(capacity));
        uri.push_str("otpauth://totp/");
        percent_encode(issuer, &mut uri);
        uri.push(':');
        percent_encode(account, &mut uri);
        uri.push_str("?secret=");
        base32(&**self.0, &mut uri);
        uri.push_str("&issuer=");
        percent_encode(issuer, &mut uri);
        uri.push_str("&algorithm=SHA1&digits=6&period=30");
        assert_eq!(uri.len(), capacity, "the URI is as long as it was counted");
        assert_eq!(uri.capacity(), capacity, "the URI is written where it was made");
        uri
    }

    #[must_use]
    pub fn matched(&self, code: &Code, now: Step) -> Option<Step> {
        assert!(now.0 >= 1, "a step is taken one either side");
        assert!(now.0 < u64::MAX, "a step is taken one either side");
        let mut found = ctutils::Choice::FALSE;
        let mut matched = 0;
        for step in [now.0 - 1, now.0, now.0 + 1] {
            let equal = ctutils::Choice::from_u32_eq(self.code_at(step), **code.0);
            matched = matched.ct_select(&step, equal);
            found |= equal;
        }
        if found.to_bool() {
            assert!(matched.abs_diff(now.0) <= 1, "{matched}: a step one either side of now");
        }
        found.to_bool().then_some(Step(matched))
    }

    fn code_at(&self, step: u64) -> u32 {
        let mut mac = <hmac::Hmac<sha1::Sha1> as hmac::KeyInit>::new_from_slice(&**self.0)
            .unwrap_or_else(|_| unreachable!("HMAC takes a key of any length"));
        mac.update(&step.to_be_bytes());
        let digest = zeroize::Zeroizing::new(<[u8; MAC_BYTES]>::from(mac.finalize().into_bytes()));
        let offset = usize::from(digest[MAC_BYTES - 1] & 0x0f);
        let bytes =
            [digest[offset] & 0x7f, digest[offset + 1], digest[offset + 2], digest[offset + 3]];
        let code = u32::from_be_bytes(bytes) % MODULUS;
        assert!(code < MODULUS);
        code
    }
}

const URI_FIXED_BYTES: usize =
    "otpauth://totp/:?secret=&issuer=&algorithm=SHA1&digits=6&period=30".len();
const PERCENT_BYTES: usize = 3;

fn unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-._~@".contains(&byte)
}

fn percent_encoded_bytes(text: &str) -> usize {
    text.bytes().map(|byte| if unreserved(byte) { 1 } else { PERCENT_BYTES }).sum()
}

fn percent_encode(text: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in text.bytes() {
        if unreserved(byte) {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
}

fn base32(bytes: &[u8], out: &mut String) {
    let (groups, rest) = bytes.as_chunks::<GROUP_BYTES>();
    assert!(rest.is_empty(), "{} bytes: whole groups of 5", bytes.len());
    for group in groups {
        let mut wide = zeroize::Zeroizing::new([0; 8]);
        wide[3..].copy_from_slice(group);
        let bits = zeroize::Zeroizing::new(u64::from_be_bytes(*wide));
        for index in (0..GROUP_CHARACTERS).rev() {
            let shift =
                u32::try_from(index).unwrap_or_else(|_| unreachable!("{index}")) * CHARACTER_BITS;
            let value =
                usize::try_from((*bits >> shift) & 0x1f).unwrap_or_else(|_| unreachable!("5 bits"));
            out.push(char::from(ALPHABET[value]));
        }
    }
}

fn base32_value(character: u8) -> Option<u64> {
    let upper = character.to_ascii_uppercase();
    let index = ALPHABET.iter().position(|&letter| letter == upper)?;
    Some(u64::try_from(index).unwrap_or_else(|_| unreachable!("{index}: one of 32")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotACode;

impl std::fmt::Display for NotACode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "a TOTP code is {DIGITS} digits")
    }
}

impl std::error::Error for NotACode {}

pub struct Code(Box<zeroize::Zeroizing<u32>>);

impl zeroize::ZeroizeOnDrop for Code {}

const _: fn(&Code) = |code| wipes(&*code.0);
const _: () = assert!(size_of::<Code>() == size_of::<usize>());

impl Code {
    pub fn from_text(text: &str) -> Result<Self, NotACode> {
        if text.len() != DIGITS || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(NotACode);
        }
        let mut code = Box::new(zeroize::Zeroizing::new(0));
        for byte in text.bytes() {
            **code = **code * 10 + u32::from(byte - b'0');
        }
        assert!(**code < MODULUS);
        Ok(Self(code))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotARecoveryCode;

impl std::fmt::Display for NotARecoveryCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "a recovery code is {RECOVERY_CODE_CHARACTERS} letters and digits 2 to 7, in groups of \
             {RECOVERY_CODE_GROUP} split by '-'"
        )
    }
}

impl std::error::Error for NotARecoveryCode {}

pub struct RecoveryCode(Box<zeroize::Zeroizing<[u8; RECOVERY_CODE_BYTES]>>);

impl zeroize::ZeroizeOnDrop for RecoveryCode {}

const _: fn(&RecoveryCode) = |code| wipes(&*code.0);
const _: () = assert!(size_of::<RecoveryCode>() == size_of::<usize>());

impl RecoveryCode {
    pub fn generate_all() -> Result<[Self; RECOVERY_CODES], GenerateError> {
        let mut bytes = zeroize::Zeroizing::new([[0; RECOVERY_CODE_BYTES]; RECOVERY_CODES]);
        getrandom::fill(bytes.as_flattened_mut()).map_err(GenerateError)?;
        Ok(std::array::from_fn(|index| {
            let mut code = Box::new(zeroize::Zeroizing::new([0; RECOVERY_CODE_BYTES]));
            code.copy_from_slice(&bytes[index]);
            Self(code)
        }))
    }

    pub fn from_text(text: &str) -> Result<Self, NotARecoveryCode> {
        let grouped = text.len() == RECOVERY_CODE_TEXT_BYTES;
        if !grouped && text.len() != RECOVERY_CODE_CHARACTERS {
            return Err(NotARecoveryCode);
        }
        let mut bits = zeroize::Zeroizing::new(0_u128);
        let mut characters = 0;
        for (index, byte) in text.bytes().enumerate() {
            let split = grouped && index % (RECOVERY_CODE_GROUP + 1) == RECOVERY_CODE_GROUP;
            if split {
                if byte != b'-' {
                    return Err(NotARecoveryCode);
                }
                continue;
            }
            let value = base32_value(byte).ok_or(NotARecoveryCode)?;
            *bits = (*bits << CHARACTER_BITS) + u128::from(value);
            characters += 1;
        }
        assert_eq!(characters, RECOVERY_CODE_CHARACTERS);
        let mut code = Box::new(zeroize::Zeroizing::new([0; RECOVERY_CODE_BYTES]));
        let wide = zeroize::Zeroizing::new(bits.to_be_bytes());
        code.copy_from_slice(&wide[wide.len() - RECOVERY_CODE_BYTES..]);
        assert!(wide[..wide.len() - RECOVERY_CODE_BYTES].iter().all(|&byte| byte == 0));
        Ok(Self(code))
    }

    #[must_use]
    pub fn to_text(&self) -> zeroize::Zeroizing<String> {
        let mut characters =
            zeroize::Zeroizing::new(String::with_capacity(RECOVERY_CODE_CHARACTERS));
        base32(&**self.0, &mut characters);
        assert_eq!(characters.len(), RECOVERY_CODE_CHARACTERS);
        let mut text = zeroize::Zeroizing::new(String::with_capacity(RECOVERY_CODE_TEXT_BYTES));
        for (index, character) in characters.chars().enumerate() {
            if index > 0 && index % RECOVERY_CODE_GROUP == 0 {
                text.push('-');
            }
            text.push(character);
        }
        assert_eq!(text.len(), RECOVERY_CODE_TEXT_BYTES);
        assert_eq!(text.capacity(), RECOVERY_CODE_TEXT_BYTES);
        text
    }

    #[must_use]
    pub fn expose(&self) -> &[u8; RECOVERY_CODE_BYTES] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    const RFC_6238_SECRET: &[u8; 20] = b"12345678901234567890";

    fn secret() -> crate::Secret {
        crate::Secret::from_bytes(RFC_6238_SECRET).unwrap()
    }

    fn code(text: &str) -> crate::Code {
        crate::Code::from_text(text).unwrap()
    }

    #[test]
    fn a_code_is_rfc_6238_s_sha1_vector_cut_to_its_last_six_digits() {
        let vectors = [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ];
        for (unix_seconds, expected) in vectors {
            let step = crate::Step::at(unix_seconds).unwrap();

            let matched = secret().matched(&code(expected), step);

            assert_eq!(matched, Some(step), "{unix_seconds}");
            assert_eq!(secret().code_at(step.get()), expected.parse::<u32>().unwrap());
        }
    }

    #[test]
    fn a_code_matches_its_step_and_one_either_side_and_says_which() {
        let at = crate::Step::at(1_111_111_111).unwrap();
        let code_at = |step: u64| format!("{:06}", secret().code_at(step));

        for offset in [-1_i64, 0, 1] {
            let step = at.get().checked_add_signed(offset).unwrap();
            assert_eq!(secret().matched(&code(&code_at(step)), at), Some(crate::Step::new(step)));
        }
        for offset in [-3_i64, -2, 2, 3] {
            let step = at.get().checked_add_signed(offset).unwrap();
            assert_eq!(secret().matched(&code(&code_at(step)), at), None, "{offset}");
        }
        let other = crate::Secret::from_bytes(&[7; 20]).unwrap();
        assert_eq!(other.matched(&code(&code_at(at.get())), at), None);
    }

    #[test]
    fn a_step_is_30_seconds_from_the_epoch() {
        assert_eq!(crate::Step::at(0), Some(crate::Step::new(0)));
        assert_eq!(crate::Step::at(29), Some(crate::Step::new(0)));
        assert_eq!(crate::Step::at(30), Some(crate::Step::new(1)));
        assert_eq!(crate::Step::at(59), Some(crate::Step::new(1)));
        assert_eq!(crate::Step::at(60), Some(crate::Step::new(2)));
        assert_eq!(crate::Step::at(-1), None);
        assert_eq!(
            crate::Step::at(i64::MAX).map(crate::Step::get),
            Some(u64::try_from(i64::MAX).unwrap() / 30)
        );
    }

    #[test]
    fn a_code_is_six_ascii_digits_and_nothing_else() {
        for text in ["000000", "999999", "012345"] {
            assert_eq!(**code(text).0, text.parse::<u32>().unwrap(), "{text}");
        }
        for text in [
            "",
            "12345",
            "1234567",
            "12345a",
            " 12345",
            "12345 ",
            "+12345",
            "-12345",
            "１２３４５６",
        ] {
            assert!(crate::Code::from_text(text).is_err(), "{text}");
        }
        assert_eq!(crate::NotACode.to_string(), "a TOTP code is 6 digits");
    }

    #[test]
    fn a_secret_is_20_bytes_and_its_uri_names_it_in_base32_with_the_rfc_s_defaults() {
        let uri = secret().uri("cashu-mint", "admin@example.com");

        assert_eq!(
            uri.as_str(),
            "otpauth://totp/cashu-mint:admin@example.com?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ\
             &issuer=cashu-mint&algorithm=SHA1&digits=6&period=30"
        );
        let odd = secret().uri("a b", "a+b%c&d?e:f/g#h@i.j");
        assert_eq!(
            odd.as_str(),
            "otpauth://totp/a%20b:a%2Bb%25c%26d%3Fe%3Af%2Fg%23h@i.j?secret=\
             GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=a%20b&algorithm=SHA1&digits=6&period=30"
        );
        for length in [0, 19, 21] {
            let refused = crate::Secret::from_bytes(&vec![1; length]).err();
            assert_eq!(refused, Some(crate::NotASecret(length)));
        }
        assert_eq!(
            crate::NotASecret(19).to_string(),
            "a TOTP secret is 20 bytes, where 19 were given"
        );
        let generated = crate::Secret::generate().unwrap();
        assert_ne!(generated.expose(), crate::Secret::generate().unwrap().expose());
    }

    #[test]
    fn a_uri_s_secret_reads_back_and_its_codes_are_the_secret_s() {
        let secret = crate::Secret::generate().unwrap();
        let uri = secret.uri("cashu-mint", "admin@example.com");

        let read = crate::testing::secret_of_uri(&uri);

        assert_eq!(read.expose(), secret.expose());
        let step = crate::Step::at(1_111_111_111).unwrap();
        let code = crate::testing::code(&read, step);
        assert_eq!(secret.matched(&code, step), Some(step));
        let text = crate::testing::code_text(&read, step);
        assert_eq!(secret.matched(&crate::Code::from_text(&text).unwrap(), step), Some(step));
    }

    #[test]
    fn base32_is_rfc_4648_s_alphabet() {
        let mut text = String::new();
        crate::base32(b"fooba", &mut text);
        assert_eq!(text, "MZXW6YTB");
        text.clear();
        crate::base32(&[0xff; 5], &mut text);
        assert_eq!(text, "77777777");
        text.clear();
        crate::base32(&[0; 10], &mut text);
        assert_eq!(text, "AAAAAAAAAAAAAAAA");
    }

    #[test]
    fn a_recovery_code_is_16_base32_characters_in_groups_of_four_and_reads_back() {
        let codes = crate::RecoveryCode::generate_all().unwrap();
        let code = &codes[0];
        let text = code.to_text();

        assert_eq!(text.len(), 19);
        assert!(text.split('-').all(|group| group.len() == 4), "{}", text.as_str());
        let again = crate::RecoveryCode::from_text(&text).unwrap();
        assert_eq!(again.expose(), code.expose());
        let lower = crate::RecoveryCode::from_text(&text.to_lowercase()).unwrap();
        assert_eq!(lower.expose(), code.expose());
        let joined = crate::RecoveryCode::from_text(&text.replace('-', "")).unwrap();
        assert_eq!(joined.expose(), code.expose());
        let distinct: std::collections::HashSet<_> =
            codes.iter().map(|code| *code.expose()).collect();
        assert_eq!(distinct.len(), crate::RECOVERY_CODES);

        let known = crate::RecoveryCode::from_text("MZXW-6YTB-MZXW-6YTB").unwrap();
        assert_eq!(known.expose(), b"foobafooba");
        assert_eq!(known.to_text().as_str(), "MZXW-6YTB-MZXW-6YTB");
        let refused = [
            "",
            "MZXW-6YTB-MZXW-6YT",
            "MZXW-6YTB-MZXW-6YTBA",
            "MZXW6YTB-MZXW-6YTB-",
            "MZXW_6YTB_MZXW_6YTB",
            "MZXW-6YTB-MZXW-6YT1",
            "MZXW-6YTB-MZXW-6YT0",
            "MZXW-6YTB-MZXW-6YT8",
            "MZXW6YTBMZXW6YT9",
            "MZXW6YTBMZXW6YT=",
            "-MZX-W6YT-BMZX-W6YTB",
        ];
        for text in refused {
            assert!(crate::RecoveryCode::from_text(text).is_err(), "{text}");
        }
        assert_eq!(
            crate::NotARecoveryCode.to_string(),
            "a recovery code is 16 letters and digits 2 to 7, in groups of 4 split by '-'"
        );
    }
}

use base64::Engine as _;

pub(crate) const TOKEN_BYTES: usize = 32;

pub(crate) const SECRET_TEXT_BYTES: usize = 43;

const _: () = assert!(SECRET_TEXT_BYTES == (TOKEN_BYTES * 4).div_ceil(3));

pub(crate) type TokenBytes = [u8; TOKEN_BYTES];

pub(crate) const fn wipes<T: zeroize::ZeroizeOnDrop>(_: &T) {}

pub(crate) fn generate() -> Result<Box<zeroize::Zeroizing<TokenBytes>>, getrandom::Error> {
    let mut bytes = Box::new(zeroize::Zeroizing::new([0; TOKEN_BYTES]));
    getrandom::fill(&mut **bytes)?;
    Ok(bytes)
}

pub(crate) fn decode(prefix: &str, text: &str) -> Option<Box<zeroize::Zeroizing<TokenBytes>>> {
    let secret = text.strip_prefix(prefix)?;
    if secret.len() != SECRET_TEXT_BYTES {
        return None;
    }
    let mut bytes = Box::new(zeroize::Zeroizing::new([0; TOKEN_BYTES]));
    let decoded =
        base64::engine::general_purpose::URL_SAFE_NO_PAD.decode_slice(secret, &mut **bytes).ok()?;
    assert_eq!(decoded, TOKEN_BYTES, "a token's text is whole");
    Some(bytes)
}

pub(crate) fn encode(prefix: &str, bytes: &TokenBytes) -> zeroize::Zeroizing<String> {
    let capacity = prefix.len() + SECRET_TEXT_BYTES;
    let mut text = zeroize::Zeroizing::new(String::with_capacity(capacity));
    text.push_str(prefix);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode_string(bytes.as_slice(), &mut text);
    assert_eq!(text.len(), capacity);
    assert_eq!(text.capacity(), capacity);
    text
}

macro_rules! bearer_token {
    (
        prefix: $prefix:expr,
        $(generate: $generate_vis:vis,)?
        not_a_token: $not_a_token:literal,
        digest: $digest:ty $(,)?
    ) => {
        pub const TOKEN_TEXT_BYTES: usize =
            $prefix.len() + crate::bearer_token::SECRET_TEXT_BYTES;

        pub struct Token(Box<zeroize::Zeroizing<crate::bearer_token::TokenBytes>>);

        impl zeroize::ZeroizeOnDrop for Token {}

        const _: fn(&Token) = |token| crate::bearer_token::wipes(&*token.0);
        const _: () = assert!(size_of::<Token>() == size_of::<usize>());

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct NotAToken;

        impl std::fmt::Display for NotAToken {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str($not_a_token)
            }
        }

        impl std::error::Error for NotAToken {}

        impl Token {
            $($generate_vis)? fn generate() -> Result<Self, getrandom::Error> {
                crate::bearer_token::generate().map(Self)
            }

            pub fn from_text(text: &str) -> Result<Self, NotAToken> {
                crate::bearer_token::decode($prefix, text).map(Self).ok_or(NotAToken)
            }

            #[must_use]
            pub fn to_text(&self) -> zeroize::Zeroizing<String> {
                crate::bearer_token::encode($prefix, &self.0)
            }

            pub(crate) fn digest(&self) -> $digest {
                <$digest>::digest(&self.0)
            }
        }
    };
}

pub(crate) use bearer_token;

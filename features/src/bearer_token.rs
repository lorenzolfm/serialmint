use base64::Engine as _;

pub(crate) const TOKEN_BYTES: usize = 32;

pub(crate) const SECRET_TEXT_BYTES: usize = 43;

const _: () = assert!(SECRET_TEXT_BYTES == (TOKEN_BYTES * 4).div_ceil(3));

pub(crate) type TokenBytes = [u8; TOKEN_BYTES];

pub(crate) const fn wipes<T: zeroize::ZeroizeOnDrop>(_: &T) {}

#[derive(Clone, Copy)]
pub(crate) struct Prefix(&'static str);

impl Prefix {
    pub(crate) const fn new(text: &'static str) -> Self {
        assert!(!text.is_empty(), "a token prefix is non-empty");
        assert!(text.is_ascii(), "a token prefix is ASCII");
        Self(text)
    }

    pub(crate) const fn as_str(self) -> &'static str {
        self.0
    }
}

pub(crate) const fn token_text_bytes(prefix: Option<Prefix>) -> usize {
    match prefix {
        Some(prefix) => prefix.as_str().len() + SECRET_TEXT_BYTES,
        None => SECRET_TEXT_BYTES,
    }
}

pub(crate) fn format_not_a_token(
    formatter: &mut std::fmt::Formatter<'_>,
    label: &str,
    prefix: Option<Prefix>,
) -> std::fmt::Result {
    match prefix {
        Some(prefix) => write!(
            formatter,
            "{label} is '{}' and {SECRET_TEXT_BYTES} characters of unpadded base64url",
            prefix.as_str(),
        ),
        None => {
            write!(formatter, "{label} is {SECRET_TEXT_BYTES} characters of unpadded base64url")
        },
    }
}

pub(crate) fn generate() -> Result<Box<zeroize::Zeroizing<TokenBytes>>, getrandom::Error> {
    let mut bytes = Box::new(zeroize::Zeroizing::new([0; TOKEN_BYTES]));
    getrandom::fill(&mut **bytes)?;
    Ok(bytes)
}

pub(crate) fn decode(
    prefix: Option<Prefix>,
    text: &str,
) -> Option<Box<zeroize::Zeroizing<TokenBytes>>> {
    let secret = match prefix {
        Some(prefix) => text.strip_prefix(prefix.as_str())?,
        None => text,
    };
    if secret.len() != SECRET_TEXT_BYTES {
        return None;
    }
    let mut bytes = Box::new(zeroize::Zeroizing::new([0; TOKEN_BYTES]));
    let decoded = match base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode_slice(secret, &mut **bytes)
    {
        Ok(decoded) => decoded,
        Err(base64::DecodeSliceError::DecodeError(_)) => return None,
        Err(base64::DecodeSliceError::OutputSliceTooSmall) => {
            unreachable!("{SECRET_TEXT_BYTES} base64url bytes fit in {TOKEN_BYTES} decoded bytes")
        },
    };
    assert_eq!(decoded, TOKEN_BYTES, "a token's text is whole");
    Some(bytes)
}

pub(crate) fn encode(prefix: Option<Prefix>, bytes: &TokenBytes) -> zeroize::Zeroizing<String> {
    let capacity = token_text_bytes(prefix);
    let mut text = zeroize::Zeroizing::new(String::with_capacity(capacity));
    if let Some(prefix) = prefix {
        text.push_str(prefix.as_str());
    }
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode_string(bytes.as_slice(), &mut text);
    assert_eq!(text.len(), capacity);
    assert_eq!(text.capacity(), capacity);
    text
}

macro_rules! bearer_token {
    (@prefix) => {
        None
    };
    (@prefix $prefix:expr) => {
        Some(crate::bearer_token::Prefix::new($prefix))
    };
    (
        $(prefix: $prefix:expr,)?
        $(generate: $generate_vis:vis,)?
        label: $label:literal,
        digest: $digest:ty $(,)?
    ) => {
        pub const TOKEN_TEXT_BYTES: usize = crate::bearer_token::token_text_bytes(Token::PREFIX);

        const _: () = assert!(!$label.is_empty(), "a token label is non-empty");

        pub struct Token(Box<zeroize::Zeroizing<crate::bearer_token::TokenBytes>>);

        impl zeroize::ZeroizeOnDrop for Token {}

        const _: fn(&Token) = |token| crate::bearer_token::wipes(&*token.0);
        const _: () = assert!(size_of::<Token>() == size_of::<usize>());

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct NotAToken;

        impl std::fmt::Display for NotAToken {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                crate::bearer_token::format_not_a_token(formatter, $label, Token::PREFIX)
            }
        }

        impl std::error::Error for NotAToken {}

        impl Token {
            const PREFIX: Option<crate::bearer_token::Prefix> =
                crate::bearer_token::bearer_token!(@prefix $($prefix)?);

            $($generate_vis)? fn generate() -> Result<Self, getrandom::Error> {
                crate::bearer_token::generate().map(Self)
            }

            pub fn from_text(text: &str) -> Result<Self, NotAToken> {
                crate::bearer_token::decode(Self::PREFIX, text).map(Self).ok_or(NotAToken)
            }

            #[must_use]
            pub fn to_text(&self) -> zeroize::Zeroizing<String> {
                crate::bearer_token::encode(Self::PREFIX, &self.0)
            }

            pub(crate) fn digest(&self) -> $digest {
                <$digest>::digest(&self.0)
            }
        }
    };
}

pub(crate) use bearer_token;

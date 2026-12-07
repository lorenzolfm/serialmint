pub const UNIT_BYTES_MAX: usize = 16;

const _: () = assert!(UNIT_BYTES_MAX >= 1);
const _: () = assert!(UNIT_BYTES_MAX <= 255);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidUnit;

impl std::fmt::Display for InvalidUnit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "unit must be 1 to {UNIT_BYTES_MAX} lowercase ASCII alphanumeric characters"
        )
    }
}

impl std::error::Error for InvalidUnit {}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Unit {
    bytes: [u8; UNIT_BYTES_MAX],
    length: u8,
}

impl Unit {
    pub fn parse(text: &str) -> Result<Self, InvalidUnit> {
        let raw = text.as_bytes();
        if raw.is_empty() || raw.len() > UNIT_BYTES_MAX {
            return Err(InvalidUnit);
        }
        if !raw.iter().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit()) {
            return Err(InvalidUnit);
        }
        let mut bytes = [0_u8; UNIT_BYTES_MAX];
        bytes[..raw.len()].copy_from_slice(raw);
        let length = u8::try_from(raw.len())
            .unwrap_or_else(|_| unreachable!("unit length is at most UNIT_BYTES_MAX"));
        Ok(Self { bytes, length })
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        let length = usize::from(self.length);
        assert!(length >= 1);
        assert!(length <= UNIT_BYTES_MAX);
        &self.bytes[..length]
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(self.as_bytes())
            .unwrap_or_else(|_| unreachable!("Unit holds ASCII bytes only"))
    }
}

impl std::str::FromStr for Unit {
    type Err = InvalidUnit;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse(text)
    }
}

impl std::fmt::Display for Unit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl std::fmt::Debug for Unit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.as_str(), formatter)
    }
}

impl PartialOrd for Unit {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Unit {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.as_str().cmp(other.as_str())
    }
}

pub use database::queries::operational_controls::MOTD_BYTES_MAX;
pub use database::queries::operational_controls::Motd;
pub use database::queries::operational_controls::MotdError;

pub const NAME_BYTES_MAX: usize = 64;
pub const DESCRIPTION_BYTES_MAX: usize = 256;
pub const DESCRIPTION_LONG_BYTES_MAX: usize = 4096;
pub const URL_BYTES_MAX: usize = 2048;
pub const URLS_MAX: usize = 8;
pub const CONTACTS_MAX: usize = 8;
pub const CONTACT_METHOD_BYTES_MAX: usize = 32;
pub const CONTACT_INFO_BYTES_MAX: usize = 256;

const _: () = {
    let bytes = crate::SERVICE_NAME.as_bytes();
    assert!(!bytes.is_empty(), "empty service name");
    assert!(bytes.len() <= NAME_BYTES_MAX, "service name past bound");
    assert!(crate::SERVICE_NAME.is_ascii(), "non-ASCII service name");
    let mut index = 0;
    while index < bytes.len() {
        assert!(!bytes[index].is_ascii_control(), "control character in service name");
        index += 1;
    }
    assert!(index == bytes.len(), "unchecked bytes in service name");
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InfoError {
    Empty,
    Long { bytes: usize, bytes_max: usize },
    Control,
    NotHttpUrl,
    TooMany { count: usize, count_max: usize },
    Repeated,
    NotMethodAndInfo,
    Method,
}

impl std::fmt::Display for InfoError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => formatter.write_str("empty"),
            Self::Long { bytes, bytes_max } => {
                write!(formatter, "{bytes} bytes, and at most {bytes_max} are shown")
            },
            Self::Control => formatter.write_str("a control character, which a wallet can't show"),
            Self::NotHttpUrl => formatter
                .write_str("not an ASCII http:// or https:// URL with a host and no credential"),
            Self::TooMany { count, count_max } => {
                write!(formatter, "{count} entries, and at most {count_max} are shown")
            },
            Self::Repeated => formatter.write_str("an entry given twice"),
            Self::NotMethodAndInfo => {
                formatter.write_str("each entry is method:info, between commas")
            },
            Self::Method => write!(
                formatter,
                "a contact method is a-z, 0-9, - and _, at most {CONTACT_METHOD_BYTES_MAX} bytes"
            ),
        }
    }
}

impl std::error::Error for InfoError {}

#[derive(Clone, Copy)]
enum LineBreaks {
    Forbidden,
    LineFeedOnly,
}

fn character_allowed(character: char, line_breaks: LineBreaks) -> bool {
    if !character.is_control() {
        return true;
    }
    match line_breaks {
        LineBreaks::Forbidden => false,
        LineBreaks::LineFeedOnly => character == '\n',
    }
}

fn text(value: &str, bytes_max: usize, line_breaks: LineBreaks) -> Result<&str, InfoError> {
    assert!(bytes_max > 0, "text bound is zero");
    if value.is_empty() {
        return Err(InfoError::Empty);
    }
    if value.len() > bytes_max {
        return Err(InfoError::Long { bytes: value.len(), bytes_max });
    }
    if !value.chars().all(|character| character_allowed(character, line_breaks)) {
        return Err(InfoError::Control);
    }
    assert!(!value.is_empty(), "empty text");
    assert!(value.len() <= bytes_max, "{} bytes, past {bytes_max}", value.len());
    Ok(value)
}

fn entries(value: &str, count_max: usize) -> Result<std::str::Split<'_, char>, InfoError> {
    let count = value.split(',').count();
    if count > count_max {
        return Err(InfoError::TooMany { count, count_max });
    }
    Ok(value.split(','))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text<const BYTES_MAX: usize, const MULTILINE: bool = false>(String);

pub type Name = Text<NAME_BYTES_MAX>;
pub type Description = Text<DESCRIPTION_BYTES_MAX>;
pub type DescriptionLong = Text<DESCRIPTION_LONG_BYTES_MAX, true>;

impl<const BYTES_MAX: usize, const MULTILINE: bool> Text<BYTES_MAX, MULTILINE> {
    #[must_use]
    pub fn as_str(&self) -> &str {
        const {
            assert!(BYTES_MAX > 0, "text bound is zero");
        }
        assert!(!self.0.is_empty(), "empty text");
        assert!(self.0.len() <= BYTES_MAX, "{} bytes, past {BYTES_MAX}", self.0.len());
        &self.0
    }
}

impl<const BYTES_MAX: usize, const MULTILINE: bool> std::str::FromStr
    for Text<BYTES_MAX, MULTILINE>
{
    type Err = InfoError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        const {
            assert!(BYTES_MAX > 0, "text bound is zero");
        }
        let line_breaks = if MULTILINE { LineBreaks::LineFeedOnly } else { LineBreaks::Forbidden };
        text(value, BYTES_MAX, line_breaks).map(|value| Self(value.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpUrl(String);

impl HttpUrl {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::str::FromStr for HttpUrl {
    type Err = InfoError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let value = text(value, URL_BYTES_MAX, LineBreaks::Forbidden)?;
        if !value.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(InfoError::NotHttpUrl);
        }
        let Some(rest) = value.strip_prefix("https://").or_else(|| value.strip_prefix("http://"))
        else {
            return Err(InfoError::NotHttpUrl);
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        if !authority_valid(authority) {
            return Err(InfoError::NotHttpUrl);
        }
        Ok(Self(value.to_owned()))
    }
}

fn authority_valid(authority: &str) -> bool {
    let (host_valid, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((literal, port)) = bracketed.split_once(']') else {
            return false;
        };
        let literal_valid = !literal.is_empty()
            && literal.bytes().all(|byte| byte.is_ascii_hexdigit() || matches!(byte, b':' | b'.'));
        (literal_valid, port)
    } else {
        let (host, port) =
            authority.find(':').map_or((authority, ""), |colon| authority.split_at(colon));
        let host_valid = !host.is_empty()
            && host
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'));
        (host_valid, port)
    };
    let port_valid = port.is_empty()
        || port.strip_prefix(':').is_some_and(|digits| {
            digits.bytes().all(|byte| byte.is_ascii_digit()) && digits.parse::<u16>().is_ok()
        });
    host_valid && port_valid
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Urls(Vec<HttpUrl>);

impl Urls {
    pub fn iter(&self) -> impl Iterator<Item = &HttpUrl> {
        assert!(self.0.len() <= URLS_MAX, "{} URLs", self.0.len());
        self.0.iter()
    }
}

impl std::str::FromStr for Urls {
    type Err = InfoError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let mut urls: Vec<HttpUrl> = Vec::with_capacity(URLS_MAX);
        for url in entries(value, URLS_MAX)? {
            let url = url.parse()?;
            if urls.contains(&url) {
                return Err(InfoError::Repeated);
            }
            urls.push(url);
        }
        assert!(!urls.is_empty(), "no URLs");
        assert!(urls.len() <= URLS_MAX, "{} URLs", urls.len());
        Ok(Self(urls))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contact {
    method: String,
    info: String,
}

impl Contact {
    #[must_use]
    pub fn method(&self) -> &str {
        &self.method
    }

    #[must_use]
    pub fn info(&self) -> &str {
        &self.info
    }
}

impl std::str::FromStr for Contact {
    type Err = InfoError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let Some((method, info)) = value.split_once(':') else {
            return Err(InfoError::NotMethodAndInfo);
        };
        let method_valid = (1..=CONTACT_METHOD_BYTES_MAX).contains(&method.len())
            && method.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
            });
        if !method_valid {
            return Err(InfoError::Method);
        }
        let info = text(info, CONTACT_INFO_BYTES_MAX, LineBreaks::Forbidden)?;
        Ok(Self { method: method.to_owned(), info: info.to_owned() })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contacts(Vec<Contact>);

impl Contacts {
    pub fn iter(&self) -> impl Iterator<Item = &Contact> {
        assert!(self.0.len() <= CONTACTS_MAX, "{} contacts", self.0.len());
        self.0.iter()
    }
}

impl std::str::FromStr for Contacts {
    type Err = InfoError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let mut contacts: Vec<Contact> = Vec::with_capacity(CONTACTS_MAX);
        for contact in entries(value, CONTACTS_MAX)? {
            let contact = contact.parse()?;
            if contacts.contains(&contact) {
                return Err(InfoError::Repeated);
            }
            contacts.push(contact);
        }
        assert!(!contacts.is_empty(), "no contacts");
        assert!(contacts.len() <= CONTACTS_MAX, "{} contacts", contacts.len());
        Ok(Self(contacts))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OperatorInfo {
    pub name: Option<Name>,
    pub description: Option<Description>,
    pub description_long: Option<DescriptionLong>,
    pub contact: Option<Contacts>,
    pub motd: Option<database::queries::operational_controls::Motd>,
    pub icon_url: Option<HttpUrl>,
    pub urls: Option<Urls>,
    pub tos_url: Option<HttpUrl>,
}

impl OperatorInfo {
    #[must_use]
    pub fn mint_name(&self) -> &str {
        let name = self.name.as_ref().map_or(crate::SERVICE_NAME, Name::as_str);
        assert!(!name.is_empty(), "empty mint name");
        assert!(name.len() <= NAME_BYTES_MAX, "{} bytes, past {NAME_BYTES_MAX}", name.len());
        name
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_text_is_shown_up_to_its_bound_and_without_control_characters() {
        let name_at_bound = "é".repeat(crate::info::NAME_BYTES_MAX / 2);
        let read_name: crate::info::Name = name_at_bound.parse().unwrap();
        assert_eq!(read_name.as_str(), name_at_bound);
        assert_eq!(
            format!("{name_at_bound}x").parse::<crate::info::Name>(),
            Err(crate::info::InfoError::Long {
                bytes: crate::info::NAME_BYTES_MAX + 1,
                bytes_max: crate::info::NAME_BYTES_MAX,
            })
        );
        assert_eq!("".parse::<crate::info::Name>(), Err(crate::info::InfoError::Empty));

        let at_bound = "é".repeat(crate::info::DESCRIPTION_BYTES_MAX / 2);
        let read: crate::info::Description = at_bound.parse().unwrap();
        assert_eq!(read.as_str(), at_bound);

        let over = format!("{at_bound}x");
        assert_eq!(
            over.parse::<crate::info::Description>(),
            Err(crate::info::InfoError::Long {
                bytes: crate::info::DESCRIPTION_BYTES_MAX + 1,
                bytes_max: crate::info::DESCRIPTION_BYTES_MAX,
            })
        );
        let long = "x".repeat(crate::info::DESCRIPTION_LONG_BYTES_MAX);
        assert_eq!(long.parse::<crate::info::DescriptionLong>().unwrap().as_str(), long);
        assert_eq!(
            format!("{long}x").parse::<crate::info::DescriptionLong>(),
            Err(crate::info::InfoError::Long {
                bytes: crate::info::DESCRIPTION_LONG_BYTES_MAX + 1,
                bytes_max: crate::info::DESCRIPTION_LONG_BYTES_MAX,
            })
        );
        let motd_at_bound = "x".repeat(crate::info::MOTD_BYTES_MAX);
        assert_eq!(motd_at_bound.parse::<crate::info::Motd>().unwrap().as_str(), motd_at_bound);
        let motd = format!("{motd_at_bound}x");
        assert_eq!(
            motd.parse::<crate::info::Motd>(),
            Err(crate::info::MotdError::TooLong { bytes: crate::info::MOTD_BYTES_MAX + 1 })
        );

        let multiline = "first line\nsecond line";
        assert_eq!(multiline.parse::<crate::info::DescriptionLong>().unwrap().as_str(), multiline);
        assert_eq!(multiline.parse::<crate::info::Motd>().unwrap().as_str(), multiline);
        assert_eq!(multiline.parse::<crate::info::Name>(), Err(crate::info::InfoError::Control));
        assert_eq!(
            multiline.parse::<crate::info::Description>(),
            Err(crate::info::InfoError::Control)
        );

        for control in [
            "carriage\rreturn",
            "line\r\nfeed",
            "tab\there",
            "nul\0",
            "escape\u{1b}[31m",
            "del\u{7f}",
            "next\u{85}line",
        ] {
            assert_eq!(
                control.parse::<crate::info::Name>(),
                Err(crate::info::InfoError::Control),
                "{control:?}"
            );
            assert_eq!(
                control.parse::<crate::info::Description>(),
                Err(crate::info::InfoError::Control),
                "{control:?}"
            );
            assert_eq!(
                control.parse::<crate::info::DescriptionLong>(),
                Err(crate::info::InfoError::Control),
                "{control:?}"
            );
            assert_eq!(
                control.parse::<crate::info::Motd>(),
                Err(crate::info::MotdError::Control),
                "{control:?}"
            );
        }
        assert_eq!("".parse::<crate::info::Motd>(), Err(crate::info::MotdError::Empty));
        assert_eq!(
            crate::SERVICE_NAME.parse::<crate::info::Name>().unwrap().as_str(),
            crate::SERVICE_NAME
        );
        assert_eq!(crate::info::OperatorInfo::default().mint_name(), crate::SERVICE_NAME);
        let named = crate::info::OperatorInfo {
            name: Some("Example Mint".parse().unwrap()),
            ..crate::info::OperatorInfo::default()
        };
        assert_eq!(named.mint_name(), "Example Mint");
    }

    #[test]
    fn a_url_is_http_or_https_with_a_host_and_no_credential() {
        for url in [
            "https://mint.example.com",
            "https://mint.example.com/",
            "http://mintxyz.onion",
            "https://mint.example.com:3338/path?query#fragment",
            "https://[::1]:3338",
            "https://[::1]",
            "https://mint.example.com:65535",
            "https://mint.example.com?query",
        ] {
            assert_eq!(url.parse::<crate::info::HttpUrl>().unwrap().as_str(), url);
        }
        for url in [
            "mint.example.com",
            "/relative",
            "ftp://mint.example.com",
            "https://user:hunter2@mint.example.com",
            "https://mint example.com",
            "https://",
            "https://:3338/",
            "https:///path",
            "https://mint.example.com\u{a0}",
            "HTTPS://mint.example.com",
            "https://mint.example.com:",
            "https://mint.example.com:port",
            "https://mint.example.com:65536",
            "https://mint.example.com:+80",
            "https://mint.example.com:80:80",
            "https://[::1",
            "https://[]:3338",
            "https://[::1]x",
            "https://[mint.example.com]",
            "https://mint]example.com",
        ] {
            assert_eq!(
                url.parse::<crate::info::HttpUrl>(),
                Err(crate::info::InfoError::NotHttpUrl),
                "{url}"
            );
        }
        let path = "a".repeat(crate::info::URL_BYTES_MAX);
        assert!(matches!(
            format!("https://example.com/{path}").parse::<crate::info::HttpUrl>(),
            Err(crate::info::InfoError::Long { bytes_max: crate::info::URL_BYTES_MAX, .. })
        ));
        assert_eq!(
            "https://mint.example.com/\n".parse::<crate::info::HttpUrl>(),
            Err(crate::info::InfoError::Control)
        );
    }

    #[test]
    fn urls_are_a_bounded_list_of_distinct_urls_between_commas() {
        let urls: crate::info::Urls =
            "https://mint.example.com,http://mintxyz.onion".parse().unwrap();
        let read: Vec<_> = urls.iter().map(crate::info::HttpUrl::as_str).collect();
        assert_eq!(read, ["https://mint.example.com", "http://mintxyz.onion"]);

        let most = (0..crate::info::URLS_MAX)
            .map(|index| format!("https://example.com/{index}"))
            .collect::<Vec<_>>()
            .join(",");
        let read = most.parse::<crate::info::Urls>().unwrap();
        assert_eq!(read.iter().count(), crate::info::URLS_MAX);
        let too_many = format!("{most},https://example.com/last");
        assert_eq!(
            too_many.parse::<crate::info::Urls>(),
            Err(crate::info::InfoError::TooMany {
                count: crate::info::URLS_MAX + 1,
                count_max: crate::info::URLS_MAX,
            })
        );
        assert_eq!(
            "https://a.example,https://a.example".parse::<crate::info::Urls>(),
            Err(crate::info::InfoError::Repeated)
        );
        assert_eq!(
            "https://a.example,,https://b.example".parse::<crate::info::Urls>(),
            Err(crate::info::InfoError::Empty)
        );
    }

    #[test]
    fn contacts_are_a_bounded_list_of_method_and_info_between_commas() {
        let contacts: crate::info::Contacts =
            "email:operator@example.com,nostr:npub1abc,web:https://example.com".parse().unwrap();
        let read: Vec<_> =
            contacts.iter().map(|contact| (contact.method(), contact.info())).collect();
        assert_eq!(
            read,
            [
                ("email", "operator@example.com"),
                ("nostr", "npub1abc"),
                ("web", "https://example.com"),
            ]
        );

        let most = (0..crate::info::CONTACTS_MAX)
            .map(|index| format!("email:{index}@example.com"))
            .collect::<Vec<_>>()
            .join(",");
        assert!(most.parse::<crate::info::Contacts>().is_ok());
        assert_eq!(
            format!("{most},email:last@example.com").parse::<crate::info::Contacts>(),
            Err(crate::info::InfoError::TooMany {
                count: crate::info::CONTACTS_MAX + 1,
                count_max: crate::info::CONTACTS_MAX,
            })
        );

        let refused = [
            ("operator@example.com", crate::info::InfoError::NotMethodAndInfo),
            (":operator@example.com", crate::info::InfoError::Method),
            ("Email:operator@example.com", crate::info::InfoError::Method),
            ("e mail:operator@example.com", crate::info::InfoError::Method),
            ("email:", crate::info::InfoError::Empty),
            ("email:a,,nostr:b", crate::info::InfoError::NotMethodAndInfo),
            ("email:a,email:a", crate::info::InfoError::Repeated),
            ("email:a\tb", crate::info::InfoError::Control),
            ("email:a\nb", crate::info::InfoError::Control),
        ];
        for (value, error) in refused {
            assert_eq!(value.parse::<crate::info::Contacts>(), Err(error), "{value}");
        }
        for method in ["x2", "x-y", "x_y"] {
            let contacts: crate::info::Contacts = format!("{method}:info").parse().unwrap();
            assert_eq!(
                contacts.iter().map(crate::info::Contact::method).collect::<Vec<_>>(),
                [method]
            );
        }
        let method = "m".repeat(crate::info::CONTACT_METHOD_BYTES_MAX);
        assert!(format!("{method}:info").parse::<crate::info::Contacts>().is_ok());
        assert_eq!(
            format!("{method}m:info").parse::<crate::info::Contacts>(),
            Err(crate::info::InfoError::Method)
        );
        let info = "i".repeat(crate::info::CONTACT_INFO_BYTES_MAX + 1);
        assert!(matches!(
            format!("email:{info}").parse::<crate::info::Contacts>(),
            Err(crate::info::InfoError::Long {
                bytes_max: crate::info::CONTACT_INFO_BYTES_MAX,
                ..
            })
        ));
    }
}

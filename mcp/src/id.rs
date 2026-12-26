#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Id {
    Integer(i64),
    Text(Text),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text(String);

impl Text {
    #[must_use]
    pub fn new(text: String) -> Option<Self> {
        (text.len() <= crate::ID_BYTES_MAX).then_some(Self(text))
    }
}

impl Id {
    #[must_use]
    pub fn text(text: String) -> Option<Self> {
        Text::new(text).map(Self::Text)
    }

    pub(crate) fn read(value: &serde_json::Value) -> Option<Self> {
        match value {
            serde_json::Value::Number(number) => number.as_i64().map(Self::Integer),
            serde_json::Value::String(text) => Self::text(text.clone()),
            serde_json::Value::Null
            | serde_json::Value::Bool(_)
            | serde_json::Value::Array(_)
            | serde_json::Value::Object(_) => None,
        }
    }

    pub(crate) fn write(&self) -> serde_json::Value {
        match self {
            Self::Integer(id) => serde_json::Value::from(*id),
            Self::Text(Text(id)) => serde_json::Value::from(id.as_str()),
        }
    }
}

pub(crate) trait FromWire<W>: Sized {
    fn from_wire(wire: W) -> Result<Self, String>;
}

#[derive(Debug)]
pub(crate) struct FieldError {
    field: &'static str,
    error: String,
}

impl FieldError {
    pub(crate) const fn field(&self) -> &'static str {
        self.field
    }
}

impl std::fmt::Display for FieldError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{} {}", self.field, self.error)
    }
}

pub(crate) fn parse_field<W, T: FromWire<W>>(
    field: &'static str,
    wire: W,
) -> Result<T, FieldError> {
    T::from_wire(wire).map_err(|error| FieldError { field, error })
}

macro_rules! parse {
    ($field:ident) => {
        $crate::parse::parse_field(stringify!($field), $field)
    };
}
pub(crate) use parse;

impl FromWire<String> for database::types::Uuidv7 {
    fn from_wire(wire: String) -> Result<Self, String> {
        let uuid = uuid::Uuid::try_parse(&wire).map_err(|_| "is not a uuid".to_owned())?;
        Self::try_from(uuid).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    fn refusal<T: std::fmt::Debug>(parsed: Result<T, crate::parse::FieldError>) -> String {
        parsed.unwrap_err().to_string()
    }

    #[test]
    fn a_field_is_its_type_or_an_error_naming_it() {
        let public_id = "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b".to_owned();
        let parsed: database::types::Uuidv7 = parse!(public_id).unwrap();
        assert_eq!(parsed.to_string(), "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b");

        let public_id = "hunter2".to_owned();
        assert_eq!(
            refusal::<database::types::Uuidv7>(parse!(public_id)),
            "public_id is not a uuid"
        );

        let public_id = "0190a1b2-c3d4-4e5f-8a6b-7c8d9e0f1a2b".to_owned();
        let refused = refusal::<database::types::Uuidv7>(parse!(public_id));
        assert_eq!(refused, "public_id is not a version 7 uuid");
    }
}

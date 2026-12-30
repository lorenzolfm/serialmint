#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid(String);

impl Invalid {
    #[must_use]
    pub fn new(rule: impl Into<String>) -> Self {
        Self(rule.into())
    }

    fn of(self, field: &str) -> Self {
        let Self(rule) = self;
        Self(format!("{field} {rule}"))
    }
}

impl std::fmt::Display for Invalid {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for Invalid {}

pub trait Argument: Sized {
    const REQUIRED: bool = true;

    fn schema() -> serde_json::Value;

    fn read(value: &serde_json::Value) -> Result<Self, Invalid>;

    fn absent() -> Result<Self, Invalid> {
        Err(Invalid::new("is required"))
    }
}

impl<T: Argument> Argument for Option<T> {
    const REQUIRED: bool = false;

    fn schema() -> serde_json::Value {
        T::schema()
    }

    fn read(value: &serde_json::Value) -> Result<Self, Invalid> {
        T::read(value).map(Some)
    }

    fn absent() -> Result<Self, Invalid> {
        Ok(None)
    }
}

impl Argument for bool {
    fn schema() -> serde_json::Value {
        <Self as Member>::schema()
    }

    fn read(value: &serde_json::Value) -> Result<Self, Invalid> {
        value.as_bool().ok_or_else(|| Invalid::new("is not a boolean"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Whole<const MIN: u32, const MAX: u32>(u32);

impl<const MIN: u32, const MAX: u32> Whole<MIN, MAX> {
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

fn whole(value: &serde_json::Value) -> Option<u32> {
    let number = value.as_number()?;
    if let Some(whole) = number.as_u64() {
        return u32::try_from(whole).ok();
    }
    let float = number.as_f64()?;
    if float.fract() != 0.0 || !(0.0..=f64::from(u32::MAX)).contains(&float) {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a whole float within a u32's range, as checked above"
    )]
    Some(float as u32)
}

impl<const MIN: u32, const MAX: u32> Argument for Whole<MIN, MAX> {
    fn schema() -> serde_json::Value {
        crate::json::object([
            ("type", serde_json::Value::from("integer")),
            ("minimum", serde_json::Value::from(MIN)),
            ("maximum", serde_json::Value::from(MAX)),
        ])
    }

    fn read(value: &serde_json::Value) -> Result<Self, Invalid> {
        whole(value)
            .filter(|whole| (MIN..=MAX).contains(whole))
            .map(Self)
            .ok_or_else(|| Invalid::new(format!("is not an integer from {MIN} to {MAX}")))
    }
}

pub struct Property {
    name: &'static str,
    description: &'static str,
    required: bool,
    schema: serde_json::Value,
}

impl Property {
    #[must_use]
    pub fn argument<T: Argument>(name: &'static str, description: &'static str) -> Self {
        Self { name, description, required: T::REQUIRED, schema: T::schema() }
    }

    #[must_use]
    pub fn optional_choice(
        name: &'static str,
        description: &'static str,
        choices: &[&str],
    ) -> Self {
        assert!(!choices.is_empty(), "{name}: an enum schema has at least one choice");
        for (index, choice) in choices.iter().enumerate() {
            assert!(!choices[..index].contains(choice), "{name}: duplicate choice {choice:?}");
        }
        let choices: Vec<serde_json::Value> =
            choices.iter().map(|choice| serde_json::Value::from(*choice)).collect();
        let schema = crate::json::object([
            ("type", serde_json::Value::from("string")),
            ("enum", serde_json::Value::Array(choices)),
        ]);
        Self { name, description, required: false, schema }
    }

    #[must_use]
    pub fn member<T: Member>(name: &'static str, description: &'static str) -> Self {
        Self { name, description, required: true, schema: T::schema() }
    }
}

#[must_use]
pub fn object(properties: Vec<Property>) -> serde_json::Value {
    let count = properties.len();
    let mut required = Vec::new();
    let mut described = serde_json::Map::new();
    for property in properties {
        let Property { name, description, required: is_required, mut schema } = property;
        if is_required {
            required.push(serde_json::Value::from(name));
        }
        if let serde_json::Value::Object(members) = &mut schema {
            members.extend([("description".to_owned(), serde_json::Value::from(description))]);
        }
        described.extend([(name.to_owned(), schema)]);
    }
    assert_eq!(described.len(), count, "each property is named once");
    crate::json::object([
        ("type", serde_json::Value::from("object")),
        ("properties", serde_json::Value::Object(described)),
        ("required", serde_json::Value::Array(required)),
        ("additionalProperties", serde_json::Value::from(false)),
    ])
}

const UNKNOWN_ARGUMENTS_MAX: usize = 5;

const UNKNOWN_ARGUMENT_CHARACTERS_MAX: usize = 64;

const UNKNOWN_ARGUMENT_ESCAPED_BYTES_PER_CHARACTER_MAX: usize = 10;

const UNKNOWN_ARGUMENT_FORMATTED_BYTES_MAX: usize =
    UNKNOWN_ARGUMENT_CHARACTERS_MAX * UNKNOWN_ARGUMENT_ESCAPED_BYTES_PER_CHARACTER_MAX + 5;

const _: () = {
    assert!(UNKNOWN_ARGUMENTS_MAX > 0);
    assert!(UNKNOWN_ARGUMENT_CHARACTERS_MAX > 0);
};

fn format_unknown_argument(name: &str) -> String {
    let formatted = match name.char_indices().nth(UNKNOWN_ARGUMENT_CHARACTERS_MAX) {
        Some((end, _)) => {
            assert!(end >= UNKNOWN_ARGUMENT_CHARACTERS_MAX);
            assert!(end < name.len());
            format!("{:?}...", &name[..end])
        },
        None => format!("{name:?}"),
    };
    assert!(formatted.len() <= UNKNOWN_ARGUMENT_FORMATTED_BYTES_MAX);
    formatted
}

fn unknown_arguments(first: String, mut rest: Vec<String>) -> Invalid {
    if rest.is_empty() {
        let listed = format_unknown_argument(&first);
        return Invalid::new(format!("unknown argument {listed}"));
    }
    rest.push(first);
    rest.sort_unstable();
    let count = rest.len();
    assert!(count >= 2);
    let shown: Vec<_> =
        rest.iter().take(UNKNOWN_ARGUMENTS_MAX).map(|name| format_unknown_argument(name)).collect();
    assert_eq!(shown.len(), count.min(UNKNOWN_ARGUMENTS_MAX));
    assert!(shown.len() <= UNKNOWN_ARGUMENTS_MAX);
    let listed = shown.join(", ");
    let message = if count <= UNKNOWN_ARGUMENTS_MAX {
        format!("unknown arguments {listed}")
    } else {
        let omitted = count - shown.len();
        assert!(omitted > 0);
        format!("unknown arguments {listed} and {omitted} more")
    };
    Invalid::new(message)
}

pub struct Given(serde_json::Map<String, serde_json::Value>);

impl Given {
    pub fn take<T: Argument>(&mut self, name: &'static str) -> Result<T, Invalid> {
        let read = self.0.remove(name).map_or_else(T::absent, |value| T::read(&value));
        read.map_err(|error| error.of(name))
    }

    pub fn take_optional<T>(
        &mut self,
        name: &'static str,
        read: impl FnOnce(&serde_json::Value) -> Result<T, Invalid>,
    ) -> Result<Option<T>, Invalid> {
        self.0.remove(name).map(|value| read(&value).map_err(|error| error.of(name))).transpose()
    }

    pub fn finish(self) -> Result<(), Invalid> {
        let mut remaining = self.0.into_iter().map(|(name, _)| name);
        let Some(first) = remaining.next() else {
            return Ok(());
        };
        Err(unknown_arguments(first, remaining.collect()))
    }
}

impl crate::message::Arguments {
    #[must_use]
    pub fn given(self) -> Given {
        Given(self.into_members())
    }
}

pub trait Input: Sized {
    fn schema() -> serde_json::Value;

    fn read(arguments: crate::message::Arguments) -> Result<Self, Invalid>;
}

pub trait Member {
    fn schema() -> serde_json::Value;

    fn write(self) -> serde_json::Value;
}

pub trait Output: Member {}

impl<T: Member> Member for Option<T> {
    fn schema() -> serde_json::Value {
        let null = crate::json::object([("type", serde_json::Value::from("null"))]);
        let either = serde_json::Value::Array(vec![T::schema(), null]);
        crate::json::object([("anyOf", either)])
    }

    fn write(self) -> serde_json::Value {
        self.map_or(serde_json::Value::Null, T::write)
    }
}

impl Member for bool {
    fn schema() -> serde_json::Value {
        crate::json::object([("type", serde_json::Value::from("boolean"))])
    }

    fn write(self) -> serde_json::Value {
        serde_json::Value::Bool(self)
    }
}

impl Member for i32 {
    fn schema() -> serde_json::Value {
        crate::json::object([
            ("type", serde_json::Value::from("integer")),
            ("minimum", serde_json::Value::from(Self::MIN)),
            ("maximum", serde_json::Value::from(Self::MAX)),
        ])
    }

    fn write(self) -> serde_json::Value {
        serde_json::Value::from(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Excerpt<const CHARACTERS_MAX: usize>(String);

impl<const CHARACTERS_MAX: usize> Excerpt<CHARACTERS_MAX> {
    #[must_use]
    pub fn of(text: &str) -> Self {
        Self(text.chars().take(CHARACTERS_MAX).collect())
    }

    #[must_use]
    pub fn is_whole(&self, text: &str) -> bool {
        self.0.len() == text.len()
    }
}

impl<const CHARACTERS_MAX: usize> Member for Excerpt<CHARACTERS_MAX> {
    fn schema() -> serde_json::Value {
        crate::json::object([
            ("type", serde_json::Value::from("string")),
            ("maxLength", serde_json::Value::from(CHARACTERS_MAX)),
        ])
    }

    fn write(self) -> serde_json::Value {
        serde_json::Value::from(self.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Page<T, const ITEMS_MAX: usize>(Vec<T>);

impl<T, const ITEMS_MAX: usize> Page<T, ITEMS_MAX> {
    #[must_use]
    pub fn new(items: Vec<T>) -> Option<Self> {
        (items.len() <= ITEMS_MAX).then_some(Self(items))
    }

    #[must_use]
    pub fn into_vec(self) -> Vec<T> {
        self.0
    }
}

fn page_schema<const ITEMS_MAX: usize>(items: serde_json::Value) -> serde_json::Value {
    crate::json::object([
        ("type", serde_json::Value::from("array")),
        ("items", items),
        ("maxItems", serde_json::Value::from(ITEMS_MAX)),
    ])
}

impl<T: Argument, const ITEMS_MAX: usize> Argument for Page<T, ITEMS_MAX> {
    fn schema() -> serde_json::Value {
        page_schema::<ITEMS_MAX>(T::schema())
    }

    fn read(value: &serde_json::Value) -> Result<Self, Invalid> {
        let items = value.as_array().ok_or_else(|| Invalid::new("is not an array"))?;
        if items.len() > ITEMS_MAX {
            return Err(Invalid::new(format!("has more than {ITEMS_MAX} items")));
        }
        let mut parsed = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            let item =
                T::read(item).map_err(|error| Invalid::new(format!("item {index} {error}")))?;
            parsed.push(item);
        }
        assert_eq!(parsed.len(), items.len());
        assert!(parsed.len() <= ITEMS_MAX);
        Ok(Self(parsed))
    }
}

impl<T: Member, const ITEMS_MAX: usize> Member for Page<T, ITEMS_MAX> {
    fn schema() -> serde_json::Value {
        page_schema::<ITEMS_MAX>(T::schema())
    }

    fn write(self) -> serde_json::Value {
        self.0.into_iter().map(T::write).collect()
    }
}

#[macro_export]
macro_rules! input {
    ($visibility:vis struct $name:ident {
        $($field:ident: $kind:ty = $description:literal,)*
    }) => {
        #[derive(Debug, Clone, PartialEq)]
        $visibility struct $name {
            $($visibility $field: $kind,)*
        }

        impl $crate::schema::Input for $name {
            fn schema() -> serde_json::Value {
                $crate::schema::object(vec![
                    $($crate::schema::Property::argument::<$kind>(
                        stringify!($field),
                        $description,
                    ),)*
                ])
            }

            fn read(
                arguments: $crate::Arguments,
            ) -> Result<Self, $crate::schema::Invalid> {
                let mut given = arguments.given();
                let read = Self {
                    $($field: given.take(stringify!($field))?,)*
                };
                given.finish()?;
                Ok(read)
            }
        }
    };
}

#[macro_export]
macro_rules! output {
    ($visibility:vis struct $name:ident {
        $($field:ident: $kind:ty = $description:literal,)+
    }) => {
        #[derive(Debug, Clone, PartialEq)]
        $visibility struct $name {
            $($visibility $field: $kind,)+
        }

        impl $crate::schema::Member for $name {
            fn schema() -> serde_json::Value {
                $crate::schema::object(vec![
                    $($crate::schema::Property::member::<$kind>(
                        stringify!($field),
                        $description,
                    ),)+
                ])
            }

            fn write(self) -> serde_json::Value {
                let Self { $($field,)+ } = self;
                let members = [
                    $((
                        stringify!($field).to_owned(),
                        $crate::schema::Member::write($field),
                    ),)+
                ];
                serde_json::Value::Object(members.into_iter().collect())
            }
        }

        impl $crate::schema::Output for $name {}
    };
}

#[cfg(test)]
mod tests {
    #[test]
    fn unknown_arguments_sorts_unsorted_names() {
        let first = "middle".to_owned();
        let rest = vec!["zeta".to_owned(), "alpha".to_owned()];
        assert_eq!(
            crate::schema::unknown_arguments(first, rest).to_string(),
            r#"unknown arguments "alpha", "middle", "zeta""#
        );
    }

    #[test]
    fn formatted_unknown_argument_bound_is_exact() {
        let worst = "\u{10ffff}".repeat(crate::schema::UNKNOWN_ARGUMENT_CHARACTERS_MAX + 1);
        assert_eq!(
            crate::schema::format_unknown_argument(&worst).len(),
            crate::schema::UNKNOWN_ARGUMENT_FORMATTED_BYTES_MAX
        );
    }
}

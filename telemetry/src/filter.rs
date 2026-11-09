//! Which events reach stdout, as `RUST_LOG`'s directives say.

use std::{
    fmt::{self, Debug, Display},
    str::FromStr,
};

use tracing_subscriber::{EnvFilter, filter::ParseError};

/// The directives, such as `info` or `info,h2=warn`, of `tracing-subscriber`'s `EnvFilter`. Each
/// must parse, where `EnvFilter::new` drops one that doesn't and says nothing. A field's value in
/// a directive is matched as plain text, and not as a regex.
pub struct Filter(EnvFilter);

impl Filter {
    pub(crate) fn into_inner(self) -> EnvFilter {
        self.0
    }
}

impl FromStr for Filter {
    type Err = FilterError;

    fn from_str(directives: &str) -> Result<Self, Self::Err> {
        let filter = EnvFilter::builder().with_regex(false).parse(directives);
        filter.map(Self).map_err(FilterError)
    }
}

/// The directives as they were read, as `EnvFilter`'s own `Debug` is its matching machinery.
impl Debug for Filter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Filter({})", self.0)
    }
}

/// A directive that doesn't parse, as `tracing-subscriber` says why, which doesn't name it.
#[derive(Debug)]
pub struct FilterError(ParseError);

impl Display for FilterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        Display::fmt(&self.0, formatter)
    }
}

impl std::error::Error for FilterError {}

#[cfg(test)]
mod tests {
    use super::Filter;

    /// A filter reads back as the directives it holds, the most specific first.
    #[test]
    fn a_filter_is_its_directives_and_each_must_parse() {
        let filter: Filter = "info,h2=warn".parse().unwrap();
        assert_eq!(format!("{filter:?}"), "Filter(h2=warn,info)");
        assert_eq!(filter.into_inner().to_string(), "h2=warn,info");

        let level = "error parsing level filter: expected one of \"off\", \"error\", \"warn\", \
                     \"info\", \"debug\", \"trace\", or a number 0-5";
        for (refused, error) in [("info,h2=loud", level), ("info,[", "invalid filter directive")] {
            let refusal = refused.parse::<Filter>().unwrap_err();
            assert_eq!(refusal.to_string(), error, "{refused}");
        }
    }
}

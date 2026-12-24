pub use database::queries::outbox::Address;
pub use database::queries::outbox::Kind;
pub use database::queries::outbox::MessageId;
pub use database::queries::outbox::Policy;
pub use database::queries::outbox::TimeToLive;

pub const SLOTS_MAX: u16 = 12;

const _: () = assert!(SLOTS_MAX >= 1);
const _: () = assert!(SLOTS_MAX <= database::queries::outbox::CLAIMED_MAX.get());
#[expect(clippy::as_conversions, reason = "a u16 to a usize, which widens, as `From` isn't const")]
const _: () = assert!(SLOTS_MAX as usize <= database::queries::outbox::ADDRESSES_MAX);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slots(std::num::NonZeroU16);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotsError(pub u16);

impl std::fmt::Display for SlotsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{} slots, where a handler runs 1 to {SLOTS_MAX}", self.0)
    }
}

impl std::error::Error for SlotsError {}

impl Slots {
    pub const ONE: Self = Self::new_or_panic(1);

    #[must_use]
    pub const fn new_or_panic(slots: u16) -> Self {
        let made = Self::new(slots);
        assert!(made.is_ok(), "a handler runs 1 to SLOTS_MAX messages at once");
        match made {
            Ok(slots) => slots,
            Err(_) => unreachable!(),
        }
    }

    pub const fn new(slots: u16) -> Result<Self, SlotsError> {
        if slots > SLOTS_MAX {
            return Err(SlotsError(slots));
        }
        match std::num::NonZeroU16::new(slots) {
            Some(slots) => Ok(Self(slots)),
            None => Err(SlotsError(0)),
        }
    }

    #[must_use]
    pub const fn get(self) -> std::num::NonZeroU16 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Concurrency {
    Concurrent(Slots),
    Serial,
}

impl Concurrency {
    #[must_use]
    pub const fn concurrent(slots: u16) -> Self {
        Self::Concurrent(Slots::new_or_panic(slots))
    }

    #[must_use]
    pub const fn slots(self) -> std::num::NonZeroU16 {
        match self {
            Self::Concurrent(slots) => slots.get(),
            Self::Serial => std::num::NonZeroU16::MIN,
        }
    }

    const fn stored(self) -> database::queries::outbox::Concurrency {
        match self {
            Self::Concurrent(_) => database::queries::outbox::Concurrency::Concurrent,
            Self::Serial => database::queries::outbox::Concurrency::Serial,
        }
    }
}

pub trait Message: serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static {
    const ADDRESS: database::queries::outbox::Address;

    const KIND: database::queries::outbox::Kind;

    const RETRY: database::queries::outbox::Policy = database::queries::outbox::Policy::DEFAULT;

    const CONCURRENCY: Concurrency;
}

#[derive(Debug, Clone, PartialEq)]
pub struct Outgoing {
    address: database::queries::outbox::Address,
    payload: database::queries::outbox::Payload,
    kind: database::queries::outbox::Kind,
    policy: database::queries::outbox::Policy,
    concurrency: database::queries::outbox::Concurrency,
}

#[derive(Debug)]
pub enum OutgoingError {
    Json(serde_json::Error),
    TooLarge(database::queries::outbox::PayloadTooLarge),
}

impl std::fmt::Display for OutgoingError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json(error) => write!(formatter, "a message that isn't JSON: {error}"),
            Self::TooLarge(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for OutgoingError {}

impl Outgoing {
    pub fn new<M: Message>(message: &M) -> Result<Self, OutgoingError> {
        let value = serde_json::to_value(message).map_err(OutgoingError::Json)?;
        let payload =
            database::queries::outbox::Payload::new(value).map_err(OutgoingError::TooLarge)?;
        Ok(Self {
            address: M::ADDRESS,
            payload,
            kind: M::KIND,
            policy: M::RETRY,
            concurrency: M::CONCURRENCY.stored(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Outcome {
    Handled,
    Dead,
    Expired,
}

impl Outcome {
    const fn name(self) -> &'static str {
        match self {
            Self::Handled => "handled",
            Self::Dead => "dead",
            Self::Expired => "expired",
        }
    }
}

struct Counters {
    created: opentelemetry::metrics::Counter<u64>,
    processed: opentelemetry::metrics::Counter<u64>,
}

fn counters() -> &'static Counters {
    static COUNTERS: std::sync::OnceLock<Counters> = std::sync::OnceLock::new();
    COUNTERS.get_or_init(|| {
        let meter = opentelemetry::global::meter("serialmint");
        Counters {
            created: meter
                .u64_counter("serialmint.outbox.created")
                .with_unit("{message}")
                .with_description("Messages that a committed transaction sent, by address")
                .build(),
            processed: meter
                .u64_counter("serialmint.outbox.processed")
                .with_unit("{message}")
                .with_description(
                    "Messages that the outbox is done with, by address and outcome. A failed try \
                     that goes back isn't one",
                )
                .build(),
        }
    })
}

fn address_attribute(address: database::queries::outbox::Address) -> opentelemetry::KeyValue {
    opentelemetry::KeyValue::new("message.address", address.get())
}

pub fn count_from_zero(address: database::queries::outbox::Address) {
    let Counters { created, processed } = counters();
    created.add(0, &[address_attribute(address)]);
    for outcome in [Outcome::Handled, Outcome::Dead, Outcome::Expired] {
        let outcome = opentelemetry::KeyValue::new("message.outcome", outcome.name());
        processed.add(0, &[address_attribute(address), outcome]);
    }
}

pub fn count_processed(
    address: Option<database::queries::outbox::Address>,
    outcome: Outcome,
    messages: u64,
) {
    let mut attributes = vec![opentelemetry::KeyValue::new("message.outcome", outcome.name())];
    attributes.extend(address.map(address_attribute));
    counters().processed.add(messages, &attributes);
}

fn count_created(
    connection: &mut database::WriteConnection<'_>,
    address: database::queries::outbox::Address,
    messages: u64,
) {
    connection.count_on_commit(
        |address, messages| {
            let address = opentelemetry::KeyValue::new("message.address", address);
            counters().created.add(messages, &[address]);
        },
        address.get(),
        messages,
    );
}

pub async fn send(
    connection: &mut database::WriteConnection<'_>,
    outgoing: &Outgoing,
) -> Result<database::queries::outbox::MessageId, database::Error> {
    let id = database::queries::outbox::send(
        connection,
        outgoing.address,
        &outgoing.payload,
        outgoing.kind,
        outgoing.policy,
        outgoing.concurrency,
    )
    .await?;
    count_created(connection, outgoing.address, 1);
    Ok(id)
}

#[cfg(test)]
mod tests {
    use crate::outbox::Message as _;

    #[derive(serde::Serialize, serde::Deserialize)]
    struct First;

    impl crate::outbox::Message for First {
        const ADDRESS: crate::outbox::Address = crate::outbox::Address::new("first");
        const KIND: crate::outbox::Kind = crate::outbox::Kind::Lasting;
        const CONCURRENCY: crate::outbox::Concurrency = crate::outbox::Concurrency::concurrent(3);
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Second;

    impl crate::outbox::Message for Second {
        const ADDRESS: crate::outbox::Address = crate::outbox::Address::new("second");
        const KIND: crate::outbox::Kind = crate::outbox::Kind::Lasting;
        const CONCURRENCY: crate::outbox::Concurrency = crate::outbox::Concurrency::Serial;
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Once;

    impl crate::outbox::Message for Once {
        const ADDRESS: crate::outbox::Address = crate::outbox::Address::new("once");
        const KIND: crate::outbox::Kind = crate::outbox::Kind::Lasting;
        const CONCURRENCY: crate::outbox::Concurrency = crate::outbox::Concurrency::concurrent(1);
        const RETRY: crate::outbox::Policy = crate::outbox::Policy::new_or_panic(
            1,
            std::time::Duration::from_millis(1),
            std::time::Duration::from_millis(1),
        );
    }

    #[test]
    fn a_message_retries_as_the_outbox_did_unless_it_says_otherwise() {
        let outgoing = crate::outbox::Outgoing::new(&First).unwrap();
        assert_eq!(outgoing.policy, crate::outbox::Policy::DEFAULT);
        assert_eq!(outgoing.concurrency, database::queries::outbox::Concurrency::Concurrent);
        let outgoing = crate::outbox::Outgoing::new(&Second).unwrap();
        assert_eq!(outgoing.concurrency, database::queries::outbox::Concurrency::Serial);
        let outgoing = crate::outbox::Outgoing::new(&Once).unwrap();
        assert_eq!(outgoing.policy, Once::RETRY);
        assert_ne!(Once::RETRY, crate::outbox::Policy::DEFAULT);
    }
}

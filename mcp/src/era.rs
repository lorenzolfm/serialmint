#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modern {
    V20260728,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Legacy {
    V20251125,
    V20250618,
}

mod sealed {
    pub trait Era {}
}

impl sealed::Era for Modern {}

impl sealed::Era for Legacy {}

pub trait Era: sealed::Era + Copy {
    fn revision(self) -> Revision;
}

impl Era for Modern {
    fn revision(self) -> Revision {
        Revision::Modern(self)
    }
}

impl Era for Legacy {
    fn revision(self) -> Revision {
        Revision::Legacy(self)
    }
}

impl Legacy {
    pub(crate) const LATEST: Self = Self::V20251125;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revision {
    Modern(Modern),
    Legacy(Legacy),
}

impl Revision {
    pub const ALL: [Self; 3] = [
        Self::Modern(Modern::V20260728),
        Self::Legacy(Legacy::V20251125),
        Self::Legacy(Legacy::V20250618),
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Modern(Modern::V20260728) => "2026-07-28",
            Self::Legacy(Legacy::V20251125) => "2025-11-25",
            Self::Legacy(Legacy::V20250618) => "2025-06-18",
        }
    }

    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|revision| revision.name() == name)
    }

    pub(crate) fn supported() -> serde_json::Value {
        Self::ALL.iter().map(|revision| revision.name()).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked<E: Era> {
    pub(crate) id: crate::id::Id,
    pub(crate) era: E,
}

impl<E: Era> Asked<E> {
    #[cfg(feature = "testing")]
    #[must_use]
    pub const fn new(id: crate::id::Id, era: E) -> Self {
        Self { id, era }
    }

    #[must_use]
    pub fn revision(&self) -> Revision {
        self.era.revision()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asking {
    Modern(Asked<Modern>),
    Legacy(Asked<Legacy>),
}

impl Asking {
    #[must_use]
    pub fn revision(&self) -> Revision {
        match self {
            Self::Modern(asked) => asked.revision(),
            Self::Legacy(asked) => asked.revision(),
        }
    }
}

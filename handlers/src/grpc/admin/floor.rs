pub const ERROR_FLOOR_MAX: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ErrorFloor(std::time::Duration);

impl ErrorFloor {
    const fn from_millis(millis: u64) -> Result<Self, FloorError> {
        if millis == 0 {
            return Err(FloorError::Zero);
        }
        let floor = std::time::Duration::from_millis(millis);
        if floor.as_millis() > ERROR_FLOOR_MAX.as_millis() {
            return Err(FloorError::PastMax);
        }
        Ok(Self(floor))
    }

    #[must_use]
    pub const fn get(self) -> std::time::Duration {
        self.0
    }

    pub(crate) async fn hold_errors<R>(
        self,
        answer: impl Future<Output = Result<R, tonic::Status>>,
    ) -> Result<R, tonic::Status> {
        let came_in_at = tokio::time::Instant::now();
        let answered = answer.await;
        if answered.is_err() {
            self.hold_from(came_in_at).await;
        }
        answered
    }

    async fn hold_from(self, came_in_at: tokio::time::Instant) {
        assert!(self.0 >= std::time::Duration::from_millis(1), "{:?}", self.0);
        assert!(self.0 <= ERROR_FLOOR_MAX, "{:?}", self.0);
        let answer_at = came_in_at + self.0;
        let late = tokio::time::Instant::now().saturating_duration_since(answer_at);
        if !late.is_zero() {
            tracing::warn!(
                floor_ms = self.0.as_millis(),
                late_ms = late.as_millis(),
                "an admin call that failed took longer than the floor, so it answers now"
            );
        }
        tokio::time::sleep_until(answer_at).await;
        let answered_at = tokio::time::Instant::now();
        assert!(answered_at >= answer_at, "answered at {answered_at:?}, before {answer_at:?}");
    }
}

impl std::str::FromStr for ErrorFloor {
    type Err = FloorError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let millis: u64 = text.parse().map_err(|_| FloorError::NotMillis)?;
        Self::from_millis(millis)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum FloorError {
    NotMillis,
    Zero,
    PastMax,
}

impl std::fmt::Display for FloorError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotMillis => formatter.write_str("a whole number of milliseconds"),
            Self::Zero => formatter
                .write_str("at least 1, so that every admin call that fails takes the same time"),
            Self::PastMax => write!(
                formatter,
                "at most {}, so that a held error finishes within a shutdown",
                ERROR_FLOOR_MAX.as_millis()
            ),
        }
    }
}

impl std::error::Error for FloorError {}

#[cfg(test)]
mod tests {
    #[test]
    fn an_error_floor_is_whole_milliseconds_from_one_to_its_most() {
        let floor =
            |text: &str| text.parse().map(|floor: crate::grpc::admin::floor::ErrorFloor| floor.0);
        for text in ["1", "+1"] {
            assert_eq!(floor(text), Ok(std::time::Duration::from_millis(1)), "{text}");
        }
        let most = crate::grpc::admin::floor::ERROR_FLOOR_MAX;
        assert_eq!(floor(&most.as_millis().to_string()), Ok(most));
        let past = (most.as_millis() + 1).to_string();
        assert_eq!(
            past.parse::<crate::grpc::admin::floor::ErrorFloor>(),
            Err(crate::grpc::admin::floor::FloorError::PastMax)
        );
        assert_eq!(
            "0".parse::<crate::grpc::admin::floor::ErrorFloor>(),
            Err(crate::grpc::admin::floor::FloorError::Zero)
        );
        for text in ["-1", "1.5", "1ms", " 1", ""] {
            assert_eq!(
                text.parse::<crate::grpc::admin::floor::ErrorFloor>(),
                Err(crate::grpc::admin::floor::FloorError::NotMillis),
                "{text}"
            );
        }
        assert_eq!(
            crate::grpc::admin::floor::FloorError::PastMax.to_string(),
            "at most 5000, so that a held error finishes within a shutdown",
        );
    }
}

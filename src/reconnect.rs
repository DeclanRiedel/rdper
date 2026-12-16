use std::time::Duration;

/// A closed transport is retryable. Protocol, identity, and authentication errors
/// deliberately never carry this marker.
#[derive(Debug)]
pub struct TransportFailure(pub &'static str);
impl std::fmt::Display for TransportFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for TransportFailure {}

#[derive(Default)]
pub struct Backoff {
    attempts: u8,
}
impl Backoff {
    pub fn next(
        &mut self,
        established: bool,
        stable_for: Duration,
        error: &anyhow::Error,
    ) -> Option<(u8, Duration)> {
        if !established || error.downcast_ref::<TransportFailure>().is_none() {
            return None;
        }
        if stable_for >= Duration::from_secs(30) {
            self.attempts = 0;
        }
        if self.attempts >= 3 {
            return None;
        }
        let delay = Duration::from_secs(1 << self.attempts);
        self.attempts += 1;
        Some((self.attempts, delay))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retries_are_bounded_and_stop_on_identity_authentication_or_protocol_failure() {
        let mut retry = Backoff::default();
        let network = anyhow::Error::new(TransportFailure("lost"));
        assert!(retry.next(false, Duration::ZERO, &network).is_none());
        for expected in [1, 2, 4] {
            assert_eq!(
                retry
                    .next(true, Duration::ZERO, &network)
                    .unwrap()
                    .1
                    .as_secs(),
                expected
            );
        }
        assert!(retry.next(true, Duration::ZERO, &network).is_none());
        assert!(
            retry
                .next(
                    true,
                    Duration::from_secs(30),
                    &anyhow::anyhow!("authentication rejected")
                )
                .is_none()
        );
        assert_eq!(
            retry
                .next(true, Duration::from_secs(30), &network)
                .unwrap()
                .0,
            1
        );
    }
}

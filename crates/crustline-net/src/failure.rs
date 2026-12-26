//! Keeps a failure that repeats from filling the log.

/// The last failure of something that is tried again and again.
#[derive(Default)]
pub struct LastFailure(Option<String>);

impl LastFailure {
    /// Returns whether the failure differs from the one before, so that it is
    /// worth a line in the log.
    pub fn is_news(&mut self, failure: &str) -> bool {
        let is_news = self.0.as_deref() != Some(failure);
        self.0 = Some(failure.to_owned());
        is_news
    }

    /// Notes a success and returns whether it ends a failure.
    pub fn end(&mut self) -> bool {
        self.0.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changes_are_news() {
        let mut last = LastFailure::default();
        assert!(!last.end());
        assert!(last.is_news("refused"));
        assert!(!last.is_news("refused"));
        assert!(last.is_news("too slow"));
        assert!(!last.is_news("too slow"));
        assert!(last.end());
        assert!(!last.end());
        assert!(last.is_news("too slow"));
    }
}

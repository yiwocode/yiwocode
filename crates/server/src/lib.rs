//! YiwoCode server library.

/// Package version embedded at compile time.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::VERSION;

    #[test]
    fn version_is_available() {
        assert!(!VERSION.is_empty());
    }
}

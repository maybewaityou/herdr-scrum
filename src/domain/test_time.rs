//! Settings that only tests of a debug build have: they make a fixed time of the program shorter
//! or longer. A release build ignores them, and a value that is not whole milliseconds leaves the
//! default in place.

use std::time::Duration;

/// The time that `name` names in milliseconds for this build, or `default` if the variable is not
/// set or is not a whole number of milliseconds. Only a debug build reads the variable.
pub fn test_setting(name: &str, default: Duration) -> Duration {
    test_setting_of(
        std::env::var(name).ok().as_deref(),
        default,
        cfg!(debug_assertions),
    )
}

/// The same, with the value and whether this build reads it given, so that both can be tested.
fn test_setting_of(value: Option<&str>, default: Duration, in_tests: bool) -> Duration {
    let ms = value
        .filter(|_| in_tests)
        .and_then(|ms| ms.parse::<u64>().ok());
    ms.map_or(default, Duration::from_millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_debug_build_reads_a_test_setting() {
        let usual = Duration::from_secs(2);
        assert_eq!(
            test_setting_of(Some("50"), usual, true),
            Duration::from_millis(50)
        );
        assert_eq!(
            test_setting_of(Some("50"), usual, false),
            usual,
            "a release ignores the setting"
        );
        assert_eq!(test_setting_of(None, usual, true), usual);
        assert_eq!(test_setting_of(Some("soon"), usual, true), usual);
        assert_eq!(test_setting_of(Some("-1"), usual, true), usual);
    }
}

//! The names of Machines, which items are assigned to.

use super::item::DomainError;

const LONGEST: usize = 32;

/// The name of a Machine as somebody wrote it, or what is wrong with it.
pub fn machine_name(text: &str) -> Result<String, DomainError> {
    let name = text.trim();
    let is_allowed =
        |symbol: char| symbol.is_ascii_lowercase() || symbol.is_ascii_digit() || symbol == '-';
    if name.is_empty() || name.len() > LONGEST || !name.chars().all(is_allowed) {
        return Err(DomainError::InvalidMachineName);
    }
    Ok(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_has_only_lowercase_letters_digits_and_hyphens() {
        let longest = "m".repeat(32);
        for name in ["mini", "m4-pro", "7", &longest] {
            assert_eq!(machine_name(name).as_deref(), Ok(name));
        }
        assert_eq!(machine_name(" mini ").as_deref(), Ok("mini"));

        let too_long = "m".repeat(33);
        for name in [
            "", "  ", "Mini", "mac mini", "mini_2", "主机", "é", &too_long,
        ] {
            assert_eq!(
                machine_name(name),
                Err(DomainError::InvalidMachineName),
                "{name}"
            );
        }
    }
}

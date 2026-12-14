//! Inputs that sit on a size cap.
//!
//! libFuzzer's default `max_len` is 4,096 bytes, so a mutation alone never reaches a cap of 1
//! MiB or more. A target that checks a cap fills the input with a byte that its format ignores,
//! up to the cap or one byte over it, as [`Pad::from_byte`] chooses. The `lockfile`,
//! `plugin_index` and `trust_store` targets use it.

/// How far a target fills an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pad {
    /// Leave the input as it is.
    None,
    /// Fill to exactly the cap.
    AtCap,
    /// Fill to one byte over the cap.
    OverCap,
}

impl Pad {
    /// The fill for a leading byte of the input: 0 is [`Pad::AtCap`], 1 is [`Pad::OverCap`],
    /// and the other 14 of 16 values leave the input alone, so most runs stay cheap.
    #[must_use]
    pub fn from_byte(byte: u8) -> Self {
        match byte % 16 {
            0 => Self::AtCap,
            1 => Self::OverCap,
            _ => Self::None,
        }
    }

    /// Append `fill` to `buf` until it is the padded size. A longer buffer stays as it is.
    pub fn apply(self, buf: &mut Vec<u8>, cap: usize, fill: u8) {
        let size = match self {
            Self::None => return,
            Self::AtCap => cap,
            Self::OverCap => cap + 1,
        };
        if buf.len() < size {
            buf.resize(size, fill);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_byte_picks_the_fill() {
        assert_eq!(Pad::from_byte(0), Pad::AtCap);
        assert_eq!(Pad::from_byte(17), Pad::OverCap);
        assert_eq!(Pad::from_byte(2), Pad::None);
        assert_eq!(Pad::from_byte(255), Pad::None);
    }

    #[test]
    fn fills_to_the_cap_or_one_over_and_never_shrinks() {
        let mut v = b"ab".to_vec();
        Pad::AtCap.apply(&mut v, 5, b' ');
        assert_eq!(v, b"ab   ");
        Pad::OverCap.apply(&mut v, 5, b' ');
        assert_eq!(v.len(), 6);
        Pad::OverCap.apply(&mut v, 3, b' ');
        assert_eq!(v.len(), 6);
        Pad::None.apply(&mut v, 100, b' ');
        assert_eq!(v.len(), 6);
    }
}

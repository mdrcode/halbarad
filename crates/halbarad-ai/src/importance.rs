/// Per-line priority/importance score from the generic 1–4 taxonomy.
///
/// `1` is the most important and `4` is the most ignorable. MUD profiles
/// define the semantic rubric for applying these values; the core owns only
/// the stable four-level shape and validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Importance {
    Important = 1,
    Normal = 2,
    Background = 3,
    Ignorable = 4,
}

impl Importance {
    /// All valid scores in priority order.
    pub const ALL: [Self; 4] = [
        Self::Important,
        Self::Normal,
        Self::Background,
        Self::Ignorable,
    ];

    /// Numeric value emitted on the wire and stored in evaluation data.
    pub const fn value(self) -> u8 {
        self as u8
    }

    /// Convert a numeric score into an importance value.
    pub const fn from_value(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Important),
            2 => Some(Self::Normal),
            3 => Some(Self::Background),
            4 => Some(Self::Ignorable),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_round_trip() {
        for importance in Importance::ALL {
            assert_eq!(Importance::from_value(importance.value()), Some(importance));
        }
    }

    #[test]
    fn rejects_out_of_range_values() {
        assert_eq!(Importance::from_value(0), None);
        assert_eq!(Importance::from_value(5), None);
    }
}

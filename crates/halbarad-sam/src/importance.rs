use halbarad_transcript::{Annotation, AnnotationNumber, AnnotationValue};

/// Annotation kind carrying a line's generic Sam importance score.
pub const IMPORTANCE_ANNOTATION_KIND: &str = "sam.importance";

/// Per-line importance score from the generic 1–3 taxonomy.
///
/// MUD profiles define the semantic rubric for applying these values; the
/// core owns only the stable three-level shape and validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Importance {
    Ignorable = 1,
    Relevant = 2,
    Critical = 3,
}

impl Importance {
    /// All valid scores in ascending order.
    pub const ALL: [Self; 3] = [Self::Ignorable, Self::Relevant, Self::Critical];

    /// Numeric value emitted on the wire and stored in annotations.
    pub const fn value(self) -> u8 {
        self as u8
    }

    /// Convert a numeric score into an importance value.
    pub const fn from_value(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Ignorable),
            2 => Some(Self::Relevant),
            3 => Some(Self::Critical),
            _ => None,
        }
    }

    /// Build the structured `sam.importance` annotation for this score.
    pub fn annotation(self) -> Annotation {
        importance_annotation(self)
    }
}

/// Build the structured `sam.importance` annotation for an importance value.
pub fn importance_annotation(importance: Importance) -> Annotation {
    Annotation {
        kind: IMPORTANCE_ANNOTATION_KIND.to_owned(),
        text: None,
        value: Some(AnnotationValue::Number(AnnotationNumber::from_i64(
            i64::from(importance.value()),
        ))),
        render: None,
    }
}

/// Parse a valid `sam.importance` annotation, returning `None` for any other
/// kind or invalid value.
pub fn parse_importance_annotation(annotation: &Annotation) -> Option<Importance> {
    if annotation.kind != IMPORTANCE_ANNOTATION_KIND {
        return None;
    }
    let AnnotationValue::Number(number) = annotation.value.as_ref()? else {
        return None;
    };
    let value = number.as_str().parse::<u8>().ok()?;
    Importance::from_value(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_round_trip_and_annotations_validate() {
        for importance in Importance::ALL {
            assert_eq!(Importance::from_value(importance.value()), Some(importance));
            let annotation = importance.annotation();
            assert_eq!(annotation.kind, IMPORTANCE_ANNOTATION_KIND);
            assert_eq!(parse_importance_annotation(&annotation), Some(importance));
        }
    }

    #[test]
    fn rejects_out_of_range_and_non_number_values() {
        assert_eq!(Importance::from_value(0), None);
        assert_eq!(Importance::from_value(4), None);

        let mut annotation = Importance::Critical.annotation();
        annotation.value = Some(AnnotationValue::String("3".to_owned()));
        assert_eq!(parse_importance_annotation(&annotation), None);

        let mut annotation = Importance::Critical.annotation();
        annotation.value = Some(AnnotationValue::Number(AnnotationNumber::from_i64(4)));
        assert_eq!(parse_importance_annotation(&annotation), None);

        let mut annotation = Importance::Critical.annotation();
        annotation.kind = "mume.trophy".to_owned();
        assert_eq!(parse_importance_annotation(&annotation), None);
    }
}

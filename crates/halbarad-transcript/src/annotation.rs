use std::fmt;

/// Exact annotation number value.
///
/// The transcript model stays free of serialization dependencies, so numbers
/// are stored in a canonical textual form. Integer values are formatted
/// directly without passing through `f64`, preserving precision for values
/// such as XP totals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnnotationNumber(String);

impl AnnotationNumber {
    /// Construct an exact integer number.
    pub fn from_i64(value: i64) -> Self {
        Self(value.to_string())
    }

    /// Construct a finite floating-point number.
    pub fn from_f64(value: f64) -> Option<Self> {
        value.is_finite().then(|| Self(value.to_string()))
    }

    /// Canonical textual representation.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AnnotationNumber {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Optional structured value carried by an annotation or render payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnnotationValue {
    Number(AnnotationNumber),
    String(String),
    Bool(bool),
    Null,
}

/// Abstract presentation hint attached to an annotation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnnotationRender {
    pub format: String,
    pub text: Option<String>,
    pub value: Option<AnnotationValue>,
}

/// Structured data and optional presentation hint attached to a transcript line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Annotation {
    pub kind: String,
    pub text: Option<String>,
    pub value: Option<AnnotationValue>,
    pub render: Option<AnnotationRender>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_preserve_exact_integers_and_reject_non_finite_f64() {
        assert_eq!(
            AnnotationNumber::from_i64(i64::MAX).as_str(),
            i64::MAX.to_string()
        );
        assert_eq!(
            AnnotationNumber::from_f64(12_000.0).unwrap().to_string(),
            "12000"
        );
        assert_eq!(AnnotationNumber::from_f64(1.5).unwrap().to_string(), "1.5");
        assert!(AnnotationNumber::from_f64(f64::NAN).is_none());
        assert!(AnnotationNumber::from_f64(f64::INFINITY).is_none());
    }

    #[test]
    fn annotation_supports_all_value_shapes() {
        let values = [
            AnnotationValue::Number(AnnotationNumber::from_i64(12_000)),
            AnnotationValue::String("Mithnaur".to_owned()),
            AnnotationValue::Bool(true),
            AnnotationValue::Null,
        ];
        assert_eq!(values.len(), 4);
        assert_ne!(values[0], values[1]);
    }
}

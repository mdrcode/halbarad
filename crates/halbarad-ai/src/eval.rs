use crate::Importance;

/// Per-class confusion counts for an importance score.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClassStats {
    pub true_positive: usize,
    pub false_positive: usize,
    pub false_negative: usize,
}

impl ClassStats {
    /// Precision for this class, or `None` when nothing was predicted.
    pub fn precision(&self) -> Option<f64> {
        let predicted = self.true_positive + self.false_positive;
        (predicted > 0).then(|| self.true_positive as f64 / predicted as f64)
    }

    /// Recall for this class, or `None` when the class has no expected cases.
    pub fn recall(&self) -> Option<f64> {
        let expected = self.true_positive + self.false_negative;
        (expected > 0).then(|| self.true_positive as f64 / expected as f64)
    }
}

/// Offline classification metrics including fail-open accounting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EvaluationReport {
    total: usize,
    classified: usize,
    fail_open: usize,
    correct: usize,
    classes: [ClassStats; 4],
    false_folds: usize,
    true_non_ignorable: usize,
}

impl EvaluationReport {
    /// Record one expected label and its optional predicted label.
    ///
    /// `None` represents an unclassified/fail-open result: the line is
    /// displayed and is not counted as a classified prediction.
    pub fn record(&mut self, expected: Importance, predicted: Option<Importance>) {
        self.total += 1;
        if expected != Importance::Ignorable {
            self.true_non_ignorable += 1;
        }

        let Some(predicted) = predicted else {
            self.fail_open += 1;
            return;
        };

        self.classified += 1;
        let expected_index = (expected.value() - 1) as usize;
        let predicted_index = (predicted.value() - 1) as usize;

        if expected == predicted {
            self.correct += 1;
            self.classes[expected_index].true_positive += 1;
        } else {
            self.classes[expected_index].false_negative += 1;
            self.classes[predicted_index].false_positive += 1;
        }

        if expected != Importance::Ignorable && predicted == Importance::Ignorable {
            self.false_folds += 1;
        }
    }

    pub fn total(&self) -> usize {
        self.total
    }

    pub fn classified(&self) -> usize {
        self.classified
    }

    pub fn fail_open(&self) -> usize {
        self.fail_open
    }

    pub fn correct(&self) -> usize {
        self.correct
    }

    /// Accuracy over classified predictions, or `None` if none were classified.
    pub fn accuracy(&self) -> Option<f64> {
        (self.classified > 0).then(|| self.correct as f64 / self.classified as f64)
    }

    /// Fraction of corpus lines that received a parsed prediction.
    pub fn coverage(&self) -> Option<f64> {
        (self.total > 0).then(|| self.classified as f64 / self.total as f64)
    }

    pub fn class(&self, importance: Importance) -> &ClassStats {
        &self.classes[(importance.value() - 1) as usize]
    }

    /// Recall for important (`1`) lines over classified predictions.
    pub fn important_recall(&self) -> Option<f64> {
        self.class(Importance::Important).recall()
    }

    pub fn false_folds(&self) -> usize {
        self.false_folds
    }

    /// False-fold rate over all non-ignorable expected lines, including
    /// unclassified/fail-open cases (which do not fold).
    pub fn false_fold_rate(&self) -> Option<f64> {
        (self.true_non_ignorable > 0)
            .then(|| self.false_folds as f64 / self.true_non_ignorable as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perfect_predictions_score_full_accuracy() {
        let mut report = EvaluationReport::default();
        for importance in Importance::ALL {
            report.record(importance, Some(importance));
        }

        assert_eq!(report.total(), 4);
        assert_eq!(report.classified(), 4);
        assert_eq!(report.fail_open(), 0);
        assert_eq!(report.correct(), 4);
        assert_eq!(report.accuracy(), Some(1.0));
        assert_eq!(report.coverage(), Some(1.0));
        assert_eq!(report.important_recall(), Some(1.0));
        assert_eq!(report.false_fold_rate(), Some(0.0));
        for importance in Importance::ALL {
            assert_eq!(report.class(importance).precision(), Some(1.0));
            assert_eq!(report.class(importance).recall(), Some(1.0));
        }
    }

    #[test]
    fn tracks_confusions_fail_open_and_false_folds() {
        let mut report = EvaluationReport::default();
        report.record(Importance::Ignorable, Some(Importance::Ignorable));
        report.record(Importance::Background, Some(Importance::Ignorable));
        report.record(Importance::Important, Some(Importance::Normal));
        report.record(Importance::Important, None);

        assert_eq!(report.total(), 4);
        assert_eq!(report.classified(), 3);
        assert_eq!(report.fail_open(), 1);
        assert_eq!(report.correct(), 1);
        assert_eq!(report.accuracy(), Some(1.0 / 3.0));
        assert_eq!(report.coverage(), Some(0.75));
        assert_eq!(report.false_folds(), 1);
        assert_eq!(report.false_fold_rate(), Some(1.0 / 3.0));
        assert_eq!(report.important_recall(), Some(0.0));

        assert_eq!(
            report.class(Importance::Ignorable),
            &ClassStats {
                true_positive: 1,
                false_positive: 1,
                false_negative: 0,
            }
        );
        assert_eq!(
            report.class(Importance::Background),
            &ClassStats {
                true_positive: 0,
                false_positive: 0,
                false_negative: 1,
            }
        );
        assert_eq!(report.class(Importance::Ignorable).precision(), Some(0.5));
        assert_eq!(report.class(Importance::Background).recall(), Some(0.0));
        assert_eq!(report.class(Importance::Normal).precision(), Some(0.0));
    }

    #[test]
    fn empty_report_rates_are_unavailable() {
        let report = EvaluationReport::default();
        assert_eq!(report.accuracy(), None);
        assert_eq!(report.coverage(), None);
        assert_eq!(report.important_recall(), None);
        assert_eq!(report.false_fold_rate(), None);
    }
}

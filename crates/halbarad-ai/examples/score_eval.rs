use std::env;
use std::error::Error;
use std::fs;
use std::io;

use halbarad_ai::{EvaluationReport, Importance};

fn parse_importance(
    value: &str,
    context: &str,
) -> Result<Importance, Box<dyn Error + Send + Sync>> {
    match value.trim() {
        "1" => Ok(Importance::Important),
        "2" => Ok(Importance::Normal),
        "3" => Ok(Importance::Background),
        "4" => Ok(Importance::Ignorable),
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{context}: expected 1, 2, 3, 4, or ?, got {other:?}"),
        )
        .into()),
    }
}

fn predicted(line: &str, index: usize) -> Result<Option<Importance>, Box<dyn Error + Send + Sync>> {
    match line.trim() {
        "?" | "" => Ok(None),
        value => parse_importance(value, &format!("prediction line {}", index + 1)).map(Some),
    }
}

fn format_rate(rate: Option<f64>) -> String {
    rate.map_or_else(
        || "n/a".to_owned(),
        |value| format!("{:.1}%", value * 100.0),
    )
}

fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let mut args = env::args().skip(1);
    let eval_path = args.next().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: score_eval <eval-corpus.jsonl> <predictions.txt>",
        )
    })?;
    let prediction_path = args.next().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: score_eval <eval-corpus.jsonl> <predictions.txt>",
        )
    })?;

    let eval_text = fs::read_to_string(&eval_path)?;
    let prediction_text = fs::read_to_string(&prediction_path)?;

    let mut expected = Vec::new();
    for (index, line) in eval_text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let value: serde_json::Value = serde_json::from_str(line)
            .map_err(|error| format!("evaluation line {}: {error}", index + 1))?;
        let label = value["label"]
            .as_u64()
            .ok_or_else(|| format!("evaluation line {}: missing numeric label", index + 1))?;
        let importance = u8::try_from(label)
            .ok()
            .and_then(Importance::from_value)
            .ok_or_else(|| format!("evaluation line {}: invalid label {label}", index + 1))?;
        expected.push(importance);
    }

    let predictions = prediction_text
        .lines()
        .enumerate()
        .map(|(index, line)| predicted(line, index))
        .collect::<Result<Vec<_>, _>>()?;
    if predictions.len() != expected.len() {
        return Err(format!(
            "expected {} predictions, found {}",
            expected.len(),
            predictions.len()
        )
        .into());
    }

    let mut report = EvaluationReport::default();
    for (expected, predicted) in expected.into_iter().zip(predictions) {
        report.record(expected, predicted);
    }

    println!("total: {}", report.total());
    println!("classified: {}", report.classified());
    println!("fail_open: {}", report.fail_open());
    println!("coverage: {}", format_rate(report.coverage()));
    println!("accuracy: {}", format_rate(report.accuracy()));
    println!(
        "important_recall: {}",
        format_rate(report.important_recall())
    );
    println!("false_fold_rate: {}", format_rate(report.false_fold_rate()));
    for importance in Importance::ALL {
        let stats = report.class(importance);
        println!(
            "class {}: precision={} recall={}",
            importance.value(),
            format_rate(stats.precision()),
            format_rate(stats.recall())
        );
    }

    Ok(())
}

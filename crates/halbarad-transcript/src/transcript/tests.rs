use std::sync::{Arc, Mutex};

use super::*;
use crate::{LineId, LineKind, Timestamp, TranscriptLine};

#[derive(Clone)]
struct RecordingObserver(Arc<Mutex<Vec<TranscriptLine>>>);

impl TranscriptObserver for RecordingObserver {
    fn line_bound(&mut self, line: &TranscriptLine) {
        self.0.lock().unwrap().push(line.clone());
    }
}

fn line(text: &str) -> TranscriptLine {
    TranscriptLine::new(text, LineKind::ServerOutput)
}

fn texts(transcript: &Transcript) -> Vec<&str> {
    transcript.lines().map(TranscriptLine::text).collect()
}

#[test]
fn evicts_oldest_lines_when_line_limit_is_exceeded() {
    let mut transcript = Transcript::new(2).unwrap();
    transcript
        .commit(["one", "two", "three"].map(line))
        .unwrap();

    assert_eq!(texts(&transcript), ["two", "three"]);
    assert_eq!(transcript.len(), 2);
}

#[test]
fn set_limits_evicts_oldest_lines_when_shrunk() {
    let mut transcript = Transcript::new(10).unwrap();
    transcript
        .commit(["one", "two", "three"].map(line))
        .unwrap();

    transcript.set_limits(2).unwrap();
    assert_eq!(texts(&transcript), ["two", "three"]);

    transcript.set_limits(1).unwrap();
    assert_eq!(texts(&transcript), ["three"]);
}

#[test]
fn zero_line_limit_is_rejected() {
    let error = Transcript::new(0).unwrap_err();
    assert_eq!(error, TranscriptLimitError::ZeroLines);

    let mut transcript = Transcript::new(2).unwrap();
    let error = transcript.set_limits(0).unwrap_err();
    assert_eq!(error, TranscriptLimitError::ZeroLines);
    assert_eq!(transcript.max_lines(), 2);
}

#[test]
fn default_transcript_enforces_its_line_bound() {
    let mut transcript = Transcript::default();
    let total = DEFAULT_TRANSCRIPT_MAX_LINES + 2;
    for index in 0..total {
        transcript.push(line(&format!("line-{index}"))).unwrap();
    }

    assert_eq!(transcript.len(), DEFAULT_TRANSCRIPT_MAX_LINES);
    assert_eq!(
        transcript.lines().next().map(TranscriptLine::text),
        Some("line-2")
    );
    let last = format!("line-{}", total - 1);
    assert_eq!(
        transcript.lines().last().map(TranscriptLine::text),
        Some(last.as_str())
    );
}

#[test]
fn binding_assigns_monotonic_ids_and_timestamps() {
    let mut transcript = Transcript::new(10).unwrap();
    let timestamp = Timestamp::from_unix_millis(1234);
    let first = TranscriptLine::new("first", LineKind::ServerOutput);
    assert_eq!(first.id(), None);
    assert_eq!(first.timestamp(), None);

    let id = transcript.push_at(first, timestamp).unwrap();
    assert_eq!(id, LineId(1));

    let second = transcript.push_at(line("second"), timestamp).unwrap();
    assert_eq!(second, LineId(2));

    let lines = transcript.lines().collect::<Vec<_>>();
    assert_eq!(lines[0].id(), Some(LineId(1)));
    assert_eq!(lines[0].timestamp(), Some(timestamp));
    assert_eq!(lines[1].id(), Some(LineId(2)));
    assert_eq!(lines[1].timestamp(), Some(timestamp));
}

#[test]
fn commit_at_shares_one_timestamp_across_the_batch() {
    let mut transcript = Transcript::new(10).unwrap();
    let timestamp = Timestamp::from_unix_millis(42);
    transcript
        .commit_at(["one", "two"].map(line), timestamp)
        .unwrap();

    let lines = transcript.lines().collect::<Vec<_>>();
    assert_eq!(
        lines
            .iter()
            .map(|line| line.timestamp())
            .collect::<Vec<_>>(),
        [Some(timestamp), Some(timestamp)]
    );
    assert_eq!(
        lines.iter().map(|line| line.id()).collect::<Vec<_>>(),
        [Some(LineId(1)), Some(LineId(2))]
    );
}

#[test]
fn already_bound_line_is_rejected_without_mutating_transcript() {
    let mut transcript = Transcript::new(10).unwrap();
    let timestamp = Timestamp::from_unix_millis(10);
    transcript.push_at(line("one"), timestamp).unwrap();
    let bound = transcript.lines().next().unwrap().clone();
    let error = transcript.push(bound).unwrap_err();

    assert_eq!(error, BindError::AlreadyBound);
    assert_eq!(transcript.len(), 1);
    assert_eq!(transcript.lines().next().unwrap().id(), Some(LineId(1)));
}

#[test]
fn commit_is_atomic_when_a_later_line_is_already_bound() {
    let mut transcript = Transcript::new(10).unwrap();
    let timestamp = Timestamp::from_unix_millis(10);
    transcript.push_at(line("existing"), timestamp).unwrap();
    let bound = transcript.lines().next().unwrap().clone();

    let error = transcript
        .commit([line("new"), bound, line("later")])
        .unwrap_err();

    assert_eq!(error, BindError::AlreadyBound);
    assert_eq!(texts(&transcript), ["existing"]);
    assert_eq!(transcript.len(), 1);
}

#[test]
fn retained_lines_consume_ids_even_when_dropped() {
    let mut transcript = Transcript::new(2).unwrap();
    let timestamp = Timestamp::from_unix_millis(10);
    transcript
        .commit_at(["one", "two", "three"].map(line), timestamp)
        .unwrap();
    assert_eq!(
        transcript
            .lines()
            .map(TranscriptLine::id)
            .collect::<Vec<_>>(),
        [Some(LineId(2)), Some(LineId(3))]
    );
}

#[test]
fn set_limits_preserves_ids_and_timestamps() {
    let mut transcript = Transcript::new(10).unwrap();
    let timestamp = Timestamp::from_unix_millis(77);
    transcript
        .commit_at(["one", "two", "three"].map(line), timestamp)
        .unwrap();
    transcript.set_limits(1).unwrap();

    let retained = transcript.lines().next().unwrap();
    assert_eq!(retained.text(), "three");
    assert_eq!(retained.id(), Some(LineId(3)));
    assert_eq!(retained.timestamp(), Some(timestamp));
}

#[test]
fn commit_keeps_only_newest_retained_lines() {
    let mut transcript = Transcript::new(2).unwrap();
    let timestamp = Timestamp::from_unix_millis(9);
    transcript
        .commit_at(["one", "two", "three"].map(line), timestamp)
        .unwrap();

    assert_eq!(texts(&transcript), ["two", "three"]);
    assert_eq!(transcript.last_id(), Some(LineId(3)));
    assert!(
        transcript
            .lines()
            .all(|line| line.timestamp() == Some(timestamp))
    );
}

#[test]
fn observer_sees_every_bound_line_in_order_before_eviction() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut transcript =
        Transcript::with_observer(2, RecordingObserver(Arc::clone(&seen))).unwrap();
    let timestamp = Timestamp::from_unix_millis(55);
    transcript
        .commit_at(["one", "two", "three"].map(line), timestamp)
        .unwrap();

    let observed = seen.lock().unwrap();
    assert_eq!(
        observed
            .iter()
            .map(TranscriptLine::text)
            .collect::<Vec<_>>(),
        ["one", "two", "three"]
    );
    assert_eq!(
        observed.iter().map(TranscriptLine::id).collect::<Vec<_>>(),
        [Some(LineId(1)), Some(LineId(2)), Some(LineId(3))]
    );
    assert!(
        observed
            .iter()
            .all(|line| line.timestamp() == Some(timestamp))
    );
    assert_eq!(texts(&transcript), ["two", "three"]);
}

#[test]
fn observer_does_not_see_rejected_batch_and_clear_stops_notifications() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut transcript =
        Transcript::with_observer(10, RecordingObserver(Arc::clone(&seen))).unwrap();
    let timestamp = Timestamp::from_unix_millis(10);
    let id = transcript.push_at(line("existing"), timestamp).unwrap();
    let bound = transcript.lines().next().unwrap().clone();
    assert_eq!(id, LineId(1));

    assert_eq!(
        transcript
            .commit([line("new"), bound, line("later")])
            .unwrap_err(),
        BindError::AlreadyBound
    );
    assert_eq!(seen.lock().unwrap().len(), 1);

    transcript.clear_observer();
    transcript.push_at(line("after-clear"), timestamp).unwrap();
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[test]
fn empty_commit_has_no_ids() {
    let mut transcript = Transcript::new(10).unwrap();
    transcript.commit(Vec::<TranscriptLine>::new()).unwrap();

    assert!(transcript.is_empty());
    assert_eq!(transcript.last_id(), None);
}

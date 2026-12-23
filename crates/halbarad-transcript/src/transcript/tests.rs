use super::*;
use crate::{LineId, LineKind, Timestamp, TranscriptLine};

fn line(text: &str) -> TranscriptLine {
    TranscriptLine::new(text, LineKind::ServerOutput)
}

fn texts(transcript: &Transcript) -> Vec<&str> {
    transcript.lines().map(TranscriptLine::text).collect()
}

#[test]
fn evicts_oldest_lines_when_line_limit_is_exceeded() {
    let mut transcript = Transcript::new(2, 100);
    transcript
        .commit(["one", "two", "three"].map(line))
        .unwrap();

    assert_eq!(texts(&transcript), ["two", "three"]);
    assert_eq!(transcript.len(), 2);
    assert_eq!(transcript.bytes(), "two".len() + "three".len());
}

#[test]
fn evicts_oldest_lines_when_byte_limit_is_exceeded() {
    let mut transcript = Transcript::new(10, 7);
    transcript.commit(["abc", "defg", "hi"].map(line)).unwrap();

    assert_eq!(texts(&transcript), ["defg", "hi"]);
    assert_eq!(transcript.bytes(), 6);
}

#[test]
fn set_limits_evicts_oldest_lines_when_shrunk() {
    let mut transcript = Transcript::new(10, 100);
    transcript
        .commit(["one", "two", "three"].map(line))
        .unwrap();

    transcript.set_limits(2, 100);
    assert_eq!(texts(&transcript), ["two", "three"]);

    transcript.set_limits(10, 5);
    assert_eq!(texts(&transcript), ["three"]);
    assert_eq!(transcript.bytes(), "three".len());
}

#[test]
fn byte_limit_counts_style_and_osc_bytes() {
    let styled = "\x1b[31mab\x1b[0m";
    let mut transcript = Transcript::new(10, styled.len() - 1);
    transcript.push(line(styled)).unwrap();

    assert!(transcript.is_empty());
    assert_eq!(transcript.bytes(), 0);
}

#[test]
fn oversized_line_is_dropped_without_evicting_existing_lines() {
    let mut transcript = Transcript::new(10, 4);
    transcript.commit(["one", "five!"].map(line)).unwrap();

    assert_eq!(texts(&transcript), ["one"]);
    assert_eq!(transcript.bytes(), 3);
}

#[test]
fn zero_line_limit_retains_nothing() {
    let mut transcript = Transcript::new(0, 100);
    let id = transcript.push(line("one")).unwrap();
    assert_eq!(id, LineId(1));
    assert!(transcript.is_empty());
    assert_eq!(transcript.bytes(), 0);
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
fn snapshot_is_an_independent_owned_copy() {
    let mut transcript = Transcript::new(10, 100);
    transcript.commit(["one", "two"].map(line)).unwrap();
    let snapshot = transcript.snapshot();
    transcript.push(line("three")).unwrap();

    assert_eq!(
        snapshot
            .lines()
            .iter()
            .map(TranscriptLine::text)
            .collect::<Vec<_>>(),
        ["one", "two"]
    );
    assert_eq!(snapshot.len(), 2);
    assert_eq!(
        snapshot
            .into_lines()
            .iter()
            .map(TranscriptLine::text)
            .collect::<Vec<_>>(),
        ["one", "two"]
    );
}

#[test]
fn binding_assigns_monotonic_ids_and_timestamps() {
    let mut transcript = Transcript::new(10, 100);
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
    let mut transcript = Transcript::new(10, 100);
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
    let mut transcript = Transcript::new(10, 100);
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
    let mut transcript = Transcript::new(10, 100);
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
    let mut transcript = Transcript::new(2, 100);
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

    let mut zero = Transcript::new(0, 100);
    assert_eq!(zero.push_at(line("dropped"), timestamp).unwrap(), LineId(1));
    assert_eq!(zero.push_at(line("also"), timestamp).unwrap(), LineId(2));
}

#[test]
fn set_limits_preserves_ids_and_timestamps() {
    let mut transcript = Transcript::new(10, 100);
    let timestamp = Timestamp::from_unix_millis(77);
    transcript
        .commit_at(["one", "two", "three"].map(line), timestamp)
        .unwrap();
    transcript.set_limits(1, 100);

    let retained = transcript.lines().next().unwrap();
    assert_eq!(retained.text(), "three");
    assert_eq!(retained.id(), Some(LineId(3)));
    assert_eq!(retained.timestamp(), Some(timestamp));
}

#[test]
fn snapshot_preserves_binding_metadata() {
    let mut transcript = Transcript::new(10, 100);
    let timestamp = Timestamp::from_unix_millis(5);
    transcript.push_at(line("one"), timestamp).unwrap();
    let snapshot = transcript.snapshot();
    let line = &snapshot.lines()[0];

    assert_eq!(line.id(), Some(LineId(1)));
    assert_eq!(line.timestamp(), Some(timestamp));
}

#[test]
fn commit_returns_bound_delta_even_when_retention_drops_lines() {
    let mut transcript = Transcript::new(2, 100);
    let timestamp = Timestamp::from_unix_millis(9);
    let commit = transcript
        .commit_at(["one", "two", "three"].map(line), timestamp)
        .unwrap();

    assert_eq!(commit.len(), 3);
    assert_eq!(commit.first_id(), Some(LineId(1)));
    assert_eq!(commit.last_id(), Some(LineId(3)));
    assert_eq!(
        commit.lines().map(TranscriptLine::text).collect::<Vec<_>>(),
        ["one", "two", "three"]
    );
    assert!(
        commit
            .lines()
            .all(|line| { line.id().is_some() && line.timestamp() == Some(timestamp) })
    );
    assert_eq!(texts(&transcript), ["two", "three"]);
    assert_eq!(transcript.last_id(), Some(LineId(3)));
}

#[test]
fn zero_retention_still_returns_commit_delta_and_latest_id() {
    let mut transcript = Transcript::new(0, 100);
    assert_eq!(transcript.last_id(), None);
    let commit = transcript.commit([line("one")]).unwrap();

    assert_eq!(commit.len(), 1);
    assert_eq!(commit.last_id(), Some(LineId(1)));
    assert_eq!(commit.lines().next().map(TranscriptLine::text), Some("one"));
    assert!(transcript.is_empty());
    assert_eq!(transcript.last_id(), Some(LineId(1)));
}

#[test]
fn empty_commit_has_no_delta_or_ids() {
    let mut transcript = Transcript::new(10, 100);
    let commit = transcript.commit(Vec::<TranscriptLine>::new()).unwrap();

    assert!(commit.is_empty());
    assert_eq!(commit.first_id(), None);
    assert_eq!(commit.last_id(), None);
    assert_eq!(transcript.last_id(), None);
}

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

#[test]
fn mume_sam_importance_eval_is_well_formed() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("mume/sam/importance-eval.jsonl");
    let content = fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!("read {}: {error}", path.display());
    });

    let mut ids = BTreeSet::new();
    let mut labels = BTreeSet::new();
    let mut count = 0;

    for (index, line) in content.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let value: serde_json::Value = serde_json::from_str(line)
            .unwrap_or_else(|error| panic!("line {}: {error}", index + 1));

        let id = value["id"]
            .as_str()
            .unwrap_or_else(|| panic!("line {}: missing id", index + 1));
        assert!(ids.insert(id.to_owned()), "duplicate id {id}");

        let label = value["label"]
            .as_u64()
            .unwrap_or_else(|| panic!("{id}: missing numeric label"));
        assert!((1..=3).contains(&label), "{id}: invalid label {label}");
        labels.insert(label);

        let kind = value["kind"]
            .as_str()
            .unwrap_or_else(|| panic!("{id}: missing kind"));
        assert!(
            matches!(
                kind,
                "server_output" | "user_input" | "client_notice" | "server_prompt_echo"
            ),
            "{id}: unexpected kind {kind}"
        );

        assert!(
            value["text"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty()),
            "{id}: missing text"
        );
        assert!(
            value["category"]
                .as_str()
                .is_some_and(|category| !category.is_empty()),
            "{id}: missing category"
        );
        assert!(
            value["note"].as_str().is_some_and(|note| !note.is_empty()),
            "{id}: missing note"
        );

        let protected = value["protected"]
            .as_bool()
            .unwrap_or_else(|| panic!("{id}: missing protected flag"));
        if protected {
            assert_eq!(label, 3, "{id}: protected cases must be critical");
        }

        count += 1;
    }

    assert!(count >= 10, "evaluation set too small: {count}");
    assert_eq!(labels, BTreeSet::from([1, 2, 3]));
}

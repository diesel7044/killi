use super::super::with_provider_fields;

fn fields(pairs: &[(&str, toml::Value)]) -> toml::Table {
    pairs
        .iter()
        .map(|(field, value)| (field.to_string(), value.clone()))
        .collect()
}

fn mapping(pairs: &[(&str, &str)]) -> toml::Value {
    toml::Value::Table(
        pairs
            .iter()
            .map(|(from, to)| (from.to_string(), toml::Value::from(*to)))
            .collect(),
    )
}

#[test]
fn a_provider_gets_the_fields_in_place_and_keeps_its_neighbours() {
    let text = "# top\n[providers.p]  # mine\ntype = \"openai\"\ntool_names.bash = \"old\"\ntool_names.keep = \"mine\"\napi_key_env = \"P_KEY\"\n\n# next\n[providers.q]\ntype = \"openai\"\napi_key = \"q\"\n";
    let given = fields(&[
        ("type", "openai_responses".into()),
        ("tool_names", mapping(&[("bash", "run_command")])),
        ("api_key", "new".into()),
    ]);
    let (out, changed) = with_provider_fields(text, "p", &given).unwrap();
    assert_eq!(changed, ["api_key", "tool_names", "type"]);
    assert_eq!(
        out,
        "# top\n[providers.p]  # mine\ntype = \"openai_responses\"\ntool_names = { bash = \"run_command\", keep = \"mine\" }\napi_key = \"new\"\n\n# next\n[providers.q]\ntype = \"openai\"\napi_key = \"q\"\n",
        "each field takes the place of the lines that set it"
    );
    let (again, none) = with_provider_fields(&out, "p", &given).unwrap();
    assert!(again == out && none.is_empty(), "{again}");
}

#[test]
fn a_new_field_goes_under_the_header_and_a_key_pair_collapses() {
    let text = "[providers.p]\ntype = \"openai\"\napi_key = \"same\"\napi_key_env = \"P_KEY\"\n";
    let given = fields(&[
        ("api_key", "same".into()),
        ("session_header", "x-session".into()),
    ]);
    let (out, changed) = with_provider_fields(text, "p", &given).unwrap();
    assert_eq!(changed, ["api_key", "session_header"]);
    assert_eq!(
        out,
        "[providers.p]\nsession_header = \"x-session\"\ntype = \"openai\"\napi_key = \"same\"\n",
        "only one key line stays, as only one is read"
    );
}

#[test]
fn a_provider_without_its_own_table_is_refused() {
    let text = "providers.p.type = \"openai\"\n";
    let error = with_provider_fields(text, "p", &fields(&[("type", "anthropic".into())]))
        .unwrap_err()
        .to_string();
    assert!(error.contains("no [providers.p] table"), "{error}");
}

#[test]
fn key_edits_write_named_blocks_and_keep_every_comment() {
    use crate::config::{EditableKey, KeyEdit, apply_key_edit};
    use crate::test_temp::TempDir;

    let root = TempDir::new("killi-key-edits");
    let path = root.join("config.toml");
    let text = "# top\n[providers.p]  # mine\ntype = \"openai\"\napi_key = \"first\"\n# keep this\napi_keys = [\"second\"]\n\n[providers.q]\ntype = \"openai\"\napi_key = \"other\"\n";
    std::fs::write(&path, text).unwrap();

    apply_key_edit(
        &path,
        "p",
        KeyEdit::Add(EditableKey {
            name: Some("work".into()),
            key: Some("third".into()),
            ..EditableKey::default()
        }),
    )
    .unwrap();
    let out = std::fs::read_to_string(&path).unwrap();
    for kept in [
        "# top",
        "# mine",
        "# keep this",
        "[providers.q]",
        "api_key = \"other\"",
    ] {
        assert!(out.contains(kept), "lost {kept}: {out}");
    }
    assert!(!out.contains("api_keys = [\"second\"]"), "{out}");
    assert!(out.contains("[[providers.p.keys]]"), "{out}");
    let config: crate::config::Config = toml::from_str(&out).unwrap();
    let keys = crate::config::editable_keys(&config, "p");
    assert_eq!(keys.len(), 3);
    assert_eq!(keys[0].key.as_deref(), Some("first"));
    assert_eq!(keys[1].key.as_deref(), Some("second"));
    assert_eq!(
        (keys[2].name.as_deref(), keys[2].key.as_deref()),
        (Some("work"), Some("third"))
    );

    apply_key_edit(&path, "p", KeyEdit::SetOff(0, true)).unwrap();
    let config: crate::config::Config =
        toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(crate::config::editable_keys(&config, "p")[0].off);
    apply_key_edit(&path, "p", KeyEdit::Move(2, 0)).unwrap();
    apply_key_edit(&path, "p", KeyEdit::Rename(0, Some("main".into()))).unwrap();
    apply_key_edit(&path, "p", KeyEdit::Remove(1)).unwrap();
    let config: crate::config::Config =
        toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let keys = crate::config::editable_keys(&config, "p");
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0].name.as_deref(), Some("main"));
    assert_eq!(keys[0].key.as_deref(), Some("third"));
    assert_eq!(keys[1].key.as_deref(), Some("second"));
}

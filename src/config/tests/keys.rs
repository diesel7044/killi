use super::super::{KeyFailure, KeyPick, KeyRing};

fn provider_with_every_key_field() -> super::super::Config {
    // SAFETY: these variable names are used only by this test.
    unsafe {
        std::env::set_var("KILLI_TEST_KEYS_FIRST", "env-first");
        std::env::set_var("KILLI_TEST_KEYS_MORE", "env-second");
        std::env::remove_var("KILLI_TEST_KEYS_MISSING");
    }
    toml::from_str(
        "[providers.keys-order]\n\
         type = \"openai\"\n\
         api_key = \"inline-first\"\n\
         api_key_env = \"KILLI_TEST_KEYS_FIRST\"\n\
         api_key_envs = [\"KILLI_TEST_KEYS_MORE\", \"KILLI_TEST_KEYS_MISSING\", \"KILLI_TEST_KEYS_FIRST\"]\n\
         api_keys = [\"\", \"inline-second\", \"inline-third\", \"inline-second\", \"  \"]\n\
         key_pick = \"rotate\"\n",
    )
    .unwrap()
}

#[test]
fn keys_are_ordered_deduped_and_blank_entries_are_skipped() {
    let config = provider_with_every_key_field();
    let provider = &config.providers["keys-order"];
    assert_eq!(
        provider.key_list(),
        ["env-first", "env-second", "inline-second", "inline-third"]
    );
    let sources: Vec<_> = provider
        .keyed_entries()
        .into_iter()
        .map(|(_, source)| source)
        .collect();
    assert_eq!(
        sources,
        [
            super::super::KeySource::First,
            super::super::KeySource::Env(0),
            super::super::KeySource::Inline(1),
            super::super::KeySource::Inline(2),
        ]
    );
    assert_eq!(provider.key_pick, Some(KeyPick::Rotate));
    assert_eq!(provider.key_pick.unwrap_or_default(), KeyPick::Rotate);
}

#[test]
fn an_existing_config_keeps_its_first_key_and_the_failover_default() {
    let config: super::super::Config =
        toml::from_str("[providers.old]\ntype = \"openai\"\napi_key = \"only\"\n").unwrap();
    let provider = &config.providers["old"];
    assert_eq!(provider.key_list(), ["only"]);
    assert_eq!(provider.key(), Some("only".to_string()));
    assert_eq!(provider.key_pick.unwrap_or_default(), KeyPick::Failover);
    assert_eq!(KeyPick::Failover.label(), "failover");
    assert_eq!(KeyPick::Rotate.label(), "rotate");
}

#[test]
fn two_resolves_of_one_provider_share_one_ring() {
    KeyRing::forget("keys-shared");
    let config: super::super::Config = toml::from_str(
        "[providers.keys-shared]\ntype = \"openai\"\napi_key = \"one\"\napi_keys = [\"two\"]\n\n\
         [models.\"keys-shared/m\"]\nprovider = \"keys-shared\"\nmodel = \"m\"\n",
    )
    .unwrap();
    let first = config.resolve(Some("keys-shared/m")).unwrap();
    let second = config.resolve(Some("keys-shared/m")).unwrap();
    assert_eq!(first.key(), "one");
    assert_eq!(second.key(), "one");
    let ring = first.keys.as_ref().unwrap();
    ring.failed(0, KeyFailure::Auth, None)
        .expect("a second key is usable");
    assert_eq!(first.key(), "two");
    assert_eq!(
        second.key(),
        "two",
        "the other resolved model shares the ring"
    );
    assert_eq!(
        ring.status()[0],
        "key 1: …one — wrong key, 0 live session(s)",
        "a rejected key stays out without showing its value"
    );
}

#[test]
fn a_ring_switches_and_its_status_never_shows_a_key() {
    KeyRing::forget("keys-status");
    let ring = KeyRing::shared(
        "keys-status",
        ["first-secret", "second-secret"]
            .into_iter()
            .map(str::to_string)
            .collect(),
        KeyPick::Failover,
    );
    assert_eq!(ring.current(), Some("first-secret".to_string()));
    let notice = ring.failed(
        0,
        KeyFailure::RateLimited,
        Some(std::time::Duration::from_millis(20)),
    );
    let notice = notice.expect("another key is usable");
    assert_eq!(
        notice,
        "keys-status: key 1 rate-limited, now using key 2 of 2"
    );
    assert!(!notice.contains("secret"), "{notice}");
    assert_eq!(ring.current(), Some("second-secret".to_string()));
    let status = ring.status().join(" | ");
    assert!(
        status.contains("key 1:") && status.contains("resting until"),
        "{status}"
    );
    assert!(
        status.contains("key 2:") && status.contains("works, in use"),
        "{status}"
    );
    assert!(!status.contains("secret"), "{status}");

    std::thread::sleep(std::time::Duration::from_millis(30));
    assert!(
        ring.status()[0].contains("works"),
        "the cooldown passed: {:?}",
        ring.status()
    );
    let back = ring.failed(1, KeyFailure::RateLimited, None);
    assert_eq!(
        back.as_deref(),
        Some("keys-status: key 2 rate-limited, now using key 1 of 2"),
        "the cooled down key is usable again"
    );
}

fn pinned_config(name: &str) -> super::super::Config {
    let source = format!(
        "[providers.{name}]\ntype = \"openai\"\napi_key = \"one\"\napi_keys = [\"two\", \"three\"]\n\n\
         [models.\"{name}/m\"]\nprovider = \"{name}\"\nmodel = \"m\"\n"
    );
    toml::from_str(&source).unwrap()
}

#[test]
fn a_suffix_pins_one_key_and_leaves_the_alias_a_model_lookup_can_use() {
    KeyRing::forget("keys-pin");
    let config = pinned_config("keys-pin");
    let first = config.resolve(Some("keys-pin/m")).unwrap();
    let second = config.resolve(Some("keys-pin/m#2")).unwrap();
    assert_eq!(first.alias, "keys-pin/m");
    assert_eq!(first.key_number, None);
    assert_eq!(first.key(), "one");
    assert_eq!(
        second.alias, "keys-pin/m",
        "the base alias stays a config key"
    );
    assert_eq!(second.key_number, Some(2));
    assert_eq!(second.api_key, "two");
    assert_eq!(second.key(), "two");
    assert_eq!(
        second.keys.as_ref().unwrap().current_index(),
        1,
        "the pinned handle reports the key it sends"
    );
    assert_eq!(
        first.keys.as_ref().unwrap().current_index(),
        0,
        "pinning did not move the shared cursor"
    );
    assert_eq!(config.efforts("keys-pin/m#2"), config.efforts("keys-pin/m"));
    assert!(config.model_allowed("keys-pin/m#2"));
    assert!(!config.missing_key(Some("keys-pin/m#2")));
    assert_eq!(
        second.alias_with_key(),
        "keys-pin/m#2",
        "the typed alias is kept for config writes"
    );
    assert_eq!(second.display_with_key(), "keys-pin/m#2");

    let deferred = config.resolve_without_key(Some("keys-pin/m#3")).unwrap();
    assert_eq!(deferred.api_key, "three");
    assert_eq!(deferred.key_number, Some(3));
}

#[test]
fn an_out_of_range_zero_or_missing_key_suffix_names_the_provider_and_key() {
    KeyRing::forget("keys-range");
    let config = pinned_config("keys-range");
    for (alias, number, count) in [("keys-range/m#4", 4, 3), ("keys-range/m#0", 0, 3)] {
        let error = config.resolve(Some(alias)).unwrap_err().to_string();
        assert_eq!(
            error,
            format!("provider keys-range has only {count} key(s); `{alias}` names key {number}")
        );
    }
    let empty: super::super::Config = toml::from_str(
        "[providers.keys-no-key]\ntype = \"openai\"\n\n\
         [models.\"keys-no-key/m\"]\nprovider = \"keys-no-key\"\nmodel = \"m\"\n",
    )
    .unwrap();
    let error = empty
        .resolve_without_key(Some("keys-no-key/m#1"))
        .unwrap_err()
        .to_string();
    assert_eq!(
        error,
        "provider keys-no-key has only 0 key(s); `keys-no-key/m#1` names key 1"
    );
}

#[test]
fn named_keys_follow_the_old_fields_and_skip_switch_off() {
    super::super::KeyRing::forget("keys-named");
    let config: super::super::Config = toml::from_str(
        "[providers.keys-named]\ntype = \"openai\"\napi_key = \"legacy\"\n\n\
         [[providers.keys-named.keys]]\nname = \"work\"\nkey = \"named-secret\"\n\n\
         [[providers.keys-named.keys]]\nname = \"spare\"\nkey_env = \"KILLI_TEST_NAMED_KEY\"\noff = true\n\n\
         [models.\"keys-named/m\"]\nprovider = \"keys-named\"\nmodel = \"m\"\n",
    )
    .unwrap();
    // SAFETY: variable name is used only by this test.
    unsafe {
        std::env::set_var("KILLI_TEST_NAMED_KEY", "from-env");
    }
    let provider = &config.providers["keys-named"];
    assert_eq!(provider.key_list(), ["legacy", "named-secret"]);
    let ring = provider.ring("keys-named");
    assert_eq!(ring.len(), 3);
    let rows = ring.rows();
    assert_eq!(rows[0].label, "…gacy");
    assert_eq!(rows[1].label, "work");
    assert_eq!(rows[2].label, "spare");
    assert!(rows[2].off);
    assert!(rows.iter().all(|row| !row.state.contains("off") || row.off));
    assert_eq!(ring.current().as_deref(), Some("legacy"));
    assert!(
        ring.status()
            .iter()
            .all(|line| !line.contains("named-secret"))
    );
}

#[test]
fn least_used_keeps_the_turn_and_skips_unusable_keys() {
    let ring = KeyRing::fresh(
        "keys-balance",
        ["a", "b", "c"]
            .into_iter()
            .map(|value| crate::config::KeyInfo::new(value, None, None, false))
            .collect(),
        KeyPick::Failover,
    );
    assert_eq!(ring.least_used(), 0);
    assert_eq!(
        ring.least_used(),
        0,
        "ties stay on the key for the prompt cache"
    );
    ring.failed(0, KeyFailure::Auth, None);
    assert_eq!(ring.least_used(), 1, "the wrong key is never picked");
    ring.failed(1, KeyFailure::RateLimited, None);
    assert_eq!(ring.least_used(), 2, "a resting key is never picked");
}

use crate::config::Config;
use crate::test_temp::{Home, TempDir};

use super::*;

fn config(extra: &str) -> Config {
    config_with_models(
        "[models.\"test/a\"]\nprovider = \"test\"\nmodel = \"a\"\n\n\
         [models.\"test/b\"]\nprovider = \"test\"\nmodel = \"b\"\n\n\
         [models.\"test/c\"]\nprovider = \"test\"\nmodel = \"c\"\n",
        extra,
    )
}

fn config_with_models(models: &str, extra: &str) -> Config {
    toml::from_str(&format!(
        "[providers.test]\ntype = \"openai\"\napi_key = \"k\"\n\n\
         {models}\n{extra}"
    ))
    .unwrap()
}

#[test]
fn old_delegation_keys_parse_and_are_ignored() {
    let parsed: Config = toml::from_str(
        "[delegation]\nenabled = false\nmodel = \"test/a\"\neffort = \"high\"\n\n\
         [delegation.agents.search]\nenabled = true\nmodels = [\"test/a\"]\nallow_same_model = true\n",
    )
    .unwrap();
    assert_eq!(parsed.delegation.enabled, Some(false));
    assert_eq!(
        parsed.delegation.agents["search"].allow_same_model,
        Some(true)
    );
    let delegation = Delegation::for_session(parsed);
    assert!(delegation.names().is_empty(), "old types are not routes");
}

#[test]
fn routes_are_types_named_by_their_purpose() {
    let cfg = config(
        "[routes.code]\npurpose = \"Writes code\"\nmodels = [\"test/a\", \"test/b\"]\n\n\
         [routes.hidden]\npurpose = \"Off\"\nmodels = [\"test/a\"]\noff = true\n",
    );
    let delegation = Delegation::for_session(cfg);
    assert_eq!(delegation.names(), ["code"]);
    let kind = delegation.kind("code").unwrap();
    assert_eq!(kind.description, "Writes code");
    assert_eq!(kind.models, ["test/a", "test/b"]);
    assert!(delegation.kind("hidden").is_none());
    assert!(!delegation.is_offered("hidden"));
}

#[test]
fn calls_go_around_a_routes_models_in_order_across_windows() {
    let root = TempDir::new("killi-route-turns");
    let _home = Home::set(root.path());
    let cfg = config(
        "[routes.code]\npurpose = \"Writes\"\nmodels = [\"test/a\", \"test/b\", \"test/c\"]\n",
    );
    let one = Delegation::for_session(cfg);
    let two = Delegation::for_session(config(
        "[routes.code]\npurpose = \"Writes\"\nmodels = [\"test/a\", \"test/b\", \"test/c\"]\n",
    ));
    let none: HashSet<String> = HashSet::new();
    let mut seen = Vec::new();
    for i in 0..6 {
        let delegation = if i % 2 == 0 { &one } else { &two };
        let clients = delegation.candidates("code", false, &none, &none).unwrap();
        seen.push(clients[0].model.alias.clone());
    }
    assert_eq!(
        seen,
        ["test/a", "test/b", "test/c", "test/a", "test/b", "test/c"]
    );
}

#[test]
fn resting_and_failed_models_are_skipped_and_spare_is_last() {
    let root = TempDir::new("killi-route-spare");
    let _home = Home::set(root.path());
    let cfg = config(
        "[routes.code]\npurpose = \"Writes\"\nmodels = [\"test/a\", \"test/b\"]\nspare = \"test/c\"\n",
    );
    let delegation = Delegation::for_session(cfg);
    let rested: HashSet<String> = ["test/a".into()].into_iter().collect();
    let failed: HashSet<String> = ["test/b".into()].into_iter().collect();
    let clients = delegation
        .candidates("code", false, &rested, &failed)
        .unwrap();
    assert_eq!(clients.len(), 1);
    assert_eq!(
        clients[0].model.alias, "test/c",
        "spare only after the list"
    );
    mark_rested("test/a", 60);
    assert!(rested_models().contains("test/a"));
    let rested = rested_models();
    let clients = delegation
        .candidates("code", false, &rested, &failed)
        .unwrap();
    assert_eq!(clients[0].model.alias, "test/c");
}

#[test]
fn private_data_skips_public_only_models() {
    let root = TempDir::new("killi-route-private");
    let _home = Home::set(root.path());
    let cfg = config_with_models(
        "[models.\"test/a\"]\nprovider = \"test\"\nmodel = \"a\"\npublic_only = true\n\n\
         [models.\"test/b\"]\nprovider = \"test\"\nmodel = \"b\"\npublic_only = true\n\n\
         [models.\"test/c\"]\nprovider = \"test\"\nmodel = \"c\"\n",
        "[routes.code]\npurpose = \"Writes\"\nmodels = [\"test/a\", \"test/b\"]\nspare = \"test/c\"\n",
    );
    let delegation = Delegation::for_session(cfg);
    let none: HashSet<String> = HashSet::new();
    let clients = delegation.candidates("code", true, &none, &none).unwrap();
    assert_eq!(clients.len(), 1);
    assert_eq!(clients[0].model.alias, "test/c");

    let cfg = config_with_models(
        "[models.\"test/a\"]\nprovider = \"test\"\nmodel = \"a\"\npublic_only = true\n\n\
         [models.\"test/b\"]\nprovider = \"test\"\nmodel = \"b\"\n\n\
         [models.\"test/c\"]\nprovider = \"test\"\nmodel = \"c\"\n",
        "[routes.code]\npurpose = \"Writes\"\nmodels = [\"test/a\"]\n",
    );
    let delegation = Delegation::for_session(cfg);
    let err = delegation
        .candidates("code", true, &none, &none)
        .err()
        .unwrap();
    assert!(err.contains("private data"), "{err}");
}

#[test]
fn local_single_slot_model_never_works_for_itself_but_cloud_may() {
    let root = TempDir::new("killi-route-local");
    let _home = Home::set(root.path());
    let cfg = config_with_models(
        "[models.\"test/a\"]\nprovider = \"test\"\nmodel = \"a\"\nslots = 1\n\n\
         [models.\"test/b\"]\nprovider = \"test\"\nmodel = \"b\"\n\n\
         [models.\"test/c\"]\nprovider = \"test\"\nmodel = \"c\"\n",
        "[routes.code]\npurpose = \"Writes\"\nmodels = [\"test/a\", \"test/b\"]\n",
    );
    let delegation = Delegation::for_session(cfg.clone());
    let model = delegation.config().resolve(Some("test/a")).unwrap();
    let _guard = local_guard(&model).unwrap();
    assert!(local_busy(&model));
    assert_eq!(silence_limit(&model), Duration::from_secs(20 * 60));
    let none = HashSet::new();
    let clients = delegation.candidates("code", false, &none, &none).unwrap();
    assert_eq!(clients[0].model.alias, "test/b");
    drop(_guard);
    assert!(!local_busy(&model));
    assert_eq!(silence_limit(&model), Duration::from_secs(20 * 60));

    let cfg = config("[routes.code]\npurpose = \"Writes\"\nmodels = [\"test/b\"]\n");
    let delegation = Delegation::for_session(cfg);
    let cloud = delegation.config().resolve(Some("test/b")).unwrap();
    let _cloud_guard = local_guard(&cloud);
    assert!(_cloud_guard.is_none());
    let clients = delegation.candidates("code", false, &none, &none).unwrap();
    assert_eq!(clients[0].model.alias, "test/b");
}

#[test]
fn no_routes_answer_is_one_line_and_tools_stay_offered() {
    let cfg = config("");
    let delegation = Delegation::for_session(cfg.clone());
    let none = HashSet::new();
    assert_eq!(
        delegation
            .candidates("code", false, &none, &none)
            .err()
            .unwrap(),
        NO_ROUTES
    );
    let mut tools = crate::tools::definitions();
    let before = tools.len();
    tool_definitions(&mut tools, &cfg);
    assert_eq!(tools.len(), before);
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .collect();
    assert!(names.contains(&crate::tools::route::AGENT));
    assert!(names.contains(&crate::tools::route::AGENT_SWARM));
    assert!(names.contains(&crate::tools::route::AGENT_MESSAGE));
}

#[test]
fn the_fifth_own_action_adds_one_reminder_per_request() {
    use serde_json::json;
    let call = |name: &str| {
        json!({
            "role": "assistant",
            "tool_calls": [{"function": {"name": name}}]
        })
    };
    let prompt = json!({"role": "user", "content": "Do it"});
    let mut history = vec![prompt.clone(), call("read"), call("bash"), call("read")];
    assert!(!needs_delegation_reminder(&history, true));
    history.push(call("grep"));
    history.push(call("read"));
    assert!(needs_delegation_reminder(&history, true));
    assert!(
        !needs_delegation_reminder(&history, false),
        "with no route on there is no worker to remind about"
    );
    history.push(json!({"role": "user", "content": DELEGATE_REMINDER}));
    assert!(!needs_delegation_reminder(&history, true));
    let mut delegated = vec![prompt, call("agent")];
    for _ in 0..6 {
        delegated.push(call("bash"));
    }
    assert!(!needs_delegation_reminder(&delegated, true));
}

#[test]
fn an_unknown_route_names_the_routes_that_are_on() {
    let root = TempDir::new("killi-route-unknown");
    let _home = Home::set(root.path());
    let none = HashSet::new();
    let empty = Delegation::for_session(config(""));
    assert_eq!(
        empty
            .candidates("bogus", false, &none, &none)
            .err()
            .unwrap(),
        NO_ROUTES
    );
    let cfg = config(
        "[routes.code]\npurpose = \"Writes\"\nmodels = [\"test/a\"]\n\n\
         [routes.review]\npurpose = \"Reviews\"\nmodels = [\"test/b\"]\n\n\
         [routes.hidden]\npurpose = \"Off\"\nmodels = [\"test/c\"]\noff = true\n",
    );
    let delegation = Delegation::for_session(cfg);
    assert_eq!(
        delegation
            .candidates("bogus", false, &none, &none)
            .err()
            .unwrap(),
        "No route `bogus`. Routes: code, review."
    );
}

#[test]
fn a_marked_failed_model_only_rests_for_the_given_seconds() {
    let root = TempDir::new("killi-route-rest-only");
    let _home = Home::set(root.path());
    let cfg = config("[routes.code]\npurpose = \"Writes\"\nmodels = [\"test/a\", \"test/b\"]\n");
    let delegation = Delegation::for_session(cfg);
    let none = HashSet::new();
    delegation.mark_failed("test/a", 60);
    assert!(rested_models().contains("test/a"));
    let clients = delegation
        .candidates("code", false, &rested_models(), &none)
        .unwrap();
    assert_eq!(clients[0].model.alias, "test/b");
    mark_rested("test/a", 0);
    assert!(!rested_models().contains("test/a"));
    let clients = delegation
        .candidates("code", false, &rested_models(), &none)
        .unwrap();
    assert!(clients.iter().any(|c| c.model.alias == "test/a"));
}

#[test]
fn spare_takes_a_string_or_a_list() {
    let one: Config = toml::from_str(
        "[routes.code]\npurpose = \"Writes\"\nmodels = [\"test/a\"]\nspare = \"test/c\"\n",
    )
    .unwrap();
    assert_eq!(one.routes["code"].spare, ["test/c"]);
    let many: Config = toml::from_str(
        "[routes.code]\npurpose = \"Writes\"\nmodels = [\"test/a\"]\nspare = [\"test/b\", \"test/c\"]\n",
    )
    .unwrap();
    assert_eq!(many.routes["code"].spare, ["test/b", "test/c"]);
}

#[test]
fn neighbouring_spares_of_one_model_take_turns_and_steps_keep_their_order() {
    let root = TempDir::new("killi-route-spares");
    let _home = Home::set(root.path());
    let cfg: Config = toml::from_str(
        "[providers.test]\ntype = \"openai\"\napi_key = \"k\"\n\n\
         [providers.alt]\ntype = \"openai\"\napi_key = \"k\"\n\n\
         [models.\"test/b\"]\nprovider = \"test\"\nmodel = \"b\"\n\n\
         [models.\"alt/b\"]\nprovider = \"alt\"\nmodel = \"b\"\n\n\
         [models.\"test/c\"]\nprovider = \"test\"\nmodel = \"c\"\n\n\
         [routes.code]\npurpose = \"Writes\"\nmodels = []\nspare = [\"test/b\", \"alt/b\", \"test/c\"]\n",
    )
    .unwrap();
    let delegation = Delegation::for_session(cfg);
    let none: HashSet<String> = HashSet::new();
    let mut seen = Vec::new();
    for _ in 0..4 {
        let clients = delegation.candidates("code", false, &none, &none).unwrap();
        let aliases: Vec<String> = clients.iter().map(|c| c.model.alias.clone()).collect();
        seen.push(aliases);
    }
    assert_eq!(seen[0], ["test/b", "alt/b", "test/c"]);
    assert_eq!(seen[1], ["alt/b", "test/b", "test/c"]);
    assert_eq!(seen[2], ["test/b", "alt/b", "test/c"]);
    assert_eq!(seen[3], ["alt/b", "test/b", "test/c"]);
}

#[test]
fn every_spare_of_one_model_follows_the_first_and_all_failed_ones_are_reachable() {
    let root = TempDir::new("killi-route-spare-group");
    let _home = Home::set(root.path());
    let cfg: Config = toml::from_str(
        "[providers.one]\ntype = \"openai\"\napi_key = \"k\"\n\n\
         [providers.two]\ntype = \"openai\"\napi_key = \"k\"\n\n\
         [providers.three]\ntype = \"openai\"\napi_key = \"k\"\n\n\
         [models.\"one/m\"]\nprovider = \"one\"\nmodel = \"m\"\n\n\
         [models.\"two/m\"]\nprovider = \"two\"\nmodel = \"m\"\n\n\
         [models.\"three/m\"]\nprovider = \"three\"\nmodel = \"m\"\n\n\
         [routes.code]\npurpose = \"Writes\"\nmodels = [\"one/m\"]\nspare = [\"two/m\", \"three/m\"]\n",
    )
    .unwrap();
    let delegation = Delegation::for_session(cfg);
    let none = HashSet::new();
    let aliases = |failed: &[&str]| {
        let failed: HashSet<String> = failed.iter().map(|s| s.to_string()).collect();
        delegation
            .candidates("code", false, &none, &failed)
            .unwrap()
            .iter()
            .map(|c| c.model.alias.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(aliases(&[]), ["one/m", "two/m", "three/m"]);
    let after_one = aliases(&["one/m"]);
    assert_eq!(after_one.len(), 2);
    assert!(after_one.contains(&"two/m".to_string()));
    assert!(after_one.contains(&"three/m".to_string()));
    assert_eq!(aliases(&["one/m", "two/m"]), ["three/m"]);
}

#[test]
fn pinned_keys_are_distinct_candidates_but_share_local_guard_identity() {
    let root = TempDir::new("killi-route-key-suffix");
    let _home = Home::set(root.path());
    crate::config::KeyRing::forget("keys-route-dedup");
    let cfg: Config = toml::from_str(
        "[providers.keys-route-dedup]\ntype = \"openai\"\napi_key = \"one\"\napi_keys = [\"two\"]\n\n\
         [models.\"keys-route-dedup/m\"]\nprovider = \"keys-route-dedup\"\nmodel = \"m\"\nslots = 1\n\n\
         [routes.code]\npurpose = \"Writes\"\nmodels = [\"keys-route-dedup/m#1\", \"keys-route-dedup/m#2\"]\n",
    )
    .unwrap();
    let delegation = Delegation::for_session(cfg);
    let none = HashSet::new();
    let clients = delegation.candidates("code", false, &none, &none).unwrap();
    assert_eq!(
        clients
            .iter()
            .map(|c| c.model.api_key.clone())
            .collect::<Vec<_>>(),
        ["one", "two"]
    );
    let first = delegation
        .config()
        .resolve(Some("keys-route-dedup/m#1"))
        .unwrap();
    let second = delegation
        .config()
        .resolve(Some("keys-route-dedup/m#2"))
        .unwrap();
    let _guard = local_guard(&first).unwrap();
    assert!(local_busy(&second));
}

#[test]
fn a_pinned_rest_rests_only_that_key_and_an_unpinned_rest_covers_every_key() {
    let root = TempDir::new("killi-route-rest-key");
    let _home = Home::set(root.path());
    crate::config::KeyRing::forget("keys-route-rest");
    let cfg: Config = toml::from_str(
        "[providers.keys-route-rest]\ntype = \"openai\"\napi_key = \"one\"\napi_keys = [\"two\"]\n\n\
         [models.\"keys-route-rest/m\"]\nprovider = \"keys-route-rest\"\nmodel = \"m\"\n\n\
         [routes.code]\npurpose = \"Writes\"\nmodels = [\"keys-route-rest/m#1\", \"keys-route-rest/m#2\"]\n",
    )
    .unwrap();
    let delegation = Delegation::for_session(cfg);
    let none = HashSet::new();
    mark_rested("keys-route-rest/m#1", 60);
    let rested = rested_models();
    assert!(rested.contains("keys-route-rest/m#1"));
    assert!(!rested.contains("keys-route-rest/m"));
    let clients = delegation
        .candidates("code", false, &rested, &none)
        .unwrap();
    assert_eq!(
        clients
            .iter()
            .map(|c| c.model.key_number)
            .collect::<Vec<_>>(),
        [Some(2)]
    );
    mark_rested("keys-route-rest/m", 60);
    let rested = rested_models();
    assert!(
        delegation
            .candidates("code", false, &rested, &none)
            .is_err()
    );
}

#[test]
fn a_resting_model_is_skipped_and_a_bad_date_is_only_a_warning() {
    let root = TempDir::new("killi-route-rest");
    let _home = Home::set(root.path());
    let cfg: Config = toml::from_str(
        "[providers.test]\ntype = \"openai\"\napi_key = \"k\"\n\n\
         [models.\"test/a\"]\nprovider = \"test\"\nmodel = \"a\"\nrest_until = \"2999-01-01\"\n\n\
         [models.\"test/b\"]\nprovider = \"test\"\nmodel = \"b\"\n\n\
         [routes.code]\npurpose = \"Writes\"\nmodels = [\"test/a\", \"test/b\"]\n",
    )
    .unwrap();
    assert!(cfg.rest_warnings().is_empty());
    let delegation = Delegation::for_session(cfg);
    let none: HashSet<String> = HashSet::new();
    assert_eq!(
        delegation.candidates("code", false, &none, &none).unwrap()[0]
            .model
            .alias,
        "test/b"
    );

    let past: Config = toml::from_str(
        "[providers.test]\ntype = \"openai\"\napi_key = \"k\"\n\n\
         [models.\"test/a\"]\nprovider = \"test\"\nmodel = \"a\"\nrest_until = \"2020-01-01\"\n\n\
         [routes.code]\npurpose = \"Writes\"\nmodels = [\"test/a\"]\n",
    )
    .unwrap();
    assert_eq!(
        Delegation::for_session(past)
            .candidates("code", false, &none, &none)
            .unwrap()[0]
            .model
            .alias,
        "test/a"
    );

    let bad: Config = toml::from_str(
        "[providers.test]\ntype = \"openai\"\napi_key = \"k\"\n\n\
         [models.\"test/a\"]\nprovider = \"test\"\nmodel = \"a\"\nrest_until = \"tomorrow\"\n\n\
         [routes.code]\npurpose = \"Writes\"\nmodels = [\"test/a\"]\n",
    )
    .unwrap();
    assert_eq!(bad.rest_warnings().len(), 1);
    assert_eq!(
        Delegation::for_session(bad)
            .candidates("code", false, &none, &none)
            .unwrap()[0]
            .model
            .alias,
        "test/a"
    );
}

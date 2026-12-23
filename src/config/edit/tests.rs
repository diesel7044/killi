#[test]
fn swarm_parallel_is_replaced_in_place_and_keeps_other_agent_keys() {
    let root = crate::test_temp::TempDir::new("killi-swarm");
    let path = root.join("config.toml");
    std::fs::write(
        &path,
        "# my config\n\n[agent]\nswarm = true\npeers = false # keep\n",
    )
    .unwrap();

    super::set_swarm_parallel(&path, 16).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let config: super::Config = toml::from_str(&text).unwrap();
    assert_eq!(config.agent.swarm_parallel, Some(16));
    assert!(text.contains("swarm = true"), "swarm stays as it was");
    assert!(text.contains("# my config"), "{text}");
    assert!(text.contains("peers = false # keep"), "{text}");

    super::set_swarm_parallel(&path, 0).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("swarm_parallel"), "{text}");
}

#[test]
fn plan_mode_is_replaced_in_place_without_touching_other_agent_keys() {
    let root = crate::test_temp::TempDir::new("killi-plan-mode");
    let path = root.join("config.toml");
    std::fs::write(
        &path,
        "# my config\n\n[agent]\nswarm = false # keep\nplan_mode = false\n",
    )
    .unwrap();

    super::set_plan_mode(&path, true).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("# my config"), "{text}");
    assert!(text.contains("plan_mode = true"), "{text}");
    assert!(!text.contains("plan_mode = false"), "{text}");
    assert!(text.contains("swarm = false # keep"), "{text}");
    let config: super::Config = toml::from_str(&text).unwrap();
    assert!(config.agent.plan_mode_on());

    super::set_plan_mode(&path, false).unwrap();
    let config: super::Config = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(!config.agent.plan_mode_on());

    let bare = root.join("bare.toml");
    std::fs::write(&bare, "default_model = \"test/model\"\n").unwrap();
    super::set_plan_mode(&bare, true).unwrap();
    let text = std::fs::read_to_string(&bare).unwrap();
    assert!(text.contains("[agent]\nplan_mode = true"), "{text}");
}

#[test]
fn removing_models_drops_only_that_providers_stale_ones() {
    let root = crate::test_temp::TempDir::new("killi-models");
    let path = root.join("config.toml");
    std::fs::write(
        &path,
        "# my config\ndefault_model = \"zai/glm-5.3\"\n\n\
         [providers.zai]\ntype = \"openai\"\napi_key = \"k\"\n\n\
         [providers.go]\ntype = \"openai\"\napi_key = \"k\"\n\n\
         # keep\n[models.\"zai/glm-5.3\"]\nprovider = \"zai\"\nmodel = \"glm-5.3\"\n\n\
         # stale\n[models.\"go/gone\"]\nprovider = \"go\"\nmodel = \"gone\"\n\n\
         # served\n[models.\"go/kept\"]\nprovider = \"go\"\nmodel = \"kept\"\n",
    )
    .unwrap();
    let dropped = super::remove_models(&path, "go", &["go/kept".to_string()]).unwrap();
    assert_eq!(dropped, vec!["go/gone".to_string()]);
    let text = std::fs::read_to_string(&path).unwrap();
    let config: super::Config = toml::from_str(&text).unwrap();
    assert!(config.models.contains_key("go/kept"), "{text}");
    assert!(!config.models.contains_key("go/gone"), "{text}");
    assert!(config.models.contains_key("zai/glm-5.3"), "{text}");
    assert!(text.contains("# keep"), "{text}");
    assert!(
        text.contains("\n\n# served\n[models.\"go/kept\"]"),
        "the comment above the next table stays: {text}"
    );
}

#[test]
fn syncing_keeps_custom_aliases_for_served_model_ids() {
    let root = crate::test_temp::TempDir::new("killi-custom-alias");
    let path = root.join("config.toml");
    std::fs::write(
        &path,
        "default_model = \"zai/fast\"\n\n[providers.zai]\ntype = \"openai\"\napi_key = \"k\"\n\n[models.\"zai/fast\"]\nprovider = \"zai\"\nmodel = \"glm-5.3\"\nmax_context_size = 123456\n\n[models.\"zai/hidden\"]\nprovider = \"zai\"\nmodel = \"glm-5.3\"\n\n[models.\"zai/old\"]\nprovider = \"zai\"\nmodel = \"glm-4.5\"\n\n[models_filter.zai]\nexclude = [\"zai/hidden\"]\n",
    )
    .unwrap();
    let config: super::Config = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let keep = super::kept_models(&config, "zai", &["glm-5.3".to_string()]);
    assert_eq!(keep, ["zai/fast"]);
    let dropped = super::remove_models(&path, "zai", &keep).unwrap();
    assert_eq!(dropped, ["zai/hidden", "zai/old"]);
    let config: super::Config = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(config.default_model.as_deref(), Some("zai/fast"));
    assert_eq!(config.models["zai/fast"].max_context_size, Some(123456));
}

#[test]
fn removing_the_default_model_moves_it_to_a_kept_one() {
    let root = crate::test_temp::TempDir::new("killi-default-model");
    let path = root.join("config.toml");
    std::fs::write(
        &path,
        "default_model = \"go/gone\"\n\n[providers.go]\ntype = \"openai\"\napi_key = \"k\"\n\n[models.\"go/gone\"]\nprovider = \"go\"\nmodel = \"gone\"\n\n[models.\"go/kept\"]\nprovider = \"go\"\nmodel = \"kept\"\n",
    )
    .unwrap();
    let dropped = super::remove_models(&path, "go", &["go/kept".to_string()]).unwrap();
    assert_eq!(dropped, vec!["go/gone".to_string()]);
    let config: super::Config = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(config.default_model.as_deref(), Some("go/kept"));
}

#[test]
fn removing_every_model_of_the_default_refuses() {
    let root = crate::test_temp::TempDir::new("killi-default-gone");
    let path = root.join("config.toml");
    let text = "default_model = \"go/gone\"\n\n[providers.go]\ntype = \"openai\"\napi_key = \"k\"\n\n[models.\"go/gone\"]\nprovider = \"go\"\nmodel = \"gone\"\n";
    std::fs::write(&path, text).unwrap();
    let error = super::remove_models(&path, "go", &[]).unwrap_err();
    assert!(error.to_string().contains("default_model"), "{error}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
}

#[test]
fn setting_the_ui_theme_replaces_the_line_adds_the_table_and_keeps_the_rest() {
    let root = crate::test_temp::TempDir::new("killi-theme");
    let path = root.join("config.toml");
    std::fs::write(&path, "# my config\ndefault_model = \"test/model\"\n\n[ui]\ntheme = \"dark\"\nfullscreen = true\n\n[models.\"test/model\"]\nprovider = \"test\"\nmodel = \"model\"\n").unwrap();

    super::set_ui_theme(&path, "batman").unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("# my config"), "{text}");
    assert!(text.contains("fullscreen = true"), "{text}");
    assert!(!text.contains("\"dark\""), "{text}");
    let config: super::Config = toml::from_str(&text).unwrap();
    assert_eq!(config.ui.theme.as_deref(), Some("batman"));

    std::fs::write(
        &path,
        "ui.theme = \"light\"\ndefault_model = \"test/model\"\n",
    )
    .unwrap();
    super::set_ui_theme(&path, "iced-coffee").unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let config: super::Config = toml::from_str(&text).unwrap();
    assert_eq!(config.ui.theme.as_deref(), Some("iced-coffee"), "{text}");
}

#[test]
fn setting_search_replaces_the_table_and_keeps_the_rest() {
    let root = crate::test_temp::TempDir::new("killi-search");
    let path = root.join("config.toml");
    std::fs::write(&path, "# my config\ndefault_model = \"test/model\"\n\n[search]\nprovider = \"tavily\"\napi_key_env = \"TAVILY_KEY\"\n\n[models.\"test/model\"]\nprovider = \"test\"\nmodel = \"model\"\n").unwrap();

    super::set_search(&path, "searxng", Some("http://localhost:8080"), None).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("# my config\ndefault_model = \"test/model\"\n\n[search]\nprovider = \"searxng\"\nurl = \"http://localhost:8080\"\n"), "{text}");
    assert!(
        !text.contains("TAVILY_KEY"),
        "a key set for another provider is dropped: {text}"
    );
    assert!(text.contains("[models.\"test/model\"]"), "{text}");
    let config: super::Config = toml::from_str(&text).unwrap();
    assert_eq!(
        (
            config.search.provider.as_deref(),
            config.search.url.as_deref()
        ),
        (Some("searxng"), Some("http://localhost:8080"))
    );
}

#[test]
fn setting_search_adds_the_table_at_the_end() {
    let root = crate::test_temp::TempDir::new("killi-search-add");
    let path = root.join("config.toml");
    std::fs::write(&path, "default_model = \"test/model\"\n").unwrap();

    super::set_search(&path, "brave", None, Some("the-key")).unwrap();
    let config: super::Config = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        (
            config.search.provider.as_deref(),
            config.search.url.as_deref(),
            config.search.api_key.as_deref()
        ),
        (Some("brave"), None, Some("the-key"))
    );
}

#[test]
fn setting_image_adds_then_replaces_the_table_and_keeps_the_rest() {
    let root = crate::test_temp::TempDir::new("killi-image");
    let path = root.join("config.toml");
    std::fs::write(&path, "# my config\ndefault_model = \"test/model\"\n").unwrap();

    super::set_image(
        &path,
        "https://api.openai.com/v1",
        "gpt-image-1",
        Some("the-key"),
        Some("1024x1024"),
    )
    .unwrap();
    let config: super::Config = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        (
            config.image.base_url.as_deref(),
            config.image.model.as_deref(),
            config.image.api_key.as_deref(),
            config.image.size.as_deref()
        ),
        (
            Some("https://api.openai.com/v1"),
            Some("gpt-image-1"),
            Some("the-key"),
            Some("1024x1024")
        )
    );

    super::set_image(&path, "http://localhost:8080/v1", "flux", None, None).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("# my config\n"), "{text}");
    assert!(!text.contains("the-key"), "{text}");
    let config: super::Config = toml::from_str(&text).unwrap();
    assert_eq!(
        (
            config.image.model.as_deref(),
            config.image.api_key.as_deref(),
            config.image.size.as_deref()
        ),
        (Some("flux"), None, None)
    );
    assert!(config.image.settings().configured());
}

#[test]
fn choosing_a_model_rewrites_the_default_model_line() {
    let root = crate::test_temp::TempDir::new("killi-choose-default");
    let path = root.join("config.toml");
    std::fs::write(&path, "default_model = \"test/first\"\n\n[models.\"test/first\"]\nprovider = \"test\"\nmodel = \"first\"\n").unwrap();
    super::set_default_model(&path, "test/second").unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "default_model = \"test/second\"\n\n[models.\"test/first\"]\nprovider = \"test\"\nmodel = \"first\"\n"
    );

    std::fs::write(
        &path,
        "[models.\"test/first\"]\nprovider = \"test\"\nmodel = \"first\"\n",
    )
    .unwrap();
    super::set_default_model(&path, "test/first").unwrap();
    let config: super::Config = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(config.default_model.as_deref(), Some("test/first"));
}

#[test]
fn setting_a_backup_model_rewrites_the_line_and_none_removes_it() {
    let root = crate::test_temp::TempDir::new("killi-backup-model");
    let path = root.join("config.toml");
    std::fs::write(&path, "# my config\ndefault_model = \"test/first\"\n\n[models.\"test/first\"]\nprovider = \"test\"\nmodel = \"first\"\n").unwrap();

    super::set_backup_model(&path, Some("test/second")).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("# my config"), "{text}");
    let config: super::Config = toml::from_str(&text).unwrap();
    assert_eq!(
        config.backup_model.as_deref(),
        Some("test/second"),
        "the line is added where the file had none"
    );

    super::set_backup_model(&path, Some("test/first")).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        text.matches("backup_model").count(),
        1,
        "a second pick replaces the line, it doesn't add one: {text}"
    );
    assert_eq!(
        toml::from_str::<super::Config>(&text)
            .unwrap()
            .backup_model
            .as_deref(),
        Some("test/first")
    );

    super::set_backup_model(&path, None).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        !text.contains("backup_model"),
        "none takes the line out: {text}"
    );
    assert_eq!(
        toml::from_str::<super::Config>(&text).unwrap().backup_model,
        None
    );
}

#[test]
fn picking_an_effort_rewrites_the_models_default_effort_line() {
    let root = crate::test_temp::TempDir::new("killi-effort");
    let path = root.join("config.toml");
    std::fs::write(&path, "# my config\n\n[providers.test]\ntype = \"openai\"\napi_key = \"k\"\n\n[models.\"test/model\"]  # my model\nprovider = \"test\"\nmodel = \"model\"\ndefault_effort = \"high\"\n\n[models.\"test/other\"]\nprovider = \"test\"\nmodel = \"other\"\ndefault_effort = \"low\"\n").unwrap();

    super::set_model_effort(&path, "test/model", "medium").unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("[models.\"test/model\"]  # my model\nprovider = \"test\"\nmodel = \"model\"\ndefault_effort = \"medium\""), "the line is replaced in place: {text}");
    assert!(
        text.contains("default_effort = \"low\""),
        "the other model keeps its own: {text}"
    );
    let config: super::Config = toml::from_str(&text).unwrap();
    assert_eq!(
        config.models["test/model"].default_effort.as_deref(),
        Some("medium")
    );
    assert_eq!(
        config.resolve(Some("test/model")).unwrap().thinking,
        super::Thinking::Effort("medium".into())
    );

    std::fs::write(&path, "[providers.test]\ntype = \"openai\"\napi_key = \"k\"\n\n[models.'test/model']\nprovider = \"test\"\nmodel = \"model\"\n").unwrap();
    super::set_model_effort(&path, "test/model", "off").unwrap();
    let config: super::Config = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        config.resolve(Some("test/model")).unwrap().thinking,
        super::Thinking::Off,
        "a missing line is added under the header, quotes either way"
    );

    assert!(
        super::set_model_effort(&path, "test/absent", "low")
            .unwrap_err()
            .to_string()
            .contains("no [models.\"test/absent\"] table")
    );
}

#[test]
fn provider_keys_are_added_and_removed_without_losing_comments_or_mode() {
    use std::os::unix::fs::PermissionsExt;

    let root = crate::test_temp::TempDir::new("killi-provider-keys");
    let path = root.join("config.toml");
    std::fs::write(
        &path,
        "# my config\n[providers.p]  # mine\ntype = \"openai\"\napi_key = \"first\"\n# keep this\n\n[providers.q]\ntype = \"openai\"\napi_key = \"other\"\n",
    )
    .unwrap();
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_mode(0o644);
    std::fs::set_permissions(&path, permissions).unwrap();

    assert!(super::add_provider_key(&path, "p", "second-key").unwrap());
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("# my config") && text.contains("# mine") && text.contains("# keep this")
    );
    assert!(text.contains("api_keys = [\"second-key\"]"), "{text}");
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let config: super::Config = toml::from_str(&text).unwrap();
    assert_eq!(config.providers["p"].api_keys, ["second-key"]);

    assert!(super::add_provider_key(&path, "p", "third-key").unwrap());
    assert!(
        !super::add_provider_key(&path, "p", "third-key").unwrap(),
        "no duplicate"
    );
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("api_keys = [\"second-key\", \"third-key\"]"),
        "{text}"
    );

    super::remove_provider_key_at(&path, "p", 0).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("api_keys = [\"third-key\"]"), "{text}");
    assert!(!text.contains("second-key"));
    assert!(text.contains("# keep this"));
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let config: super::Config = toml::from_str(&text).unwrap();
    assert_eq!(config.providers["p"].api_keys, ["third-key"]);
    assert_eq!(config.providers["p"].api_key.as_deref(), Some("first"));
    assert_eq!(config.providers["q"].api_key.as_deref(), Some("other"));

    assert!(super::remove_provider_key_at(&path, "p", 5).is_err());
}

#[test]
fn an_advisor_model_is_written_beside_the_backup_and_removed_with_its_model() {
    let root = crate::test_temp::TempDir::new("killi-advisor-model");
    let path = root.join("config.toml");
    std::fs::write(&path, "# my config\nbackup_model = \"go/kept\"\n\n[providers.go]\ntype = \"openai\"\napi_key = \"k\"\n\n[models.\"go/kept\"]\nprovider = \"go\"\nmodel = \"kept\"\n\n[models.\"go/strong\"]\nprovider = \"go\"\nmodel = \"strong\"\n").unwrap();

    super::set_advisor_model(&path, Some("go/strong")).unwrap();
    super::set_advisor_model(&path, Some("go/strong")).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.matches("advisor_model").count(), 1, "{text}");
    let config: super::Config = toml::from_str(&text).unwrap();
    assert_eq!(config.advisor_model.as_deref(), Some("go/strong"));
    assert_eq!(config.backup_model.as_deref(), Some("go/kept"), "{text}");

    super::remove_models(&path, "go", &["go/kept".to_string()]).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let config: super::Config = toml::from_str(&text).unwrap();
    assert_eq!(
        config.advisor_model, None,
        "a removed advisor isn't swapped for a weaker model: {text}"
    );
    assert_eq!(config.backup_model.as_deref(), Some("go/kept"));
    assert!(text.contains("# my config"), "{text}");
}

#[test]
fn the_work_folder_is_written_replaced_and_removed() {
    let root = crate::test_temp::TempDir::new("killi-edit-work");
    let path = root.join("config.toml");
    std::fs::write(&path, "# mine\n\n[agent]\npeers = false\n").unwrap();

    super::set_work_folder(&path, Some("~/Work")).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("[work]\nfolder = \"~/Work\""), "{text}");
    assert!(text.contains("peers = false"), "{text}");
    assert!(text.contains("# mine"), "{text}");

    super::set_work_folder(&path, Some("")).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("folder = \"\""), "{text}");

    super::set_work_folder(&path, None).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("folder"), "{text}");
    assert!(text.contains("peers = false"), "{text}");
}

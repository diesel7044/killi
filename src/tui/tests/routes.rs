use super::*;

const CONFIG: &str = "\
[providers.p]
type = \"openai\"
base_url = \"http://127.0.0.1:1/v1\"
api_key = \"x\"

[models.\"p/a\"]
provider = \"p\"
model = \"a\"

[models.\"p/b\"]
provider = \"p\"
model = \"b\"

[delegation.agents.search]
description = \"search the web\"
models = [\"p/a\"]

[delegation.agents.code]
description = \"write code\"
model = \"p/b\"
";

fn setup() -> (crate::test_temp::Home, crate::test_temp::TempDir) {
    let dir = crate::test_temp::TempDir::new("killi-routes");
    let home = crate::test_temp::Home::set(dir.path());
    std::fs::create_dir_all(crate::config::killi_home()).unwrap();
    std::fs::write(crate::config::killi_home().join("config.toml"), CONFIG).unwrap();
    (home, dir)
}

fn route_rows(app: &App) -> Vec<String> {
    app.picker
        .as_ref()
        .expect("a picker is open")
        .options
        .iter()
        .map(|(name, _, _)| name.clone())
        .collect()
}

fn press(app: &mut App, code: KeyCode) {
    app.on_key_picker(KeyEvent::new(code, KeyModifiers::NONE));
}

fn answer(app: &mut App, text: &str) {
    app.editor.clear();
    app.editor.insert(text);
    app.on_key_asking(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
}

#[test]
fn the_route_list_imports_the_old_routes_and_then_stops_offering_it() {
    let _home = setup();
    let mut app = test_app();
    assert!(app.route_local(""));
    assert_eq!(route_rows(&app), ["New route", "Import 2 old routes"]);

    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);

    let saved = crate::config::Config::load().unwrap();
    assert!(saved.routes.contains_key("search") && saved.routes.contains_key("code"));
    assert_eq!(route_rows(&app), ["code", "search", "New route"]);

    assert!(app.route_local(""));
    assert_eq!(route_rows(&app), ["code", "search", "New route"]);
}

#[test]
fn a_new_route_walks_from_its_name_to_save_and_lands_in_the_list() {
    let _home = setup();
    let mut app = test_app();
    assert!(app.route_local(""));
    press(&mut app, KeyCode::Enter);

    let question = app.asking.as_ref().expect("the name is asked");
    assert!(
        question.question.text.starts_with("Route name"),
        "{}",
        question.question.text
    );
    answer(&mut app, "demo");
    let question = app.asking.as_ref().expect("the purpose is asked");
    assert!(question.question.text.contains("What is this route for"));
    answer(&mut app, "do demo things");

    let picker = app.picker.as_ref().expect("the providers are listed");
    assert_eq!(picker.title, "Route providers");
    assert!(
        picker
            .options
            .iter()
            .any(|(name, note, _)| name == "p" && note == "0 of 2 models ticked")
    );

    press(&mut app, KeyCode::Enter);
    assert_eq!(app.picker.as_ref().unwrap().title, "p models");
    assert!(app.picker.as_ref().unwrap().is_multi());
    press(&mut app, KeyCode::Char(' '));
    press(&mut app, KeyCode::Enter);
    let picker = app.picker.as_ref().unwrap();
    assert_eq!(picker.title, "Route providers");
    assert!(
        picker
            .options
            .iter()
            .any(|(name, note, _)| name == "p" && note == "1 of 2 models ticked")
    );

    let save = picker
        .options
        .iter()
        .position(|(name, _, _)| name == "Save")
        .unwrap();
    for _ in 0..save {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);

    let saved = crate::config::Config::load().unwrap();
    assert_eq!(saved.routes["demo"].purpose, "do demo things");
    assert_eq!(saved.routes["demo"].models, ["p/a".to_string()]);
    assert!(app.routes.is_none());
    assert!(route_rows(&app).contains(&"demo".to_string()));
}

#[test]
fn leaving_the_model_list_with_esc_keeps_the_ticks() {
    let _home = setup();
    let mut app = test_app();
    assert!(app.route_local(""));
    press(&mut app, KeyCode::Enter);
    answer(&mut app, "demo");
    answer(&mut app, "do demo things");
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char(' '));
    press(&mut app, KeyCode::Esc);

    let flow = app.routes.as_ref().expect("the new route stays");
    assert!(flow.ticked.contains("p/a"));
    assert_eq!(app.picker.as_ref().unwrap().title, "Route providers");
}

#[test]
fn the_menu_takes_keys_while_a_turn_runs() {
    let _home = setup();
    let mut app = test_app();
    app.busy = Some(Instant::now());
    assert!(app.route_local(""));

    assert!(app.picker_key_while_busy(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)));
    assert_eq!(app.picker.as_ref().unwrap().selected, 1);
    assert!(app.picker_key_while_busy(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)));

    let saved = crate::config::Config::load().unwrap();
    assert!(saved.routes.contains_key("search"));
    assert!(route_rows(&app).contains(&"search".to_string()));

    assert!(app.picker_key_while_busy(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
    assert!(app.picker.is_none(), "Esc closes the menu");
}

#[test]
fn a_busy_app_without_a_menu_leaves_keys_alone() {
    let mut app = test_app();
    assert!(!app.picker_key_while_busy(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE)));
    assert!(app.editor.text().is_empty());
}

fn idle_press(app: &mut App, code: KeyCode) {
    let event = crossterm::event::Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
    let _ = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(app.on_key_idle(event));
}

fn setup_two() -> (crate::test_temp::Home, crate::test_temp::TempDir) {
    let dir = crate::test_temp::TempDir::new("killi-routes2");
    let home = crate::test_temp::Home::set(dir.path());
    std::fs::create_dir_all(crate::config::killi_home()).unwrap();
    std::fs::write(
        crate::config::killi_home().join("config.toml"),
        "\
[providers.p1]
type = \"openai\"
base_url = \"http://127.0.0.1:1/v1\"
api_key = \"x\"

[providers.p2]
type = \"openai\"
base_url = \"http://127.0.0.1:2/v1\"
api_key = \"x\"

[models.\"p1/a\"]
provider = \"p1\"
model = \"a\"

[models.\"p2/a\"]
provider = \"p2\"
model = \"a\"
",
    )
    .unwrap();
    (home, dir)
}

fn select_row(app: &mut App, name: &str) {
    let idx = app
        .picker
        .as_ref()
        .unwrap()
        .options
        .iter()
        .position(|(n, _, _)| n == name)
        .unwrap_or_else(|| panic!("row {name} not found in {:?}", route_rows(app)));
    let cur = app.picker.as_ref().unwrap().selected;
    if idx >= cur {
        for _ in 0..(idx - cur) {
            press(app, KeyCode::Down);
        }
    } else {
        for _ in 0..(cur - idx) {
            press(app, KeyCode::Up);
        }
    }
}

#[test]
fn remove_route_question_takes_keys_through_idle_path() {
    let _home = setup();
    let mut app = test_app();
    assert!(app.route_local(""));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    select_row(&mut app, "Remove");
    press(&mut app, KeyCode::Enter);

    let question = app.asking.as_ref().expect("remove asks a question");
    assert!(question.question.text.contains("Remove route"));
    assert!(app.picker.is_none());

    idle_press(&mut app, KeyCode::Enter);

    let saved = crate::config::Config::load().unwrap();
    assert!(!saved.routes.contains_key("code"));
    assert!(app.asking.is_none());
    assert!(app.route_local(""));
    let rows = route_rows(&app);
    assert!(!rows.contains(&"code".to_string()));
    assert!(rows.contains(&"search".to_string()));
}

#[test]
fn remove_route_no_keeps_route_and_opens_menu() {
    let _home = setup();
    let mut app = test_app();
    assert!(app.route_local(""));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    select_row(&mut app, "Remove");
    press(&mut app, KeyCode::Enter);
    assert!(app.asking.is_some());

    app.editor.insert("no");
    idle_press(&mut app, KeyCode::Enter);

    let saved = crate::config::Config::load().unwrap();
    assert!(saved.routes.contains_key("code"));
    let picker = app.picker.as_ref().expect("route menu opens");
    assert_eq!(picker.title, "Route code");
}

#[test]
fn remove_route_esc_returns_to_route_menu_without_change() {
    let _home = setup();
    let mut app = test_app();
    assert!(app.route_local(""));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    select_row(&mut app, "Remove");
    press(&mut app, KeyCode::Enter);
    assert!(
        app.asking
            .as_ref()
            .unwrap()
            .question
            .text
            .contains("Remove route")
    );

    idle_press(&mut app, KeyCode::Esc);

    let saved = crate::config::Config::load().unwrap();
    assert!(saved.routes.contains_key("code"));
    assert!(app.asking.is_none());
    let picker = app.picker.as_ref().expect("back to route menu");
    assert_eq!(picker.title, "Route code");
}

#[test]
fn fallback_tick_saves_to_spare_and_keeps_models() {
    let _home = setup_two();
    let mut app = test_app();
    assert!(app.route_local(""));
    select_row(&mut app, "New route");
    press(&mut app, KeyCode::Enter);
    answer(&mut app, "demo");
    answer(&mut app, "do demo things");

    select_row(&mut app, "p1");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.picker.as_ref().unwrap().title, "p1 models");
    press(&mut app, KeyCode::Char(' '));
    press(&mut app, KeyCode::Enter);

    select_row(&mut app, "Fallbacks");
    press(&mut app, KeyCode::Enter);
    select_row(&mut app, "p2");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.picker.as_ref().unwrap().title, "p2 fallbacks");
    press(&mut app, KeyCode::Char(' '));
    press(&mut app, KeyCode::Enter);

    let picker = app.picker.as_ref().unwrap();
    assert!(
        picker
            .options
            .iter()
            .any(|(n, note, _)| n == "p1" && note == "0 of 1 models ticked")
    );
    assert!(
        picker
            .options
            .iter()
            .any(|(n, note, _)| n == "p2" && note == "1 of 1 models ticked")
    );

    select_row(&mut app, "Save");
    press(&mut app, KeyCode::Enter);

    let saved = crate::config::Config::load().unwrap();
    assert_eq!(saved.routes["demo"].models, vec!["p1/a".to_string()]);
    assert_eq!(saved.routes["demo"].spare, vec!["p2/a".to_string()]);
}

#[test]
fn esc_from_tick_list_refreshes_provider_counts() {
    let _home = setup();
    let mut app = test_app();
    assert!(app.route_local(""));
    press(&mut app, KeyCode::Enter);
    answer(&mut app, "demo");
    answer(&mut app, "do demo things");
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char(' '));
    press(&mut app, KeyCode::Esc);

    let picker = app.picker.as_ref().unwrap();
    assert_eq!(picker.title, "Route providers");
    assert!(
        picker
            .options
            .iter()
            .any(|(n, note, _)| n == "p" && note == "1 of 2 models ticked")
    );
}

#[test]
fn existing_route_purpose_saves_at_once() {
    let _home = setup();
    let mut app = test_app();
    assert!(app.route_local(""));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    select_row(&mut app, "Purpose");
    press(&mut app, KeyCode::Enter);
    answer(&mut app, "a much better purpose for code work");

    let saved = crate::config::Config::load().unwrap();
    assert_eq!(
        saved.routes["code"].purpose,
        "a much better purpose for code work"
    );
    let picker = app.picker.as_ref().expect("route menu opens");
    assert_eq!(picker.title, "Route code");
    assert!(
        picker
            .options
            .iter()
            .any(|(n, note, _)| n == "Purpose" && note == "a much better purpose for code work")
    );
}

#[test]
fn pinned_model_alias_is_kept_when_saving() {
    let _home = setup_two();
    let mut app = test_app();
    app.routes = Some(super::super::routes::RouteFlow {
        name: Some("demo".into()),
        purpose: "demo".into(),
        models: vec!["p1/a#2".into()],
        spare: vec!["p2/a#1".into()],
        effort: None,
        off: false,
        provider: None,
        ticked: ["p1/a#2".into(), "p2/a#1".into()].into_iter().collect(),
        fallbacks: ["p2/a#1".into()].into_iter().collect(),
        picking_fallbacks: false,
        ask: super::super::routes::RouteAsk::Name,
    });
    let config = crate::config::Config::load().unwrap();
    let models = app.ordered_models(&config);
    let spare = app.ordered_fallbacks(&config);
    assert_eq!(models, vec!["p1/a#2".to_string(), "p2/a#1".to_string()]);
    assert_eq!(spare, vec!["p2/a#1".to_string()]);
}

#[test]
fn route_note_after_switch_reflects_new_state() {
    let _home = setup();
    let mut app = test_app();
    assert!(app.route_local(""));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    select_row(&mut app, "Switch off");
    press(&mut app, KeyCode::Enter);

    let saved = crate::config::Config::load().unwrap();
    assert!(saved.routes["code"].off);
    let note = app.route_note.as_deref().unwrap_or("");
    assert!(
        !note.contains("code - "),
        "off route must not be listed as active: {note}"
    );
}

#[test]
fn delegation_follows_route_menu_changes() {
    let _home = setup();
    let config = crate::config::Config::load().unwrap();
    let delegation = std::rc::Rc::new(crate::delegation::Delegation::for_session(config));
    let mut app = test_app();
    app.delegation = Some(delegation.clone());

    assert!(app.route_local(""));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    assert!(delegation.names().contains(&"search".to_string()));

    press(&mut app, KeyCode::Enter);
    select_row(&mut app, "Remove");
    press(&mut app, KeyCode::Enter);
    app.editor.insert("yes");
    idle_press(&mut app, KeyCode::Enter);

    assert!(!delegation.names().contains(&"code".to_string()));
    assert!(delegation.names().contains(&"search".to_string()));
}

#[test]
fn route_order_moves_model_up_and_writes_file() {
    let dir = crate::test_temp::TempDir::new("killi-routes-order");
    let _home = crate::test_temp::Home::set(dir.path());
    std::fs::create_dir_all(crate::config::killi_home()).unwrap();
    std::fs::write(
        crate::config::killi_home().join("config.toml"),
        "\
[providers.p]
type = \"openai\"
base_url = \"http://127.0.0.1:1/v1\"
api_key = \"x\"

[models.\"p/a\"]
provider = \"p\"
model = \"a\"

[models.\"p/b\"]
provider = \"p\"
model = \"b\"

[routes.demo]
purpose = \"demo\"
models = [\"p/a\", \"p/b\"]
",
    )
    .unwrap();
    let mut app = test_app();
    assert!(app.route_local(""));
    select_row(&mut app, "demo");
    press(&mut app, KeyCode::Enter);
    select_row(&mut app, "Order models");
    press(&mut app, KeyCode::Enter);
    select_row(&mut app, "up p/b");
    press(&mut app, KeyCode::Enter);

    let saved = crate::config::Config::load().unwrap();
    assert_eq!(
        saved.routes["demo"].models,
        vec!["p/b".to_string(), "p/a".to_string()]
    );
}

#[test]
fn route_thinking_level_chosen_and_written() {
    let _home = setup();
    let mut app = test_app();
    assert!(app.route_local(""));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    select_row(&mut app, "Thinking level");
    press(&mut app, KeyCode::Enter);
    select_row(&mut app, "high");
    press(&mut app, KeyCode::Enter);

    let saved = crate::config::Config::load().unwrap();
    assert_eq!(saved.routes["code"].effort.as_deref(), Some("high"));
}

#[test]
fn route_switches_off_and_on_again() {
    let _home = setup();
    let mut app = test_app();
    assert!(app.route_local(""));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    select_row(&mut app, "Switch off");
    press(&mut app, KeyCode::Enter);
    let saved = crate::config::Config::load().unwrap();
    assert!(saved.routes["code"].off);

    select_row(&mut app, "Switch on");
    press(&mut app, KeyCode::Enter);
    let saved = crate::config::Config::load().unwrap();
    assert!(!saved.routes["code"].off);
}

#[test]
fn delegation_sees_new_route_and_new_purpose() {
    let _home = setup();
    let config = crate::config::Config::load().unwrap();
    let delegation = std::rc::Rc::new(crate::delegation::Delegation::for_session(config));
    let mut app = test_app();
    app.delegation = Some(delegation.clone());

    assert!(app.route_local(""));
    press(&mut app, KeyCode::Enter);
    answer(&mut app, "demo");
    answer(&mut app, "do demo things");
    select_row(&mut app, "p");
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char(' '));
    press(&mut app, KeyCode::Enter);
    select_row(&mut app, "Save");
    press(&mut app, KeyCode::Enter);

    let kind = delegation.kind("demo").expect("new route visible");
    assert_eq!(kind.description, "do demo things");

    assert!(app.route_local(""));
    select_row(&mut app, "demo");
    press(&mut app, KeyCode::Enter);
    select_row(&mut app, "Purpose");
    press(&mut app, KeyCode::Enter);
    answer(&mut app, "changed purpose");

    let kind = delegation.kind("demo").expect("route still visible");
    assert_eq!(kind.description, "changed purpose");
}

#[test]
fn picker_refresh_keeps_cursor_row() {
    let mut picker = Picker::new(
        "t".into(),
        vec![
            ("a".into(), String::new(), PickerChoice::Stay),
            ("b".into(), String::new(), PickerChoice::Stay),
            ("c".into(), String::new(), PickerChoice::Stay),
        ],
        0,
    );
    picker.selected = 2;
    picker.refresh(vec![
        ("a".into(), String::new(), PickerChoice::Stay),
        ("b".into(), String::new(), PickerChoice::Stay),
        ("c".into(), "note".into(), PickerChoice::Stay),
    ]);
    assert_eq!(picker.selected, 2);
}

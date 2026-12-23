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

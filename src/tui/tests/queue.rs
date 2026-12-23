use super::*;

fn key(code: KeyCode) -> TermEvent {
    TermEvent::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn ctrl(c: char) -> TermEvent {
    TermEvent::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
}

fn wait(app: &mut App, text: &str, images: Vec<Image>) {
    app.controls
        .steer
        .borrow_mut()
        .push_back((text.to_string(), images));
    app.queued.push(text.to_string());
}

#[tokio::test(flavor = "current_thread")]
async fn up_takes_the_newest_waiting_message_back_into_the_prompt() {
    let mut app = test_app();
    app.busy = Some(Instant::now());
    wait(&mut app, "first", Vec::new());
    wait(&mut app, "second", Vec::new());
    assert!(!app.on_key_busy(key(KeyCode::Up)).await);
    assert_eq!(app.editor.text(), "second");
    assert_eq!(app.queued, ["first"]);
    assert_eq!(app.controls.steer.borrow().len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn a_taken_back_message_keeps_its_images() {
    let mut app = test_app();
    app.busy = Some(Instant::now());
    let image = Image {
        label: "[Image #1]".into(),
        url: "data:image/png;base64,AA".into(),
    };
    wait(&mut app, "look [Image #1]", vec![image.clone()]);
    app.on_key_busy(key(KeyCode::Up)).await;
    let (text, images) = app.editor.take_with_images();
    assert_eq!(text, "look [Image #1]");
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].url, image.url);
}

#[tokio::test(flavor = "current_thread")]
async fn up_again_puts_the_next_older_message_above() {
    let mut app = test_app();
    app.busy = Some(Instant::now());
    wait(&mut app, "first", Vec::new());
    wait(&mut app, "second", Vec::new());
    app.on_key_busy(key(KeyCode::Up)).await;
    app.on_key_busy(key(KeyCode::Up)).await;
    assert_eq!(app.editor.text(), "first\n\nsecond");
    assert!(app.queued.is_empty());
    assert!(app.controls.steer.borrow().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn an_edited_prompt_stops_the_take_back_and_up_moves_as_usual() {
    let mut app = test_app();
    app.busy = Some(Instant::now());
    wait(&mut app, "first", Vec::new());
    app.on_key_busy(key(KeyCode::Up)).await;
    app.editor.insert(" changed");
    app.on_key_busy(key(KeyCode::Up)).await;
    assert_eq!(app.editor.text(), "first changed");
    assert_eq!(app.queued, ["first"]);
}

#[tokio::test(flavor = "current_thread")]
async fn up_is_history_when_nothing_waits() {
    let mut app = test_app();
    app.busy = Some(Instant::now());
    app.editor = Editor::with_history(vec!["old".into()]);
    app.on_key_busy(key(KeyCode::Up)).await;
    assert_eq!(app.editor.text(), "old");
}

#[tokio::test(flavor = "current_thread")]
async fn ctrl_x_drops_the_newest_waiting_message_without_bringing_it_back() {
    let mut app = test_app();
    app.busy = Some(Instant::now());
    wait(&mut app, "first", Vec::new());
    wait(&mut app, "second", Vec::new());
    app.on_key_busy(ctrl('x')).await;
    assert!(app.editor.is_empty());
    assert_eq!(app.queued, ["first"]);
    assert_eq!(app.controls.steer.borrow().len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn a_message_the_agent_already_took_cannot_come_back() {
    let mut app = test_app();
    app.busy = Some(Instant::now());
    wait(&mut app, "sent", Vec::new());
    app.controls.steer.borrow_mut().clear();
    app.on_key_busy(key(KeyCode::Up)).await;
    assert!(app.editor.is_empty());
    assert!(app.queued.is_empty());
    assert!(
        app.pending.iter().any(|row| unstyled(row).contains("sent")),
        "{:?}",
        app.pending
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_taken_back_message_is_not_sent_when_the_turn_ends() {
    let mut app = test_app();
    app.busy = Some(Instant::now());
    wait(&mut app, "keep", Vec::new());
    app.on_key_busy(key(KeyCode::Up)).await;
    app.restore_queued(&Ended::Done(Ok((String::new(), Stop::Completed))));
    assert!(app.controls.steer.borrow().is_empty());
    assert_eq!(app.editor.text(), "keep");
}

#[test]
fn the_waiting_row_names_both_keys() {
    assert_eq!(
        unstyled(&queued_row("fix\nthis")),
        "waiting: fix this  (Up: edit, Ctrl+X: cancel)"
    );
}

use super::*;
use crate::test_temp::TempDir;
use serde_json::json;
use std::cell::RefCell;

fn lister(now: Rc<RefCell<BTreeSet<String>>>) -> Apps {
    Rc::new(move || now.borrow().clone())
}

fn counted(calls: Rc<RefCell<usize>>) -> Apps {
    Rc::new(move || {
        *calls.borrow_mut() += 1;
        BTreeSet::new()
    })
}

fn call(name: &str, args: Value) -> (String, ToolCall) {
    (
        "call-1".to_string(),
        ToolCall {
            id: "call-1".to_string(),
            name: name.to_string(),
            arguments: args.to_string(),
            extra_content: None,
        },
    )
}

fn bash(command: &str) -> (String, ToolCall) {
    call(route::BASH, json!({"command": command}))
}

fn leftovers(apps: Apps, cwd: &Path) -> Leftovers {
    Leftovers {
        since: SystemTime::now(),
        cwd: cwd.to_path_buf(),
        opened: Rc::default(),
        lister: apps,
        mounts_before: None,
        checked: false,
    }
}

#[test]
fn an_app_running_before_the_call_is_not_ours() {
    let now = Rc::new(RefCell::new(BTreeSet::from(["Notes".to_string()])));
    let mut left = leftovers(lister(now), Path::new("/nowhere"));
    left.watch(&[bash("open -a Notes")], Path::new("/nowhere"));
    left.done();
    assert!(left.note(Vec::new()).is_none());
}

#[test]
fn an_app_open_before_is_named_and_its_first_quit_is_held() {
    let now = Rc::new(RefCell::new(BTreeSet::from(["Calculator".to_string()])));
    let mut left = leftovers(lister(now), Path::new("/nowhere"));
    left.watch(&[bash("open -a Calculator")], Path::new("/nowhere"));
    let open = bash("open -a Calculator");
    let note = already_open_note(&left.opened.borrow(), &open.1).expect("a note");
    assert!(note.contains("Calculator was already open"), "{note}");
    let quit = bash("osascript -e 'tell application \"calculator\" to quit'");
    let held = hold(&mut left.opened.borrow_mut(), &quit.1).expect("held");
    assert!(held.contains("run the command again"), "{held}");
    assert!(hold(&mut left.opened.borrow_mut(), &quit.1).is_none());
    left.done();
}

#[test]
fn an_app_the_session_opened_is_quit_at_once() {
    let now = Rc::new(RefCell::new(BTreeSet::new()));
    let mut left = leftovers(lister(now.clone()), Path::new("/nowhere"));
    left.watch(&[bash("open -a Notes")], Path::new("/nowhere"));
    now.borrow_mut().insert("Notes".to_string());
    left.done();
    left.watch(&[bash("killall Notes")], Path::new("/nowhere"));
    let quit = bash("killall Notes");
    assert!(hold(&mut left.opened.borrow_mut(), &quit.1).is_none());
    left.done();
}

#[test]
fn an_app_that_appeared_and_still_runs_is_named() {
    let now = Rc::new(RefCell::new(BTreeSet::new()));
    let mut left = leftovers(lister(now.clone()), Path::new("/nowhere"));
    left.watch(&[bash("open -a Notes")], Path::new("/nowhere"));
    now.borrow_mut().insert("Notes".to_string());
    left.done();
    let note = left.note(Vec::new()).expect("a note");
    assert!(note.contains("Notes is still open"), "{note}");
    assert!(note.contains("never close an app"), "{note}");
}

#[test]
fn an_app_that_closed_meanwhile_is_not_named() {
    let now = Rc::new(RefCell::new(BTreeSet::new()));
    let mut left = leftovers(lister(now.clone()), Path::new("/nowhere"));
    left.watch(&[bash("open -a Notes")], Path::new("/nowhere"));
    now.borrow_mut().insert("Notes".to_string());
    left.done();
    now.borrow_mut().clear();
    assert!(left.note(Vec::new()).is_none());
}

#[test]
fn other_calls_do_not_even_ask_for_the_app_list() {
    let calls = Rc::new(RefCell::new(0));
    let mut left = leftovers(counted(calls.clone()), Path::new("/nowhere"));
    left.watch(
        &[call(route::READ, json!({"path": "a.txt"}))],
        Path::new("/nowhere"),
    );
    left.done();
    assert_eq!(*calls.borrow(), 0);
}

#[test]
fn the_note_is_given_only_once() {
    let now = Rc::new(RefCell::new(BTreeSet::new()));
    let mut left = leftovers(lister(now.clone()), Path::new("/nowhere"));
    left.watch(&[bash("open -a Notes")], Path::new("/nowhere"));
    now.borrow_mut().insert("Notes".to_string());
    left.done();
    assert!(left.note(Vec::new()).is_some());
    assert!(left.note(Vec::new()).is_none());
}

#[test]
fn background_tasks_are_named_too() {
    let mut left = leftovers(Rc::new(BTreeSet::new), Path::new("/nowhere"));
    let note = left
        .note(vec!["task 2 `python server.py` (4s)".to_string()])
        .expect("a note");
    assert!(note.contains("task 2"), "{note}");
}

#[test]
fn the_note_stays_short() {
    let now = Rc::new(RefCell::new(BTreeSet::new()));
    let mut left = leftovers(lister(now.clone()), Path::new("/nowhere"));
    left.watch(&[bash("open -a Notes")], Path::new("/nowhere"));
    for n in 0..20 {
        now.borrow_mut().insert(format!("App{n}"));
    }
    left.done();
    let note = left.note(Vec::new()).expect("a note");
    assert!(note.lines().count() <= MAX_ITEMS + 2, "{note}");
}

#[test]
fn a_file_this_session_named_in_its_tmp_is_found() {
    let temp = TempDir::new("killi-leftovers");
    std::fs::create_dir(temp.join("tmp")).unwrap();
    let mut left = leftovers(Rc::new(BTreeSet::new), temp.path());
    std::fs::write(temp.join("tmp/new.log"), "new").unwrap();
    let command = format!("echo hi > {}/tmp/new.log", temp.path().display());
    left.watch(&[bash(&command)], temp.path());
    let note = left.note(Vec::new()).expect("a note");
    assert!(note.contains("new.log"), "{note}");
}

#[test]
fn a_write_call_names_its_path() {
    let temp = TempDir::new("killi-leftovers");
    std::fs::create_dir(temp.join("tmp")).unwrap();
    let mut left = leftovers(Rc::new(BTreeSet::new), temp.path());
    let path = temp.join("tmp/out.txt");
    left.watch(
        &[call(route::WRITE, json!({"path": path.to_str().unwrap()}))],
        temp.path(),
    );
    std::fs::write(&path, "x").unwrap();
    let note = left.note(Vec::new()).expect("a note");
    assert!(note.contains("out.txt"), "{note}");
}

#[test]
fn a_file_nobody_named_is_not_found() {
    let temp = TempDir::new("killi-leftovers");
    std::fs::create_dir(temp.join("tmp")).unwrap();
    let mut left = leftovers(Rc::new(BTreeSet::new), temp.path());
    std::fs::write(temp.join("tmp/other.log"), "other").unwrap();
    left.watch(&[bash("echo hi")], temp.path());
    assert!(left.note(Vec::new()).is_none());
}

#[test]
fn a_file_from_before_the_turn_is_not_found() {
    let temp = TempDir::new("killi-leftovers");
    std::fs::create_dir(temp.join("tmp")).unwrap();
    let old = temp.join("tmp/old.log");
    std::fs::write(&old, "old").unwrap();
    let mut left = leftovers(Rc::new(BTreeSet::new), temp.path());
    let command = format!("ls {}/tmp/old.log", temp.path().display());
    left.watch(&[bash(&command)], temp.path());
    assert!(left.note(Vec::new()).is_none());
}

#[test]
fn a_path_outside_the_zones_is_not_found() {
    let zones = [PathBuf::from("/tmp")];
    let home = Path::new("/Users/someone");
    assert!(in_zone(Path::new("/tmp/x"), &zones, Some(home)));
    assert!(in_zone(
        Path::new("/Users/someone/top.txt"),
        &zones,
        Some(home)
    ));
    assert!(!in_zone(
        Path::new("/Users/someone/work/src/main.rs"),
        &zones,
        Some(home)
    ));
    assert!(!in_zone(Path::new("/Users/someone/top.txt"), &zones, None));
}

#[test]
fn build_folders_are_never_named() {
    let temp = TempDir::new("killi-leftovers");
    std::fs::create_dir_all(temp.join("tmp/target/debug")).unwrap();
    let mut left = leftovers(Rc::new(BTreeSet::new), temp.path());
    let path = temp.join("tmp/target/debug/killi");
    left.watch(
        &[call(route::WRITE, json!({"path": path.to_str().unwrap()}))],
        temp.path(),
    );
    std::fs::write(&path, "x").unwrap();
    assert!(left.note(Vec::new()).is_none());
}

#[test]
fn a_folder_is_named_once_not_its_files() {
    let temp = TempDir::new("killi-leftovers");
    let mut left = leftovers(Rc::new(BTreeSet::new), temp.path());
    let dir = temp.join("tmp/run");
    let file = dir.join("a.log");
    let command = format!("mkdir -p {} && touch {}", dir.display(), file.display());
    left.watch(&[bash(&command)], temp.path());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(&file, "x").unwrap();
    let note = left.note(Vec::new()).expect("a note");
    assert!(note.contains("tmp/run is still there"), "{note}");
    assert!(!note.contains("a.log"), "{note}");
}

#[test]
fn the_app_list_reads_lsappinfo() {
    let text = " 1) \"loginwindow\" ASN:0x0-0x2002: \n    type=\"UIElement\"\n 2) \"helper\" ASN:0x0-a00a: \n    type=\"BackgroundOnly\"\n 3) \"Safari\" ASN:0x0-0x7e07e: (in front) \n    type=\"Foreground\"\n";
    let apps = parse_apps(text);
    assert!(apps.contains("loginwindow"));
    assert!(apps.contains("Safari"));
    assert!(!apps.contains("helper"));
}

#[test]
fn a_plain_command_opens_nothing() {
    assert!(!starts_app("ls -la src"));
    assert!(!starts_app("echo reopen"));
    assert!(starts_app("open -a Notes"));
    assert!(starts_app("osascript -e 'tell app \"Safari\" to activate'"));
    assert!(starts_app("/Applications/Safari.app/Contents/MacOS/Safari"));
}

#[test]
fn command_words_split_on_shell_punctuation() {
    assert_eq!(
        words("echo 'a b' > /tmp/x; rm -rf y"),
        ["echo", "a b", "/tmp/x", "rm", "-rf", "y"]
    );
}

#[test]
fn a_subagents_leftovers_reach_the_main_note() {
    use crate::tools::Opened;
    let temp = TempDir::new("killi-leftovers-shared");
    std::fs::create_dir_all(temp.join("tmp")).unwrap();
    let shared = Rc::new(RefCell::new(Opened::default()));
    let mut main = leftovers(Rc::new(BTreeSet::new), temp.path());
    main.opened = shared.clone();
    let mut child = leftovers(Rc::new(BTreeSet::new), temp.path());
    child.opened = shared;
    let path = temp.join("tmp/child.log");
    child.watch(&[bash(&format!("touch {}", path.display()))], temp.path());
    std::fs::write(&path, "x").unwrap();
    let note = main.note(Vec::new()).expect("a note");
    assert!(note.contains("child.log"), "{note}");
}

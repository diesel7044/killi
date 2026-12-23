use std::ffi::OsString;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

pub(crate) struct TempDir(PathBuf);

impl TempDir {
    pub(crate) fn new(prefix: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(format!("{prefix}-{pid}-{nanos}-{unique}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("test scratch folder");
        Self(dir)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Deref for TempDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) struct Home {
    previous: Option<OsString>,
    _lock: MutexGuard<'static, ()>,
}

impl Home {
    pub(crate) fn set(path: &Path) -> Self {
        static LOCK: Mutex<()> = Mutex::new(());
        let lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let previous = std::env::var_os("HOME");
        // SAFETY: the lock keeps every HOME override in this binary sequential.
        unsafe { std::env::set_var("HOME", path) };
        Self {
            previous,
            _lock: lock,
        }
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // SAFETY: the lock is still held.
        unsafe {
            match &self.previous {
                Some(home) => std::env::set_var("HOME", home),
                None => std::env::remove_var("HOME"),
            }
        }
    }
}

pub(crate) fn await_unlocked(path: &Path) {
    for _ in 0..100 {
        if !crate::session::is_locked(path) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("the lock on {} outlived its session", path.display());
}

// Runs before main, so before the first test: whatever starts the test binary, its home is a
// scratch folder and never the user's own.
#[used]
#[cfg_attr(target_os = "macos", unsafe(link_section = "__DATA,__mod_init_func"))]
#[cfg_attr(not(target_os = "macos"), unsafe(link_section = ".init_array"))]
static OWN_HOME: extern "C" fn() = own_home;

extern "C" fn own_home() {
    let dir = own_home_path();
    std::fs::create_dir_all(&dir).expect("a home folder for the test run");
    private(&dir);
    std::fs::create_dir_all(dir.join(".killi")).expect("a home folder for the test run");
    private(&dir.join(".killi"));
    // SAFETY: nothing else runs yet, there is only one thread.
    unsafe {
        std::env::set_var("HOME", &dir);
        std::env::remove_var("KILLI_HOME");
        std::env::remove_var("XDG_CONFIG_HOME");
        libc::atexit(drop_own_home);
    }
}

fn private(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = path;
}

extern "C" fn drop_own_home() {
    let _ = std::fs::remove_dir_all(own_home_path());
}

fn own_home_path() -> PathBuf {
    std::env::temp_dir().join(format!("killi-test-home-{}", std::process::id()))
}

// A test that reaches the user's own killi folder stops before it reads or writes anything.
pub(crate) fn refuse_real_folder(dir: &Path) {
    let Some(home) = crate::config::system_home() else {
        return;
    };
    for name in [
        ".killi",
        ".killi-public-home",
        ".config/killi",
        "Library/Application Support/killi",
    ] {
        assert!(
            !dir.starts_with(home.join(name)),
            "a test reached the real killi folder {}",
            dir.display()
        );
    }
}

#[test]
fn a_test_run_has_a_home_of_its_own() {
    let real = crate::config::system_home().expect("the user has a home");
    assert_ne!(crate::config::home(), real);
    assert!(!crate::config::killi_home().starts_with(real.join(".killi")));
    assert!(own_home_path().join(".killi").is_dir());
}

#[test]
#[should_panic(expected = "a test reached the real killi folder")]
fn the_real_folder_stops_a_test() {
    refuse_real_folder(&crate::config::system_home().unwrap().join(".killi"));
}

//! The locker's settings: the `[lockscreen]` table of
//! `~/.config/midgard/config.toml`, the file all Midgard apps share.
//!
//! ```toml
//! [lockscreen]
//! wallpaper = "~/Pictures/wallpaper.png"
//! latitude = 51.5074
//! longitude = -0.1278
//! avatar = "~/Pictures/me.png"
//! ```
//!
//! Every key is optional, and so are the table and the file. `midgard-config`
//! finds the file (`MIDGARD_CONFIG_DIR` included), parses it and fills in
//! [`LockscreenConfig`] through serde's `Deserialize` trait. The settings are
//! read **once**, at start. This module never writes to the file.
//!
//! # Nothing here may stop the lock
//!
//! The settings are read *before* the session is locked, so a problem with
//! them must never delay the lock for long, panic or end the app:
//!
//! - No file, or no `[lockscreen]` table: the defaults, silently.
//! - A file that cannot be read or parsed, or a bad value in the table: the
//!   defaults for the whole table, and one line on stderr with the file and
//!   the line.
//! - A read that does not come back (`config.toml` is a named pipe, or sits on
//!   a dead network mount): the defaults after [`LOAD_LIMIT`]. That is why the
//!   file is read on a thread of its own (see [`load_within`]).
//! - Lines go to stderr through [`warn`], never `eprintln!`.
//!
//! A `lockscreen.toml` or `lockscreen.kdl` from before the shared file is
//! never read. One line says where the settings live now.

use std::ffi::OsString;
use std::fmt;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use midgard_config::Config;
use serde::de::{self, value::MapAccessDeserializer, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

/// The locker's table in `config.toml`.
const TABLE: &str = "lockscreen";

/// How long the lock waits for the settings. A local file takes well under a
/// millisecond.
const LOAD_LIMIT: Duration = Duration::from_secs(1);

/// The `[lockscreen]` table. `None` everywhere is the default: there is no
/// second value behind an absent key, only "draw nothing" or "look elsewhere".
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LockscreenConfig {
    /// The wallpaper ground, cover-fit. A leading `~/` is `$HOME`.
    pub wallpaper: Option<PathBuf>,
    /// Degrees north, for the Open-Meteo temperature. Always finite.
    pub latitude: Option<f64>,
    /// Degrees east. Always finite.
    pub longitude: Option<f64>,
    /// Overrides the unlock prompt's avatar. A leading `~/` is `$HOME`.
    pub avatar: Option<PathBuf>,
}

/// The keys of the table, as serde's derive reads them.
///
/// Teaching note: `#[serde(default)]` fills in every key the file leaves out,
/// and `deserialize_with` names the function that reads one key, which is
/// where `~` is expanded and `inf`/`nan` are refused.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Keys {
    #[serde(deserialize_with = "path")]
    wallpaper: Option<PathBuf>,
    #[serde(deserialize_with = "coordinate")]
    latitude: Option<f64>,
    #[serde(deserialize_with = "coordinate")]
    longitude: Option<f64>,
    #[serde(deserialize_with = "path")]
    avatar: Option<PathBuf>,
}

/// Written by hand for one reason: a derived struct also accepts an *array*
/// (`lockscreen = []`), taking its items as the fields in order. This accepts
/// a table and nothing else, then hands the table to [`Keys`].
impl<'de> Deserialize<'de> for LockscreenConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TableOnly;

        impl<'de> Visitor<'de> for TableOnly {
            type Value = LockscreenConfig;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a table")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                let keys = Keys::deserialize(MapAccessDeserializer::new(map))?;
                Ok(LockscreenConfig {
                    wallpaper: keys.wallpaper,
                    latitude: keys.latitude,
                    longitude: keys.longitude,
                    avatar: keys.avatar,
                })
            }
        }

        deserializer.deserialize_map(TableOnly)
    }
}

fn path<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<PathBuf>, D::Error> {
    let text = String::deserialize(deserializer)?;
    Ok(Some(expand_tilde(&text, std::env::var_os("HOME"))))
}

fn coordinate<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<f64>, D::Error> {
    // An integer (`51`) is accepted as well as a float (`51.5`).
    let number = f64::deserialize(deserializer)?;
    if number.is_finite() {
        Ok(Some(number))
    } else {
        Err(de::Error::custom("a coordinate must be a finite number"))
    }
}

/// A leading `~/` (or a bare `~`) is `$HOME`; anything else is left alone.
fn expand_tilde(path: &str, home: Option<OsString>) -> PathBuf {
    if let Some(home) = home {
        if let Some(rest) = path.strip_prefix("~/") {
            return PathBuf::from(home).join(rest);
        }
        if path == "~" {
            return PathBuf::from(home);
        }
    }
    PathBuf::from(path)
}

impl LockscreenConfig {
    /// Read the settings. Called once, by `boot`, before the session is
    /// locked. Never fails: see the module documentation.
    pub fn load() -> Self {
        load_within(LOAD_LIMIT, || {
            let old_dir = old_config_dir(
                std::env::var_os("SAOLA_CONFIG_DIR"),
                std::env::var_os("XDG_CONFIG_HOME"),
                std::env::var_os("HOME"),
            );
            let new_dir = midgard::theme::paths::config_dir();
            read(&Config::new(), old_dir.as_deref(), new_dir.as_deref())
        })
    }
}

/// The settings in `file`, and the lines to write to stderr about them and
/// about a leftover settings file in `old_dir`.
fn read(
    file: &Config,
    old_dir: Option<&Path>,
    new_dir: Option<&Path>,
) -> (LockscreenConfig, Vec<String>) {
    let loaded = file.load::<LockscreenConfig>(TABLE);
    let mut lines = Vec::new();
    if let Some(error) = &loaded.error {
        // A parser's message can span lines; the promise is one line.
        let error = error.to_string().replace('\n', " ");
        lines.push(format!("{error} — using the default settings"));
    }
    if let (Some(old_dir), Some(new_dir)) = (old_dir, new_dir) {
        let leftover = ["lockscreen.toml", "lockscreen.kdl"]
            .into_iter()
            .map(|name| old_dir.join(name))
            .find(|path| path.is_file());
        if let Some(leftover) = leftover {
            lines.push(format!(
                "{} is no longer read — settings live in the [{TABLE}] table of {}; move \
                 them there, then delete the old file",
                leftover.display(),
                new_dir.join("config.toml").display()
            ));
        }
    }
    (loaded.settings, lines)
}

/// Run `read` on a thread and wait at most `limit` for its settings. The
/// defaults if it takes longer, panics or cannot be started.
///
/// Teaching note: a thread that is stuck in a system call cannot be stopped
/// from outside. It is left behind, and whatever it sends later goes nowhere.
fn load_within(
    limit: Duration,
    read: impl FnOnce() -> (LockscreenConfig, Vec<String>) + Send + 'static,
) -> LockscreenConfig {
    let (sender, receiver) = mpsc::channel();
    // `Builder::spawn` returns an error where `thread::spawn` would panic.
    let started = std::thread::Builder::new()
        .name("settings".into())
        .spawn(move || {
            let (settings, lines) = read();
            // Hand the settings over first, so that writing to a stderr
            // nobody drains cannot hold the lock up either.
            let _ = sender.send(settings);
            for line in lines {
                warn(line);
            }
        });
    if let Err(error) = started {
        warn(format_args!(
            "cannot read the settings ({error}) — using the default settings"
        ));
        return LockscreenConfig::default();
    }
    receiver.recv_timeout(limit).unwrap_or_else(|_| {
        warn("the settings could not be read in time — using the default settings");
        LockscreenConfig::default()
    })
}

/// One line on stderr. Not `eprintln!`, which panics when stderr is a closed
/// pipe: a lost warning is better than no lock screen.
pub(crate) fn warn(message: impl fmt::Display) {
    let _ = writeln!(std::io::stderr(), "gleipnir: {message}");
}

/// Where `lockscreen.toml` was read from before the shared file:
/// `$SAOLA_CONFIG_DIR`, `$XDG_CONFIG_HOME/saola`, then `~/.config/saola`.
/// Nothing is read from there now; this only finds a file still to be moved.
/// An empty variable counts as unset.
fn old_config_dir(
    saola: Option<OsString>,
    xdg: Option<OsString>,
    home: Option<OsString>,
) -> Option<PathBuf> {
    let set = |value: Option<OsString>| value.filter(|value| !value.is_empty()).map(PathBuf::from);
    set(saola)
        .or_else(|| set(xdg).map(|dir| dir.join("saola")))
        .or_else(|| set(home).map(|dir| dir.join(".config/saola")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch folder, removed on drop. Tests never read or write the real
    /// `~/.config/midgard`.
    pub(crate) struct Scratch(pub(crate) PathBuf);

    impl Scratch {
        pub(crate) fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("gleipnir-config-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create the scratch dir");
            Scratch(dir)
        }

        /// Write `config.toml` here and read the settings back.
        fn load(&self, contents: &str) -> (LockscreenConfig, Vec<String>) {
            std::fs::write(self.0.join("config.toml"), contents).expect("write config.toml");
            self.read()
        }

        fn read(&self) -> (LockscreenConfig, Vec<String>) {
            read(&Config::in_dir(&self.0), None, Some(&self.0))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The defaults and exactly one line, which names the file and `line`.
    #[track_caller]
    fn assert_refused(dir: &Scratch, contents: &str, line: usize) {
        let (config, lines) = dir.load(contents);
        assert_eq!(config, LockscreenConfig::default(), "{contents:?}");
        let [message] = &lines[..] else {
            panic!("expected one line for {contents:?}, got {lines:?}");
        };
        let place = format!("{}:{line}:", dir.0.join("config.toml").display());
        assert!(message.contains(&place), "{message}");
        assert!(!message.contains('\n'), "{message}");
    }

    #[test]
    fn every_key_is_read_from_the_lockscreen_table() {
        let dir = Scratch::new("full");
        let (config, lines) = dir.load(
            "[lockscreen]\n\
             wallpaper = \"/opt/dune.png\"\n\
             latitude = 51.5074\n\
             longitude = -0.1278\n\
             avatar = \"/opt/me.png\"\n",
        );
        assert_eq!(
            config,
            LockscreenConfig {
                wallpaper: Some("/opt/dune.png".into()),
                latitude: Some(51.5074),
                longitude: Some(-0.1278),
                avatar: Some("/opt/me.png".into()),
            }
        );
        assert!(lines.is_empty(), "{lines:?}");
    }

    #[test]
    fn a_leading_tilde_in_a_path_is_the_home_folder() {
        let home = std::env::var_os("HOME").map(PathBuf::from).expect("$HOME");
        let dir = Scratch::new("tilde");
        let (config, _) = dir.load("[lockscreen]\nwallpaper = \"~/w.png\"\navatar = \"~\"\n");
        assert_eq!(config.wallpaper, Some(home.join("w.png")));
        assert_eq!(config.avatar, Some(home));
    }

    #[test]
    fn a_tilde_with_no_home_is_left_as_written() {
        assert_eq!(expand_tilde("~/w.png", None), PathBuf::from("~/w.png"));
    }

    #[test]
    fn keys_that_are_left_out_keep_their_defaults() {
        let dir = Scratch::new("partial");
        let (config, lines) = dir.load("[lockscreen]\nwallpaper = \"/opt/dune.png\"\nnew = 1\n");
        assert_eq!(
            config,
            LockscreenConfig {
                wallpaper: Some("/opt/dune.png".into()),
                ..LockscreenConfig::default()
            }
        );
        assert!(lines.is_empty(), "{lines:?}");
    }

    #[test]
    fn integer_coordinates_are_accepted() {
        let dir = Scratch::new("integers");
        let (config, lines) = dir.load("[lockscreen]\nlatitude = 51\nlongitude = 0\n");
        assert_eq!((config.latitude, config.longitude), (Some(51.0), Some(0.0)));
        assert!(lines.is_empty(), "{lines:?}");
    }

    #[test]
    fn coordinates_that_are_not_finite_are_refused() {
        let dir = Scratch::new("non-finite");
        for key in ["latitude", "longitude"] {
            for value in ["nan", "inf", "-inf"] {
                let contents = format!("[lockscreen]\navatar = \"/a\"\n{key} = {value}\n");
                assert_refused(&dir, &contents, 3);
            }
        }
    }

    #[test]
    fn a_value_of_the_wrong_type_is_refused() {
        let dir = Scratch::new("wrong-type");
        for bad in [
            "wallpaper = 42",
            "avatar = [\"/a\"]",
            "latitude = \"north\"",
            "longitude = {}",
        ] {
            assert_refused(&dir, &format!("[lockscreen]\n{bad}\n"), 2);
        }
    }

    #[test]
    fn a_lockscreen_that_is_not_a_table_is_refused() {
        let dir = Scratch::new("not-a-table");
        for bad in ["5", "\"x\"", "[]", "[\"/opt/dune.png\"]"] {
            assert_refused(&dir, &format!("lockscreen = {bad}\n"), 1);
        }
        assert_refused(&dir, "[[lockscreen]]\n", 1);
    }

    #[test]
    fn a_file_that_does_not_parse_is_refused() {
        let dir = Scratch::new("syntax");
        assert_refused(&dir, "[lockscreen]\nwallpaper = [[[\n", 2);
    }

    #[test]
    fn a_file_that_cannot_be_read_gives_the_defaults_and_one_line() {
        let dir = Scratch::new("unreadable");
        // A folder in the file's place opens, and then cannot be read.
        std::fs::create_dir(dir.0.join("config.toml")).expect("create the folder");
        let (config, lines) = dir.read();
        assert_eq!(config, LockscreenConfig::default());
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("config.toml"), "{}", lines[0]);
    }

    #[test]
    fn a_missing_file_or_table_is_silent() {
        let dir = Scratch::new("missing");
        assert_eq!(dir.read(), (LockscreenConfig::default(), Vec::new()));
        // Another app's bad value is not this app's to report.
        assert_eq!(
            dir.load("[panel]\nheight = \"tall\"\n"),
            (LockscreenConfig::default(), Vec::new())
        );
    }

    #[test]
    fn a_leftover_file_is_not_read_and_is_named_once() {
        let old = Scratch::new("old");
        let new = Scratch::new("new");
        for name in ["lockscreen.kdl", "lockscreen.toml"] {
            let mut file = std::fs::File::create(old.0.join(name)).expect("create");
            writeln!(file, "wallpaper = \"/opt/old.png\"").expect("write");
            let (config, lines) = read(&Config::in_dir(&new.0), Some(&old.0), Some(&new.0));
            assert_eq!(config, LockscreenConfig::default());
            let [message] = &lines[..] else {
                panic!("expected one line, got {lines:?}");
            };
            // The TOML file, the later format, is the one named when both exist.
            assert!(message.contains(&old.0.join(name).display().to_string()));
            assert!(message.contains(&new.0.join("config.toml").display().to_string()));
            assert!(message.contains("[lockscreen]"), "{message}");
        }
    }

    #[test]
    fn an_old_folder_without_a_leftover_file_is_silent() {
        let old = Scratch::new("old-empty");
        let (_, lines) = read(&Config::in_dir(&old.0), Some(&old.0), Some(&old.0));
        assert!(lines.is_empty(), "{lines:?}");
    }

    /// Where the locker used to read `lockscreen.toml`, which is where a
    /// leftover one is looked for.
    #[test]
    fn the_old_folder_is_found_as_it_used_to_be() {
        let old = |saola: &str, xdg: &str, home: &str| {
            old_config_dir(Some(saola.into()), Some(xdg.into()), Some(home.into()))
        };
        assert_eq!(old("/s", "/x", "/h"), Some("/s".into()));
        assert_eq!(old("", "/x", "/h"), Some("/x/saola".into()));
        assert_eq!(old("", "", "/h"), Some("/h/.config/saola".into()));
        assert_eq!(old("", "", ""), None);
    }

    /// Settings are read before the lock: a `config.toml` that never ends (a
    /// named pipe with no writer) must not hold the lock up.
    #[test]
    fn a_config_file_that_blocks_is_given_up_on() {
        let dir = Scratch::new("pipe");
        let path = dir.0.join("config.toml");
        let c_path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).expect("path");
        // SAFETY: `c_path` is a valid NUL-terminated string that outlives the call.
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);

        let file = Config::in_dir(&dir.0);
        let started = std::time::Instant::now();
        let config = load_within(Duration::from_millis(100), move || read(&file, None, None));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(config, LockscreenConfig::default());

        // Let the reading thread finish. Opening for reading *and* writing
        // never blocks, whether or not the thread has opened the pipe yet.
        let _ = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path);
    }

    #[test]
    fn settings_read_in_time_are_used() {
        let dir = Scratch::new("in-time");
        std::fs::write(dir.0.join("config.toml"), "[lockscreen]\nlatitude = 1\n").expect("write");
        let file = Config::in_dir(&dir.0);
        let config = load_within(LOAD_LIMIT, move || read(&file, None, None));
        assert_eq!(config.latitude, Some(1.0));
    }
}

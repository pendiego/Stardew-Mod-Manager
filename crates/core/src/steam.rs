//! Makes Steam's Play button open SMAPI, by writing the game's launch options.
//!
//! Steam keeps `localconfig.vdf` in memory and writes it back when it closes, so changes only last
//! when they are made while it is closed.

use std::{
    fs,
    ops::Range,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

use crate::{Error, Result, game};

const STEAM_DIR_OVERRIDE: &str = "STARDEW_HUB_STEAM";
const APPS: [&str; 5] = ["UserLocalConfigStore", "Software", "Valve", "Steam", "apps"];
const APP: &str = "413150";
const KEY: &str = "LaunchOptions";

/// The Steam folder, when `game` is the copy that Steam installed.
pub fn dir_for(game: &Path) -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(STEAM_DIR_OVERRIDE) {
        return Some(dir.into());
    }
    let (steam, installed) = game::steam_dirs()?;
    (fs::canonicalize(installed).ok()? == fs::canonicalize(game).ok()?).then_some(steam)
}

/// The settings of every account that has the game; without any, those of the last account used.
pub fn configs(steam: &Path) -> Vec<PathBuf> {
    let accounts = fs::read_dir(steam.join("userdata")).into_iter().flatten().flatten();
    let files = accounts
        .filter(|a| a.file_name().to_str().and_then(|n| n.parse::<u64>().ok()).is_some_and(|id| id != 0))
        .map(|a| a.path().join("config").join("localconfig.vdf"));
    let (mut with_game, mut others) = (Vec::new(), Vec::new());
    for file in files {
        let Ok(bytes) = fs::read(&file) else { continue };
        match find(&String::from_utf8_lossy(&bytes)) {
            Some(Place { app: Some(_), .. }) => with_game.push(file),
            Some(_) => others.push(file),
            None => {}
        }
    }
    if with_game.is_empty() {
        let modified = |file: &PathBuf| fs::metadata(file).and_then(|m| m.modified()).ok();
        with_game.extend(others.into_iter().max_by_key(modified));
    }
    with_game
}

struct Place {
    apps: usize,
    app: Option<usize>,
    value: Option<Range<usize>>,
}

fn is_apps(blocks: &[&str]) -> bool {
    blocks.len() == APPS.len() && blocks.iter().zip(APPS).all(|(a, b)| a.eq_ignore_ascii_case(b))
}

fn is_game(blocks: &[&str]) -> bool {
    blocks.split_last().is_some_and(|(last, apps)| *last == APP && is_apps(apps))
}

fn find(vdf: &str) -> Option<Place> {
    let bytes = vdf.as_bytes();
    let (mut apps, mut app, mut value) = (None, None, None);
    let mut blocks: Vec<&str> = Vec::new();
    let mut key: Option<&str> = None;
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'{' => {
                blocks.push(key.take()?);
                at += 1;
                if is_apps(&blocks) {
                    apps.get_or_insert(at);
                } else if is_game(&blocks) {
                    app.get_or_insert(at);
                }
            }
            b'}' => {
                blocks.pop()?;
                key = None;
                at += 1;
            }
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                at += bytes[at..].iter().position(|&b| b == b'\n').unwrap_or(bytes.len() - at);
            }
            b if b.is_ascii_whitespace() => at += 1,
            first => {
                let quoted = first == b'"';
                let start = at + usize::from(quoted);
                let mut end = start;
                while !bytes.get(end).is_none_or(|&b| match quoted {
                    true => b == b'"',
                    false => b.is_ascii_whitespace() || matches!(b, b'"' | b'{' | b'}'),
                }) {
                    end += if bytes[end] == b'\\' { 2 } else { 1 };
                }
                let text = vdf.get(start..end)?;
                at = end + usize::from(quoted);
                match key.take() {
                    None => key = Some(text),
                    Some(name) => {
                        if quoted && is_game(&blocks) && name.eq_ignore_ascii_case(KEY) {
                            value.get_or_insert(start..end);
                        }
                    }
                }
            }
        }
    }
    let apps = apps.filter(|_| blocks.is_empty())?;
    Some(Place { apps, app, value })
}

fn unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        match if c == '\\' { chars.next() } else { None } {
            None => out.push(c),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(escaped) => out.push(escaped),
        }
    }
    out
}

pub fn launch_options(vdf: &str) -> Option<String> {
    Some(unescape(&vdf[find(vdf)?.value?]))
}

/// The file with the game's launch options set to `value`, and every other byte as it was.
pub fn with_launch_options(vdf: &str, value: &str) -> Option<String> {
    let place = find(vdf)?;
    let value = value.replace('\\', "\\\\").replace('"', "\\\"");
    let eol = if vdf.contains("\r\n") { "\r\n" } else { "\n" };
    let indent = |brace: usize| {
        let line = &vdf[vdf[..brace].rfind('\n').map_or(0, |n| n + 1)..brace];
        &line[..line.len() - line.trim_start().len()]
    };
    let (range, text) = match (place.value, place.app) {
        (Some(range), _) => (range, value),
        (None, Some(app)) => (app..app, format!("{eol}{}\t\"{KEY}\"\t\t\"{value}\"", indent(app))),
        (None, None) => {
            let tabs = indent(place.apps);
            let block = [
                format!("\t\"{APP}\""),
                "\t{".into(),
                format!("\t\t\"{KEY}\"\t\t\"{value}\""),
                "\t}".into(),
            ];
            (place.apps..place.apps, block.iter().map(|line| format!("{eol}{tabs}{line}")).collect())
        }
    };
    Some(format!("{}{text}{}", &vdf[..range.start], &vdf[range.end..]))
}

fn names(options: &str, exe: &Path) -> bool {
    options.to_lowercase().contains(&exe.to_string_lossy().to_lowercase())
}

/// Launch options that start `exe` and keep what the user had there.
pub fn merged(existing: &str, exe: &Path) -> String {
    const COMMAND: &str = "%command%";
    let quoted = format!("\"{}\"", exe.display());
    if names(existing, exe) {
        return existing.to_owned();
    }
    if let Some(name) = existing.to_ascii_lowercase().find(&game::SMAPI_EXE.to_ascii_lowercase()) {
        let end = name + game::SMAPI_EXE.len();
        let before = &existing[..name];
        let (start, end) = if before.matches('"').count() % 2 == 1 {
            (before.rfind('"').unwrap_or(0), end + usize::from(existing[end..].starts_with('"')))
        } else {
            (before.rfind(char::is_whitespace).map_or(0, |space| space + 1), end)
        };
        return format!("{}{quoted}{}", &existing[..start], &existing[end..]);
    }
    if existing.contains(COMMAND) {
        return existing.replacen(COMMAND, &format!("{quoted} {COMMAND}"), 1);
    }
    format!("{quoted} {COMMAND} {existing}").trim_end().to_owned()
}

pub fn configured(configs: &[PathBuf], exe: &Path) -> bool {
    !configs.is_empty()
        && configs.iter().all(|file| {
            let vdf = fs::read(file).unwrap_or_default();
            launch_options(&String::from_utf8_lossy(&vdf)).is_some_and(|options| names(&options, exe))
        })
}

/// The Steam program.
pub trait Client {
    fn running(&self) -> bool;
    /// Whether one of its games is running.
    fn playing(&self) -> bool;
    fn shutdown(&self) -> Result<()>;
    fn start(&self) -> Result<()>;
}

/// The real one, in its folder.
pub struct System(pub PathBuf);

impl System {
    fn overridden() -> bool {
        std::env::var_os(STEAM_DIR_OVERRIDE).is_some()
    }

    fn steam(&self, args: &[&str]) -> Result<()> {
        quiet(self.0.join("steam.exe")).args(args).spawn()?;
        Ok(())
    }
}

fn quiet(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
    command
}

fn output(command: &mut Command) -> String {
    command.output().map(|out| String::from_utf8_lossy(&out.stdout).into_owned()).unwrap_or_default()
}

impl Client for System {
    fn running(&self) -> bool {
        !Self::overridden()
            && output(quiet("tasklist").args(["/FI", "IMAGENAME eq steam.exe", "/NH"])).to_lowercase().contains("steam.exe")
    }

    fn playing(&self) -> bool {
        // `RunningAppID    REG_DWORD    0x0`
        let query = ["query", "HKCU\\Software\\Valve\\Steam", "/v", "RunningAppID"];
        !Self::overridden() && output(quiet("reg").args(query)).split_whitespace().last().is_some_and(|id| id != "0x0")
    }

    fn shutdown(&self) -> Result<()> {
        self.steam(&["-shutdown"])
    }

    fn start(&self) -> Result<()> {
        self.steam(&[])
    }
}

fn failed(e: impl ToString) -> Error {
    Error::new("steam_config", e.to_string())
}

fn updated_config(file: &Path, exe: &Path) -> Result<Option<String>> {
    let vdf = String::from_utf8(fs::read(file).map_err(failed)?).map_err(failed)?;
    let old = launch_options(&vdf).unwrap_or_default();
    let new = merged(&old, exe);
    if new == old {
        return Ok(None);
    }
    with_launch_options(&vdf, &new).map(Some).ok_or_else(|| failed(file.display()))
}

fn write(file: &Path, exe: &Path) -> Result<()> {
    let Some(vdf) = updated_config(file, exe)? else { return Ok(()) };
    fs::copy(file, file.with_extension("vdf.hub-backup")).map_err(failed)?;
    let temp = file.with_extension("vdf.hub-tmp");
    fs::write(&temp, &vdf).and_then(|()| fs::rename(&temp, file)).map_err(failed)?;
    if fs::read(file).map_err(failed)? != vdf.as_bytes() {
        return Err(failed(file.display()));
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Setup {
    Unchanged,
    Changed,
    /// Nothing was written: Steam is open and may not be closed.
    SteamOpen,
}

/// Writes the launch options. An open Steam is closed and opened again only when `close_within`
/// says how long that may take.
pub fn setup(configs: &[PathBuf], exe: &Path, client: &dyn Client, close_within: Option<Duration>) -> Result<Setup> {
    if configs.is_empty() {
        return Err(failed("localconfig.vdf"));
    }
    let mut pending = false;
    for file in configs {
        pending |= updated_config(file, exe)?.is_some();
    }
    if !pending {
        return Ok(Setup::Unchanged);
    }
    let was_running = client.running();
    if was_running {
        let Some(wait) = close_within else { return Ok(Setup::SteamOpen) };
        if client.playing() {
            return Err(Error::new("steam_game", ""));
        }
        client.shutdown().map_err(|e| Error::new("steam_running", e.detail))?;
        let start = Instant::now();
        while client.running() {
            if start.elapsed() >= wait {
                return Err(Error::new("steam_running", ""));
            }
            thread::sleep(Duration::from_millis(500));
        }
    }
    let result = configs.iter().try_for_each(|file| write(file, exe));
    if was_running {
        client.start().map_err(failed)?;
    }
    result.map(|()| Setup::Changed)
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    const EXE: &str = "D:\\Games\\Stardew Valley\\StardewModdingAPI.exe";

    fn vdf(game: &str) -> String {
        format!(
            "\"UserLocalConfigStore\"\n{{\n\t\"Decoy\"\n\t{{\n\t\t\"apps\"\n\t\t{{\n\t\t\t\"413150\"\n\t\t\t{{\n\t\t\t\t\"LaunchOptions\"\t\t\"no\"\n\t\t\t}}\n\t\t}}\n\t}}\n\
             \t\"software\"\n\t{{\n\t\t\"Valve\"\n\t\t{{\n\t\t\t\"Steam\"\n\t\t\t{{\n\t\t\t\t\"Note\"\t\t\"a \\\"{{\\\" brace\"\n\t\t\t\t// a }} comment\n\t\t\t\t\"apps\"\n\t\t\t\t{{\n\
             \t\t\t\t\t\"10\"\n\t\t\t\t\t{{\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"-ten\"\n\t\t\t\t\t}}\n{game}\t\t\t\t}}\n\t\t\t}}\n\t\t}}\n\t}}\n\
             \t\"413150\"\n\t{{\n\t\t\"LaunchOptions\"\t\t\"no\"\n\t}}\n}}\n"
        )
    }

    fn game(line: &str) -> String {
        vdf(&format!("\t\t\t\t\t\"413150\"\n\t\t\t\t\t{{\n{line}\t\t\t\t\t\t\"LastPlayed\"\t\t\"1\"\n\t\t\t\t\t}}\n"))
    }

    #[test]
    fn changes_only_the_launch_options_of_the_game() {
        let line = "\t\t\t\t\t\t\"LaunchOptions\"\t\t\"\\\"C:\\\\a b\\\" %command%\"\n";
        let value = "\"C:\\a b\" %command%";
        assert_eq!(launch_options(&game(line)).as_deref(), Some(value));
        assert_eq!(launch_options(&game("")), None);

        assert_eq!(with_launch_options(&game(""), value).unwrap(), game(line));
        let old = "\t\t\t\t\t\t\"launchoptions\"\t\t\"-old\"\n";
        assert_eq!(with_launch_options(&game(old), value).unwrap(), game(&line.replace("LaunchOptions", "launchoptions")));
        let crlf = |s: String| s.replace('\n', "\r\n");
        assert_eq!(with_launch_options(&crlf(game("")), value).unwrap(), crlf(game(line)));

        let created = with_launch_options(&vdf(""), value).unwrap();
        assert_eq!(launch_options(&created).as_deref(), Some(value));
        let block = format!("\t\t\t\t\t\"413150\"\n\t\t\t\t\t{{\n{line}\t\t\t\t\t}}\n");
        assert_eq!(created.replacen(&block, "", 1), vdf(""));
    }

    #[test]
    fn refuses_files_without_apps_or_cut_short() {
        assert_eq!(with_launch_options("\"UserLocalConfigStore\"\n{\n}\n", "x"), None);
        let whole = game("");
        for end in [whole.len() - 2, whole.len() / 2] {
            assert_eq!(with_launch_options(&whole[..end], "x"), None);
        }
        assert_eq!(with_launch_options("} {", "x"), None);
        assert_eq!(with_launch_options("\"a\\", "x"), None);
    }

    #[test]
    fn merging_keeps_what_the_user_had() {
        let merge = |existing: &str| merged(existing, Path::new(EXE));
        let quoted = format!("\"{EXE}\"");
        assert_eq!(merge(""), format!("{quoted} %command%"));
        let mine = format!("{} %command% -x", quoted.to_uppercase());
        assert_eq!(merge(&mine), mine);
        assert_eq!(merge("\"E:\\old one\\StardewModdingAPI.exe\" %command%"), format!("{quoted} %command%"));
        assert_eq!(merge("A=1 E:\\old\\stardewmoddingapi.exe %command%"), format!("A=1 {quoted} %command%"));
        assert_eq!(merge("wrap %command% -x"), format!("wrap {quoted} %command% -x"));
        assert_eq!(merge("-x -y"), format!("{quoted} %command% -x -y"));
    }

    #[derive(Default)]
    struct Fake {
        running: Cell<bool>,
        playing: bool,
        stubborn: bool,
        corrupt_on_shutdown: Option<PathBuf>,
        calls: RefCell<Vec<&'static str>>,
    }

    impl Client for Fake {
        fn running(&self) -> bool {
            self.running.get()
        }
        fn playing(&self) -> bool {
            self.playing
        }
        fn shutdown(&self) -> Result<()> {
            self.calls.borrow_mut().push("shutdown");
            self.running.set(self.stubborn);
            if let Some(file) = &self.corrupt_on_shutdown {
                fs::write(file, b"\xff").unwrap();
            }
            Ok(())
        }
        fn start(&self) -> Result<()> {
            self.calls.borrow_mut().push("start");
            Ok(())
        }
    }

    fn account(steam: &Path, id: &str, text: &str) -> PathBuf {
        let dir = steam.join("userdata").join(id).join("config");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("localconfig.vdf"), text).unwrap();
        dir.join("localconfig.vdf")
    }

    fn run(file: &Path, client: &Fake) -> std::result::Result<Setup, &'static str> {
        setup(&[file.to_owned()], Path::new(EXE), client, Some(Duration::ZERO)).map_err(|e| e.code)
    }

    #[test]
    fn setup_closes_writes_and_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let file = account(dir.path(), "1", &game(""));
        let client = Fake { running: Cell::new(true), ..Fake::default() };
        assert!(!configured(std::slice::from_ref(&file), Path::new(EXE)));
        assert_eq!(run(&file, &client), Ok(Setup::Changed));
        assert_eq!(*client.calls.borrow(), ["shutdown", "start"]);
        assert!(configured(std::slice::from_ref(&file), Path::new(EXE)));
        assert_eq!(fs::read_to_string(file.with_extension("vdf.hub-backup")).unwrap(), game(""));

        let client = Fake { running: Cell::new(true), ..Fake::default() };
        assert_eq!(run(&file, &client), Ok(Setup::Unchanged));
        assert!(client.calls.borrow().is_empty());
    }

    #[test]
    fn setup_leaves_steam_usable_when_it_fails() {
        let dir = tempfile::tempdir().unwrap();
        let file = account(dir.path(), "1", &game(""));
        let client = Fake { running: Cell::new(true), playing: true, ..Fake::default() };
        assert_eq!(run(&file, &client), Err("steam_game"));
        assert!(client.calls.borrow().is_empty());

        let client = Fake { running: Cell::new(true), stubborn: true, ..Fake::default() };
        assert_eq!(run(&file, &client), Err("steam_running"));
        assert_eq!(fs::read_to_string(&file).unwrap(), game(""));

        let client = Fake { running: Cell::new(true), corrupt_on_shutdown: Some(file.clone()), ..Fake::default() };
        assert_eq!(run(&file, &client), Err("steam_config"));
        assert_eq!(*client.calls.borrow(), ["shutdown", "start"]);
    }

    #[test]
    fn setup_never_closes_steam_without_permission() {
        let dir = tempfile::tempdir().unwrap();
        let file = account(dir.path(), "1", &game(""));
        let without_permission =
            |client: &Fake| setup(std::slice::from_ref(&file), Path::new(EXE), client, None).unwrap();

        let client = Fake::default();
        client.running.set(true);
        assert_eq!(without_permission(&client), Setup::SteamOpen);
        assert!(client.calls.borrow().is_empty());
        assert_eq!(fs::read_to_string(&file).unwrap(), game(""));

        client.running.set(false);
        assert_eq!(without_permission(&client), Setup::Changed);
        assert!(client.calls.borrow().is_empty());
    }

    #[test]
    fn picks_the_accounts_that_have_the_game() {
        let dir = tempfile::tempdir().unwrap();
        account(dir.path(), "0", &game(""));
        account(dir.path(), "anonymous", &game(""));
        account(dir.path(), "5", "\"UserLocalConfigStore\"\n{\n}\n");
        assert!(configs(dir.path()).is_empty());
        let other = account(dir.path(), "7", &vdf(""));
        assert_eq!(configs(dir.path()), [other]);
        let owner = account(dir.path(), "8", &game(""));
        assert_eq!(configs(dir.path()), [owner]);
    }

    #[test]
    #[ignore = "set STEAM_VDF to a copy of a real localconfig.vdf"]
    fn edits_a_real_config() {
        let old = fs::read_to_string(std::env::var("STEAM_VDF").unwrap()).unwrap();
        let options = merged(&launch_options(&old).unwrap_or_default(), Path::new(EXE));
        let new = with_launch_options(&old, &options).unwrap();
        assert_eq!(launch_options(&new), Some(options));
        let changed = |a: &str, b: &str| -> Vec<String> {
            let known: std::collections::HashSet<&str> = b.lines().collect();
            a.lines().filter(|l| !known.contains(l)).map(str::to_owned).collect()
        };
        println!("- {:#?}\n+ {:#?}", changed(&old, &new), changed(&new, &old));
        assert!(changed(&old, &new).iter().chain(&changed(&new, &old)).all(|l| l.contains(KEY)));
        assert!(changed(&new, &old).len() <= 1 && new.lines().count() - old.lines().count() <= 1);
    }
}

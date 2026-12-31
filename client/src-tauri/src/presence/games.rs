//! Which game is being played (docs/modules/presence.md). Only runs while its switch is on.
//!
//! It looks at the programs that have a window and at where they are installed: a Steam, Epic or Xbox games folder, or
//! Windows' own list of games it has recognised. Nothing inside a game is read or touched, so there is nothing for an
//! anti-cheat to mind: Task Manager asks for the same. Only the name goes to friends, never the path.

use farder_protocol::server::{Presence, PresenceKind};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Mutex;

/// The person's own say about programs, by path in small letters.
const KEY: &str = "presence_games";
const LONGEST: usize = 80;

/// `name`: shown like that. Without one it is never shown.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Say {
    pub path: String,
    #[serde(default)]
    pub name: Option<String>,
}
type Says = BTreeMap<String, Say>;

/// A program with a window.
#[derive(Clone, Debug, PartialEq)]
pub struct Open {
    pub path: String,
    pub front: bool,
}

pub fn wanted() -> bool {
    crate::commands::settings_get("presence_game").and_then(|v| v.as_bool()).unwrap_or(false)
}
fn says() -> Says {
    crate::commands::settings_get(KEY).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

/// Games that sit in no games folder, and whose own name is not what people call them.
const KNOWN: &[(&str, &str)] = &[
    ("runelite.exe", "Old School RuneScape"), ("osclient.exe", "Old School RuneScape"), ("rs2client.exe", "RuneScape"),
    ("robloxplayerbeta.exe", "Roblox"), ("league of legends.exe", "League of Legends"), ("valorant-win64-shipping.exe", "VALORANT"),
    ("minecraft.windows.exe", "Minecraft"), ("wow.exe", "World of Warcraft"), ("wowclassic.exe", "World of Warcraft Classic"),
    ("overwatch.exe", "Overwatch"), ("hearthstone.exe", "Hearthstone"), ("ffxiv_dx11.exe", "FINAL FANTASY XIV"),
    ("genshinimpact.exe", "Genshin Impact"), ("starrail.exe", "Honkai: Star Rail"), ("osu!.exe", "osu!"),
];
/// In a games folder, but not games.
const NEVER: &[&str] = &[
    "robloxstudiobeta.exe", "steam.exe", "steamwebhelper.exe", "epicgameslauncher.exe", "wallpaper32.exe", "wallpaper64.exe", "ui32.exe",
    "vrserver.exe", "vrmonitor.exe", "vrdashboard.exe", "obs64.exe", "blender.exe", "aseprite.exe", "crashreportclient.exe",
    "easyanticheat_eos_setup.exe", "chrome.exe", "msedge.exe", "firefox.exe", "discord.exe", "farder-client.exe", "explorer.exe",
];

fn parts(path: &str) -> Vec<&str> { path.split(['\\', '/']).filter(|p| !p.is_empty()).collect() }
fn file_of(path: &str) -> &str { parts(path).last().copied().unwrap_or(path) }
fn stem(path: &str) -> &str { let f = file_of(path); f.rsplit_once('.').map_or(f, |(a, _)| a) }

/// A value out of Steam's own text format: `"name"   "Hades"`.
fn steam_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let mut q = l.trim().split('"').skip(1).step_by(2);
        (q.next()?.eq_ignore_ascii_case(key)).then(|| q.next()).flatten().map(str::to_string)
    })
}

/// The name of a game in a Steam folder: Steam keeps a small file about each one next to the folder.
fn steam_name(path: &str, files: &dyn Fn(&str) -> Vec<String>) -> Option<String> {
    let low = path.to_lowercase().replace('/', "\\");
    let at = low.find("\\steamapps\\common\\")?;
    let folder = parts(&path[at..]).get(2)?.to_string();
    // What Steam itself needs to run Windows games on Linux lies there too.
    if folder.starts_with("Proton") || folder.starts_with("SteamLinuxRuntime") || folder == "Steamworks Shared" { return None; }
    if parts(&path[at..]).len() < 4 { return None; }
    let about = files(&path[..at + "\\steamapps".len()]).into_iter().find(|t| steam_value(t, "installdir").is_some_and(|d| d.eq_ignore_ascii_case(&folder)));
    Some(about.and_then(|t| steam_value(&t, "name")).unwrap_or(folder))
}

/// The folder of an Epic game and its name, out of one of Epic's own files. Extras for a game say "addons".
fn epic_game(text: &str) -> Option<(String, String)> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let s = |k: &str| v[k].as_str().map(str::to_string);
    let kinds: Vec<_> = v["AppCategories"].as_array()?.iter().filter_map(|c| c.as_str()).collect();
    if !kinds.contains(&"games") || kinds.contains(&"addons") { return None; }
    // An addition can call itself a game too; the real one starts something.
    if s("LaunchExecutable").unwrap_or_default().is_empty() && s("MainGameAppName").unwrap_or_default() != s("AppName").unwrap_or_default() { return None; }
    Some((s("InstallLocation")?, s("DisplayName")?))
}

/// Folders that say nothing about the game in them.
fn says_nothing(folder: &str) -> bool {
    matches!(folder.to_lowercase().as_str(), "binaries" | "win64" | "win32" | "wingdk" | "x64" | "x86" | "bin" | "bin64" | "game" | "client" | "live" | "content" | "build" | "release" | "egs" | "windows" | "retail" | "_retail_" | "_classic_")
}
fn is_shelf(folder: &str) -> bool {
    let f = folder.to_lowercase();
    f.ends_with(':') || matches!(f.as_str(), "games" | "epic games" | "gog games" | "riot games" | "program files" | "program files (x86)" | "desktop" | "downloads" | "local" | "roaming" | "programs")
}
/// The best guess from where it is: the first folder upwards that says something, otherwise the name of the file.
fn folder_name(path: &str) -> String {
    let all = parts(path);
    let up = all[..all.len().saturating_sub(1)].iter().rev().find(|f| !says_nothing(f));
    match up { Some(f) if !is_shelf(f) => f.to_string(), _ => stem(path).trim_end_matches("-Shipping").trim_end_matches("-Win64").to_string() }
}

/// What this computer knows about installed games.
#[derive(Default)]
struct Installed {
    /// Windows' own list of programs it has seen being games; paths in small letters.
    windows: Vec<String>,
    /// Folder in small letters, name.
    epic: Vec<(String, String)>,
}

/// The game a program is, if it is one.
fn name_of(path: &str, says: &Says, inst: &Installed, files: &dyn Fn(&str) -> Vec<String>, own: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let low = path.to_lowercase();
    if let Some(s) = says.get(&low) { return s.name.clone(); }
    // A Windows program has the same name on Linux, and most games made for Linux have it without the end.
    let named = file_of(&low);
    let file = &if named.ends_with(".exe") { named.to_string() } else { format!("{}.exe", named.trim_end_matches(".x86_64").trim_end_matches(".x86")) };
    let file = file.as_str();
    if NEVER.contains(&file) { return None; }
    if let Some((_, n)) = KNOWN.iter().find(|(f, _)| *f == file) { return Some(n.to_string()); }
    if let Some(n) = steam_name(path, files) { return Some(n); }
    if let Some((_, n)) = inst.epic.iter().find(|(d, _)| low.strip_prefix(d.as_str()).is_some_and(|r| r.starts_with('\\'))) { return Some(n.clone()); }
    if let Some(at) = low.find("\\xboxgames\\") { return parts(&path[at..]).get(1).map(|s| s.to_string()); }
    inst.windows.contains(&low).then(|| own(path).unwrap_or_else(|| folder_name(path)))
}

/// Of the games that are open: the one in front, otherwise the one from before while it is still open, otherwise any.
fn pick<'a>(games: &'a [(Open, String)], before: Option<&str>) -> Option<&'a (Open, String)> {
    games.iter().find(|(o, _)| o.front).or_else(|| games.iter().find(|(o, _)| Some(o.path.as_str()) == before)).or_else(|| games.first())
}

fn tidy(name: &str) -> String {
    name.chars().filter(|c| !c.is_control() && !matches!(c, '\u{2122}' | '\u{ae}' | '\u{a9}')).take(LONGEST).collect::<String>().trim().to_string()
}

#[derive(Default)]
struct Seen {
    names: HashMap<String, Option<String>>,
    now: Option<(String, String)>,
}
static SEEN: std::sync::LazyLock<Mutex<Seen>> = std::sync::LazyLock::new(Default::default);

/// Looks once. The path and name of the game, if one is open.
fn look() -> Option<(String, String)> {
    let open = os::open_programs();
    let says = says();
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let mut inst: Option<Installed> = None;
    let mut games = Vec::new();
    for o in open {
        let name = match says.get(&o.path.to_lowercase()) {
            Some(s) => s.name.clone(),
            // Looked up once for each program that is opened: that reads files.
            None => match seen.names.get(&o.path) {
                Some(n) => n.clone(),
                None => {
                    let inst = inst.get_or_insert_with(os::installed);
                    let n = name_of(&o.path, &says, inst, &steam_files, &os::own_name);
                    seen.names.insert(o.path.clone(), n.clone());
                    n
                }
            },
        };
        if let Some(n) = name.map(|n| tidy(&n)).filter(|n| !n.is_empty()) { games.push((o, n)); }
    }
    // A program that Windows has only just recognised as a game is found when it is looked up again later.
    if seen.names.len() > 300 { seen.names.clear(); }
    let now = pick(&games, seen.now.as_ref().map(|n| n.0.as_str())).map(|(o, n)| (o.path.clone(), n.clone()));
    if now != seen.now { eprintln!("[presence] game: {}", now.as_ref().map_or("none", |n| &n.1)); }
    seen.now = now.clone();
    now
}

fn steam_files(folder: &str) -> Vec<String> {
    let Ok(all) = std::fs::read_dir(folder) else { return vec![] };
    all.flatten().filter(|e| { let n = e.file_name().to_string_lossy().to_lowercase(); n.starts_with("appmanifest_") && n.ends_with(".acf") })
        .filter_map(|e| std::fs::read(e.path()).ok()).map(|b| String::from_utf8_lossy(&b).into_owned()).collect()
}

pub struct GameSource;
impl super::PresenceSource for GameSource {
    fn wanted(&self) -> bool { wanted() }
    fn current(&self) -> Option<Presence> {
        look().map(|(_, name)| Presence { kind: PresenceKind::Game, details: name, state: None })
    }
}

/// For the settings screen.
#[derive(serde::Serialize)]
pub struct Games {
    pub on: bool,
    /// What friends see now.
    pub now: Option<Say>,
    pub says: Vec<Say>,
    /// Programs that are open and are not a game yet, to choose from. The name is a proposal.
    pub open: Vec<Say>,
}

#[tauri::command]
pub async fn get_games() -> Games {
    let on = wanted() && crate::commands::read_presence_enabled();
    let now = if on { look().map(|(path, name)| Say { path, name: Some(name) }) } else { None };
    let says = says();
    let mut open: Vec<Say> = os::open_programs().into_iter()
        .filter(|o| !says.contains_key(&o.path.to_lowercase()) && now.as_ref().is_none_or(|n| n.path != o.path))
        .filter(|o| !matches!(file_of(&o.path.to_lowercase()), "explorer.exe" | "applicationframehost.exe" | "textinputhost.exe" | "farder-client.exe" | "farder-client"))
        .map(|o| Say { name: Some(tidy(&os::own_name(&o.path).unwrap_or_else(|| stem(&o.path).to_string()))), path: o.path }).collect();
    open.sort_by_key(|s| s.name.clone().unwrap_or_default().to_lowercase());
    Games { on, now, says: says.into_values().collect(), open }
}

/// A program is a game called `name`, or never shown (no name), or up to Farder again (`forget`).
#[tauri::command]
pub fn set_game(path: String, name: Option<String>, forget: bool) -> Result<(), String> {
    if path.is_empty() || path.len() > 1000 { return Err("no such program".into()); }
    let mut all = says();
    let name = name.map(|n| tidy(&n));
    if name.as_deref() == Some("") { return Err("it needs a name".into()); }
    if forget { all.remove(&path.to_lowercase()); } else { all.insert(path.to_lowercase(), Say { path, name }); }
    let r = crate::commands::settings_set(KEY, serde_json::to_value(all).map_err(|e| e.to_string())?);
    super::PRESENCE_WAKE.notify_one();
    r
}

#[tauri::command]
pub fn set_presence_game(enabled: bool) -> Result<(), String> {
    let r = crate::commands::settings_set("presence_game", serde_json::json!(enabled));
    super::PRESENCE_WAKE.notify_one();
    r
}

/// Linux: the windows of an X11 desktop, and whatever runs out of a Steam folder (all that can be known under Wayland).
#[cfg(target_os = "linux")]
mod os {
    use super::*;

    pub fn open_programs() -> Vec<Open> {
        let mut all: Vec<Open> = Vec::new();
        let mut add = |path: String, front: bool| match all.iter_mut().find(|o| o.path == path) { Some(o) => o.front |= front, None => all.push(Open { path, front }) };
        for (pid, front) in crate::x11::programs() { if let Some(p) = path_of(pid) { add(p, front); } }
        for pid in std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()) {
            if let Some(p) = path_of(pid).filter(|p| p.to_lowercase().contains("/steamapps/common/")) { add(p, false); }
        }
        all
    }

    fn path_of(pid: u32) -> Option<String> {
        let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?.to_string_lossy().trim_end_matches(" (deleted)").to_string();
        if !file_of(&exe).starts_with("wine") { return Some(exe); }
        let said = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        behind_wine(&said.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect::<Vec<_>>())
    }

    pub fn installed() -> Installed { let _ = (epic_game("{}"), Path::new("")); Installed::default() }
    pub fn own_name(_path: &str) -> Option<String> { None }
}

/// Wine runs a Windows program: which one, as a path of this computer. Its drive Z is the whole computer.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn behind_wine(said: &[String]) -> Option<String> {
    let exe = said.iter().find(|a| a.to_lowercase().ends_with(".exe"))?;
    let path = exe.replace('\\', "/");
    let system = path.to_lowercase();
    if system.contains("/windows/system32/") || system.contains("/windows/syswow64/") { return None; }
    Some(path.strip_prefix("Z:").or(path.strip_prefix("z:")).unwrap_or(&path).to_string())
}

#[cfg(not(any(windows, target_os = "linux")))]
mod os {
    use super::*;
    pub fn open_programs() -> Vec<Open> { vec![] }
    pub fn installed() -> Installed { let _ = (epic_game("{}"), Path::new("")); Installed::default() }
    pub fn own_name(_path: &str) -> Option<String> { None }
}

#[cfg(windows)]
mod os {
    use super::*;
    use windows::core::{w, HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, BOOL, ERROR_SUCCESS, HWND, LPARAM};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    use windows::Win32::System::Registry::{RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ};
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetForegroundWindow, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible};

    fn path_of(pid: u32) -> Option<String> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let (mut b, mut n) = ([0u16; 1024], 1024u32);
            let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n);
            let _ = CloseHandle(h);
            r.ok().map(|_| String::from_utf16_lossy(&b[..n as usize]))
        }
    }

    /// Programs that show a window with a title, each once.
    pub fn open_programs() -> Vec<Open> {
        unsafe extern "system" fn each(h: HWND, all: LPARAM) -> BOOL {
            let all = &mut *(all.0 as *mut Vec<u32>);
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4);
            if IsWindowVisible(h).as_bool() && cloaked == 0 && GetWindowTextLengthW(h) > 0 {
                let mut pid = 0;
                GetWindowThreadProcessId(h, Some(&mut pid));
                if pid != 0 && pid != std::process::id() && !all.contains(&pid) { all.push(pid); }
            }
            BOOL(1)
        }
        let (mut pids, mut front) = (Vec::<u32>::new(), 0u32);
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&mut pids as *mut _ as isize));
            GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut front));
        }
        let mut out: Vec<Open> = Vec::new();
        for pid in pids {
            let Some(path) = path_of(pid) else { continue };
            match out.iter_mut().find(|o| o.path == path) {
                Some(o) => o.front |= pid == front,
                None => out.push(Open { path, front: pid == front }),
            }
        }
        out
    }

    pub fn installed() -> Installed {
        let mut i = Installed::default();
        unsafe {
            let mut key = HKEY::default();
            if RegOpenKeyExW(HKEY_CURRENT_USER, w!("System\\GameConfigStore\\Children"), 0, KEY_READ, &mut key) == ERROR_SUCCESS {
                for n in 0.. {
                    let (mut name, mut len) = ([0u16; 256], 256u32);
                    if RegEnumKeyExW(key, n, PWSTR(name.as_mut_ptr()), &mut len, None, PWSTR::null(), None, None) != ERROR_SUCCESS { break; }
                    let (mut v, mut size) = ([0u16; 1024], 2048u32);
                    if RegGetValueW(key, PCWSTR(name.as_ptr()), w!("MatchedExeFullPath"), RRF_RT_REG_SZ, None, Some(v.as_mut_ptr() as _), Some(&mut size)) == ERROR_SUCCESS {
                        i.windows.push(String::from_utf16_lossy(&v[..(size as usize / 2).saturating_sub(1)]).to_lowercase());
                    }
                }
                let _ = RegCloseKey(key);
            }
        }
        let data = std::env::var("ProgramData").unwrap_or_else(|_| "C:\\ProgramData".into());
        if let Ok(all) = std::fs::read_dir(Path::new(&data).join("Epic\\EpicGamesLauncher\\Data\\Manifests")) {
            i.epic = all.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "item"))
                .filter_map(|e| epic_game(&std::fs::read_to_string(e.path()).ok()?))
                .map(|(d, n)| (d.replace('/', "\\").trim_end_matches('\\').to_lowercase(), n)).collect();
        }
        i
    }

    /// What the program calls itself (Properties > Details).
    pub fn own_name(path: &str) -> Option<String> {
        unsafe {
            let p = HSTRING::from(path);
            let size = GetFileVersionInfoSizeW(&p, None);
            if size == 0 { return None; }
            let mut b = vec![0u8; size as usize];
            GetFileVersionInfoW(&p, 0, size, b.as_mut_ptr() as _).ok()?;
            let ask = |what: &str| -> Option<(*const u16, usize)> {
                let (mut v, mut n) = (std::ptr::null_mut(), 0u32);
                (VerQueryValueW(b.as_ptr() as _, &HSTRING::from(what), &mut v, &mut n).as_bool() && n > 0).then_some((v as *const u16, n as usize))
            };
            let (lang, n) = ask("\\VarFileInfo\\Translation")?;
            if n < 4 { return None; }
            let (a, c) = (*lang, *lang.add(1));
            ["ProductName", "FileDescription"].iter().find_map(|k| {
                let (t, n) = ask(&format!("\\StringFileInfo\\{a:04x}{c:04x}\\{k}"))?;
                let s = String::from_utf16_lossy(std::slice::from_raw_parts(t, n)).trim_matches(['\0', ' ']).to_string();
                // What game engines fill in when the makers did not.
                (!s.is_empty() && !["BootstrapPackagedGame", "Unreal Engine", "UnityPlayer", "UE4Game"].contains(&s.as_str())).then_some(s)
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(path: &str, says: &Says) -> Option<String> {
        let inst = Installed {
            windows: ["d:\\epic games\\multiversus\\multiversus\\binaries\\win64\\multiversus-win64-shipping.exe", "e:\\elden ring\\game\\eldenring.exe", "d:\\games\\cube.exe", "c:\\x\\robloxstudiobeta.exe", "d:\\own\\a.exe"].map(String::from).to_vec(),
            epic: vec![("d:\\games\\falloutnewvegas".into(), "Fallout: New Vegas".into())],
        };
        let files = |d: &str| if d == "D:\\SteamLibrary\\steamapps" { vec!["\"AppState\"\n{\n\t\"appid\"\t\t\"1\"\n\t\"name\"\t\t\"Hades II\"\n\t\"installdir\"\t\t\"Hades2\"\n}".to_string()] } else { vec![] };
        name_of(path, says, &inst, &files, &|p| p.contains("Own").then(|| "Own Name".to_string()))
    }

    #[test]
    fn games_are_known_by_where_they_are() {
        let n = |p: &str| named(p, &Says::new());
        assert_eq!(n("D:\\SteamLibrary\\steamapps\\common\\Hades2\\Ship\\Hades2.exe").as_deref(), Some("Hades II"));
        assert_eq!(n("E:\\Steam\\SteamApps\\common\\Core Keeper\\CoreKeeper.exe").as_deref(), Some("Core Keeper"));
        assert_eq!(n("D:\\Games\\FalloutNewVegas\\FalloutNV.exe").as_deref(), Some("Fallout: New Vegas"));
        assert_eq!(n("D:\\Games\\FalloutNewVegasTools\\Edit.exe"), None);
        assert_eq!(n("C:\\XboxGames\\Sea of Thieves\\Content\\SoTGame.exe").as_deref(), Some("Sea of Thieves"));
        assert_eq!(n("D:\\Epic Games\\Multiversus\\MultiVersus\\Binaries\\Win64\\MultiVersus-Win64-Shipping.exe").as_deref(), Some("MultiVersus"));
        assert_eq!(n("E:\\ELDEN RING\\Game\\eldenring.exe").as_deref(), Some("ELDEN RING"));
        assert_eq!(n("D:\\Games\\Cube.exe").as_deref(), Some("Cube"));
        assert_eq!(n("D:\\Own\\a.exe").as_deref(), Some("Own Name"));
        assert_eq!(n("C:\\Users\\x\\AppData\\Local\\RuneLite\\RuneLite.exe").as_deref(), Some("Old School RuneScape"));
        for no in ["C:\\Windows\\notepad.exe", "C:\\x\\RobloxStudioBeta.exe", "D:\\SteamLibrary\\steamapps\\common\\wallpaper_engine\\wallpaper64.exe", "D:\\SteamLibrary\\steamapps\\common\\loose.exe", ""] {
            assert_eq!(n(no), None, "{no}");
        }
    }

    #[test]
    fn games_on_linux_with_and_without_wine() {
        let n = |p: &str| named(p, &Says::new());
        let steam = "/home/me/.local/share/Steam/steamapps/common";
        assert_eq!(n(&format!("{steam}/Hades II/Ship/Hades2")).as_deref(), Some("Hades II"));
        assert_eq!(n(&format!("{steam}/Proton 9.0/files/bin/wine64")), None);
        assert_eq!(n(&format!("{steam}/SteamLinuxRuntime_sniper/pressure-vessel/bin/pv-adverb")), None);
        assert_eq!(n("/usr/bin/firefox"), None);
        assert_eq!(n("/opt/osu/osu!").as_deref(), Some("osu!"));
        let said = |a: &[&str]| behind_wine(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let game = said(&[r"Z:\home\me\.local\share\Steam\steamapps\common\ELDEN RING\Game\eldenring.exe", "-x"]).unwrap();
        assert_eq!(game, format!("{steam}/ELDEN RING/Game/eldenring.exe"));
        assert_eq!(n(&game).as_deref(), Some("ELDEN RING"));
        assert_eq!(said(&[r"C:\windows\system32\services.exe"]), None);
        assert_eq!(said(&["wine64", "/home/me/x/Setup.exe"]).as_deref(), Some("/home/me/x/Setup.exe"));
    }

    #[test]
    fn the_person_has_the_last_word() {
        let hades = "D:\\SteamLibrary\\steamapps\\common\\Hades2\\Ship\\Hades2.exe";
        let say = |p: &str, n: Option<&str>| (p.to_lowercase(), Say { path: p.into(), name: n.map(String::from) });
        let says: Says = [say(hades, None), say("C:\\Tools\\paint.exe", Some("Painting"))].into();
        assert_eq!(named(hades, &says), None);
        assert_eq!(named("C:\\tools\\PAINT.exe", &says).as_deref(), Some("Painting"));
    }

    #[test]
    fn the_game_in_front_wins_and_stays_until_it_is_closed() {
        let g = |p: &str, front| (Open { path: p.into(), front }, p.to_uppercase());
        assert_eq!(pick(&[g("a", false), g("b", true)], Some("a")).unwrap().1, "B");
        assert_eq!(pick(&[g("a", false), g("b", false)], Some("b")).unwrap().1, "B");
        assert_eq!(pick(&[g("a", false)], Some("b")).unwrap().1, "A");
        assert!(pick(&[], Some("b")).is_none());
    }

    #[test]
    fn epics_own_files_name_the_game_and_not_its_extras() {
        let f = |name: &str, kinds: &str, exe: &str, main: &str| format!(r#"{{"DisplayName":"{name}","InstallLocation":"D:\\Games\\F","AppCategories":[{kinds}],"LaunchExecutable":"{exe}","AppName":"x","MainGameAppName":"{main}"}}"#);
        assert_eq!(epic_game(&f("Game", r#""public","games","applications""#, "a.exe", "x")), Some(("D:\\Games\\F".into(), "Game".into())));
        assert_eq!(epic_game(&f("Ark", r#""games""#, "", "x")).unwrap().1, "Ark");
        assert_eq!(epic_game(&f("Map", r#""games""#, "", "other")), None);
        assert_eq!(epic_game(&f("Extra", r#""addons","applications""#, "", "x")), None);
        assert_eq!(epic_game("nonsense"), None);
    }

    #[test]
    fn a_name_is_short_and_plain() {
        assert_eq!(tidy(" League\u{2122} of\n Legends\u{ae} "), "League of Legends");
        assert_eq!(tidy(&"x".repeat(500)).len(), LONGEST);
    }
}

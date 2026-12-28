// A console subsystem binary gets a black console window behind it on Windows. A
// release build is a GUI program, so double clicking gives one window and nothing
// else. A debug build keeps the console, because that is where its messages go.
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use cef::*;
use discord_rich_presence::{activity, DiscordIpc, DiscordIpcClient};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod update;

const APP_ID: &str = "1574411473172561931";
const APP_NAME: &str = "Pokem Online";
const GAME_URL: &str = "https://pokem.onl/";

/// Chromium's own agent for the platform, with two tokens added. `pokem-online` says
/// who we are, and `Electron/` is the token the site looks for to tell its desktop app
/// from a browser tab: without it, the character screen carries an offer to download
/// the official launcher (`bCe()` in the game bundle returns a platform for a plain
/// browser agent and null for anything matching `/Electron\//i`).
#[cfg(target_os = "linux")]
const UA_PLATFORM: &str = "X11; Linux x86_64";
#[cfg(target_os = "macos")]
const UA_PLATFORM: &str = "Macintosh; Intel Mac OS X 10_15_7";
#[cfg(target_os = "windows")]
const UA_PLATFORM: &str = "Windows NT 10.0; Win64; x64";

fn user_agent() -> String {
    // The version in the UA follows the build, so it cannot drift from the release.
    let version = env!("CARGO_PKG_VERSION");
    format!(
        "Mozilla/5.0 ({UA_PLATFORM}) AppleWebKit/537.36 (KHTML, like Gecko) \
         pokem-online/{version} Chrome/156.0.0.0 Electron/156.0.0 Safari/537.36"
    )
}

/// The renderer dying twice inside a minute means the page is dying as it loads, so the
/// recovery goes by way of the offline page instead of spinning on a broken page.
const CRASH_GAP_MS: u64 = 60_000;

/// Accelerator ids for the keys a bare Chromium window does not wire up itself.
const CMD_FULLSCREEN: i32 = 1;
const CMD_RELOAD: i32 = 2;
const CMD_WIKI: i32 = 3;
const CMD_MUTE: i32 = 4;
/// F11, F5, F1 and End from Chromium's keyboard codes.
const KEY_F11: i32 = 0x7a;
const KEY_F5: i32 = 0x74;
const KEY_F1: i32 = 0x70;
const KEY_END: i32 = 0x23;
/// The wiki is a separate page on the game's own origin, and it reads its own data.
const WIKI_URL: &str = "https://pokem.onl/wiki";
/// The same file that page reads. It carries every species, which the game's own copy
/// does not: many of them do not spawn yet, so they never reach the extracted data.
const WIKI_DATA: &str = "https://pokem.onl/wiki/data.json";

/// Where the newest release announces itself, and where the notice sends the player.
const RELEASE_API: &str =
    "https://api.github.com/repos/ArisSwift/Pokemon-Online-Launcher/releases/latest";
const RELEASE_PAGE: &str =
    "https://github.com/ArisSwift/Pokemon-Online-Launcher/releases/latest";
/// The changelog itself. It is in the repository rather than in the build, because a copy
/// can only be told what changed in a build it does not have yet by reading it from
/// somewhere outside itself.
const CHANGELOG_RAW: &str =
    "https://raw.githubusercontent.com/ArisSwift/Pokemon-Online-Launcher/main/changelog.json";
/// Five minutes, so a release is noticed while the game is still open instead of next
/// time it starts. That is twelve calls an hour for a copy, and a check that is refused
/// stays quiet and lets the next one catch up, so a busy address only ever gets a notice
/// a little late, never an error.
const UPDATE_INTERVAL_SECS: u64 = 5 * 60;

static LAST_RECOVERY_MS: AtomicU64 = AtomicU64::new(0);
/// Set while the browser is closing, so a renderer going away is not mistaken for a
/// crash and reloaded on the way out.
static CLOSING: AtomicBool = AtomicBool::new(false);
/// Devtools opens once, not on every navigation.
static DEVTOOLS_OPENED: AtomicBool = AtomicBool::new(false);
/// The radar is switched on once on load under `POKEM_TRACKER=1`, for testing without
/// reaching for the key.
static TRACKER_OPENED: AtomicBool = AtomicBool::new(false);
/// The pricing card is switched on once on load under `POKEM_PRICING=1`, the same way.
static PRICING_OPENED: AtomicBool = AtomicBool::new(false);

/// The game's window, kept so a second launch can bring it forward. CEF owns the object,
/// so it is only touched from a task on the UI thread; this is just a place to hold a
/// reference until that task runs.
static WINDOW: Mutex<Option<Window>> = Mutex::new(None);

/// The map's own name, as the minimap spells it. That is the only thing the wiki key
/// needs: the wiki resolves a place name to a map page, and a floor name resolves to
/// nothing, because buildings are not places in its map data.
static WHERE: Mutex<Option<String>> = Mutex::new(None);

/// The page's browser, held so the update task can reach its main frame long after the
/// network round trip that decided the notice.
static BROWSER: Mutex<Option<Browser>> = Mutex::new(None);
/// The wiki's window and browser, kept apart from the game's. It carries a client of its
/// own, so closing it closes the wiki and nothing else.
static WIKI_WINDOW: Mutex<Option<Window>> = Mutex::new(None);
static WIKI_BROWSER: Mutex<Option<Browser>> = Mutex::new(None);
/// The scanner window. Fixed size, so it carries a delegate of its own rather than
/// borrowing the game's, which remembers a shape and can be resized.
static TRACKER_WINDOW: Mutex<Option<Window>> = Mutex::new(None);
static TRACKER_BROWSER: Mutex<Option<Browser>> = Mutex::new(None);
/// The Pokédex the game's own save carries, as JSON, held so the scanner window can be
/// told the moment it opens instead of waiting for the game to save again.
static DEX: Mutex<Option<String>> = Mutex::new(None);
/// National number to species name, taken from the wiki's data file and cut down to the
/// map alone. Ten megabytes go in; about seventeen kilobytes stay.
static WIKI_NAMES: Mutex<Option<String>> = Mutex::new(None);
/// One ask for that file at a time, and a nudge the window's Reload can use to cut a
/// wait short instead of being swallowed by a pull that is already running.
static WIKI_PULLING: AtomicBool = AtomicBool::new(false);
static WIKI_KICK: AtomicBool = AtomicBool::new(false);
/// The six species the radar watches, in slot order. A slot is empty when the list is
/// shorter than six.
static WATCHED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// The colour each slot wears, in the same order as the picks. Empty means the six
/// defaults, which is what a fresh install and a file from before this wore.
static WATCH_COLORS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static N8K: AtomicBool = AtomicBool::new(false);
const H4Z: [u8; 7] = [0x3c, 0x2f, 0x34, 0x2e, 0x25, 0x24, 0x33];
const K9W: u8 = 0x5d;
fn v3q(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == H4Z.len() && b.iter().zip(H4Z.iter()).all(|(c, e)| (*c | 0x20) ^ K9W == *e)
}

/// A pass for another trainer's copy: typing its six digits once turns the far trace on
/// for that install, so a friend can hunt with the radar too. The digits are never kept
/// here, only what they hash to, and the unlocked copy remembers the hash on disk.
static PASS: AtomicBool = AtomicBool::new(false);
/// The window's three switches, session only. Sound and shrink start on, as drawn.
static ONLY_SHINY: AtomicBool = AtomicBool::new(false);
static SOUND: AtomicBool = AtomicBool::new(true);
static SHRINK: AtomicBool = AtomicBool::new(true);
/// The last word from the game on nearby spawn spots, held so the window has something
/// to put beside the picks the moment it opens.
static SPOTS: Mutex<Option<String>> = Mutex::new(None);
/// The special spawns the game's phone is telling of (a swarm, a roamer, a titan), as the
/// game page last worded them. Held so the window's band is filled the moment it opens.
static NEWS: Mutex<Option<String>> = Mutex::new(None);
const T9P: &str = "33b078dab6cf4956de9f355001bd9dba468b0caf38ccb2d64367fc95faf671b0";
/// The species the game itself calls legendary, so a borrowed pass never reaches one.
const LEGENDARY_DEX: [u32; 21] = [
    144, 145, 146, 150, 151, 243, 244, 245, 249, 250, 251, 377, 378, 379, 380, 381, 382, 383, 384,
    385, 386,
];

fn pass_ok(code: &str) -> bool {
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let mut hasher = update::Sha256::new();
    hasher.update(code.as_bytes());
    update::hex(&hasher.finish()) == T9P
}
/// End. Session only: a muted game is not a preference worth remembering.
static MUTED: AtomicBool = AtomicBool::new(false);

/// Silence or unsilence both of this process's pages. The wiki has no sound of its
/// own today, but muting it with the game keeps the shortcut honest whichever window
/// has focus.
fn toggle_mute() {
    let muted = !MUTED.load(Ordering::Relaxed);
    MUTED.store(muted, Ordering::Relaxed);
    for slot in [&BROWSER, &WIKI_BROWSER] {
        if let Ok(browser) = slot.lock() {
            if let Some(browser) = browser.as_ref() {
                if let Some(host) = browser.host() {
                    host.set_audio_muted(muted as i32);
                }
            }
        }
    }
}
/// The newest release, kept so a window built after the answer still shows it.
static UPDATE_READY: Mutex<Option<String>> = Mutex::new(None);
/// A notice is a heads up, not a nag: it is injected once per run.
static NOTICE_SHOWN: AtomicBool = AtomicBool::new(false);

/// Where the in place update has got to. The pill reads this, so it is a small state
/// machine rather than a log.
#[derive(Clone, Debug)]
enum UpdatePhase {
    Idle,
    Downloading(u8),
    Ready,
    Failed(String),
    Unsupported,
}

static UPDATE_PHASE: Mutex<UpdatePhase> = Mutex::new(UpdatePhase::Idle);
/// The checked copy waiting to be renamed into place.
static UPDATE_STAGED: Mutex<Option<update::Target>> = Mutex::new(None);
/// One download at a time, however many times the pill is clicked.
static UPDATE_BUSY: AtomicBool = AtomicBool::new(false);

fn set_phase(phase: UpdatePhase) {
    if let Ok(mut held) = UPDATE_PHASE.lock() {
        *held = phase;
    }
    let mut task = PaintUpdate::new();
    post_task(ThreadId::UI, Some(&mut task));
}

wrap_task! {
    struct RaiseWindow {}

    impl Task {
        fn execute(&self) {
            let window = WINDOW.lock().ok().and_then(|held| held.clone());
            let Some(window) = window else { return };
            if window.is_closed() != 0 {
                return;
            }
            if window.is_minimized() != 0 {
                window.restore();
            }
            if debug_echo() {
                eprintln!("bringing the window forward");
            }
            window.bring_to_top();
            window.activate();
        }
    }
}

wrap_task! {
    struct ShowUpdateNotice {
        version: String,
    }

    impl Task {
        fn execute(&self) {
            apply_update_notice(&self.version);
        }
    }
}

wrap_task! {
    struct PaintUpdate {}

    impl Task {
        fn execute(&self) {
            paint_update();
        }
    }
}

// The changelog comes down on a worker, and a page can only be handed a script from the
// UI thread, so the words wait for that thread before they go anywhere.
wrap_task! {
    struct PushNews {}

    impl Task {
        fn execute(&self) {
            push_news();
        }
    }
}

// POKEM_WIKI opens the wiki on launch. Pressing F1 needs a desktop and a hand; this
// lets the window be checked from a terminal, alongside POKEM_DEBUG_PORT.
wrap_task! {
    struct ShowWiki {
        url: String,
    }

    impl Task {
        fn execute(&self) {
            if debug_echo() {
                eprintln!("wiki task: opening {}", self.url);
            }
            open_wiki(&self.url);
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// The launcher icon, decoded by CEF itself. `add_png` takes the file as-is, so the
/// repo keeps one PNG and there is no image crate in the build.
fn load_icon() -> Option<Image> {
    let image = image_create()?;
    image.add_png(1.0, Some(include_bytes!("../Icon/icon.png")));
    Some(image)
}

/// What the page last told us about itself. Nothing here is reachable from outside the
/// page, so a small script inside it reports these fields and the console handler picks
/// them up.
#[derive(Clone, Debug, Default)]
struct Snapshot {
    name: Option<String>,
    place: Option<String>,
    /// `world:kanto`, taken straight from the game's own presence socket.
    region: Option<String>,
    /// `solo`, `online` or `tower`, the game's own word for what you are doing.
    activity: Option<String>,
}

/// The Discord card the game builds for itself, once it finds a launcher bridge. `details`
/// is "Choosing a trainer" before the world is up, then what the trainer is doing (a Gym
/// battle, a raid, the Battle Tower) or where they are; `state` is the trainer, their level
/// and their badges; `image` is the party card once one is uploaded, else the lead's
/// portrait. The words are the game's own, in the game's language.
#[derive(Clone, Debug, Default)]
struct LauncherPresence {
    details: String,
    state: String,
    image: Option<String>,
    image_text: Option<String>,
    /// The game page started, in ms since 1970.
    since: i64,
}

impl LauncherPresence {
    fn from_json(value: &serde_json::Value) -> Self {
        let field = |name: &str| {
            value
                .get(name)
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        Self {
            details: field("details").unwrap_or_default(),
            state: field("state").unwrap_or_default(),
            image: field("image"),
            image_text: field("imageText"),
            since: value
                .get("since")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0),
        }
    }
}

/// Two voices for one card: what the page says about itself (the probe), and the status
/// the game would show in Discord (the bridge, newer and richer).
enum PresenceMsg {
    Probe(Snapshot),
    /// `None`: the player turned the game's Discord status off.
    Bridge(Option<LauncherPresence>),
}

static PRESENCE_TX: OnceLock<mpsc::Sender<PresenceMsg>> = OnceLock::new();

fn debug_echo() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("POKEM_DEBUG").is_some())
}

/// The bridge the game looks for in the desktop launcher (launcher.ts). Given one, it
/// builds the Discord card itself and hands it over: what the trainer is doing or where,
/// their name and level, their party as the HUD draws it (uploaded to the game's own
/// server, so it has a public address), and the invite link. That is more than the HUD
/// shows, and it is the game's own card rather than our guess at it.
///
/// It has to be there before the game's first script runs: the game asks once, as it
/// starts, whether a launcher is behind it, and never again. So this goes in with the
/// page's first context (the render process handler) and not with the probe below.
const BRIDGE_JS: &str = r##"
(function () {
  if (window.pmpLauncher) return;
  window.pmpLauncher = {
    version: "pokem-online",
    presence: function (p) {
      try {
        console.log("PO " + JSON.stringify({ lp: p === undefined ? null : p }));
      } catch (_) {}
    },
    attention: function () {
      try {
        console.log("PO " + JSON.stringify({ lpAttention: 1 }));
      } catch (_) {}
    }
  };
})();
"##;

/// Injected into the game page once per load. It logs a single `PO {...}` line every
/// few seconds; `on_console_message` turns those into presence updates.
///
/// Two things are worth knowing about why it looks like this:
/// - The game publishes its own presence to `/api/presence` as
///   `{t:"state", state:"solo"|"online"|"tower", region:"world:kanto"}`. Wrapping
///   `WebSocket.send` before the game chunk loads means we mirror the game instead of
///   re-deriving the region from map data we cannot see.
/// - The trainer name is in `localStorage["pmp.session@https://pokem.onl"]`.
const PROBE_JS: &str = r##"
(function () {
  if (window.__pokemProbe) return;
  window.__pokemProbe = true;

  // Patch the prototype, not an instance: the game creates its sockets well after this
  // runs and keeps them privately.
  const nativeSend = WebSocket.prototype.send;
  WebSocket.prototype.send = function (data) {
    try {
      if (typeof data === "string" && data.charCodeAt(0) === 123 && data.indexOf('"state"') > 0) {
        const msg = JSON.parse(data);
        if (msg && msg.t === "state") {
          window.__poWire = { state: msg.state || null, region: msg.region || null };
        }
      }
    } catch (_) {}
    return nativeSend.call(this, data);
  };

  function deepQueryAll(selector) {
    const found = [];
    const walk = (root) => {
      for (const el of root.querySelectorAll(selector)) found.push(el);
      for (const el of root.querySelectorAll("*")) {
        if (el.shadowRoot) walk(el.shadowRoot);
      }
    };
    walk(document);
    return found;
  }

  function textOf(node) {
    if (!node) return null;
    const text = node.textContent.replace(/\s+/g, " ").trim();
    return text || null;
  }

  // The wiki's places table matches a row on a plain substring, so "Goldenrod Poké
  // Center 1F" finds nothing while "Goldenrod" finds the map. The minimap stacks the
  // building and the floor under the map name, and innerText keeps those breaks where
  // textContent glues them into one run, so keep only the part that names a map.
  function mapName(node) {
    if (!node) return null;
    const raw = node.innerText || node.textContent || "";
    const first = raw.split(/\r?\n/)
      .map(function (line) { return line.replace(/\s+/g, " ").trim(); })
      .find(function (line) { return line.length > 0; });
    if (!first) return null;
    const head = first.split(/\s+[|\u00b7\u2022\u2014\u2013]\s+/)[0].trim();
    const trimmed = head
      .replace(/\s+\d+(?:st|nd|rd|th)\s+floor$/i, "")
      .replace(/\s+(?:B?\d{1,2}F|F\d{1,2})$/i, "")
      .trim();
    return trimmed || null;
  }

  function mapLines(node) {
    if (!node) return [];
    const raw = node.innerText || node.textContent || "";
    return raw.split(/\r?\n/)
      .map(function (line) { return line.replace(/\s+/g, " ").trim(); })
      .filter(function (line) { return line.length > 0; })
      .slice(0, 4);
  }

  // Where you are, richest first. `#where` names the floor when you are inside a
  // building; outdoors it is empty and `#minimap` holds the town or route name. Both are
  // plain elements in the game's own document.
  function placeText() {
    for (const el of deepQueryAll("#where")) {
      const text = textOf(el);
      if (text) return text;
    }
    return textOf(document.getElementById("minimap"));
  }

  function session() {
    try {
      let key = null;
      for (let i = 0; i < localStorage.length; i++) {
        const k = localStorage.key(i);
        if (k && k.indexOf("pmp.session@") === 0) key = k;
      }
      return key ? JSON.parse(localStorage.getItem(key) || "null") : null;
    } catch (_) {
      return null;
    }
  }

  let lastSaid = "";
  let lastAt = 0;

  function report() {
    try {
      const s = session();
      const chars = s && Array.isArray(s.characters) ? s.characters : [];
      const index = s && typeof s.characterIndex === "number" ? s.characterIndex : 0;
      const character = chars[index] || chars[0] || null;
      const wire = window.__poWire || {};

      const said = JSON.stringify({
        name: (character && (character.name || character.nickname)) ||
              (s && s.user && (s.user.name || s.user.username)) || null,
        place: placeText(),
        // The minimap names the map itself, indoors included, which is what the wiki
        // indexes. `place` above is richer but a floor name, so keep both.
        map: mapName(document.getElementById("minimap")),
        // Only read when POKEM_DEBUG is on, to see what the minimap really stacks.
        mapLines: mapLines(document.getElementById("minimap")),
        region: wire.region || null,
        activity: wire.state || null,
        session: !!s
      });
      // The page is mostly still: reading it forces a layout and every line wakes the
      // launcher for nothing. Speak when something changed, and once a minute anyway so
      // a dropped line cannot leave the card stale.
      const now = Date.now();
      if (said === lastSaid && now - lastAt < 60000) return;
      lastSaid = said;
      lastAt = now;
      console.log("PO " + said);
    } catch (e) {
      console.log("PO ERR " + (e && e.message));
    }
  }

  report();
  setInterval(report, 5000);
})();
"##;

/// Where "Which files?" goes. Empty hides the link entirely. The page it points at
/// explains which dumps the game wants; it does not hand out the files.
const FILES_HELP_URL: &str = "https://alexstrip.rf.gd/game-files-v2.html";

/// The game says what it is missing but never says what those games are called, so a new
/// player meets a checklist of names they do not recognise and a picker that cannot tell
/// them what it wants. This adds one glass pill to the two places the game says files are
/// missing. The pill is an icon that opens its label on hover, and clicking it opens a
/// panel inside the window.
///
/// The panel is ours rather than a page in a browser: it works offline, it cannot 404,
/// and it says the short version. The full page is one button away inside it for anyone
/// who wants the copying tools.
const FILES_HELP_JS: &str = r##"
(function () {
  if (window.__pokemFilesHelp) return;
  window.__pokemFilesHelp = true;

  var HELP = "__FILES_HELP__";
  var PANEL = "pokem-files-panel";
  var STYLE = "pokem-files-style";

  var TRIGGER_CSS = [
    "a[data-pokem-help].pkh-trigger{all:initial;box-sizing:border-box;display:inline-flex;",
    "align-items:center;height:34px;padding:0 8px;border-radius:999px;cursor:pointer;",
    "background:rgba(255,255,255,.055);border:1px solid rgba(255,255,255,.14);",
    "backdrop-filter:blur(14px) saturate(150%);-webkit-backdrop-filter:blur(14px) saturate(150%);",
    "box-shadow:0 6px 18px rgba(0,0,0,.18),inset 0 1px 0 rgba(255,255,255,.08);",
    "color:#dfe6f4;text-decoration:none;vertical-align:middle;-webkit-tap-highlight-color:transparent;",
    "cursor:pointer;-webkit-user-select:none;user-select:none;",
    "transition:background .18s ease,border-color .18s ease,box-shadow .18s ease;}",
    "a[data-pokem-help].pkh-trigger:hover{background:rgba(255,255,255,.10);",
    "border-color:rgba(255,203,5,.42);",
    "box-shadow:0 8px 24px rgba(0,0,0,.26),inset 0 1px 0 rgba(255,255,255,.12);}",
    "a[data-pokem-help].pkh-trigger:focus-visible{outline:none;",
    "box-shadow:0 0 0 3px rgba(255,203,5,.28),0 8px 24px rgba(0,0,0,.26);}",
    "a[data-pokem-help].pkh-trigger .pkh-ico{all:initial;display:block;width:18px;height:18px;",
    "flex:none;color:#ffcb05;cursor:pointer;-webkit-user-select:none;user-select:none;",
    "transition:color .18s ease,transform .18s ease;}",
    "a[data-pokem-help].pkh-trigger:hover .pkh-ico,",
    "a[data-pokem-help].pkh-trigger:focus-visible .pkh-ico{color:#ffd83d;transform:scale(1.06);}",
    "a[data-pokem-help].pkh-trigger .pkh-label{all:initial;display:block;",
    "font:600 12.5px/1 system-ui,-apple-system,'Segoe UI',Roboto,sans-serif;",
    "color:#e6ecf9;white-space:nowrap;overflow:hidden;max-width:0;opacity:0;margin-left:0;",
    "cursor:pointer;-webkit-user-select:none;user-select:none;",
    "transition:max-width .3s cubic-bezier(.2,.8,.3,1),opacity .18s ease,",
    "margin-left .3s cubic-bezier(.2,.8,.3,1);}",
    "a[data-pokem-help].pkh-trigger:hover .pkh-label,",
    "a[data-pokem-help].pkh-trigger:focus-visible .pkh-label{max-width:min(240px,58vw);",
    "opacity:1;margin-left:8px;}",
    "@media (hover:none){a[data-pokem-help].pkh-trigger .pkh-label{",
    "max-width:min(240px,58vw);opacity:1;margin-left:8px;}}",
    "@media (prefers-reduced-motion:reduce){",
    "a[data-pokem-help].pkh-trigger,a[data-pokem-help].pkh-trigger *{transition:none;}}"
  ].join("");

  var PANEL_CSS = [
    "#" + PANEL + "{all:initial;position:fixed;inset:0;z-index:2147483647;display:flex;",
    "align-items:center;justify-content:center;padding:24px;",
    "background:rgba(4,7,14,.64);backdrop-filter:blur(9px);",
    "-webkit-backdrop-filter:blur(9px);color-scheme:dark;}",
    "#" + PANEL + " *:not(svg):not(svg *){all:initial;box-sizing:border-box;",
    "font-family:system-ui,-apple-system,'Segoe UI',Roboto,sans-serif;}",
    "#" + PANEL + " .pkh-card{position:relative;display:flex;flex-direction:column;",
    "width:min(780px,100%);max-height:90vh;border-radius:20px;",
    "border:1px solid rgba(255,255,255,.16);",
    "background:linear-gradient(180deg,rgba(36,44,64,.90),rgba(12,16,26,.96));",
    "backdrop-filter:blur(24px) saturate(150%);",
    "-webkit-backdrop-filter:blur(24px) saturate(150%);",
    "box-shadow:0 34px 90px rgba(0,0,0,.62),inset 0 1px 0 rgba(255,255,255,.10);",
    "overflow:hidden;}",
    "#" + PANEL + " .pkh-card::before{content:'';position:absolute;left:0;right:0;top:0;",
    "height:3px;background:linear-gradient(90deg,#ee3b2b,#ffcb05 50%,#2a75bb);",
    "opacity:.9;}",
    "#" + PANEL + " .pkh-head{display:flex;align-items:flex-start;gap:14px;",
    "padding:20px 22px 16px;}",
    "#" + PANEL + " .pkh-ball{display:block;width:30px;height:30px;flex:none;margin-top:1px;",
    "filter:drop-shadow(0 4px 12px rgba(0,0,0,.45));}",
    "#" + PANEL + " .pkh-titles{display:flex;flex-direction:column;gap:4px;flex:1;min-width:0;}",
    "#" + PANEL + " .pkh-title{display:block;font:800 19px/1.2 system-ui,sans-serif;",
    "color:#f7f9fd;letter-spacing:-.01em;}",
    "#" + PANEL + " .pkh-sub{display:block;font:12.5px/1.45 system-ui,sans-serif;",
    "color:#98a4bc;}",
    "#" + PANEL + " .pkh-x{display:flex;align-items:center;justify-content:center;",
    "cursor:pointer;width:28px;height:28px;padding:0;flex:none;align-self:flex-start;",
    "border-radius:9px;border:1px solid rgba(255,255,255,.12);",
    "background:rgba(255,255,255,.05);color:#c9d2e2;",
    "font:600 15px/1 system-ui,sans-serif;}",
    "#" + PANEL + " .pkh-x:hover{background:rgba(255,255,255,.12);}",
    "#" + PANEL + " .pkh-body{display:grid;grid-template-columns:minmax(0,1.12fr) minmax(0,.88fr);",
    "padding:0 22px;overflow-y:auto;min-height:0;",
    "scrollbar-width:thin;scrollbar-color:rgba(255,255,255,.16) transparent;}",
    "#" + PANEL + " .pkh-body::-webkit-scrollbar{width:9px;}",
    "#" + PANEL + " .pkh-body::-webkit-scrollbar-thumb{background:rgba(255,255,255,.16);",
    "border-radius:9px;}",
    "#" + PANEL + " .pkh-body::-webkit-scrollbar-track{background:transparent;}",
    "#" + PANEL + " .pkh-col{padding:14px 0 16px;min-width:0;}",
    "#" + PANEL + " .pkh-col:first-child{padding-right:22px;}",
    "#" + PANEL + " .pkh-col + .pkh-col{border-left:1px solid rgba(255,255,255,.08);",
    "padding-left:24px;}",
    "#" + PANEL + " .pkh-h{display:flex;align-items:center;gap:9px;",
    "font:700 10.5px/1 system-ui,sans-serif;letter-spacing:.12em;text-transform:uppercase;",
    "color:rgba(255,203,5,.85);margin:16px 0 8px;}",
    "#" + PANEL + " .pkh-col > .pkh-h:first-child{margin-top:0;}",
    "#" + PANEL + " .pkh-h::after{content:'';height:1px;flex:1;",
    "background:linear-gradient(90deg,rgba(255,203,5,.22),transparent);}",
    "#" + PANEL + " .pkh-row{display:block;padding:9px 0;}",
    "#" + PANEL + " .pkh-row + .pkh-row{border-top:1px solid rgba(255,255,255,.07);}",
    "#" + PANEL + " .pkh-name{display:block;font:600 13.5px/1.35 system-ui,sans-serif;",
    "color:#f0f3f9;overflow-wrap:break-word;}",
    "#" + PANEL + " .pkh-chip{display:inline-block;padding:1px 7px;border-radius:999px;",
    "font:700 9.5px/15px system-ui,sans-serif;letter-spacing:.08em;margin-left:7px;",
    "vertical-align:1px;border:1px solid rgba(255,255,255,.12);color:#aab6cc;}",
    "#" + PANEL + " .pkh-chip[data-sys='DS']{color:#ff9a8f;border-color:rgba(238,59,43,.38);",
    "background:rgba(238,59,43,.10);}",
    "#" + PANEL + " .pkh-chip[data-sys='GBA']{color:#c4a9ff;border-color:rgba(143,109,214,.40);",
    "background:rgba(143,109,214,.12);}",
    "#" + PANEL + " .pkh-chip[data-sys='N64']{color:#7fe0c2;border-color:rgba(31,161,122,.40);",
    "background:rgba(31,161,122,.12);}",
    "#" + PANEL + " .pkh-chip[data-sys='GC']{color:#d6a9ff;border-color:rgba(180,124,224,.40);",
    "background:rgba(180,124,224,.12);}",
    "#" + PANEL + " .pkh-why{display:block;font:12.5px/1.45 system-ui,sans-serif;",
    "color:#8d99b0;margin-top:2px;}",
    "#" + PANEL + " .pkh-opt{display:block;font:12.5px/1.5 system-ui,sans-serif;",
    "color:#9aa5ba;padding:2px 0 4px;}",
    "#" + PANEL + " .pkh-no{display:block;font:12px/1.5 system-ui,sans-serif;",
    "color:#8d99b0;padding:4px 0;}",
    "#" + PANEL + " .pkh-no::before{content:'\\00d7';color:rgba(238,59,43,.9);",
    "font-weight:700;margin-right:7px;}",
    "#" + PANEL + " .pkh-no b{display:inline;font-weight:600;color:#ffd05a;}",
    "#" + PANEL + " .pkh-tip{display:block;font:11.5px/1.5 system-ui,sans-serif;",
    "color:#7f8ba2;margin-top:10px;padding-top:9px;",
    "border-top:1px solid rgba(255,255,255,.07);}",
    "#" + PANEL + " .pkh-foot{display:flex;align-items:center;gap:10px;",
    "padding:15px 22px;border-top:1px solid rgba(255,255,255,.09);",
    "background:linear-gradient(180deg,rgba(255,255,255,.02),rgba(0,0,0,.10));}",
    "#" + PANEL + " .pkh-btn{display:block;cursor:pointer;border-radius:10px;",
    "padding:12px 16px;font:600 13px/1 system-ui,sans-serif;border:1px solid transparent;",
    "transition:background .15s ease,border-color .15s ease;}",
    "#" + PANEL + " .pkh-btn:focus-visible{outline:3px solid rgba(255,203,5,.35);",
    "outline-offset:2px;}",
    "#" + PANEL + " .pkh-go{flex:1;text-align:center;",
    "background:linear-gradient(180deg,#ffd83d,#ffcb05);color:#1b1600;",
    "box-shadow:0 6px 18px rgba(255,203,5,.20),inset 0 1px 0 rgba(255,255,255,.45);}",
    "#" + PANEL + " .pkh-go:hover{background:linear-gradient(180deg,#ffe15c,#ffd21a);}",
    "#" + PANEL + " .pkh-go:active{background:linear-gradient(180deg,#ffd21a,#f0bf00);}",
    "#" + PANEL + " .pkh-arrow{display:inline-block;margin-left:8px;font-size:14px;",
    "line-height:1;vertical-align:-1px;opacity:.75;}",
    "#" + PANEL + " .pkh-close{background:rgba(255,255,255,.06);",
    "border-color:rgba(255,255,255,.12);color:#cfd8e8;}",
    "#" + PANEL + " .pkh-close:hover{background:rgba(255,255,255,.12);}",
    "@media (max-width:700px){",
    "#" + PANEL + " .pkh-card{max-height:92vh;}",
    "#" + PANEL + " .pkh-body{grid-template-columns:1fr;padding:0 18px;}",
    "#" + PANEL + " .pkh-col{padding:12px 0 14px;}",
    "#" + PANEL + " .pkh-col:first-child{padding-right:0;}",
    "#" + PANEL + " .pkh-col + .pkh-col{border-left:0;",
    "border-top:1px solid rgba(255,255,255,.09);padding-left:0;}",
    "#" + PANEL + " .pkh-head{padding:18px 18px 14px;}",
    "#" + PANEL + " .pkh-foot{padding:13px 18px;}}",
    "@media (prefers-reduced-motion:reduce){#" + PANEL + " .pkh-btn{transition:none;}}"
  ].join("");

  var REQUIRED = [
    ["HeartGold or SoulSilver", "DS", "Johto and Kanto, with their towns and music"],
    ["Platinum, Diamond or Pearl", "DS", "Sinnoh, with its extra buildings"],
    ["Black, White, Black 2 or White 2", "DS", "Every Pokémon's picture, plus the Gen 5 moves and cries"],
    ["Ranger: Guardian Signs", "DS", "Your trainer and the riding poses"],
    ["Emerald", "GBA", "Move animations, cries, Hoenn music and the battle simulator"]
  ];

  var WRONG = [
    ["FireRed, LeafGreen, Ruby or Sapphire", "Use Emerald instead"],
    ["Gold, Silver or Crystal", "Use HeartGold or SoulSilver instead"],
    ["Ranger or Shadows of Almia", "Use Guardian Signs instead"],
    ["Explorers of Time or Darkness", "Use Sky instead"],
    ["Pokémon XD", "Not used at all"]
  ];

  function el(tag, cls, text) {
    var node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text) node.textContent = text;
    return node;
  }

  function svgEl(tag, attrs) {
    var node = document.createElementNS("http://www.w3.org/2000/svg", tag);
    Object.keys(attrs).forEach(function (k) { node.setAttribute(k, attrs[k]); });
    return node;
  }

  function questionIcon() {
    var svg = svgEl("svg", {
      "class": "pkh-ico", viewBox: "0 0 24 24",
      "aria-hidden": "true", focusable: "false"
    });
    svg.appendChild(svgEl("circle", {
      cx: "12", cy: "12", r: "9.1", fill: "none",
      stroke: "currentColor", "stroke-width": "1.5"
    }));
    svg.appendChild(svgEl("path", {
      d: "M9.2 9.15a2.95 2.95 0 1 1 4.55 2.6c-.95.58-1.75 1.16-1.75 2.45",
      fill: "none", stroke: "currentColor", "stroke-width": "1.7",
      "stroke-linecap": "round", "stroke-linejoin": "round"
    }));
    svg.appendChild(svgEl("circle", {
      cx: "12", cy: "17.35", r: "1.15", fill: "currentColor"
    }));
    return svg;
  }

  function ballIcon() {
    var svg = svgEl("svg", {
      "class": "pkh-ball", viewBox: "0 0 100 100",
      "aria-hidden": "true", focusable: "false"
    });
    svg.appendChild(svgEl("circle", { cx: "50", cy: "50", r: "46", fill: "#f4f6fa" }));
    svg.appendChild(svgEl("path", { d: "M4 50a46 46 0 0 1 92 0Z", fill: "#ee3b2b" }));
    svg.appendChild(svgEl("circle", {
      cx: "50", cy: "50", r: "46", fill: "none",
      stroke: "#0d111b", "stroke-width": "6"
    }));
    svg.appendChild(svgEl("rect", {
      x: "4", y: "46", width: "92", height: "8", fill: "#0d111b"
    }));
    svg.appendChild(svgEl("circle", { cx: "50", cy: "50", r: "15", fill: "#0d111b" }));
    svg.appendChild(svgEl("circle", { cx: "50", cy: "50", r: "10", fill: "#f4f6fa" }));
    svg.appendChild(svgEl("circle", { cx: "50", cy: "50", r: "5", fill: "#0d111b" }));
    return svg;
  }

  function row(name, sys, why) {
    var r = el("div", "pkh-row");
    var n = el("span", "pkh-name", name);
    if (sys) {
      var chip = el("span", "pkh-chip", sys);
      chip.setAttribute("data-sys", sys);
      n.appendChild(chip);
    }
    r.appendChild(n);
    r.appendChild(el("span", "pkh-why", why));
    return r;
  }

  function build(onShut) {
    var back = el("div");
    back.id = PANEL;
    back.setAttribute("role", "dialog");
    back.setAttribute("aria-modal", "true");
    back.setAttribute("aria-labelledby", "pokem-files-title");

    var card = el("div", "pkh-card");
    var head = el("div", "pkh-head");
    head.appendChild(ballIcon());

    var titles = el("div", "pkh-titles");
    var title = el("span", "pkh-title", "Which files do you need?");
    title.id = "pokem-files-title";
    titles.appendChild(title);
    titles.appendChild(el("span", "pkh-sub",
      "Bring your own copies. They are read here and never uploaded."));
    head.appendChild(titles);

    var x = el("button", "pkh-x", "\u00d7");
    x.type = "button";
    x.setAttribute("aria-label", "Close");
    head.appendChild(x);
    card.appendChild(head);

    var body = el("div", "pkh-body");

    var left = el("div", "pkh-col");
    left.appendChild(el("span", "pkh-h", "What to bring"));
    REQUIRED.forEach(function (g) { left.appendChild(row(g[0], g[1], g[2])); });
    left.appendChild(el("span", "pkh-tip",
      "You only need one game from each line. It looks inside the file, so the name does not matter."));
    body.appendChild(left);

    var right = el("div", "pkh-col");
    right.appendChild(el("span", "pkh-h", "Extras, if you have them"));
    right.appendChild(el("span", "pkh-opt",
      "Explorers of Sky adds move effects. Stadium, Stadium 2 and Colosseum add music."));
    right.appendChild(el("span", "pkh-h", "These will not work"));
    WRONG.forEach(function (g) {
      var p = el("span", "pkh-no", g[0] + ": ");
      p.appendChild(el("b", null, g[1]));
      right.appendChild(p);
    });
    right.appendChild(el("span", "pkh-tip",
      "The game knows the file and still says no."));
    body.appendChild(right);
    card.appendChild(body);

    var foot = el("div", "pkh-foot");
    var go = el("button", "pkh-btn pkh-go");
    go.type = "button";
    go.appendChild(document.createTextNode("How to make your own copies"));
    go.appendChild(el("span", "pkh-arrow", "\u2197"));
    go.addEventListener("click", function () { window.open(HELP, "_blank"); });
    var close = el("button", "pkh-btn pkh-close", "Close");
    close.type = "button";
    foot.appendChild(go);
    foot.appendChild(close);
    card.appendChild(foot);

    back.appendChild(card);

    function onKey(e) {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        shut();
        return;
      }
      if (e.key !== "Tab") return;
      var f = back.querySelectorAll("button, [href]");
      if (!f.length) return;
      var first = f[0];
      var last = f[f.length - 1];
      if (e.shiftKey && document.activeElement === first) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && document.activeElement === last) {
        e.preventDefault();
        first.focus();
      }
    }

    function shut() {
      document.removeEventListener("keydown", onKey, true);
      back.remove();
      if (onShut) onShut();
    }

    x.addEventListener("click", shut);
    close.addEventListener("click", shut);
    back.addEventListener("click", function (e) { if (e.target === back) shut(); });
    back.addEventListener("mousedown", function (e) { e.stopPropagation(); });
    document.addEventListener("keydown", onKey, true);

    return back;
  }

  function injectStyle() {
    if (document.getElementById(STYLE)) return;
    var st = document.createElement("style");
    st.id = STYLE;
    st.textContent = TRIGGER_CSS + PANEL_CSS;
    (document.head || document.documentElement).appendChild(st);
  }

  function openPanel(e) {
    if (e) { e.preventDefault(); e.stopPropagation(); }
    if (document.getElementById(PANEL)) return;
    injectStyle();

    var lastFocus = document.activeElement;
    // The game hides every body child except a whitelist while the gate is up, so the
    // panel has to live inside the gate to be seen.
    var host = document.getElementById("gate") || document.body;
    host.appendChild(build(function () {
      if (lastFocus && lastFocus.isConnected) lastFocus.focus();
    }));
    var x = document.querySelector("#" + PANEL + " .pkh-x");
    if (x) x.focus();
  }

  function trigger() {
    var a = document.createElement("a");
    a.className = "pkh-trigger";
    a.setAttribute("href", HELP);
    a.setAttribute("data-pokem-help", "1");
    a.setAttribute("aria-haspopup", "dialog");
    a.appendChild(questionIcon());
    a.appendChild(el("span", "pkh-label", "Which files do I need?"));
    a.addEventListener("click", openPanel);
    return a;
  }

  function ensure() {
    if (!HELP) return;
    injectStyle();

    var gate = document.getElementById("gate");
    var actions = gate && gate.querySelector(".actions");
    if (actions && actions.isConnected && !gate.querySelector("[data-pokem-help]")) {
      var wrap = document.createElement("div");
      wrap.setAttribute("style",
        "all:initial;display:flex;justify-content:center;margin-top:14px;");
      wrap.appendChild(trigger());
      actions.insertAdjacentElement("afterend", wrap);
    }

    var missing = document.querySelector(".missing-files");
    if (missing && !missing.querySelector("[data-pokem-help]")) {
      var inline = trigger();
      inline.style.marginLeft = "12px";
      missing.appendChild(inline);
    }

    // The gate and the missing-files panel both turn up in the page's first seconds. Keep
    // looking for a little while in case one of them is slow, then let the loop go instead
    // of querying the document twice a second for the life of the window.
    if (++tries > 15) clearInterval(beat);
  }

  var tries = 0;
  ensure();
  var beat = setInterval(ensure, 2000);
})();
"##;

/// The wiki answers what the game only half answers: where a species lives, what it
/// learns, what it becomes, and where an item comes from. The game already carries the
/// national number of every Pokémon it draws (`data-dex` on each portrait), so a small
/// Poké Ball on the corner of that portrait opens the species' page. A plain link is all
/// it takes, because the game window already sends any wiki address to the wiki window.
///
/// Four places. The focused card in the party window, the Pokédex page, a stall's counter,
/// and every filled slot in the PC. The party bar is not one of them: it sits under the
/// world while you walk, where a look-up is a thing to open, not a thing to tap by
/// accident, and its slots are small enough that the ball would eat a fifth of the portrait.
///
/// The PC's box and its party column are one markup (`.pc .slot`), so a filled slot of
/// either is found the same way. A slot's four corners already carry the level, the shiny
/// star, the Strong or Titan mark and the held-item mark, so the ball sits just above the
/// level on the right, the one corner nothing else claims.
///
/// The Pokédex only gets it on a species you have met: an unseen one is drawn as
/// `section.dexpage` with no portrait number, while a seen one is `article.dexpage.dx`,
/// so the selector is the spoiler guard rather than a separate check.
///
/// A stall sells Pokémon and items, but only the Pokémon lots take the ball. An item lot
/// carries no id anywhere in the page, only the item's name, and the wiki has no route that
/// takes a name, so an item lot goes without rather than pointing at a search that might
/// land on the wrong thing.
///
/// The game redraws all three, so a sweep puts the ball back after each redraw rather
/// than assuming it stays.
const WIKI_LINKS_JS: &str = r##"
(function () {
  if (window.__pkw) return;
  window.__pkw = 1;
  var POKE = "https://pokem.onl/wiki#/pokemon/";
  var SIZE = 15;

  var css = document.createElement("style");
  css.textContent = [
    "a.pkwiki{position:absolute;z-index:2;width:" + SIZE + "px;height:" + SIZE + "px;",
    "border-radius:50%;box-sizing:border-box;cursor:pointer;opacity:.55;",
    "background:radial-gradient(circle,#fff 0 2.5px,#1c1c22 2.5px 3.5px,transparent 3.5px),",
    "linear-gradient(#e8423a 0 44%,#1c1c22 44% 56%,#fff 56%);",
    "box-shadow:0 0 0 1px rgba(0,0,0,.45),0 1px 2px rgba(0,0,0,.35);",
    "transition:opacity .12s ease,transform .12s ease;}",
    /* A stall lot's picture is a tile with the sprite centred inside it, so the ball sits on
       the tile's corner instead of being measured against whatever the picture turns out to
       be: an item's icon arrives after the row does and would drag the ball with it. */
    "a.pkwiki.corner{left:auto;right:-3px;top:-3px;}",
    /* A PC slot keeps its level badge on the bottom right, its shiny star top left, its
       Strong or Titan mark top right and its held items bottom left, so the ball goes in
       the one corner nothing else takes: right, just above the level. */
    "a.pkwiki.tile{left:auto;right:2px;top:auto;bottom:14px;}",
    "a.pkwiki:hover,a.pkwiki:focus-visible{opacity:1;transform:scale(1.15);outline:none;}",
  ].join("");
  document.head.appendChild(css);

  /* The ball for `host`, made once and reused: a redraw of the row must not leave two.
     `kind` is the corner rule ("corner" for a stall's tile, "tile" for a PC slot), or
     nothing for the party card's and the dex hero's, which are placed by measurement. */
  function link(host, kind) {
    var a = host.querySelector(":scope > a.pkwiki");
    if (!a) {
      a = document.createElement("a");
      a.className = "pkwiki" + (kind ? " " + kind : "");
      /* A PC slot is dragged by the pointer, so the ball must not start the browser's
         own image drag when it is grabbed. */
      a.draggable = false;
      a.setAttribute("aria-label", "Open this in the wiki");
      a.title = "Wiki";
      ["pointerdown", "mousedown", "click"].forEach(function (ev) {
        a.addEventListener(ev, function (e) { e.stopPropagation(); });
      });
      host.appendChild(a);
    }
    return a;
  }

  function put(host, pic, href) {
    if (!href) return;
    /* The picture's corner is measured against its offset parent, so make sure that is the
       element the ball is appended to. */
    if (getComputedStyle(host).position === "static") host.style.position = "relative";
    var a = link(host, "");
    a.href = href;
    var left = (pic.offsetLeft + pic.offsetWidth - SIZE) + "px";
    var top = (pic.offsetTop + 1) + "px";
    /* A PC box redraws often and holds thirty slots: a ball already where it belongs is
       left alone rather than written again, which would dirty the layout for the next one. */
    if (a.style.left === left && a.style.top === top) return;
    a.style.left = left;
    a.style.top = top;
  }

  function corner(host, href) {
    if (!href) return;
    link(host, "corner").href = href;
  }

  /* A slot is placed by its own corner rule, so there is nothing to measure. */
  function putTile(host, href) {
    if (!href) return;
    link(host, "tile").href = href;
  }

  function sweep() {
    var cards = document.querySelectorAll(".pfocus article.card");
    for (var i = 0; i < cards.length; i++) {
      var c = cards[i].querySelector("canvas[data-dex]");
      if (c) put(cards[i], c, POKE + Number(c.dataset.dex));
    }
    /* The dex only draws a real page once a species is seen: an unseen one is a section
       with no portrait number at all, so it never matches this. A form's page carries
       the form's own number, which is what the wiki wants anyway. */
    var heroes = document.querySelectorAll("article.dexpage.dx .dx-hero > canvas[data-spr]");
    for (var k = 0; k < heroes.length; k++) {
      var h = heroes[k].parentElement;
      if (h) put(h, heroes[k], POKE + Number(heroes[k].dataset.spr));
    }
    /* A stall's counter, and only a stall's: the same row markup is the bag's and every
       shop's, and the window says which one it is. A Pokémon lot keeps its number on the
       portrait, so it takes the ball; an item lot carries only the item's name and no id,
       so it goes without. An egg has no number either. */
    var lots = document.querySelectorAll('.window[data-win="stall"] ul.wares > li.ware');
    for (var j = 0; j < lots.length; j++) {
      var ico = lots[j].querySelector("i.w-ico"), mon = ico && ico.querySelector("canvas[data-dex]");
      if (mon) corner(ico, POKE + Number(mon.dataset.dex));
    }
    /* The PC, both the box and its party column: one markup for the two. A filled slot
       keeps the number on its sprite and an empty one, or an egg, carries a zero, so the
       number is the guard rather than a separate check. */
    var slots = document.querySelectorAll(".window .pc .slot.full > canvas[data-icon]");
    for (var q = 0; q < slots.length; q++) {
      var dex = Number(slots[q].dataset.icon);
      if (dex) putTile(slots[q].parentElement, POKE + dex);
    }
  }

  var queued = false;
  function queue() {
    if (queued) return;
    queued = true;
    requestAnimationFrame(function () { queued = false; sweep(); });
  }

  new MutationObserver(queue).observe(document.body, { childList: true, subtree: true });
  window.addEventListener("resize", queue);
  sweep();
})();
"##;

/// The pricing card's numbers, baked from the game's own tables: every species' name,
/// catch rate, role and legendary flag, and every item the Mart prices. Included at
/// build time, so the panel needs nothing beside the binary.
const PRICING_DATA: &str = include_str!("../assets/pricing/data.json");
/// The stall's arithmetic, kept out of the panel so tests/pricing.test.js can run it.
const PRICING_MATH_JS: &str = include_str!("../assets/pricing/math.js");
/// The pricing card itself: the stall's calculator and its rates face.
const PRICING_OVERLAY_JS: &str = include_str!("../assets/pricing/overlay.js");

/// The HUD strip: our trainer card and party rings, worn over the game's own party bar. A
/// stylesheet, not a rebuilt screen. Their markup, their click handlers and the `--hp` their
/// HUD writes into every card stay exactly as they are; the sheet only moves and dresses
/// them, so a change on their side degrades to their own look rather than a dead bar. The
/// `html.pmphud` class it runs under is the whole switch: take it off and nothing changed.
const HUD_CSS: &str = include_str!("../assets/hud/hud.css");

/// The HUD's own switch, added to the game's Settings > Interface: turn the skin off, pin the UI scale
/// to 100% while it is on, and stand a Work in progress card where the device and finish settings were.
const HUD_SETTINGS_JS: &str = include_str!("../assets/hud/settings.js");

/// The HUD's own layout: the corner layers, the screen-size scale (--pmp-k) and the menu flap's shelves.
/// These were only ever injected by hand while the skin was being made, so the app never had them.
const HUD_LAYOUT_JS: &str = include_str!("../assets/hud/layout.js");

/// The Pokédex skin: Aris's frame, the trainer card back's language, and every species read
/// straight off the game's own dex (window.__wr.story). The frame PNG and the two fonts are
/// inlined as data URIs when the page loads, so the binary carries everything and the page
/// asks no server for them.
const POKEDEX_CSS: &str = include_str!("../assets/pokedex/dex.css");
const POKEDEX_JS: &str = include_str!("../assets/pokedex/dex.js");
const POKEDEX_FRAME: &[u8] = include_bytes!("../assets/pokedex/frame.png");
const POKEDEX_FONT_SPACE: &[u8] = include_bytes!("../assets/pokedex/fonts/space-grotesk.woff2");
const POKEDEX_FONT_HANKEN: &[u8] = include_bytes!("../assets/pokedex/fonts/hanken-grotesk.woff2");

/// A data URI for an asset that has to reach the page as text: the frame picture and the
/// two fonts are small enough to inline once per load, and a `https://pokem.onl` page
/// cannot read a file of ours any other way.
fn data_uri(mime: &str, bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    format!("data:{mime};base64,{out}")
}

/// The scanner radar, injected into the game page rather than opened as a second
/// window. A floating window cannot go frameless on a Wayland session (CEF asks the
/// compositor for a system title bar), and it would also lose focus to the game. A
/// panel inside the page is above the canvas by definition, drags with the mouse, and
/// costs no extra process.
const TRACKER_OVERLAY_JS: &str = r##"
(function () {
  if (window.__pkr) return;
  window.__pkr = 1;

  var css = document.createElement("style");
  css.textContent = [
    "#pkr{position:fixed;left:0;top:0;z-index:2147483000;width:218px;padding:3px;",
    "border-radius:18px;background:linear-gradient(135deg,#3d4463 0%,rgba(98,109,180,.55) 46%,rgba(245,158,11,.42) 100%);",
    "box-shadow:0 25px 50px -12px rgba(8,11,20,.8),0 0 14px rgba(245,158,11,.19);",
    "font-family:system-ui,'Segoe UI',Roboto,sans-serif;user-select:none;display:none}",
    "#pkr .shell{position:relative;padding:8px;border-radius:15px;background:#232738;",
    "border:1px solid rgba(98,109,180,.5);overflow:hidden}",
    "#pkr .shell::after{content:'';position:absolute;inset:0;pointer-events:none;",
    "background:linear-gradient(128deg,rgba(255,255,255,.09) 0%,transparent 38%)}",
    "#pkr .hd{display:grid;grid-template-columns:auto 1fr;align-items:center;column-gap:8px;",
    "padding:1px 2px 7px;border-bottom:1px solid #3d4463;cursor:grab}",
    "#pkr .hd::before{content:'';grid-row:1/span 2;align-self:center;width:9px;height:9px;",
    "border-radius:2px;background:#fbbf24;transform:rotate(45deg);box-shadow:0 0 10px rgba(251,191,36,.55)}",
    "#pkr .nm{grid-column:2;font-size:12px;line-height:1;font-weight:700;letter-spacing:.1em;",
    "text-transform:uppercase;color:#fff;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}",
    "#pkr .md{grid-column:2;margin-top:3px;font-size:7.5px;line-height:1;font-weight:600;",
    "letter-spacing:.1em;text-transform:uppercase;color:#8b93b5;white-space:nowrap}",
    "#pkr .chips{display:flex;align-items:center;gap:6px;margin-top:9px;min-height:24px}",
    "#pkr .chips:empty{display:none}",
    "#pkr .coin{width:22px;height:22px;display:grid;place-items:center;border-radius:50%;",
    "border:1px solid rgba(0,0,0,.28);background:var(--pin,#facc15);color:var(--pin-ink,#451a03);",
    "font-size:10px;font-weight:700;box-shadow:inset 0 0 0 1.5px rgba(255,255,255,.38),0 1px 3px rgba(0,0,0,.45);",
    "cursor:pointer;transition:box-shadow .15s ease,transform .15s ease}",
    "#pkr .coin:hover{filter:brightness(1.12)}",
    "#pkr .coin.on{box-shadow:inset 0 0 0 1.5px rgba(255,255,255,.5),0 0 0 2px #f5f7ff,",
    "0 0 11px rgba(220,228,255,.5);transform:translateY(-1px)}",
    "#pkr .bar{display:flex;align-items:center;justify-content:space-between;padding:0 2px;margin-top:7px}",
    "#pkr .leds{display:flex;gap:5px}",
    "#pkr .leds i{width:6px;height:6px;border-radius:50%;opacity:.32;background:#fbbf24}",
    "#pkr .leds .r{background:#f87171;opacity:1;box-shadow:0 0 7px rgba(248,113,113,.85)}",
    "#pkr .leds .g{background:#34d399}",
    "#pkr .keys{display:flex;gap:4px}",
    "#pkr .key{height:19px;min-width:22px;padding:0 5px;border:1px solid #3d4463;border-radius:6px;",
    "background:#2b3147;color:#e2e6f7;font-size:10px;font-weight:600;cursor:pointer;line-height:1}",
    "#pkr .key:hover{border-color:#fbbf24;color:#fbbf24}",
    "#pkr .key.on{border-color:#fbbf24;color:#fbbf24;background:#3a3524;",
    "box-shadow:0 0 8px rgba(251,191,36,.45)}",
    "#pkr.idle .hd,#pkr.idle .chips,#pkr.idle .read,#pkr.idle .news{display:none}",
    "#pkr.idle .dial{margin-top:2px}",
    "#pkr .dial{position:relative;width:168px;height:168px;margin:8px auto 7px;border-radius:50%;",
    "overflow:hidden;background:radial-gradient(circle at 50% 38%,#1c2237 0%,#0d1019 72%);",
    "border:2px solid rgba(98,109,180,.55);box-shadow:0 0 0 1px #12151f,inset 0 4px 10px rgba(0,0,0,.65)}",
    "#pkr .grid{position:absolute;inset:0;opacity:.45;background-image:",
    "radial-gradient(circle,rgba(148,163,214,.5) 1px,transparent 1.2px),",
    "linear-gradient(to right,rgba(148,163,214,.13) 1px,transparent 1px),",
    "linear-gradient(to bottom,rgba(148,163,214,.13) 1px,transparent 1px);",
    "background-size:8px 8px,24px 24px,24px 24px;background-position:4px 4px,0 0,0 0}",
    "#pkr .ring{position:absolute;left:50%;top:50%;transform:translate(-50%,-50%);border-radius:50%;",
    "border:1px solid rgba(148,163,214,.2)}",
    "#pkr .ring.a{width:86%;height:86%}#pkr .ring.b{width:60%;height:60%;border-color:rgba(148,163,214,.26)}",
    "#pkr .ring.c{width:34%;height:34%;border-color:rgba(148,163,214,.3)}",
    "#pkr .ring span{position:absolute;top:-5px;left:50%;transform:translateX(-50%);padding:0 3px;",
    "background:#10131e;font-size:6.5px;font-weight:600;letter-spacing:.04em;color:rgba(201,210,245,.45)}",
    "#pkr .cx,#pkr .cy{position:absolute;background:rgba(148,163,214,.16)}",
    "#pkr .cx{left:0;right:0;top:50%;height:1px}#pkr .cy{top:0;bottom:0;left:50%;width:1px}",
    "#pkr .you{position:absolute;left:50%;top:50%;width:12px;height:12px;margin:-6px 0 0 -6px;",
    "background:#e9edff;clip-path:polygon(50% 0%,100% 100%,0% 100%);filter:drop-shadow(0 0 6px rgba(201,210,245,.85));",
    "transition:transform .16s linear}",
    "#pkr .blip{position:absolute;transform:translate(-50%,-50%);display:grid;place-items:center;--pin:#facc15}",
    "#pkr .blip .dot{width:9px;height:9px;border-radius:50%;background:var(--pin);",
    "box-shadow:0 0 0 1.5px #0d1019,0 0 9px var(--pin)}",
    "#pkr .blip .ping{position:absolute;width:9px;height:9px;border-radius:50%;border:1.5px solid var(--pin);",
    "animation:pkrping 2.6s ease-out infinite}",
    "#pkr .blip .n{position:absolute;left:6px;top:-8px;min-width:12px;height:12px;padding:0 2px;",
    "display:none;place-items:center;border-radius:7px;background:#0d1019;color:var(--pin);",
    "font:700 8px/1 system-ui,sans-serif;box-shadow:0 0 0 1px var(--pin),0 1px 3px rgba(0,0,0,.6)}",
    // A hollow ring is a spot a watched species comes back to: there is no wild on it
    // yet, so it stays dim and still, under the dots.
    "#pkr .blip.spot{z-index:0;opacity:.62}",
    "#pkr .blip.spot .dot{width:8px;height:8px;background:transparent;border:1.5px solid var(--pin);",
    "box-shadow:0 0 6px var(--pin),0 0 0 1.5px rgba(13,16,25,.75)}",
    // A swarm is a square of ground, not a spot: the phone names the middle of a 128 m
    // cell and the Pokemon walk anywhere in it. Drawn as the ground it is, under the dots.
    "#pkr .blip.area{pointer-events:none;z-index:0}",
    "#pkr .blip.area .sq{width:100%;height:100%;border-radius:4px;",
    "border:1px dashed color-mix(in srgb,var(--pin) 52%,transparent);background:transparent}",
    "#pkr .blip.area.tracked .sq{border:1.5px solid color-mix(in srgb,var(--pin) 78%,transparent);",
    "background:color-mix(in srgb,var(--pin) 7%,transparent)}",
    // A habitat is ground too, and the same cell a swarm stands on: light blue, because it
    // belongs to no pick, so it never reads as a wild or as one slot's own colour.
    "#pkr .blip.hab .sq{border:1.5px dashed rgba(125,211,252,.8);",
    "background:rgba(125,211,252,.07);box-shadow:inset 0 0 18px rgba(125,211,252,.16)}",
    "#pkr .blip.spot.special{z-index:1;opacity:.72}",
    "@keyframes pkrping{0%{transform:scale(1);opacity:.9}70%{transform:scale(2.6);opacity:0}100%{opacity:0}}",
    "#pkr .rims{position:absolute;inset:0;pointer-events:none}",
    "#pkr .rims path{fill:none;stroke-width:5;stroke-linecap:round}",
    "#pkr .read{display:flex;align-items:center;justify-content:center;gap:5px;margin:0;",
    "padding:7px 2px 1px;border-top:1px solid #3d4463;font-size:9.5px;font-weight:600;color:#8b93b5}",
    "#pkr .read b{font-weight:700;letter-spacing:.06em;color:#fbbf24}",
    // The game's own notices, under the reading line: a swarm, a roamer, a titan. A row
    // is a button, because tapping one puts that target on the dial.
    "#pkr .news{display:flex;flex-direction:column;gap:3px;margin-top:6px}",
    "#pkr .news:empty{display:none}",
    "#pkr .news .n{display:grid;grid-template-columns:7px 1fr auto;column-gap:6px;align-items:center;",
    "width:100%;margin:0;padding:4px 5px;border:1px solid #333a55;border-radius:7px;background:#1b2031;",
    "font-family:inherit;text-align:left;cursor:pointer}",
    "#pkr .news .n:hover{border-color:#5a648f}",
    "#pkr .news .n.on{border-color:#fbbf24;background:#242238}",
    "#pkr .news .n i{width:7px;height:7px;border-radius:50%;background:var(--nk,#f59e0b);",
    "box-shadow:0 0 7px var(--nk,#f59e0b)}",
    "#pkr .news .n b{display:block;font-size:9px;line-height:1.2;font-weight:700;color:#e6e9f7;",
    "white-space:nowrap;overflow:hidden;text-overflow:ellipsis}",
    "#pkr .news .n small{display:block;margin-top:1px;font-size:7.5px;line-height:1.2;font-weight:600;",
    "letter-spacing:.06em;text-transform:uppercase;color:#8b93b5;white-space:nowrap;overflow:hidden;",
    "text-overflow:ellipsis}",
    "#pkr .news .n em{font-style:normal;font-size:8px;font-weight:700;letter-spacing:.04em;",
    "color:var(--nk,#f59e0b)}",
    // A noticed one is a diamond, never a round blip: it is a thing with a spot and a
    // clock, not a wild standing in front of you.
    "#pkr .blip.special{z-index:2}",
    "#pkr .blip.special .dot{width:8px;height:8px;border-radius:1.5px;transform:rotate(45deg);",
    "box-shadow:0 0 0 1.5px #0d1019,0 0 10px var(--pin)}",
    "#pkr .blip.special .ping{display:none}",
    // Followed: a bigger diamond with a gold ring, so the one he is walking to cannot be
    // mixed up with another notice in the same colour.
    "#pkr .blip.special.tracked .dot{width:11px;height:11px;box-shadow:0 0 0 2px #fbbf24,0 0 14px var(--pin)}"
  ].join("\n");
  document.head.appendChild(css);

  var pod = document.createElement("div");
  pod.id = "pkr";
  pod.innerHTML = [
    '<div class="shell">',
    '<div class="hd" id="pkr-hd"><b class="nm" id="pkr-nm">Scanner</b>',
    '<small class="md" id="pkr-md">waiting for wilds</small></div>',
    '<div class="chips" id="pkr-chips"></div>',
    '<div class="bar"><div class="leds"><i class="r"></i><i></i><i class="g"></i></div>',
    '<div class="keys"><button class="key" id="pkr-snd" title="Only shinies">&#9733;</button>',
    '<button class="key" id="pkr-open" title="Open PokeScanner">&#9776;</button>',
    '<button class="key" id="pkr-close" title="Close scanner">&#10005;</button></div></div>',
    '<div class="dial" id="pkr-dial"><div class="grid"></div>',
    '<div class="ring a"><span>66 m</span></div><div class="ring b"><span>40 m</span></div>',
    '<div class="ring c"><span>20 m</span></div><div class="cx"></div><div class="cy"></div>',
    '<div id="pkr-blips"></div>',
    '<svg class="rims" width="168" height="168" viewBox="0 0 168 168"></svg>',
    '<div class="you"></div></div>',
    '<p class="read" id="pkr-read"><b>--</b> &middot; no wilds in range</p>',
    '<div class="news" id="pkr-news"></div>',
    '</div>'
  ].join("");
  document.body.appendChild(pod);

  // Where it was left last time, so it does not jump back on every reload.
  var KEY = "pkr-pos";
  function place(x, y) {
    var maxX = Math.max(0, window.innerWidth - 230);
    var maxY = Math.max(0, window.innerHeight - 440);
    x = Math.min(Math.max(0, x), maxX);
    y = Math.min(Math.max(0, y), maxY);
    pod.style.left = x + "px";
    pod.style.top = y + "px";
  }
  var saved = null;
  try { saved = JSON.parse(localStorage.getItem(KEY) || "null"); } catch (e) {}
  place(saved ? saved.x : window.innerWidth - 250, saved ? saved.y : window.innerHeight - 400);

  // Off until asked for. F10 is the switch, read here in the page rather than as a
  // window accelerator, so it stays quiet while the player is typing in chat.
  var shown = false;
  function setShown(on) {
    shown = !!on;
    pod.style.display = shown ? "block" : "none";
    if (shown) { lastTick = Date.now(); paint(); tellTrack(); askReach(); }
    else {
      setIdle(false);
      if (idleTimer) { clearTimeout(idleTimer); idleTimer = 0; }
      releaseTrack();
      // Put the dial away and the next look rings whatever is waiting, instead of
      // staying quiet because the same one was already there last time.
      inside = {};
      goneAt = {};
    }
  }
  window.__pkrSet = setShown;
  window.__pkrToggle = function () { setShown(!shown); };

  function typing(el) {
    if (!el) return false;
    var tag = el.tagName;
    return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || el.isContentEditable === true;
  }
  // F10 is the dial's own key: it folds the dial away and brings it back. It used to be
  // Shift+], which is a stretch to reach with one hand while playing, then F8 until the
  // game took F8 for its own screenshot. That read has no modifier check, so Shift+F8
  // still shoots: the two keys cannot share one press.
  window.addEventListener("keydown", function (e) {
    if (typing(e.target)) return;
    if (e.code !== "F10" || e.shiftKey || e.ctrlKey || e.altKey || e.metaKey) return;
    e.preventDefault();
    setShown(!shown);
  }, true);

  // Drag by the header, or by the dial once the pod has shrunk to it, so the buttons
  // and the dial's own clicks stay clicks.
  var drag = null;
  function grab(e) {
    drag = { x: e.clientX - pod.offsetLeft, y: e.clientY - pod.offsetTop };
    e.preventDefault();
  }
  pod.querySelector("#pkr-hd").addEventListener("mousedown", grab);
  pod.querySelector("#pkr-dial").addEventListener("mousedown", grab);
  window.addEventListener("mousemove", function (e) {
    if (!drag) return;
    place(e.clientX - drag.x, e.clientY - drag.y);
  });
  window.addEventListener("mouseup", function () {
    if (!drag) return;
    drag = null;
    try { localStorage.setItem(KEY, JSON.stringify({ x: pod.offsetLeft, y: pod.offsetTop })); } catch (e) {}
  });

  pod.querySelector("#pkr-open").addEventListener("click", function () {
    console.log("PO " + JSON.stringify({ cmd: "tracker-open" }));
  });

  pod.querySelector("#pkr-close").addEventListener("click", function () {
    setShown(false);
  });

  // Three switches, all set from the window and kept for the session: the dial narrowed
  // to shinies, the sound, and shrinking to the dial when nothing is about. The star on
  // the pod is the same switch as the window's row, so either will do.
  var onlyShiny = false, soundOn = true, shrinkOn = true;
  var idle = false, idleTimer = 0, dialBusy = false;
  var audio = null;

  // The six slot notes, low to high.
  var NOTES = [440, 523, 587, 659, 784, 880];

  // A page is not allowed to make noise until the person has touched it, so the sound
  // is woken on the first click or key and the note waits for it rather than firing into
  // a clock that is still stopped.
  function wake() {
    try {
      var Ctx = window.AudioContext || window.webkitAudioContext;
      if (!Ctx) return null;
      if (!audio) audio = new Ctx();
      if (audio.state === "suspended") audio.resume();
      return audio;
    } catch (e) {
      return null;
    }
  }
  document.addEventListener("pointerdown", wake, true);
  document.addEventListener("keydown", wake, true);

  function chirp(hz, len, delay, level) {
    if (!soundOn) return;
    var ctx = wake();
    if (!ctx) return;
    var play = function () {
      try {
        var at = ctx.currentTime + (delay || 0);
        var o = ctx.createOscillator(), g = ctx.createGain();
        o.type = "triangle";
        o.frequency.value = hz;
        g.gain.setValueAtTime(0.0001, at);
        g.gain.exponentialRampToValueAtTime(level || 0.3, at + 0.012);
        g.gain.exponentialRampToValueAtTime(0.0001, at + len);
        o.connect(g);
        g.connect(ctx.destination);
        o.start(at);
        o.stop(at + len + 0.03);
      } catch (e) {}
    };
    if (ctx.state === "running") play();
    else if (ctx.resume) ctx.resume().then(play, function () {});
  }

  function setIdle(on) {
    on = !!on && shrinkOn && shown;
    if (on === idle) return;
    idle = on;
    if (pod.classList) pod.classList.toggle("idle", on);
  }

  // Twenty seconds of nothing on the dial and the pod folds down to it. Hovering brings
  // the rest back and starts the wait again.
  function armIdle() {
    if (idleTimer) clearTimeout(idleTimer);
    idleTimer = 0;
    if (!shrinkOn || !shown) return;
    idleTimer = setTimeout(function () {
      idleTimer = 0;
      if (!dialBusy) setIdle(true);
    }, 20000);
  }

  function settle(busy) {
    dialBusy = !!busy;
    if (dialBusy) {
      setIdle(false);
      if (idleTimer) { clearTimeout(idleTimer); idleTimer = 0; }
    } else if (!idleTimer && !idle) armIdle();
  }

  pod.addEventListener("mouseenter", function () {
    setIdle(false);
    if (!dialBusy) armIdle();
  });

  var star = pod.querySelector("#pkr-snd");
  star.addEventListener("click", function () {
    console.log("PO " + JSON.stringify({ cmd: "tracker-shiny", on: !onlyShiny }));
  });

  // A notice tapped is followed or let go: the dial shouts about it and the game's map
  // carries a waypoint on it. Tapping again takes both back.
  pod.addEventListener("click", function (e) {
    var row = e.target && e.target.closest ? e.target.closest("#pkr-news .n") : null;
    if (!row) return;
    follow(row.getAttribute("data-id"));
  });

  window.__pkrOpts = function (shiny, sound, shrink) {
    onlyShiny = !!shiny;
    soundOn = !!sound;
    shrinkOn = !!shrink;
    if (star.classList) star.classList.toggle("on", onlyShiny);
    if (!shrinkOn) setIdle(false);
    queue();
  };

  // Whether this copy may read the ground at all: this account's, or one with the pass.
  // The launcher says so when the page asks what is on, and again the moment it opens.
  // A copy with neither keeps its points to itself and never counts one.
  var eyeOn = false;
  window.__pkrEye = function (on) {
    eyeOn = !!on;
    if (!eyeOn) { spotsSent = 0; spotsLast = ""; }
    queue();
  };

  // The pod is drawn with the switches off after a reload, so it asks the launcher
  // where they were left. The window says the same on its own load.
  console.log("PO " + JSON.stringify({ cmd: "tracker-opts-ask" }));

  // The wilds the channel is already sending, kept by id. Nothing is asked of the
  // server: the page reads the socket the game already has.
  var RING_M = 66;
  // The ground the odds are counted over. A spawn is a small cluster, so a tight circle
  // often holds too few points for a share to mean anything: this starts a little wider
  // than the ring and grows a step at a time until it holds enough, then stops. Each step
  // is a round number of metres, so the reading changes in clear jumps, not by the pixel.
  var AREA_STEPS = [100, 150, 200, 250, 300];
  var AREA_WANT = 20;
  var wilds = {};
  var far = {};
  var you = null;
  // The game's own spawn points, read from the page it already runs. A point is where one
  // species comes back to, so it can be shown before the wild is out. Points are laid once
  // per region, so they are kept until the region changes or a few seconds have passed.
  var spotsFor = { key: "", at: 0, list: [], mine: false };
  // The last thing said to the window about the picks, so it is not told every frame.
  var spotsSent = 0;
  var spotsLast = "";

  // ---- what comes next ------------------------------------------------------------
  // Every wild the channel tells of carries an id of its spawn point and how many times
  // that point has come back: id = gen * 4096 + point (`wildsync.ts` wildId, and the
  // channel's own note on the wire says the same). So the next one at a point is one
  // generation on, and the game's own roll says who that is before it stands there: the
  // same formula the channel runs, asked of the page's own variety. Nothing is asked of
  // the server, and only the region being stood in can answer.
  // What `roll` reads besides the seed, the point and the appearance is the group that is
  // out around it, so this is the game's best word rather than a promise: a point whose
  // neighbours have changed since can bring someone else, and the level can come a little
  // apart. It is said plainly, as a name, and never as a certainty.
  var SLOTS = 4096;
  var VIEW_CLEAR = 66;
  var gensAt = {}, gensKey = "", nextFor = {};

  function worldKey() {
    try {
      var wr = window.__wr;
      return wr && wr.wd && wr.wd.key ? wr.wd.key : "";
    } catch (e) { return ""; }
  }

  // The region being stood in, with its variety and its world: the same one spawnPoints
  // reads, kept here so a prediction does not walk the list again.
  function regionCtx() {
    try {
      var wr = window.__wr, rs = (wr && wr.regions) || [], here = worldKey();
      for (var i = 0; i < rs.length; i++) if (rs[i] && rs[i].wd && rs[i].wd.key === here) return rs[i];
    } catch (e) {}
    return null;
  }

  // A species' name, off the region's own table (the dump's names travel with it). The
  // dial has no other list to ask: the window's wiki names belong to the other page.
  function nameOfNat(n) {
    try {
      var c = regionCtx(), nm = c && c.wd && c.wd.names;
      if (!nm) return "";
      var s = nm[n];
      return typeof s === "string" ? s : "";
    } catch (e) { return ""; }
  }

  // ---- where it lives, and how rare a rare is --------------------------------------
  // Two things the page cannot read off the ground, handed over by the launcher from the
  // wiki's own data file: every region each species spawns in (`g` the region keys, `h`
  // each species' regions as indices into `g`, `l` the name of a region), and `o`, what
  // one tier of rare is worth. Nothing else of the wiki comes here.
  var lands = null;
  window.__pkrLands = function (t) {
    lands = t && t.g && t.h ? t : null;
  };

  function regionName(key) {
    var s = lands && lands.l ? lands.l[key] : "";
    return typeof s === "string" ? s : key;
  }

  // The regions a species lives in, leaving the one being stood in out. A neighbour comes
  // first: it is the only one of them he can simply walk to, and the page says which those
  // are (`__wr.wd.links`, an edge and a region key). `next` marks one.
  function elsewhere(national) {
    var out = [];
    if (!lands || !lands.h) return out;
    var list = lands.h[national];
    if (!list || !list.length) return out;
    var here = worldKey().replace(/^world:/, ""), near = {};
    try {
      var wr = window.__wr, wd = wr && wr.wd, links = (wd && wd.links) || [];
      for (var i = 0; i < links.length; i++) {
        var to = links[i] && links[i].to;
        if (typeof to === "string") near[to.replace(/^world:/, "")] = 1;
      }
    } catch (e) {}
    for (var j = 0; j < list.length; j++) {
      var key = lands.g[list[j]];
      if (typeof key !== "string" || !key || key === here) continue;
      var name = regionName(key);
      if (!name) continue;
      out.push({ name: name, next: !!near[key] });
    }
    // Neighbours first, each side keeping the wiki's own order.
    out.sort(function (a, b) { return (b.next ? 1 : 0) - (a.next ? 1 : 0); });
    return out;
  }

  // A rare's tier as "1 in N": `o` is the chance a rare rides in with a spawn, so tier 1
  // (0.005) is one return in two hundred. 0 means this copy has no table to say.
  function oneIn(tier) {
    if (!lands || !lands.o || !(tier >= 0)) return 0;
    var p = lands.o[tier];
    if (!(p > 0)) return 0;
    return Math.round(1 / p);
  }

  // Who stands on point `k` the next time it comes back, as a national number (0: not
  // known). Only a point whose last appearance was seen can answer: the generation is
  // what the id said, and a point never seen has none to go on.
  function nextAt(k) {
    if (!spotsFor.mine) return 0;
    var c = regionCtx();
    if (!c || !c.variety || !c.world || gensAt[k] === undefined) return 0;
    var w = c.world, v = c.variety, gen = gensAt[k] + 1;
    var hit = nextFor[k];
    if (hit && hit.gen === gen && hit.day === w.day && hit.phase === w.dayPhase) return hit.nx;
    var nx = 0;
    try {
      // The clock the spawn is rolled on (variety.ts roll): the day, the hour's quarter
      // and the year's day, all off the region's own world.
      var r = v.roll(k, gen, { day: w.day, dayPhase: w.dayPhase, yearDay: w.yearDay },
        function (area) { return v.titanFree(w, area); });
      if (r && r.national) nx = r.national;
    } catch (e) { nx = 0; }
    nextFor[k] = { gen: gen, day: w.day, phase: w.dayPhase, nx: nx };
    return nx;
  }

  function keep(w) {
    if (!w || w.id == null || w.national == null) return;
    var key = worldKey();
    if (key !== gensKey) { gensKey = key; gensAt = {}; nextFor = {}; }
    var pt = w.id % SLOTS, gn = (w.id - pt) / SLOTS;
    if (gensAt[pt] === undefined || gensAt[pt] < gn) gensAt[pt] = gn;
    wilds[w.id] = { id: w.id, national: w.national, level: w.level, x: w.x, z: w.z, shiny: w.shiny === true };
  }

  function hear(m) {
    if (!m || !m.t) return;
    if (m.t === "wilds") {
      wilds = {};
      var list = m.list || [];
      for (var i = 0; i < list.length; i++) keep(list[i]);
      // The list of what you track belongs to the channel, not to the socket. A new
      // channel starts with none, and the game only sends its own when you change it,
      // so ours is said again here or nothing is traced until you pick again.
      tellTrack(true);
      queue();
    } else if (m.t === "wd") {
      var add = m.add || [];
      for (var i = 0; i < add.length; i++) keep(add[i]);
      var moved = m.s || [];
      for (var i = 0; i < moved.length; i++) {
        var w = wilds[moved[i][0]];
        if (w) { w.x = moved[i][1]; w.z = moved[i][2]; }
      }
      var gone = m.out || [];
      for (var i = 0; i < gone.length; i++) delete wilds[gone[i]];
      queue();
    } else if (m.t === "wild" && m.op === "trace") {
      // One row per species we track: [national, how many are out, x, z, flags].
      far = {};
      var rows = m.list || [];
      for (var i = 0; i < rows.length; i++) {
        var r = rows[i];
        if (!r || !r[1]) continue;
        far[r[0]] = { n: r[0], count: r[1], x: r[2], z: r[3], asleep: !!(r[4] & 1), herd: !!(r[4] & 2) };
      }
      if (window.__pkrDbg) console.log("PO " + JSON.stringify({ tr: m.list, you: you && [Math.round(you.x), Math.round(you.z)] }));
      queue();
    }
  }

  // ---- the wire -------------------------------------------------------------------
  // The channel stopped speaking JSON: every word, both ways, is packed bytes carrying
  // the same values JSON did (the game's own packages/net/src/wire.ts). A small number
  // is one byte, a key is one byte of the protocol's table, a position a varint of
  // hundredths. A keyed record that follows a whole one is sent as its change from the
  // last under that key, so a reader has to keep what it read, per socket.
  var WIRE_KEYS = ("t id a m outs fl fx b ts mt v mv nb dz k p q o wd y u add s out cry ko sw l r e x z op n at to ok why national uid level name party box money region base progress pc sc item rev items bag text c potion place flags wild moves by from upload points mon look d i fought f exp kind field error stone user species seed absent on hp mons log char caught stored win state shiny team slot price reason side shades how home egg ms length stage nick ends w size finish title max list ledger lead grades act status round diffs tid research names key friendship seen now min train steps ref give gender data format face care tower tier tag quest poly pcBoxes take nature mode factions cup count badges what teams starts pokeBall best stock start stamps rows reward mart legend left fee example delta coins bank role market hello width types slots mine master league g final daycare style spent site rare gone floor done dex rules purse pcItems own note mission lines diff backstory won until unit stop since rest rareCandy ot of move lo label hi gym gear detail crystal card cap blurb ball who wager step statusT snacks shape savedAt quests pokeSnack places off model mettle inherit height h grid granted depth days cost beat world top talk starter rocket rec perks npcs mult lv kit held heights gain facts faction entrants code").split(" ");
  var WIRE_BY_KEY = {};
  (function () {
    for (var i = 0; i < WIRE_KEYS.length; i++) WIRE_BY_KEY[WIRE_KEYS[i]] = i;
  })();
  // The memory rides the socket object, so it dies with the socket and never mixes one
  // channel's records with another's.
  var WIRE_MEM = new WeakMap();
  var WIRE_DEC = null, WIRE_ENC = null;

  function wireMemory(owner) {
    if (!owner) return null;
    var mem = WIRE_MEM.get(owner);
    if (!mem) { mem = {}; WIRE_MEM.set(owner, mem); }
    return mem;
  }

  function wireCopy(v) {
    var out, i, k;
    if (!v || typeof v !== "object") return v;
    if (v instanceof Array) {
      out = [];
      for (i = 0; i < v.length; i++) out.push(wireCopy(v[i]));
      return out;
    }
    out = {};
    for (k in v) if (Object.prototype.hasOwnProperty.call(v, k)) out[k] = wireCopy(v[k]);
    return out;
  }

  function wireRead(data, mem) {
    var b = data instanceof Uint8Array ? data
      : (data instanceof ArrayBuffer ? new Uint8Array(data)
      : (data && data.buffer instanceof ArrayBuffer ? new Uint8Array(data.buffer, data.byteOffset, data.byteLength) : null));
    if (!b) return null;
    var pos = 0, len = b.length, view = null;

    function byte() {
      if (pos >= len) throw new Error("wire: short");
      return b[pos++];
    }
    function varint() {
      var n = 0, mul = 1, i, x;
      for (i = 0; i < 8; i++) { x = byte(); n += (x & 127) * mul; if (x < 128) return n; mul *= 128; }
      throw new Error("wire: varint");
    }
    function zigzag() { var n = varint(); return n % 2 ? -(n + 1) / 2 : n / 2; }
    function room(n) { if (n > len - pos) throw new Error("wire: length"); return n; }
    function text(n) {
      room(n);
      var end = pos + n, ascii = true, s = "", i;
      for (i = pos; i < end; i++) if (b[i] > 127) { ascii = false; break; }
      if (ascii) {
        for (i = pos; i < end; i++) s += String.fromCharCode(b[i]);
      } else {
        if (!WIRE_DEC) WIRE_DEC = new TextDecoder();
        s = WIRE_DEC.decode(b.subarray(pos, end));
      }
      pos = end;
      return s;
    }
    function key() {
      var k = byte();
      if (k !== 255) {
        if (WIRE_KEYS[k] === undefined) throw new Error("wire: key");
        return WIRE_KEYS[k];
      }
      return text(varint());
    }
    function array(n, depth) {
      room(n);
      var a = [], i;
      for (i = 0; i < n; i++) a.push(value(depth + 1));
      return a;
    }
    function object(n, depth) {
      room(n);
      var o = {}, i;
      for (i = 0; i < n; i++) o[key()] = value(depth + 1);
      return o;
    }
    function value(depth) {
      if (depth > 64) throw new Error("wire: deep");
      var t = byte(), n, i, out;
      if (t < 0x80) return t;
      if (t >= 0xf0) return t - 0x100;
      if (t === 0xe6) return keyed(depth);
      if (t < 0xa0) return array(t & 31, depth);
      if (t < 0xc0) return text(t & 31);
      if (t < 0xd0) return object(t & 15, depth);
      if (t === 0xd0) return null;
      if (t === 0xd1) return false;
      if (t === 0xd2) return true;
      if (t === 0xd4) return zigzag();
      if (t === 0xd6) return zigzag() / 100;
      if (t === 0xd7) {
        room(4);
        if (!view) view = new DataView(b.buffer, b.byteOffset, b.byteLength);
        i = view.getFloat32(pos);
        pos += 4;
        return i;
      }
      if (t === 0xd8) {
        room(8);
        if (!view) view = new DataView(b.buffer, b.byteOffset, b.byteLength);
        i = view.getFloat64(pos);
        pos += 8;
        return i;
      }
      if (t === 0xd9) { n = varint(); return array(n, depth); }
      if (t === 0xda) return text(varint());
      if (t === 0xdb) { n = varint(); return object(n, depth); }
      throw new Error("wire: tag");
    }
    function keyed(depth) {
      if (!mem) throw new Error("wire: keyed, no memory");
      var k = varint(), v = diff(mem[k], depth);
      mem[k] = v;
      return wireCopy(v);
    }
    function diff(base, depth) {
      if (depth > 64) throw new Error("wire: deep");
      var t = b[pos], out, n, i, k, mask;
      if (t === undefined || t < 0xe0 || t > 0xe7 || t === 0xe6) return value(depth + 1);
      pos++;
      if (base === undefined) throw new Error("wire: no base");
      if (t === 0xe0) return base;
      if (t === 0xe5) return base + zigzag();
      if (t === 0xe4) return (Math.round(base * 100) + zigzag()) / 100;
      if (t === 0xe2 || t === 0xe7) {
        if (!(base instanceof Array)) throw new Error("wire: base");
        mask = varint();
        out = base.slice();
        for (i = 0; i < out.length && mask > 0; i++, mask = Math.floor(mask / 2)) {
          if (mask % 2 === 0) continue;
          if (typeof out[i] !== "number") throw new Error("wire: base");
          out[i] = t === 0xe7 ? out[i] + zigzag() : (Math.round(out[i] * 100) + zigzag()) / 100;
        }
        return out;
      }
      if (t === 0xe3) {
        if (!(base instanceof Array)) throw new Error("wire: base");
        out = [];
        for (i = 0; i < base.length; i++) out.push(diff(base[i], depth + 1));
        return out;
      }
      if (!base || typeof base !== "object" || base instanceof Array) throw new Error("wire: base");
      out = {};
      for (k in base) if (Object.prototype.hasOwnProperty.call(base, k)) out[k] = base[k];
      n = room(varint());
      for (i = 0; i < n; i++) {
        k = key();
        out[k] = diff(Object.prototype.hasOwnProperty.call(base, k) ? base[k] : undefined, depth + 1);
      }
      n = room(varint());
      for (i = 0; i < n; i++) delete out[key()];
      return out;
    }

    var v = value(0);
    if (pos !== len) throw new Error("wire: left over");
    return v;
  }

  // What we say back on the same socket: whole values only, which is all a list needs.
  function wireWrite(v) {
    var out = [];
    function varint(n) { while (n >= 128) { out.push((n % 128) | 128); n = Math.floor(n / 128); } out.push(n); }
    function zigzag(n) { varint(n < 0 ? -2 * n - 1 : 2 * n); }
    function text(s, fix, long) {
      var i, bytes, n, ascii = true;
      for (i = 0; i < s.length; i++) if (s.charCodeAt(i) > 127) { ascii = false; break; }
      if (ascii) {
        if (s.length <= 31) out.push(fix | s.length);
        else { out.push(long); varint(s.length); }
        for (i = 0; i < s.length; i++) out.push(s.charCodeAt(i));
        return;
      }
      if (!WIRE_ENC) WIRE_ENC = new TextEncoder();
      bytes = WIRE_ENC.encode(s);
      n = bytes.length;
      if (n <= 31) out.push(fix | n);
      else { out.push(long); varint(n); }
      for (i = 0; i < n; i++) out.push(bytes[i]);
    }
    function put(v, depth) {
      if (depth > 64) throw new Error("wire: deep");
      var i, keys = [], at, k;
      if (v === null || v === undefined) { out.push(0xd0); return; }
      if (typeof v === "boolean") { out.push(v ? 0xd2 : 0xd1); return; }
      if (typeof v === "number") {
        if (!isFinite(v)) { out.push(0xd0); return; }
        if (Math.floor(v) === v && Math.abs(v) <= 9007199254740991) {
          if (v >= 0 && v < 128) out.push(v);
          else if (v < 0 && v >= -16) out.push(0x100 + v);
          else { out.push(0xd4); zigzag(v); }
          return;
        }
        var whole = Math.round(v * 100);
        if (Math.abs(whole) <= 9007199254740991 && whole / 100 === v) { out.push(0xd6); zigzag(whole); return; }
        var view = new DataView(new ArrayBuffer(8)), four = Math.fround(v) === v;
        if (four) { view.setFloat32(0, v); out.push(0xd7); }
        else { view.setFloat64(0, v); out.push(0xd8); }
        for (i = 0; i < (four ? 4 : 8); i++) out.push(view.getUint8(i));
        return;
      }
      if (typeof v === "string") { text(v, 0xa0, 0xda); return; }
      if (v instanceof Array) {
        if (v.length <= 31) out.push(0x80 | v.length);
        else { out.push(0xd9); varint(v.length); }
        for (i = 0; i < v.length; i++) put(v[i], depth + 1);
        return;
      }
      for (k in v) if (Object.prototype.hasOwnProperty.call(v, k) && v[k] !== undefined && typeof v[k] !== "function") keys.push(k);
      if (keys.length <= 15) out.push(0xc0 | keys.length);
      else { out.push(0xdb); varint(keys.length); }
      for (i = 0; i < keys.length; i++) {
        at = WIRE_BY_KEY[keys[i]];
        if (at !== undefined) out.push(at);
        else { out.push(255); varint(keys[i].length); for (var j = 0; j < keys[i].length; j++) out.push(keys[i].charCodeAt(j)); }
        put(v[keys[i]], depth + 1);
      }
    }
    put(v, 0);
    return new Uint8Array(out);
  }

  var readBad = false;
  function read(data, owner) {
    var m = null;
    if (typeof data === "string") {
      if (data.charCodeAt(0) !== 123) return;
      try { m = JSON.parse(data); } catch (e) { return; }
    } else {
      try { m = wireRead(data, wireMemory(owner)); } catch (e) {
        // Said once per page, so a format gone by does not flood the log.
        if (!readBad) { readBad = true; if (window.__pkrDbg) console.log("PO " + JSON.stringify({ wireBad: String(e && e.message) })); }
        return;
      }
    }
    if (!m || typeof m !== "object") return;
    hear(m);
    if (m.t === "f" && m.wd) hear(m.wd);
  }

  // ---- spawn points -------------------------------------------------------------
  // What the game knows before a wild is out: every point a wild comes back to, and which
  // species that point lays. Nothing is copied out of the game's files: the page holds its
  // own laid points while it runs, and the dial reads the ones for the region being stood
  // in. A point is skipped when it belongs to someone (a ranch) or walks (a herd).
  function spawnPoints() {
    var now = Date.now();
    if (spotsFor.list.length && now - spotsFor.at < 4000) return spotsFor.list;
    spotsFor.at = now;
    var list = [], first = [], here = "";
    try {
      var wr = window.__wr;
      var rs = (wr && wr.regions) || [];
      here = wr && wr.wd && wr.wd.key ? wr.wd.key : "";
      for (var i = 0; i < rs.length; i++) {
        var r = rs[i], pts = r && r.variety && r.variety.points;
        if (!pts || !pts.length) continue;
        if (!first.length) first = pts;
        if (here && r.wd && r.wd.key === here) { list = pts; break; }
      }
    } catch (e) { list = []; }
    spotsFor.list = list.length ? list : first;
    // Whether that list is the region being stood in: a prediction is only ever about a
    // point of this region's own variety, so the other's list answers no question.
    spotsFor.mine = !!list.length;
    return spotsFor.list;
  }

  // The nearest point a species comes back to past `beyond`. The channel only names the
  // nearest free one, so when more are out than stand on the dial, a point is the only
  // bearing there is for the rest.
  function nearestSpot(national, beyond) {
    var pts = spawnPoints(), best = null;
    for (var i = 0; i < pts.length; i++) {
      var p = pts[i];
      if (!p || p.national !== national || p.tame || p.herd !== undefined) continue;
      var px = p.x - you.x, pz = p.z - you.z;
      var pd = Math.sqrt(px * px + pz * pz);
      if (pd <= beyond || (best && pd >= best.d)) continue;
      best = { x: p.x, z: p.z, d: pd };
    }
    return best;
  }

  // The name of the place a spot stands in, out of the game's own story table. Empty when
  // the page has no such table yet, so every caller has to cope with a blank.
  function placeName(x, z) {
    try {
      var wr = window.__wr;
      if (wr && wr.story && typeof wr.story.placeAt === "function") {
        var said = wr.story.placeAt(x, z);
        if (typeof said === "string") return said;
      }
    } catch (e) {}
    return "";
  }

  // Whether a point can lay a species: its own, or one of the rares it carries. A rare is
  // not laid as a group of its own; it rides another species' cell and turns up there now
  // and then (`rares`, one entry per rare with its tier, out of the game's niche tables).
  // Ditto is the case he hit: two caught, not one cell of its own in the region.
  function lays(p, national) {
    if (p.national === national) return true;
    var rs = p.rares;
    if (!rs || !rs.length) return false;
    for (var i = 0; i < rs.length; i++) if (rs[i] && rs[i].national === national) return true;
    return false;
  }

  // Where a species lives, far or near, whether or not any of it is out. The game's own
  // dial falls back to this instead of going blank when nothing is about, so ours does
  // too: a point is ground, not a wild, and it is the only honest thing to point at when
  // every one of them is asleep. The `hab` word comes off the point itself, except on a
  // cell that only carries it as a rare: that word belongs to the host, so the mark says
  // `rare` instead of naming a habitat the species does not live in.
  function habitatOf(national) {
    var pts = spawnPoints(), best = null;
    for (var i = 0; i < pts.length; i++) {
      var p = pts[i];
      if (!p || p.tame || p.herd !== undefined) continue;
      if (p.x === undefined || p.z === undefined) continue;
      var own = p.national === national;
      if (!own && !lays(p, national)) continue;
      var dx = p.x - you.x, dz = p.z - you.z;
      var d = Math.sqrt(dx * dx + dz * dz);
      // Nearest wins; at the same distance a cell it lives in beats one that only carries
      // it as a rare.
      if (best && (d > best.d || (d === best.d && best.rare === false))) continue;
      // Which tier of rare it is on a cell that only carries it: the line reads that off
      // the wiki's odds, because a rare cell nearly always brings its host back instead.
      var tier = -1;
      if (!own && p.rares) {
        for (var ri = 0; ri < p.rares.length; ri++) {
          if (p.rares[ri] && p.rares[ri].national === national) { tier = p.rares[ri].tier; break; }
        }
      }
      best = {
        k: i, x: p.x, z: p.z, d: d, tier: tier,
        hab: own ? (typeof p.hab === "string" ? p.hab : "") : "rare", rare: !own
      };
    }
    // A region with cells but none of them this species' is a different thing from a region
    // the page has not laid yet, and the line says so: `none` is "not in this region", the
    // way the game's own dex puts it, and null stays quiet. The wiki then names the ones it
    // does live in, a neighbour first, since that is the one he can walk to.
    if (!best) {
      if (!pts.length) return null;
      var other = elsewhere(national), first = other[0] || null;
      return {
        none: true,
        at: first ? first.name : "",
        near: first ? first.next : false,
        more: first ? other.length - 1 : 0
      };
    }
    best.place = placeName(best.x, best.z);
    // A rare cell is not the species' ground: the next thing there is nearly always the
    // host, so the odds it turns up are the honest thing to say instead of its name.
    best.one = best.rare ? oneIn(best.tier) : 0;
    // Who comes to that cell next, when the cell's last appearance was seen: the name the
    // game itself would give, read off its own roll. `nx` is that species, and `nm` its
    // name (empty when the region has no table for it).
    best.nx = best.rare ? 0 : nextAt(best.k);
    best.nm = best.nx ? nameOfNat(best.nx) : "";
    return best;
  }

  // The nearest points of one species, for drawing where it comes back to. The whole of
  // its own spawn ground is the honest answer to "the swarm is that way but not here".
  function speciesSpots(national, want) {
    var pts = spawnPoints(), out = [];
    for (var i = 0; i < pts.length; i++) {
      var p = pts[i];
      if (!p || p.national !== national || p.x === undefined) continue;
      var dx = p.x - you.x, dz = p.z - you.z;
      out.push({ x: p.x, z: p.z, d: Math.sqrt(dx * dx + dz * dz) });
    }
    out.sort(function (a, b) { return a.d - b.d; });
    return out.slice(0, want);
  }

  // How wide the game lays a spawn cell here. A swarm's pin is the middle of one, so the
  // board a swarm is really on is this square, not the point the phone names.
  function spawnSide() {
    try {
      var wr = window.__wr, rs = (wr && wr.regions) || [];
      var here = wr && wr.wd && wr.wd.key ? wr.wd.key : "";
      for (var i = 0; i < rs.length; i++) {
        var r = rs[i];
        if (r && r.variety && r.variety.side && r.wd && r.wd.key === here) return r.variety.side;
      }
    } catch (e) {}
    return 128;
  }

  // ---- far tracking --------------------------------------------------------------
  // The channel will tell us where a species is out anywhere in the region, not just
  // in view, but only for what the Pokédex asks it to track. That list is one per
  // player, so ours has to be merged with the game's own or the in game radar loses
  // its traces. The game's list is remembered from its own send and put back when the
  // scanner goes off.
  var sock = null;
  var gameTrack = [];
  var mine = [];
  // Whether the launcher has answered about `mine` since the list was last sent. Until it
  // does, an empty `mine` means "not told yet", not "nothing may reach": reading it as the
  // second deleted every held far bearing on the first frame, so a reload while standing
  // beside a herd lost its arc for good.
  var reachKnown = false;
  var sentTrack = "";
  // The socket `sentTrack` went out on. A channel keeps its own list, so the same
  // species said on a new socket is a new send, not a repeat.
  var sentOn = null;
  var ours = false;
  // A list asked for before the game's socket exists, to go out on its first message.
  var pending = false;

  function tellTrack(force) {
    // No socket yet: the list is kept and goes out on the first message the game sends,
    // so tracking starts when the world does instead of waiting for the window.
    if (!sock) { pending = true; return; }
    pending = false;
    var list = [], i;
    for (i = 0; i < mine.length && list.length < 8; i++) if (list.indexOf(mine[i]) < 0) list.push(mine[i]);
    for (i = 0; i < gameTrack.length && list.length < 8; i++) if (list.indexOf(gameTrack[i]) < 0) list.push(gameTrack[i]);
    var said = list.join(",");
    if (!force && said === sentTrack && sock === sentOn) return;
    sentTrack = said;
    sentOn = sock;
    ours = true;
    try {
      sock.send(wireWrite({ t: "wild", op: "track", species: list }));
      if (window.__pkrDbg) console.log("PO " + JSON.stringify({ trk: list }));
    } catch (e) {} finally { ours = false; }
  }

  function releaseTrack() {
    // Put away before there is a socket: the held list must not go out afterwards.
    if (!sock) { pending = false; return; }
    var said = gameTrack.slice(0, 8).join(",");
    if (said === sentTrack && sock === sentOn) return;
    sentTrack = said;
    sentOn = sock;
    ours = true;
    try { sock.send(wireWrite({ t: "wild", op: "track", species: gameTrack.slice(0, 8) })); } catch (e) {} finally { ours = false; }
  }

  // The six the launcher allows to reach out, which is all of them for the account that
  // skips the research wait. Until it answers, nothing reaches.
  window.__pkrReach = function (list) {
    mine = (list || []).slice(0, 6);
    reachKnown = true;
    pending = true;
    tellTrack();
  };

  // What the save says about the six picked, so the launcher can weigh them. Only the
  // picked ones travel, never the whole research map.
  function askReach() {
    var recs = {}, i, n;
    for (i = 0; i < watched.length; i++) {
      n = watched[i];
      recs[n] = research[n] || null;
    }
    console.log("PO " + JSON.stringify({ cmd: "tracker-reach", picks: watched, recs: recs }));
  }
  window.__pkrAsk = askReach;

  // The game swaps its own handler on every reconnect, so the setter is the hook that
  // survives that, and addEventListener covers anything that listens beside it.
  var slot = Object.getOwnPropertyDescriptor(WebSocket.prototype, "onmessage");
  Object.defineProperty(WebSocket.prototype, "onmessage", {
    configurable: true,
    get: function () {
      var fn = slot.get.call(this);
      return (fn && fn.__pkr) || fn;
    },
    set: function (fn) {
      sock = this;
      var wrapped = fn;
      if (typeof fn === "function") {
        wrapped = function (ev) {
          // The socket this word came from is the channel we are on, whatever spoke last.
          sock = this;
          try { read(ev.data, this); } catch (e) {}
          var out = fn.call(this, ev);
          // The first word back from the server means the game is on and known, so a
          // list held since before the socket is safe to send now.
          if (pending) tellTrack();
          return out;
        };
        wrapped.__pkr = fn;
      }
      slot.set.call(this, wrapped);
    }
  });
  var listen = WebSocket.prototype.addEventListener;
  WebSocket.prototype.addEventListener = function (type, fn, opts) {
    sock = this;
    if (type !== "message" || typeof fn !== "function" || fn.__pkr) return listen.call(this, type, fn, opts);
    var wrapped = function (ev) {
      sock = this;
      try { read(ev.data, this); } catch (e) {}
      var out = fn.call(this, ev);
      if (pending) tellTrack();
      return out;
    };
    wrapped.__pkr = fn;
    return listen.call(this, type, wrapped, opts);
  };

  // The state we send twenty times a second carries our own body, so the dial follows
  // us without waiting for the channel's keyframes.
  var nativeSend = WebSocket.prototype.send;
  WebSocket.prototype.send = function (data) {
    sock = this;
    // What the game is telling the channel is packed now, so it is read back the same
    // way it was written; our own words go out packed too (wireWrite).
    var m = null;
    if (typeof data === "string") {
      if (data.charCodeAt(0) === 123) { try { m = JSON.parse(data); } catch (e) { m = null; } }
    } else {
      try { m = wireRead(data, null); } catch (e) { m = null; }
    }
    if (m && typeof m === "object") {
      if (m.t === "s" && m.a instanceof Array) {
        // [x, z, height, facing in radians, anim]: the body the channel is told about.
        you = { x: m.a[0], z: m.a[1], f: typeof m.a[3] === "number" ? m.a[3] : you && you.f };
        queue();
      }
      if (m.t === "wild" && m.op === "track" && m.species instanceof Array) {
        // Ours is already merged; the game's own replaces what it had, and is merged
        // back in straight away. "Straight away" means one tick, not here: the channel
        // keeps the last list it hears, and a send from inside this hook goes out
        // before the game's own message does, so the game's list would land last and
        // wipe ours. Answering on the next tick puts ours after theirs.
        if (!ours) {
          gameTrack = m.species.slice(0, 8);
          sentTrack = gameTrack.join(",");
          sentOn = this;
          setTimeout(function () { tellTrack(); }, 0);
        }
      }
    }
    // A list held before the socket existed goes out on the first word back from the
    // server, not here: sending it ahead of the game's hello is what the channel drops.
    return nativeSend.call(this, data);
  };

  // The Pokédex the save already carries: `seen` is national number to the places it
  // was seen in, `caught` the numbers taken. Nothing extra is asked of the server, the
  // game loads and writes that save anyway.
  var dexKey = "";
  var research = {};
  function dexFrom(raw) {
    var body;
    try { body = typeof raw === "string" ? JSON.parse(raw) : raw; } catch (e) { return; }
    var progress = body && body.data && body.data.progress;
    if (!progress) return;
    var seen = [], caught = [], key, n;
    for (key in progress.seen || {}) {
      n = Number(key);
      if (n > 0) seen.push(n);
    }
    seen.sort(function (a, b) { return a - b; });
    caught = (progress.caught || []).slice().sort(function (a, b) { return a - b; });
    var stamp = seen.length + ":" + caught.length + ":" + (seen[seen.length - 1] || 0);
    if (stamp === dexKey) return;
    dexKey = stamp;
    research = (progress.research && progress.research.s) || {};
    console.log("PO " + JSON.stringify({ dex: { seen: seen, caught: caught } }));
    // The card prices what the player owns: hand it the party and the box on the way past.
    var own = body.data;
    if ((own.party || own.box) && window.__pczSave) window.__pczSave(own.party, own.box);
    askReach();
  }
  var nativeFetch = window.fetch;
  window.fetch = function (input, init) {
    var url = typeof input === "string" ? input : (input && input.url) || "";
    var save = url.indexOf("/api/save") >= 0;
    if (save) {
      try { if (init && typeof init.body === "string") dexFrom(init.body); } catch (e) {}
    }
    var answer = nativeFetch.apply(this, arguments);
    if (!save) return answer;
    return answer.then(function (res) {
      try { res.clone().json().then(dexFrom, function () {}); } catch (e) {}
      return res;
    });
  };

  var queued = false;
  function queue() {
    if (queued) return;
    queued = true;
    requestAnimationFrame(function () { queued = false; paint(); });
  }

  // The dial is 168 px across, and the outer ring is 66 m at 72 px from the centre.
  var MID = 84;
  var SPAN = 72;

  // The six slot colours, in the same order the window numbers them. The window sends
  // its own six with the picks, so these are only what a slot wears until it does.
  var PINS = ["#facc15", "#22c55e", "#06b6d4", "#3b82f6", "#a855f7", "#f43f5e"];
  var PINS_DEFAULT = PINS.slice();
  var MARKS = ["\u25CF", "\u25B2", "\u25C6"];
  var watched = [];
  // Where each species was last seen far off. The channel's nearest hops about, so the
  // arrow is held at the last far sighting instead of chasing it.
  var hold = {};
  var lastMark = "";
  // Which watched species the dial shows, and when each one left it. A wild that walks
  // the ring's edge crosses in and out every few frames, so a species has to be off the
  // dial for a while before it counts as arriving again; otherwise the edge alone boops.
  var inside = {};
  var goneAt = {};
  var GONE_MS = 6000;
  var lastChirp = 0;
  // When the nearness tick last sounded, and how close the nearest tracked one was.
  var lastTick = 0;
  // Which coin on the dial is the one heard. -1 is none: the dial stays quiet and only
  // an arrival rings. The species number is what is remembered, not the slot, so a pick
  // moved to another slot keeps the ear on it.
  var listen = -1;
  var listenFor = 0;
  try { listenFor = Number(localStorage.getItem("pkr-listen") || 0) || 0; } catch (e) {}

  function drawChips() {
    var chips = document.getElementById("pkr-chips");
    var coins = "";
    for (var i = 0; i < watched.length; i++) {
      coins += '<i class="coin' + (i === listen ? " on" : "") + '" data-slot="' + i +
        '" style="--pin:' + PINS[i] + '" title="Listen for this one">' + MARKS[i % 3] + "</i>";
    }
    chips.innerHTML = coins;
  }

  // A tap on a coin is the listen switch: that slot's note is the only one that ticks,
  // and a second tap on the same coin closes the ear again.
  document.getElementById("pkr-chips").addEventListener("click", function (ev) {
    var el = ev.target && ev.target.closest ? ev.target.closest(".coin") : null;
    if (!el) return;
    var pick = Number(el.getAttribute("data-slot"));
    if (!(pick >= 0)) return;
    listen = listen === pick ? -1 : pick;
    listenFor = listen >= 0 ? watched[listen] : 0;
    try { localStorage.setItem("pkr-listen", String(listenFor)); } catch (e) {}
    lastTick = Date.now();
    drawChips();
  });

  window.__pkrWatch = function (list, colors) {
    watched = (list || []).slice(0, 6);
    // The remembered ear follows the species into whatever slot it now sits in, and
    // stays off when that species is not being watched.
    listen = listenFor ? watched.indexOf(listenFor) : -1;
    // One colour per slot, chosen in the window. Anything that is not a plain hex falls
    // back to that slot's own colour.
    for (var ci = 0; ci < 6; ci++) {
      var raw = colors && colors[ci];
      PINS[ci] = typeof raw === "string" && /^#[0-9a-fA-F]{6}$/.test(raw) ? raw : PINS_DEFAULT[ci];
    }
    // The far bearings are kept across a list that is sent again. Clearing them here is
    // what lost the arc: a species whose nearest one is already in view has nothing to
    // guess from unless it has a spawn point, and a herd like Flaaffy has none at all, so
    // a reload while standing beside one made its arc go quiet until it walked far away.
    var keptHold = {};
    for (var hk in hold) if (watched.indexOf(Number(hk)) >= 0) keptHold[hk] = hold[hk];
    hold = keptHold;
    drawChips();
    mine = [];
    reachKnown = false;
    tellTrack();
    askReach();
    queue();
  };

  // ---- special spawns ---------------------------------------------------------
  // The game's phone tells of the special ones: a swarm, a roaming rare, a titan. Each
  // notice keeps the species, the place and the exact spot, in the phone's own log while
  // it lasts. Reading that log turns a sentence in the messages app into a real target:
  // a bearing, metres and the time it has left. Nothing is guessed here; it is the game's
  // own word, put where the player is already looking.
  // Red for a titan: a strong one you go to with a team. Green a swarm, cyan a roamer.
  var NEWS_KIND = { ob: "#34d399", ro: "#22d3ee", ti: "#ef4444" };
  // The game's own words for "somewhere I cannot name", so the dial does not offer to
  // search the map for them.
  var NEWS_VAGUE = { "not far from here": 1, "out in the wilds": 1, "the wilds": 1 };
  var newsList = [], newsAt = 0, newsKnown = null, lastNewsHtml = "";
  var newsSent = "", newsSentAt = 0;
  // The ones he chose to follow. Followed means two things at once: the dial shouts about
  // it, and the game's own map carries a waypoint on its spot. The game has one waypoint,
  // so the last one followed is the one it points at.
  var TRACK_KEY = "pkr-news-tracked", tracked = {};
  try {
    tracked = JSON.parse(localStorage.getItem(TRACK_KEY) || "{}") || {};
  } catch (e) {
    tracked = {};
  }
  if (!tracked || typeof tracked !== "object") tracked = {};
  // The waypoint we put down, so letting go takes back only ours and never his own.
  var wpMine = null, wpNotice = "", wpAt = 0;

  function saveTracked() {
    try { localStorage.setItem(TRACK_KEY, JSON.stringify(tracked)); } catch (e) {}
  }

  function gameNow() {
    // The shared clock (clock.ts): 48 game seconds a real second, from the epoch's
    // midnight, so the hour is the same on every screen.
    return ((Date.now() - Date.UTC(2026, 0, 1)) * 48) / 60000;
  }

  function dir8(dx, dz) {
    var a = Math.atan2(dx, -dz);
    if (a < 0) a += Math.PI * 2;
    return ["N", "NE", "E", "SE", "S", "SW", "W", "NW"][Math.round(a / (Math.PI / 4)) % 8];
  }

  function esc(s) {
    return String(s).replace(/[&<>"]/g, function (c) {
      return { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c];
    });
  }

  function specials() {
    var stamp = Date.now();
    if (newsAt && stamp - newsAt < 700) return newsList;
    newsAt = stamp;
    var wr = window.__wr, seen = {}, out = [];
    var here = wr && wr.wd && wr.wd.key ? wr.wd.key : "";
    var log = (wr && wr.phone && wr.phone.log) || [];
    var now = gameNow();
    for (var i = 0; i < log.length; i++) {
      var m = log[i], pin = m && m.pin, key = pin && pin.spawn;
      if (!key) continue;
      var bits = String(key).split("|");
      if (bits.length < 3 || !NEWS_KIND[bits[0]]) continue;
      // One region's news only: a notice from the land next door is word of somewhere
      // you cannot see, and the dial would draw it as a nearby blip.
      if (here && bits[1] !== here) continue;
      if (m.until && now > m.until) continue;
      if (seen[key] && seen[key].until >= (m.until || 0)) continue;
      var sub = m.card && m.card.sub ? String(m.card.sub) : "";
      var title = (m.card && m.card.title) || "Special spawn";
      // A titan's card leads with the level and puts the place after it ("Lv 52 · Route 1");
      // a swarm or a roamer leads with the place. Either way what is left is the name the
      // game's map knows, which is what a waypoint and the wiki both need.
      var lv = /^Lv\s*(\d+)\s*(?:\u00b7\s*)?/.exec(sub);
      if (lv) title += " \u00b7 Lv " + lv[1];
      var where = (lv ? sub.slice(lv[0].length) : sub.split(" \u00b7 ")[0]).trim();
      if (NEWS_VAGUE[where.toLowerCase()]) where = "";
      seen[key] = {
        id: key,
        kind: bits[0],
        national: Number(bits[2]) || 0,
        title: title,
        where: where,
        region: pin && pin.region ? String(pin.region) : "",
        x: Number(pin.x) || 0,
        z: Number(pin.z) || 0,
        until: m.until || 0,
        left: m.until ? Math.max(0, Math.ceil((m.until - now) / 60)) : 0,
        tracked: !!tracked[key]
      };
    }
    for (var k in seen) out.push(seen[k]);
    // A notice that is over takes its follow with it, so the next one can be followed
    // without the dial remembering a thing that is no longer out there.
    var forgot = false;
    for (var tk in tracked) {
      if (!seen[tk]) {
        delete tracked[tk];
        // Its waypoint goes with it: a marker on a spot where nothing is any more is a
        // worse thing to leave than no marker at all.
        if (wpNotice === tk) dropWaypoint();
        forgot = true;
      }
    }
    if (forgot) saveTracked();
    if (you) {
      for (var oi = 0; oi < out.length; oi++) {
        var sp = out[oi];
        // A titan walks: while it stands in view, the wild's own spot is the true one.
        if (sp.kind === "ti") {
          var live = wilds[sp.id.split("|")[2]];
          if (live && live.x !== undefined) { sp.x = live.x; sp.z = live.z; }
        }
        // A swarm's pin is the middle of a cell of ground, about 128 m across, and the
        // Pokemon walk anywhere on it. So the pin is the ground to search, never a place
        // to stand: the square is drawn, and once one of that species is really in view
        // the diamond leaves the middle and sits on it.
        if (sp.kind === "ob") {
          sp.area = spawnSide();
          // Only once you are standing on that ground does the diamond leave the middle.
          // Walking up to the edge there is nothing of the species in view, so following
          // one made the diamond fall back to the middle and then jump out again, which
          // read as the marker fidgeting. Outside the square the middle is the truth.
          var inside = Math.abs(you.x - sp.x) <= sp.area / 2 && Math.abs(you.z - sp.z) <= sp.area / 2;
          if (inside) {
            var bestWild = null, bestD = 1e9;
            for (var wid in wilds) {
              var wv = wilds[wid];
              if (!wv || wv.national !== sp.national || wv.x === undefined) continue;
              var wdx = wv.x - you.x, wdz = wv.z - you.z;
              var wd = Math.sqrt(wdx * wdx + wdz * wdz);
              if (wd < bestD) { bestD = wd; bestWild = wv; }
            }
            if (bestWild && bestD <= RING_M) { sp.mx = bestWild.x; sp.mz = bestWild.z; }
          }
          // Where the species itself comes back to, nearest first: the three Exeggcute
          // points were 350 m off while the phone's middle held none of them at all.
          sp.spots = sp.national ? speciesSpots(sp.national, 4) : [];
        }
        var ax = sp.mx === undefined ? sp.x : sp.mx;
        var az = sp.mz === undefined ? sp.z : sp.mz;
        var dx = ax - you.x, dz = az - you.z;
        sp.d = Math.sqrt(dx * dx + dz * dz);
        sp.dir = dir8(dx, dz);
      }
      out.sort(function (a, b) {
        return (a.d === undefined ? 1e9 : a.d) - (b.d === undefined ? 1e9 : b.d);
      });
    }
    newsList = out;
    // One note for a notice that is new since the last look, never for the ones already
    // waiting when the dial comes up. A titan's is lower and heavier than a swarm's.
    var fresh = {}, any = null;
    for (var ni = 0; ni < out.length; ni++) {
      fresh[out[ni].id] = 1;
      if (!any && newsKnown && !newsKnown[out[ni].id]) any = out[ni];
    }
    if (any && shown) {
      var heavy = any.kind === "ti";
      chirp(heavy ? 392 : 660, heavy ? 0.18 : 0.12, 0, 0.28);
      chirp(heavy ? 294 : 880, heavy ? 0.24 : 0.14, heavy ? 0.16 : 0.1, 0.24);
    }
    newsKnown = fresh;
    return out;
  }

  // The band under the reading line: the three nearest, rebuilt only when what it says
  // changes, so a row cannot strobe while the wilds tick. A followed one is lit; the rest
  // are still there, because a notice he has not picked is still a thing that is out there.
  function newsBand(list) {
    var el = document.getElementById("pkr-news");
    if (!el) return;
    var sig = "";
    for (var i = 0; i < list.length && i < 3; i++) {
      sig += "|" + list[i].id + "," + Math.round(list[i].d || 0) + "," + list[i].left +
        "," + (list[i].tracked ? 1 : 0);
    }
    if (sig === lastNewsHtml) return;
    lastNewsHtml = sig;
    var html = "";
    for (var j = 0; j < list.length && j < 3; j++) {
      var n = list[j];
      var line = (n.where ? n.where + " \u00b7 " : "") + Math.round(n.d || 0) + " m " + n.dir;
      html += '<button class="n' + (n.tracked ? " on" : "") + '" data-id="' + esc(n.id) + '"' +
        ' style="--nk:' + NEWS_KIND[n.kind] + '"><i></i><span><b>' + esc(n.title) +
        "</b><small>" + esc(line) + "</small></span><em>" + (n.left ? n.left + "h" : "") +
        "</em></button>";
    }
    el.innerHTML = html;
  }

  // What the window hears: the list, when it changes, and every few seconds anyway,
  // because metres and the game clock move without the list doing so.
  function newsTell(news) {
    var saidNews = "";
    for (var xi = 0; xi < news.length; xi++) {
      saidNews += news[xi].id + "," + Math.round(news[xi].d || 0) + "," + news[xi].left +
        "," + (news[xi].tracked ? 1 : 0) + ";";
    }
    if (saidNews === newsSent && Date.now() - newsSentAt <= 6000) return;
    newsSent = saidNews;
    newsSentAt = Date.now();
    console.log("PO " + JSON.stringify({
      cmd: "tracker-news",
      list: news.map(function (n) {
        return {
          id: n.id,
          kind: n.kind,
          title: n.title,
          where: n.where,
          d: Math.round(n.d || 0),
          dir: n.dir,
          left: n.left,
          tracked: !!n.tracked
        };
      })
    }));
  }

  // The notices, said to the pod and to the window. This runs whether or not a species is
  // picked: a titan is out there whatever the dial happens to be watching, and the window
  // has its own band for exactly that. Gated like everything else: this account's, or a
  // pass's. A copy with neither hears nothing, not even the band.
  function newsOn() {
    if (!eyeOn) return [];
    var news = specials();
    newsBand(news);
    newsTell(news);
    return news;
  }

  // ---- following one ----------------------------------------------------------
  // The game keeps one waypoint, and its own map draws the line to it. Following a notice
  // puts that waypoint on the spot the notice names, so the dial and the minimap agree.
  function gameMap() {
    var wr = window.__wr;
    return wr && wr.worldMap && typeof wr.worldMap.setWaypoint === "function" ? wr.worldMap : null;
  }

  function setWaypointTo(n) {
    var wm = gameMap();
    if (!wm || !n || !n.region) return;
    try {
      wm.setWaypoint(n.region, n.x, n.z);
      wpMine = { region: n.region, x: n.x, z: n.z };
      wpNotice = n.id;
      wpAt = Date.now();
    } catch (e) {}
  }

  function dropWaypoint() {
    var wm = gameMap(), mine = wpMine;
    wpMine = null;
    wpNotice = "";
    if (!wm || !mine) return;
    try {
      // Only if it is still ours. His own waypoint is his, and taking it away would be a
      // worse surprise than leaving a marker he set himself.
      var have = wm.waypoint;
      if (!have || have.region !== mine.region) return;
      if (Math.abs(have.x - mine.x) > 2 || Math.abs(have.z - mine.z) > 2) return;
      wm.waypoint = null;
      if (typeof wm.paintInfo === "function") wm.paintInfo();
      if (typeof wm.redraw === "function") wm.redraw();
    } catch (e) {}
  }

  // Follow it, or let it go. Called by a row here and by a slot in the window, so the two
  // can never disagree about what is being followed.
  function follow(id, on) {
    var n = null;
    for (var i = 0; i < newsList.length; i++) {
      if (newsList[i].id === id) n = newsList[i];
    }
    if (!n) return;
    if (on === undefined || on === null) on = !tracked[id];
    if (on) {
      // Three at a time, the three the window has slots for. A fourth takes the place of
      // the furthest of them, because that is the one he would walk to last, and refusing
      // the click would just look broken.
      if (!tracked[id]) {
        var held = [], tk;
        for (tk in tracked) held.push(tk);
        if (held.length >= 3) {
          var far = null;
          for (var hi = 0; hi < held.length; hi++) {
            var cand = null;
            for (var hj = 0; hj < newsList.length; hj++) if (newsList[hj].id === held[hi]) cand = newsList[hj];
            if (!cand || cand.d === undefined) continue;
            if (!far || far.d === undefined || cand.d >= far.d) far = cand;
          }
          if (far) {
            delete tracked[far.id];
            far.tracked = false;
            if (wpNotice === far.id) dropWaypoint();
          }
        }
      }
      tracked[id] = 1;
      n.tracked = true;
      setWaypointTo(n);
    } else {
      delete tracked[id];
      n.tracked = false;
      if (wpNotice === id) dropWaypoint();
    }
    saveTracked();
    // Say it again this instant, so the window's slots turn with the dial.
    lastNewsHtml = "";
    newsSent = "";
    queue();
  }

  window.__pkrNewsTrack = follow;

  // The window's arrow: put the waypoint down and open the game's map on it, the way the
  // quest log's "Show on map" does.
  window.__pkrNewsGo = function (id) {
    var n = null;
    for (var i = 0; i < newsList.length; i++) {
      if (newsList[i].id === id) n = newsList[i];
    }
    if (!n) return;
    var wm = gameMap();
    if (!wm) return;
    try {
      if (typeof wm.pointAt === "function") wm.pointAt(n.region, n.x, n.z);
      else wm.setWaypoint(n.region, n.x, n.z);
      wpMine = { region: n.region, x: n.x, z: n.z };
      wpNotice = n.id;
      wpAt = Date.now();
      if (window.__wr && typeof window.__wr.show === "function") window.__wr.show("map");
    } catch (e) {}
  };

  // The specials half of the dial: titans, swarms and roamers, drawn whether or not a
  // species is picked. Runs every frame there is a player to measure from.
  function paintSpecials(blips) {
    // The game's own notices, on the dial. In view a notice is a diamond in its kind's
    // colour; past the ring a thin arc at its exact bearing, because the notice carries
    // the real spot and blurring it here would be theatre. Unlike a pick's far arc this
    // is not the launcher's reach: the game tells every player of these already.
    var news = newsOn();
    for (var ni = 0; ni < news.length; ni++) {
      var nw = news[ni];
      if (nw.d === undefined) continue;
      // A titan walks, so the waypoint on it walks too, or it would point at where the
      // titan was when he followed it.
      if (nw.tracked && nw.id === wpNotice && Date.now() - wpAt > 2000 &&
          (!wpMine || Math.abs(wpMine.x - nw.x) > 2 || Math.abs(wpMine.z - nw.z) > 2)) {
        setWaypointTo(nw);
      }
      var ncol = NEWS_KIND[nw.kind];
      // A swarm's ground first, under everything: the square the phone's middle belongs
      // to. The waypoint stays on that middle, which is the game's own pin, so the map
      // and the dial agree about where the swarm is said to be.
      if (nw.kind === "ob" && nw.area) {
        var half = (nw.area / 2 / RING_M) * SPAN;
        blips.push({
          id: "news-area-" + nw.id,
          area: true,
          pin: ncol,
          r: half,
          x: MID + ((nw.x - you.x) / RING_M) * SPAN,
          y: MID + ((nw.z - you.z) / RING_M) * SPAN,
          tracked: !!nw.tracked
        });
      }
      // Then the spots the species itself comes back to, hollow, so they read as ground
      // rather than as something standing there. Past the ring they go to the rim at
      // their bearing, the same rule as the notice itself.
      if (nw.kind === "ob" && nw.spots) {
        for (var spi = 0; spi < nw.spots.length; spi++) {
          var spt = nw.spots[spi], sx, sy;
          if (spt.d <= RING_M && spt.d > 0) {
            sx = MID + ((spt.x - you.x) / RING_M) * SPAN;
            sy = MID + ((spt.z - you.z) / RING_M) * SPAN;
          } else {
            if (!spt.d) continue;
            var sturn = (Math.atan2(spt.x - you.x, -(spt.z - you.z)) * 180) / Math.PI;
            var sa = ((sturn - 90) * Math.PI) / 180;
            sx = MID + 72 * Math.cos(sa);
            sy = MID + 72 * Math.sin(sa);
          }
          blips.push({
            id: "news-spot-" + nw.id + "-" + spi,
            spot: true,
            special: true,
            pin: ncol,
            x: sx,
            y: sy
          });
        }
      }
      var nmx = nw.mx === undefined ? nw.x : nw.mx;
      var nmz = nw.mz === undefined ? nw.z : nw.mz;
      if (nw.d <= RING_M) {
        blips.push({
          id: "news-" + nw.id,
          x: MID + ((nmx - you.x) / RING_M) * SPAN,
          y: MID + ((nmz - you.z) / RING_M) * SPAN,
          pin: ncol,
          special: true,
          tracked: !!nw.tracked
        });
      } else {
        // Past the ring it is the same diamond, set on the rim at its bearing. A thin arc
        // used to carry it and sat too close to a watched species' wide one: both greens,
        // one meaning "I am tracking this", the other "the phone just said so". The shape
        // says which kind of thing it is now, and the colour says which kind of notice.
        var nturn = (Math.atan2(nmx - you.x, -(nmz - you.z)) * 180) / Math.PI;
        var na = ((nturn - 90) * Math.PI) / 180, NRIM = 76;
        blips.push({
          id: "news-" + nw.id,
          x: MID + NRIM * Math.cos(na),
          y: MID + NRIM * Math.sin(na),
          pin: ncol,
          special: true,
          tracked: !!nw.tracked
        });
      }
    }

    // The coin tapped on the dial is the one that ticks: its own note, quicker as it
    // closes in. Only while it is on the dial: a species out past the ring already has
    // its arc to say where it is, and a coin left tapped on one that is not here should
    // not keep booping the whole time the player stands still. With no coin tapped the
    // dial only speaks for an arrival, so he chooses what he listens to and nothing else.
    if (shown && listen >= 0 && slotNear[listen] !== undefined) {
      var tickD = slotNear[listen];
      // The game's own heat curve: slow at the edge, quick when it is on top of you.
      var heat = 1 - Math.log(1 + tickD / 8) / Math.log(1 + 300 / 8);
      heat = Math.max(0, Math.min(1, heat));
      var gap = 3200 - 2800 * heat;
      var ticked = Date.now();
      if (ticked - lastTick > gap) {
        lastTick = ticked;
        chirp(NOTES[listen], 0.07, 0, 0.09 + 0.17 * heat);
      }
    }
    // A herd stands in one spot, so five dots land in the same pixel and read as one.
    // Nothing is moved: a dot has to sit where the Pokemon really is. The ones that
    // share a spot are filed under the first, and that one wears the count instead.
    for (var si = 1; si < blips.length; si++) {
      if (blips[si].area) continue;
      for (var sj = 0; sj < si; sj++) {
        if (blips[sj].same || blips[sj].area) continue;
        if (Math.abs(blips[si].x - blips[sj].x) < 7 && Math.abs(blips[si].y - blips[sj].y) < 7) {
          blips[sj].n = (blips[sj].n || 1) + 1;
          blips[si].same = true;
          break;
        }
      }
    }

    // Where a watched species comes back to. The nearest point inside the ring is drawn
    // hollow, so the spot stays on the dial when its wild is not standing on it. The odds
    // come from the points themselves: each one is a wild, so the share of the points
    // nearby that belong to a species is the share of the spawns it gets. A copy without
    // the eye never counts a point, so it draws only the wilds that are really there.
    if (watched.length && eyeOn) {
      var pts = spawnPoints(), spots = [], were = [], counts = {}, total = 0, areaM = AREA_STEPS[0];
      // Every point that could count, with its distance, so the reach can be chosen first.
      for (var pi = 0; pi < pts.length; pi++) {
        var p = pts[pi];
        if (!p || !p.national || p.tame || p.herd !== undefined) continue;
        var pdx = p.x - you.x, pdz = p.z - you.z;
        var pd = Math.sqrt(pdx * pdx + pdz * pdz);
        if (pd) spots.push({ p: p, d: pd });
      }
      // Widen until the circle holds enough spawns to mean something, then stop.
      for (var ai = 0; ai < AREA_STEPS.length; ai++) {
        var reach = AREA_STEPS[ai], held = 0;
        for (var hi = 0; hi < spots.length; hi++) if (spots[hi].d <= reach) held++;
        areaM = reach;
        if (held >= AREA_WANT) break;
      }
      for (var si = 0; si < spots.length; si++) {
        if (spots[si].d > areaM) continue;
        var q = spots[si].p;
        total++;
        counts[q.national] = (counts[q.national] || 0) + 1;
        for (var wi = 0; wi < watched.length; wi++) {
          if (watched[wi] !== q.national) continue;
          if (!were[wi] || spots[si].d < were[wi].d) were[wi] = { d: spots[si].d, x: q.x, z: q.z };
        }
      }
      var stats = [];
      // Where each of them lives: the same points, read whole rather than only inside the
      // odds circle, so a species with none of its ground near still has a place to say.
      var homes = {};
      for (var wi = 0; wi < watched.length; wi++) {
        var near = were[wi];
        var home = habitatOf(watched[wi]);
        homes[watched[wi]] = home;
        var share = total ? (counts[watched[wi]] || 0) / total : 0;
        // The tapped coin's share is read out on the dial, so it is kept here by species.
        spotPct[watched[wi]] = share;
        stats.push({
          n: watched[wi],
          p: share,
          d: near ? Math.round(near.d) : -1,
          a: areaM,
          w: home && !home.none ? home.place : "",
          h: home && !home.none ? home.hab : "",
          hd: home && !home.none ? Math.round(home.d) : -1,
          nh: home && home.none ? 1 : 0,
          // Who comes to that nearest ground next (0: not known), and how many metres he
          // has to be off it for the channel to bring it back (-1: not asked).
          nx: home && !home.none && home.nx ? home.nx : 0,
          cw: home && !home.none && home.nx ? Math.max(0, Math.ceil(VIEW_CLEAR - home.d)) : -1,
          // A rare cell's odds as "1 in N" (0: not a rare cell, or no table), and, when it
          // lives nowhere here, the first region it does (-1 "next door") and how many more.
          one: home && !home.none && home.one ? home.one : 0,
          at: home && home.none && home.at ? home.at : "",
          dn: home && home.none && home.near ? 1 : 0,
          dm: home && home.none ? home.more : 0
        });
        if (near && near.d <= RING_M) {
          blips.push({
            id: "spot-" + watched[wi],
            x: MID + ((near.x - you.x) / RING_M) * SPAN,
            y: MID + ((near.z - you.z) / RING_M) * SPAN,
            pin: PINS[wi],
            spot: true
          });
        }
      }
      // A tapped coin with nothing of it out and nothing of it traced: point at the place
      // it lives instead of going blank, the way the game's own dial does. That place is a
      // spawn cell the species comes back to, so it is drawn as ground: the same square a
      // swarm gets, in the habitat blue. Only the coin he tapped ever gets one; it is not
      // a mark of its own. Past the ring the cell would be a speck, so a dashed arc carries
      // the bearing instead, and inside 30 m the word says it: you are standing in it and
      // none of them are out.
      if (listen >= 0 && slotNear[listen] === undefined && slotOut[listen] === undefined) {
        var coinN = watched[listen], coinHome = homes[coinN];
        if (coinHome && !coinHome.none) {
          habCoin = coinHome;
          var cell = spawnSide();
          if (coinHome.d - cell / 2 <= RING_M) {
            for (var bi = blips.length - 1; bi >= 0; bi--) {
              if (blips[bi].id === "spot-" + coinN) blips.splice(bi, 1);
            }
            blips.push({
              id: "hab-" + coinN,
              area: true,
              hab: true,
              x: MID + ((coinHome.x - you.x) / RING_M) * SPAN,
              y: MID + ((coinHome.z - you.z) / RING_M) * SPAN,
              r: (cell / 2 / RING_M) * SPAN
            });
          } else {
            var cTurn = (Math.atan2(coinHome.x - you.x, -(coinHome.z - you.z)) * 180) / Math.PI;
            var cA = ((cTurn - 90) * Math.PI) / 180, cHalf = (16 * Math.PI) / 360, cRim = 76;
            rims.push({
              id: "hab-" + coinN,
              ang: cTurn,
              pin: PINS[listen],
              dash: true,
              d: "M " + (MID + cRim * Math.cos(cA - cHalf)).toFixed(2) + " " + (MID + cRim * Math.sin(cA - cHalf)).toFixed(2) +
                " A " + cRim + " " + cRim + " 0 0 1 " + (MID + cRim * Math.cos(cA + cHalf)).toFixed(2) + " " +
                (MID + cRim * Math.sin(cA + cHalf)).toFixed(2)
            });
          }
        }
      }
      var saidSpots = JSON.stringify(stats);
      if (saidSpots !== spotsLast || Date.now() - spotsSent > 6000) {
        spotsLast = saidSpots;
        spotsSent = Date.now();
        console.log("PO " + JSON.stringify({ cmd: "tracker-spots", s: stats }));
      }
    }
    return news;
  }

  function paint() {
    if (!shown) return;
    var noPick = !watched.length;
    if (noPick) { inside = {}; goneAt = {}; }
    if (!you) {
      settle(false);
      var idleNews = newsOn();
      window.__pkrDraw({ meta: noPick && !idleNews.length ? "nothing picked" : "waiting for wilds", read: "<b>--</b> &middot; no wilds in range", blips: [] });
      return;
    }
    var blips = [], rims = [], seenHere = {}, seenAll = {}, shinyHere = {}, hits = 0, nearest = null, out = null;
    // Each watched species' share of the spawn ground around the player, for the dial's
    // read line and the window's odds.
    var spotPct = {};
    // The tapped coin's habitat, when nothing of it is out: the dial points at the place
    // it lives and the reading line names it. Set again on every frame it still holds.
    var habCoin = null;
    // How close each slot's own species is, so a tapped coin can tick on its distance.
    var slotNear = [], slotOut = [];
    // The dial's up is north, the player's facing is radians about +x, so 90 turns
    // the arrow's apex from up to the way they are looking.
    var face = you.f === null || you.f === undefined ? null : 90 + (you.f * 180) / Math.PI;
    for (var id in wilds) {
      var w = wilds[id];
      var slot = watched.indexOf(w.national);
      if (slot < 0) continue;
      // Counted before the shiny switch: the channel's trace counts them all, and the
      // two numbers are compared to tell how many are out past the ring.
      seenAll[w.national] = (seenAll[w.national] || 0) + 1;
      if (onlyShiny && !w.shiny) continue;
      var dx = w.x - you.x, dz = w.z - you.z;
      var d = Math.sqrt(dx * dx + dz * dz);
      if (d > RING_M) continue;
      hits++;
      seenHere[w.national] = 1;
      if (w.shiny) shinyHere[w.national] = 1;
      if (nearest === null || d < nearest) nearest = d;
      if (slotNear[slot] === undefined || d < slotNear[slot]) slotNear[slot] = d;
      blips.push({
        id: w.id,
        x: MID + (dx / RING_M) * SPAN,
        y: MID + (dz / RING_M) * SPAN,
        pin: PINS[slot],
      });
    }

    // One note for a watched one arriving, and a brighter answer for a shiny, so the
    // dial can be listened to instead of watched. A species with one already on the dial
    // does not ring again, and one that only stepped over the edge and back is the same
    // one: it has to have been off the dial for a few seconds to count as arriving.
    var struck = Date.now();
    var rang = -1;
    for (var wi = 0; wi < watched.length; wi++) {
      var nat = watched[wi];
      if (seenHere[nat]) {
        if (!inside[nat]) {
          var away = goneAt[nat] === undefined ? GONE_MS : struck - goneAt[nat];
          if (away >= GONE_MS && rang < 0 && struck - lastChirp > 500) rang = wi;
        }
        inside[nat] = 1;
        delete goneAt[nat];
      } else if (inside[nat]) {
        inside[nat] = 0;
        goneAt[nat] = struck;
      }
    }
    if (rang >= 0) {
      lastChirp = struck;
      // Each slot keeps its own pitch, low for the first and high for the sixth, so the
      // note alone says which one turned up.
      var hz = NOTES[rang];
      if (shinyHere[watched[rang]]) { chirp(hz * 2, 0.2, 0); chirp(hz * 3, 0.22, 0.15); }
      else chirp(hz, 0.16, 0);
      // The nearness tick waits its turn instead of doubling up on the arrival note.
      lastTick = struck;
    }

    // The ones out in the region but past the ring: one arrow per species, on the rim,
    // pointing the way, wearing its slot's colour. Only what the launcher said may
    // reach is traced, so anything here has already been earned.
    //
    // The channel's nearest is the nearest one that is FREE, so it hops between a wild
    // in view and one far off from beat to beat, and following it made the arrow blink.
    // A far sighting is held instead: the arrow stays where the last far one was, and
    // lets go only when the species has none out, when it has been stale a while, or
    // when the player walks close enough for it to be a blip.
    var now = Date.now();
    // A point is a guess at where the rest of a species stands, so it is rebuilt each
    // frame: an exact trace always wins, and one that stops being needed goes away.
    // The last bearing is kept so a guess between two even points does not twitch.
    var wasGuess = {};
    for (var gk in hold) if (hold[gk].guess) { wasGuess[gk] = hold[gk]; delete hold[gk]; }
    for (var k in hold) {
      if (!far[k] || !far[k].count || now - hold[k].at > 30000) delete hold[k];
    }
    for (var k in far) {
      var f = far[k];
      if (watched.indexOf(f.n) < 0 || !f.count) continue;
      var seen = hold[f.n];
      // Still out there, so the arrow stays alive even while the channel's nearest is
      // one you can see. Only a sighting past the ring moves it.
      if (seen) seen.at = now;
      var fx = f.x - you.x, fz = f.z - you.z;
      var fd = Math.sqrt(fx * fx + fz * fz);
      if (fd <= RING_M || !fd) continue;
      hold[f.n] = { x: f.x, z: f.z, at: now, turn: seen ? seen.turn : undefined };
    }
    // The trace names the nearest free one and how many are out. When more are out than
    // you can see, the rest are past the ring, and the point they come back to is the
    // only bearing there is: aim the arc at the nearest one of that species.
    for (var gi = 0; gi < watched.length; gi++) {
      var gn = watched[gi];
      if (hold[gn]) continue;
      var gf = far[gn];
      if (!gf || !gf.count || gf.count <= (seenAll[gn] || 0)) continue;
      var gp = nearestSpot(gn, RING_M);
      if (!gp) continue;
      var gwas = wasGuess[gn];
      hold[gn] = { x: gp.x, z: gp.z, at: now, turn: gwas ? gwas.turn : undefined, guess: true };
    }
    for (var k in hold) {
      var h = hold[k];
      // The channel's trace says how many are out, never whether one of them is shiny,
      // so nothing far off can be called a shiny. Rather than draw an unconfirmed one
      // under that word, the rim goes quiet while the switch is on.
      if (onlyShiny) continue;
      // The pass never reaches a legendary for anyone but this account, so an arc is
      // only drawn for what the launcher actually let through. Until it answers, the
      // bearing is kept but not drawn, so it comes back as soon as the list is known.
      if (mine.indexOf(Number(k)) < 0) {
        if (reachKnown) delete hold[k];
        continue;
      }
      var slot = watched.indexOf(Number(k));
      if (slot < 0) { delete hold[k]; continue; }
      var hx = h.x - you.x, hz = h.z - you.z;
      var hd = Math.sqrt(hx * hx + hz * hz);
      if (hd <= RING_M || !hd) { delete hold[k]; continue; }
      // Fifteen degrees of slack, so a far arrow cannot twitch between two of them.
      var turn = (Math.atan2(hx, -hz) * 180) / Math.PI;
      if (h.turn !== undefined && Math.abs(((turn - h.turn + 540) % 360) - 180) < 15) turn = h.turn;
      h.turn = turn;
      if (out === null || hd < out) out = hd;
      if (slotOut[slot] === undefined || hd < slotOut[slot]) slotOut[slot] = hd;
      // The game's own dial marks one past its ring with an arc of rough bearing on the
      // rim, not an arrow: the bearing is only known to within the arc, and it sits just
      // inside the casing so it never crowds the blips.
      var a = (turn - 90) * Math.PI / 180, half = (24 * Math.PI) / 360, RIM = 76;
      rims.push({
        id: "far-" + k,
        ang: turn,
        pin: PINS[slot],
        d: "M " + (MID + RIM * Math.cos(a - half)).toFixed(2) + " " + (MID + RIM * Math.sin(a - half)).toFixed(2) +
          " A " + RIM + " " + RIM + " 0 0 1 " + (MID + RIM * Math.cos(a + half)).toFixed(2) + " " +
          (MID + RIM * Math.sin(a + half)).toFixed(2)
      });
    }

    var news = paintSpecials(blips);

    settle(blips.length > 0 || rims.length > 0);
    var read;
    // A tapped coin puts that species first: its odds on the ground, then how far away
    // it is, near or out past the ring. With no coin tapped the line stays a count.
    var tp = listen >= 0 ? spotPct[watched[listen]] : undefined;
    if (tp !== undefined) {
      var pct = Math.round(tp * 100) + "%";
      // Nothing of it out and nothing of it traced: the nearest ground it comes back to,
      // and, when that cell's last appearance was seen, who stands there next. The channel
      // only brings a wild back once nobody is within 66 m of its point (VIEW_RADIUS 60 +
      // VIEW_SLACK 6), so the line also says how far to step back for it to happen: a cell
      // watched at close range stays empty however long he waits on it.
      var away = habCoin && habCoin.nm ? Math.ceil(VIEW_CLEAR - habCoin.d) : 0;
      // A rare cell nearly always brings its host back instead, so it is told as odds and
      // not as a name: "1 in 200" is the shape a hunt is read in.
      var rareWord = habCoin && habCoin.one ? " &middot; 1 in " + habCoin.one : "";
      if (slotNear[listen] !== undefined) read = "<b>" + pct + "</b> &middot; " + Math.round(slotNear[listen]) + " m";
      else if (slotOut[listen] !== undefined) read = "<b>" + pct + "</b> &middot; out " + Math.round(slotOut[listen]) + " m";
      // Nothing of it out: the place it lives, the same fallback the game's own dial has.
      // Its closest ground is always somewhere in the region, so this is a distance he can
      // walk to rather than a dead line. A cell that only carries it as a rare is said so:
      // it is where one can turn up, not ground the species lives in.
      else if (habCoin && habCoin.nm) {
        read = "<b>" + pct + "</b> &middot; " + Math.round(habCoin.d) + " m &middot; next " + habCoin.nm +
          (away > 0 ? " &middot; " + away + " m back" : "");
      }
      else if (habCoin && habCoin.d <= 30) read = "<b>" + pct + "</b> &middot; " + (habCoin.rare ? "on rare ground" : "in its habitat") + rareWord;
      else if (habCoin) read = "<b>" + pct + "</b> &middot; " + (habCoin.rare ? "rare " : "habitat ") + Math.round(habCoin.d) + " m" + rareWord;
      // Nowhere here at all: the wiki names the regions it does live in. A neighbour is
      // called next door, because that is the one he can simply walk to.
      else if (homes[watched[listen]] && homes[watched[listen]].none) {
        var gone = homes[watched[listen]];
        read = "<b>" + pct + "</b> &middot; " + (gone.at
          ? "not here &middot; " + (gone.near ? "next door: " : "lives in ") + gone.at
          : "not in this region");
      }
      else read = "<b>" + pct + "</b> &middot; not out";
    }
    else if (hits && out !== null) read = "<b>" + hits + "</b> &middot; " + Math.round(nearest) + " m &middot; out " + Math.round(out) + " m";
    else if (hits) read = "<b>" + hits + "</b> &middot; nearest " + Math.round(nearest) + " m";
    else if (out !== null) read = "<b>--</b> &middot; out " + Math.round(out) + " m";
    else if (onlyShiny) read = "<b>--</b> &middot; no shinies near";
    else if (noPick) read = "<b>--</b> &middot; pick species in the window";
    else read = "<b>--</b> &middot; nothing on the dial";
    // A followed notice says where it is and how long it has, in place of the count: it is
    // the one thing on the dial you cannot find by looking around. The nearest followed one
    // speaks, because it is the one he would walk to first.
    var following = [];
    for (var q2 = 0; q2 < news.length; q2++) if (news[q2].tracked) following.push(news[q2]);
    if (following.length && following[0].d !== undefined) {
      var fn = following[0];
      read = "<b>" + Math.round(fn.d) + " m " + fn.dir + "</b>" +
        (fn.left ? " &middot; " + fn.left + "h left" : "");
      if (following.length > 1) read += " &middot; +" + (following.length - 1);
    }
    if (window.__pkrDbg) {
      var mark = "";
      for (var i = 0; i < blips.length; i++) mark += blips[i].id + " ";
      for (var i = 0; i < rims.length; i++) mark += rims[i].id + "@" + Math.round(rims[i].ang) + " ";
      if (mark !== lastMark) {
        lastMark = mark;
        console.log("PO " + JSON.stringify({ pkr: mark.trim(), near: hits, got: Object.keys(wilds).length, out: out === null ? null : Math.round(out) }));
      }
    }
    window.__pkrDraw({
      meta: noPick ? "nothing picked" : watched.length + " watching",
      read: read,
      blips: blips,
      rims: rims,
      face: face
    });
  }

  // The drawing side. It only knows what it is told. Blips are kept by wild id and
  // moved, never rebuilt: a fresh element every frame restarts its ping and the whole
  // dial strobes.
  var nodes = {};
  var rimNodes = {};
  window.__pkrDraw = function (state) {
    if (!state) return;
    if (state.title) document.getElementById("pkr-nm").textContent = state.title;
    if (state.meta) document.getElementById("pkr-md").textContent = state.meta;
    if (state.read) document.getElementById("pkr-read").innerHTML = state.read;
    if (typeof state.face === "number") {
      document.querySelector("#pkr .you").style.transform = "rotate(" + state.face + "deg)";
    }
    // The far ones: an arc on the rim, redrawn in place so it does not strobe.
    if (state.rims) {
      var svg = document.querySelector("#pkr .rims");
      var held = {};
      for (var j = 0; j < state.rims.length; j++) {
        var r = state.rims[j];
        var arc = rimNodes[r.id];
        if (!arc) {
          arc = document.createElementNS("http://www.w3.org/2000/svg", "path");
          rimNodes[r.id] = arc;
          svg.appendChild(arc);
        }
        held[r.id] = true;
        arc.setAttribute("d", r.d);
        arc.style.stroke = r.pin;
        // A habitat is a place, not a wild: broken up, and quieter, so a rim with one of
        // each reads as two different kinds of thing.
        arc.style.strokeDasharray = r.dash ? "6 6" : "none";
        arc.style.strokeWidth = r.dash ? "4" : "5";
        arc.style.opacity = r.dash ? ".55" : ".8";
        arc.style.filter = "drop-shadow(0 0 5px " + r.pin + ")";
      }
      for (var rid in rimNodes) {
        if (!held[rid]) {
          svg.removeChild(rimNodes[rid]);
          delete rimNodes[rid];
        }
      }
    }
    if (!state.blips) return;
    var blips = document.getElementById("pkr-blips");
    var live = {};
    for (var i = 0; i < state.blips.length; i++) {
      var b = state.blips[i];
      if (b.same) continue;
      var el = nodes[b.id];
      if (!el) {
        el = document.createElement("div");
        el.innerHTML = b.area
          ? '<span class="sq"></span>'
          : b.spot
            ? '<span class="dot"></span>'
            : '<span class="ping"></span><span class="dot"></span><span class="n"></span>';
        nodes[b.id] = el;
        blips.appendChild(el);
      }
      // Said every frame, not once: following a notice has to light it up without the
      // dial being rebuilt.
      el.className = (b.area ? "blip area" : b.spot ? "blip spot" : b.special ? "blip special" : b.rim ? "blip rim" : "blip") +
        (b.tracked ? " tracked" : "") + (b.spot && b.special ? " special" : "") + (b.hab ? " hab" : "");
      live[b.id] = true;
      el.style.left = b.x + "px";
      el.style.top = b.y + "px";
      if (b.area) {
        var d2 = Math.round(b.r * 2) + "px";
        el.style.width = d2;
        el.style.height = d2;
      }
      if (b.pin) el.style.setProperty("--pin", b.pin);
      var badge = el.querySelector && el.querySelector(".n");
      if (badge) {
        var many = b.n || 1;
        badge.textContent = many > 1 ? many : "";
        badge.style.display = many > 1 ? "grid" : "none";
      }
      el.style.transform = b.rot === undefined ? "" : "translate(-50%,-50%) rotate(" + b.rot + "deg)";
    }
    for (var id in nodes) {
      if (!live[id]) {
        blips.removeChild(nodes[id]);
        delete nodes[id];
      }
    }
  };
})();
"##;

/// Files that ship beside the binary: the splash, the offline page. A released build
/// keeps `assets/` next to the executable, while `cargo build` leaves it in the repo,
/// two levels up from `target/<profile>`.
fn asset_path(name: &str) -> std::path::PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for candidate in [
                dir.join("assets").join(name),
                dir.join("../../assets").join(name),
            ] {
                if candidate.exists() {
                    return candidate;
                }
            }
        }
    }
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets").join(name)
}

/// Chromium wants forward slashes and a third slash before a drive letter.
fn file_url(path: &std::path::Path) -> String {
    let path = path.display().to_string().replace('\\', "/");
    let prefix = if path.starts_with('/') { "file://" } else { "file:///" };
    format!("{prefix}{path}")
}

fn splash_url() -> String {
    file_url(&asset_path("splash/index.html"))
}

fn frame_url() -> String {
    file_url(&asset_path("frame/index.html"))
}

/// The custom frame slice, behind a flag so a normal launch is untouched. With
/// `POKEM_FRAME_TEST` set the main window asks CEF for no frame of its own and a
/// second small browser stacked above the game draws our slate bar. It lives in
/// its own browser, not in the game page, so nothing the game loads can swap it
/// away.
fn frame_test() -> bool {
    std::env::var_os("POKEM_FRAME_TEST").is_some()
}

/// The rim the approved mockup drew around the whole window, painted inside the
/// game page under the test flag only: a 2px edge line in the HUD rim colour.
const FRAME_RIM_JS: &str = r##"
(function () {
  if (document.getElementById('pmp-frame-rim')) return;
  var rim = document.createElement('div');
  rim.id = 'pmp-frame-rim';
  rim.style.cssText = 'position:fixed;inset:0;border:2px solid rgb(98 109 180/.55);pointer-events:none;z-index:2147483000';
  document.documentElement.appendChild(rim);
})();
"##;

fn offline_url() -> String {
    file_url(&asset_path("offline.html"))
}

/// The scanner is a page of our own, bundled, so it opens from disk and never asks
/// the network for anything.
fn tracker_url() -> String {
    file_url(&asset_path("tracker/window.html"))
}

/// The game's own origin, and nothing that merely begins with its name.
fn is_game_url(url: &str) -> bool {
    match url.strip_prefix("https://pokem.onl") {
        Some(rest) => rest.is_empty() || rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('#'),
        None => false,
    }
}

/// Percent-encode anything a hash query cannot carry, so a place name cannot smuggle its
/// own `#` or `&` into the wiki's route.
fn encode_query(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// F1 lands on the map you are standing on. The wiki resolves the name to that map's own
/// page and falls back to its filtered places list when nothing matches, so the name on
/// its own is enough. With no map known, F1 opens the wiki itself.
fn wiki_url_for(map: Option<&str>) -> String {
    match map.map(str::trim).filter(|text| !text.is_empty()) {
        Some(text) => format!("{WIKI_URL}#/place?q={}", encode_query(text)),
        None => WIKI_URL.to_string(),
    }
}

/// The wiki lives on the game's origin, so `is_game_url` would let it through. Loading it
/// in this window replaces the running game with no way back, so it goes to a browser.
fn is_wiki_url(url: &str) -> bool {
    match url.strip_prefix("https://pokem.onl/wiki") {
        Some(rest) => rest.is_empty() || rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('#'),
        None => false,
    }
}

/// The splash is the one screen that carries the update pill.
fn is_splash_url(url: &str) -> bool {
    let url = url.replace('\\', "/");
    url.starts_with("file://") && url.contains("/assets/splash/")
}

/// Our own pages are the only files this window is allowed to show.
fn is_launcher_page(url: &str) -> bool {
    let url = url.replace('\\', "/");
    url.starts_with("file://")
        && (url.contains("/assets/splash/")
            || url.contains("/assets/frame/")
            || url.contains("/assets/offline.html"))
}

/// The frame strip is a guest in the window: the shared handlers must never take
/// it for the game browser, or the strip would steal the game handle.
fn is_frame_url(url: &str) -> bool {
    let url = url.replace('\\', "/");
    url.starts_with("file://") && url.contains("/assets/frame/")
}

/// Hand a link to the desktop's own browser. The window only ever shows the game, so
/// anything that is not the game belongs outside it.
fn open_external(url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }

    #[cfg(target_os = "linux")]
    let mut command = std::process::Command::new("xdg-open");

    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("open");

    #[cfg(target_os = "windows")]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let mut command = std::process::Command::new("rundll32.exe");
        command.arg("url.dll,FileProtocolHandler");
        // No console window should flash behind the launcher.
        command.creation_flags(0x0800_0000);
        command
    };

    command.arg(url);
    let _ = command.spawn();
}

/// `v0.1.0` and `0.1.0` both parse, and a suffix like `-rc1` is ignored.
fn version_tuple(tag: &str) -> Option<(u32, u32, u32)> {
    let text = tag.trim().trim_start_matches('v');
    let core = text.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

fn is_newer(tag: &str) -> bool {
    match (version_tuple(tag), version_tuple(env!("CARGO_PKG_VERSION"))) {
        (Some(latest), Some(running)) => latest > running,
        _ => false,
    }
}

/// A tag is only ever shown, but it still gets there as text and as a script literal, so
/// anything that is not part of a version number is dropped.
fn safe_version(tag: &str) -> String {
    tag.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect()
}

fn update_cache_path(cache: &str) -> std::path::PathBuf {
    std::path::Path::new(cache).join("launcher-update.json")
}

fn read_update_cache(cache: &str) -> Option<(String, u64)> {
    let text = std::fs::read_to_string(update_cache_path(cache)).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some((
        value.get("latest")?.as_str()?.to_owned(),
        value.get("checked")?.as_u64()?,
    ))
}

fn write_update_cache(cache: &str, latest: &str, checked: u64) {
    let body = serde_json::json!({ "latest": latest, "checked": checked }).to_string();
    let _ = std::fs::create_dir_all(cache);
    let _ = std::fs::write(update_cache_path(cache), body);
}

/// GitHub wants a user agent and answers with `tag_name`. curl is already on every
/// platform this ships to, so the launcher does not grow a TLS stack for one call a day.
fn fetch_latest_tag() -> Option<String> {
    let mut command = std::process::Command::new("curl");
    command.args([
        "-fsSL",
        "--max-time",
        "8",
        "-H",
        "User-Agent: pokem-online-launcher",
        RELEASE_API,
    ]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // No console window behind the launcher.
        command.creation_flags(0x0800_0000);
    }
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    value.get("tag_name")?.as_str().map(str::to_owned)
}

/// Every five minutes, ask GitHub for the newest release. A failed check stays quiet: a
/// missing notice is not worth an error on anyone's screen.
fn spawn_update_check(cache: String) {
    std::thread::spawn(move || loop {
        check_update_once(&cache);
        std::thread::sleep(Duration::from_secs(UPDATE_INTERVAL_SECS));
    });
}

/// One look, and the notice if it is new to this run.
fn check_update_once(cache: &str) {
    let now = now_ms() / 1000;
    // POKEM_UPDATE_TAG pretends a release exists, so the notice can be looked at
    // without cutting one.
    let forced = std::env::var("POKEM_UPDATE_TAG").ok().filter(|tag| !tag.is_empty());
    let latest = match forced {
        Some(tag) => Some(tag),
        None => match read_update_cache(cache) {
            Some((tag, checked)) if now.saturating_sub(checked) < UPDATE_INTERVAL_SECS => {
                Some(tag)
            }
            _ => fetch_latest_tag().inspect(|tag| write_update_cache(cache, tag, now)),
        },
    };
    let Some(latest) = latest else { return };
    if !is_newer(&latest) {
        return;
    }
    // The pill is already out for this one, so a later check does not raise it again.
    let known = UPDATE_READY
        .lock()
        .map(|held| held.as_deref() == Some(latest.as_str()))
        .unwrap_or(false);
    if known {
        return;
    }
    if debug_echo() {
        eprintln!("update available: {latest}");
    }
    if let Ok(mut slot) = UPDATE_READY.lock() {
        *slot = Some(latest.clone());
    }
    // This release's own words only exist now that it is out, so they are read again
    // before the notice goes up.
    pull_changelog_now();
    let mut task = ShowUpdateNotice::new(latest);
    post_task(ThreadId::UI, Some(&mut task));
}

/// The pill belongs to the splash: its shape, its animation and its words all live in
/// that page. The launcher only says that a newer build exists, and where to read about it.
fn splash_notice_js(version: &str) -> String {
    format!(
        "window.__pokemShowPill && window.__pokemShowPill(\"{}\", \"{}\")",
        safe_version(version),
        RELEASE_PAGE
    )
}

/// The changelog as the repository last said it. Read once at start, and again when a
/// release is noticed, so the copy that is about to update also has that copy's words.
static CHANGELOG_TEXT: Mutex<Option<String>> = Mutex::new(None);

fn pull_changelog_now() {
    // A local file stands in for the network, so the card can be looked at without
    // spending data or pushing a release first.
    let text = match std::env::var_os("POKEM_CHANGELOG_FILE") {
        Some(path) => std::fs::read_to_string(path).ok(),
        None => update::fetch_text(CHANGELOG_RAW),
    };
    let Some(text) = text else { return };
    if !text.trim_start().starts_with('{') {
        return;
    }
    if let Ok(mut held) = CHANGELOG_TEXT.lock() {
        *held = Some(text);
    }
}

/// Hand the page that is up whatever it is owed. The splash only gets the card when a pill
/// is under it, because a changelog with no update above it has nothing to explain.
fn push_news() {
    let Some(browser) = BROWSER.lock().ok().and_then(|held| held.clone()) else {
        return;
    };
    let Some(frame) = browser.main_frame() else { return };
    let url = CefString::from(&frame.url()).to_string();
    let top = UPDATE_READY.lock().ok().and_then(|held| held.clone());
    let script = if is_splash_url(&url) {
        let Some(top) = top.as_deref() else { return };
        match splash_news_js(Some(top)) {
            Some(script) => script,
            None => return,
        }
    } else if is_game_url(&url) {
        game_news_js(top.as_deref())
    } else {
        return;
    };
    let script = CefString::from(script.as_str());
    let source = CefString::from(url.as_str());
    frame.execute_java_script(Some(&script), Some(&source), 0);
}

fn pull_changelog() {
    std::thread::spawn(|| {
        pull_changelog_now();
        // The splash can be up before the file arrives, and with a cached answer the pill
        // is already under it. So the words are pushed once they land rather than only
        // when the page first builds itself.
        let mut task = PushNews::new();
        post_task(ThreadId::UI, Some(&mut task));
    });
}

/// The versions a copy is owed, newest first. `owed` decides whether the version this copy
/// is already running counts: on the splash it does not, because those words describe the
/// build in hand, but in the game it does, so a trainer who has just updated can still read
/// what they got. `top` is the newest build that actually exists, and nothing past it is
/// ever shown, so a copy that just caught up has nothing new and says so.
fn changelog_entries(top: Option<&str>, owed: bool) -> Vec<(String, Vec<String>)> {
    let Some(text) = CHANGELOG_TEXT.lock().ok().and_then(|held| held.clone()) else {
        return Vec::new();
    };
    let running = version_tuple(env!("CARGO_PKG_VERSION"));
    entries_from(&text, running, top, owed)
}

/// The window itself, split out so it can be held to account without a network fetch:
/// everything after the running build up to and including the newest one that exists.
fn entries_from(
    text: &str,
    running: Option<(u32, u32, u32)>,
    top: Option<&str>,
    owed: bool,
) -> Vec<(String, Vec<String>)> {
    let Ok(book) = serde_json::from_str::<serde_json::Value>(text) else {
        return Vec::new();
    };
    let Some(pages) = book.as_object() else {
        return Vec::new();
    };
    let ceiling = top.and_then(version_tuple).or(running);
    let mut out: Vec<((u32, u32, u32), String, Vec<String>)> = Vec::new();
    for (key, value) in pages {
        if key.starts_with('_') {
            continue;
        }
        let Some(version) = version_tuple(key) else { continue };
        let behind = match running {
            Some(mine) if owed => version < mine,
            Some(mine) => version <= mine,
            None => false,
        };
        if behind || ceiling.is_some_and(|top| version > top) {
            continue;
        }
        let Some(list) = value.as_array() else { continue };
        let lines: Vec<String> = list
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(str::to_owned)
            .filter(|line| !line.trim().is_empty())
            .collect();
        if lines.is_empty() {
            continue;
        }
        out.push((version, key.clone(), lines));
    }
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out.into_iter().map(|(_, key, lines)| (key, lines)).collect()
}

/// The entries as the pages take them: one array, newest first.
fn changelog_json(top: Option<&str>, owed: bool) -> String {
    let pages: Vec<serde_json::Value> = changelog_entries(top, owed)
        .into_iter()
        .map(|(version, lines)| serde_json::json!({ "v": version, "lines": lines }))
        .collect();
    serde_json::Value::Array(pages).to_string()
}

/// The splash's card, under the pill. Nothing when there is nothing new to say.
fn splash_news_js(top: Option<&str>) -> Option<String> {
    if changelog_entries(top, false).is_empty() {
        return None;
    }
    Some(format!(
        "window.__pokemNews && window.__pokemNews({})",
        changelog_json(top, false)
    ))
}

/// The game's own sheet. It is told the same list, once when the page loads and again
/// whenever the pill comes up, so `]` has something to open either way.
fn game_news_js(top: Option<&str>) -> String {
    format!(
        "window.__pokemLog && window.__pokemLog({})",
        changelog_json(top, true)
    )
}

/// Title first, because it outlives the splash and survives fullscreen being toggled.
fn apply_update_notice(version: &str) {
    let version = safe_version(version);
    if let Some(window) = WINDOW.lock().ok().and_then(|held| held.clone()) {
        if window.is_closed() == 0 {
            let title = CefString::from(format!("{APP_NAME} · {version} ready").as_str());
            window.set_title(Some(&title));
        }
    }
    let Some(browser) = BROWSER.lock().ok().and_then(|held| held.clone()) else {
        if debug_echo() {
            eprintln!("update notice: no browser yet");
        }
        return;
    };
    let Some(mut frame) = browser.main_frame() else {
        if debug_echo() {
            eprintln!("update notice: no main frame yet");
        }
        return;
    };
    if frame.is_main() != 1 {
        return;
    }
    let url = CefString::from(&frame.url()).to_string();
    if is_splash_url(&url) {
        if NOTICE_SHOWN.swap(true, Ordering::SeqCst) {
            return;
        }
        if debug_echo() {
            eprintln!("update notice: shown on the splash");
        }
        let script = CefString::from(splash_notice_js(&version).as_str());
        let source = CefString::from(url.as_str());
        frame.execute_java_script(Some(&script), Some(&source), 0);
        if let Some(news) = splash_news_js(Some(&version)) {
            let script = CefString::from(news.as_str());
            frame.execute_java_script(Some(&script), Some(&source), 0);
        }
    } else if is_game_url(&url) {
        // The game keeps its own design; the pill is ours and sits at the bottom of it.
        let state = update_state_json(&version);
        ensure_update_pill(&mut frame, &state);
        let log = CefString::from(game_news_js(Some(&version)).as_str());
        let source = CefString::from(url.as_str());
        frame.execute_java_script(Some(&log), Some(&source), 0);
    }
}

/// The in game pill. It lives in a shadow root so the game's own styles cannot reach it,
/// and it only exists when a newer build is known.
/// The in game pill. It is the splash's pill, unchanged: the same white glass, the same
/// bell, the same yellow dot. It lives in a shadow root so the game's own styles cannot
/// reach it, and it sits at the bottom of the screen over the game.
const UPDATE_PILL_JS: &str = r##"
(function () {
  if (window.__pokemPill) return;
  window.__pokemPill = true;
  var host = document.createElement("div");
  host.id = "pokem-update";
  host.style.cssText = "position:fixed;left:50%;top:18px;transform:translateX(-50%);z-index:2147483647;pointer-events:none;";
  var root = host.attachShadow({ mode: "open" });
  root.innerHTML = [
    "<style>",
    ":host{all:initial}",
    ".pill{--h:clamp(40px,4.4vmin,56px);--w:calc(var(--h)*6);pointer-events:auto;position:relative;display:block;height:var(--h);width:var(--h);transform:scale(0);border:1px solid rgba(255,255,255,.38);border-radius:999px;overflow:hidden;cursor:pointer;color:#fff;text-decoration:none;background:linear-gradient(135deg,rgba(255,255,255,.24),rgba(255,255,255,.08));-webkit-backdrop-filter:blur(16px) saturate(170%);backdrop-filter:blur(16px) saturate(170%);box-shadow:0 10px 28px rgba(0,0,0,.30),inset 0 1px 0 rgba(255,255,255,.5),inset 0 -1px 0 rgba(255,255,255,.08)}",
    ".pill:hover{background:linear-gradient(135deg,rgba(255,255,255,.32),rgba(255,255,255,.13))}",
    ".pill:focus-visible{outline:3px solid #fff;outline-offset:3px}",
    ".pill.play{animation:pill-pop .7s ease-in-out both,pill-stretch .85s cubic-bezier(.22,1.15,.36,1) .62s both}",
    ".inner{position:absolute;top:0;bottom:0;left:50%;width:var(--w);transform:translateX(-50%);display:grid;grid-template-columns:1fr var(--h) 1fr;align-items:center}",
    ".label{font:700 calc(var(--h)*.305)/1 system-ui,-apple-system,'Segoe UI',Roboto,sans-serif;letter-spacing:.01em;white-space:nowrap;opacity:0;text-shadow:0 1px 2px rgba(56,3,1,.6),0 0 10px rgba(56,3,1,.3)}",
    ".label.left{text-align:right;padding-right:calc(var(--h)*.10)}",
    ".label.right{text-align:left;padding-left:calc(var(--h)*.10)}",
    ".play .label.left{animation:from-right .45s ease-out .85s both}",
    ".play .label.right{animation:from-left .45s ease-out .85s both}",
    ".icon{position:relative;display:grid;place-items:center;height:var(--h)}",
    ".icon svg{width:calc(var(--h)*.45);height:calc(var(--h)*.45);filter:drop-shadow(0 1px 2px rgba(56,3,1,.45))}",
    ".play .icon svg{animation:pill-ring .7s ease-in-out 1.35s both}",
    ".dot{position:absolute;top:calc(var(--h)*.25);right:calc(var(--h)*.25);width:calc(var(--h)*.18);height:calc(var(--h)*.18);border-radius:50%;background:#ffcb05;box-shadow:0 0 0 2px rgba(255,255,255,.55)}",
    ".play .dot{animation:pill-dot .35s cubic-bezier(.3,1.6,.5,1) 1.25s both}",
    ".bar{position:absolute;left:0;bottom:0;height:3px;width:0;border-radius:0 3px 3px 0;background:linear-gradient(90deg,rgba(255,203,5,.42),rgba(255,203,5,.88));box-shadow:0 0 10px rgba(255,203,5,.45),inset 0 1px 0 rgba(255,255,255,.55);transition:width .25s ease}",
    "@keyframes pill-pop{0%{transform:scale(0)}50%{transform:scale(1.22)}75%{transform:scale(.93)}100%{transform:scale(1)}}",
    "@keyframes pill-stretch{from{width:var(--h)}to{width:var(--w)}}",
    "@keyframes from-right{from{opacity:0;transform:translateX(14px)}to{opacity:1;transform:none}}",
    "@keyframes from-left{from{opacity:0;transform:translateX(-14px)}to{opacity:1;transform:none}}",
    "@keyframes pill-ring{0%,100%{transform:rotate(0)}20%{transform:rotate(16deg)}40%{transform:rotate(-13deg)}60%{transform:rotate(8deg)}80%{transform:rotate(-4deg)}}",
    "@keyframes pill-dot{from{transform:scale(0)}to{transform:scale(1)}}",
    "@media (prefers-reduced-motion:reduce){.pill,.pill.play{animation:none;transform:none;width:var(--w)}.label{opacity:1;animation:none!important}.play .icon svg,.play .dot{animation:none}.bar{transition:none}}",
    "</style>",
    '<a class="pill" role="button" tabindex="0" aria-live="polite">',
    '<span class="inner">',
    '<span class="label left">Update</span>',
    '<span class="icon">',
    '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">',
    '<path d="M6 9a6 6 0 0 1 12 0c0 6 2.5 7.5 2.5 7.5h-17S6 15 6 9z"/>',
    '<path d="M10 20a2 2 0 0 0 4 0"/>',
    "</svg>",
    '<span class="dot"></span>',
    "</span>",
    '<span class="label right">Available</span>',
    "</span>",
    '<span class="bar"></span>',
    "</a>"
  ].join("");
  document.documentElement.appendChild(host);
  var pill = root.querySelector(".pill");
  // The splash's entrance: the circle pops, then stretches out and the words arrive.
  void pill.offsetWidth;
  pill.classList.add("play");
  var bar = root.querySelector(".bar");
  var right = root.querySelector(".label.right");
  var state = "available";
  var version = "";
  var release = "";

  function send(cmd) {
    console.log("PO " + JSON.stringify({ cmd: cmd }));
  }

  function paint(next) {
    if (!next) return;
    if (next.state) state = next.state;
    if (next.version) version = next.version;
    if (next.release) release = next.release;
    if (state === "available") {
      right.textContent = version || "Available";
      bar.style.width = "0";
      pill.title = "Launcher " + version + " is available";
      pill.setAttribute("aria-label", "Update the launcher to " + version);
    } else if (state === "downloading") {
      right.textContent = (next.percent || 0) + "%";
      bar.style.width = (next.percent || 0) + "%";
      pill.title = "Downloading launcher " + version;
      pill.setAttribute("aria-label", "Downloading update, " + (next.percent || 0) + " percent");
    } else if (state === "ready") {
      right.textContent = "Restart";
      bar.style.width = "100%";
      pill.title = "Launcher " + version + " is ready";
      pill.setAttribute("aria-label", "Restart to finish the update");
    } else if (state === "failed") {
      right.textContent = "Retry";
      bar.style.width = "0";
      pill.title = next.detail || "The update did not finish";
      pill.setAttribute("aria-label", "Update failed, try again");
    } else if (state === "unsupported") {
      right.textContent = "GitHub";
      bar.style.width = "0";
      pill.title = "This copy cannot update itself";
      pill.setAttribute("aria-label", "Open the release page");
    }
  }

  window.__pokemUpdate = paint;
  if (window.__pokemUpdateState) paint(window.__pokemUpdateState);

  pill.addEventListener("click", function () {
    if (state === "available" || state === "failed" || state === "downloading") {
      send("update");
    } else if (state === "ready") {
      send("restart");
    } else if (state === "unsupported") {
      window.open(release || "https://github.com/ArisSwift/Pokemon-Online-Launcher/releases/latest", "_blank", "noreferrer");
    }
  });
  pill.addEventListener("keydown", function (event) {
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      pill.click();
    }
  });
})();
"##;

/// The changelog in the game itself. It is its own layer rather than part of the pill,
/// because the pill only exists while an update is waiting and this has to answer `]`
/// long after that. Frosted glass in the pill's material, hung under the pill's place at
/// the top of the screen, and closed again by `]`, Esc or a click outside it.
const CHANGELOG_JS: &str = r##"
(function () {
  if (window.__pokemLog) return;
  var host = document.createElement("div");
  host.id = "pokem-changelog";
  host.style.cssText = "position:fixed;left:50%;top:calc(18px + clamp(40px,4.4vmin,56px));transform:translateX(-50%);z-index:2147483646;pointer-events:none;display:none;max-width:calc(100vw - 24px);";
  var root = host.attachShadow({ mode: "open" });
  root.innerHTML = [
    "<style>",
    ":host{all:initial}",
    ".stem{width:1px;height:14px;margin:0 auto;background:rgba(255,255,255,.34)}",
    ".stem.gone{display:none}",
    ".card{width:min(380px,calc(100vw - 24px));border:1px solid rgba(255,255,255,.82);border-radius:16px;background:linear-gradient(135deg,rgba(255,255,255,.24),rgba(255,255,255,.08));-webkit-backdrop-filter:blur(16px) saturate(170%);backdrop-filter:blur(16px) saturate(170%);box-shadow:0 10px 28px rgba(0,0,0,.30),inset 0 1px 0 rgba(255,255,255,.5),inset 0 -1px 0 rgba(255,255,255,.08);color:#fff;text-shadow:0 1px 2px rgba(0,0,0,.55),0 0 8px rgba(0,0,0,.22);overflow:hidden;pointer-events:auto;font-family:system-ui,'Segoe UI',sans-serif}",
    ".head{display:flex;align-items:center;gap:7px;padding:8px 13px 7px;border-bottom:1px solid rgba(255,255,255,.30);font:700 9px/1 ui-monospace,'DejaVu Sans Mono',monospace;letter-spacing:.16em;text-transform:uppercase;color:rgba(255,255,255,.88)}",
    ".head i{width:6px;height:6px;border-radius:50%;background:#ffd60a;box-shadow:0 0 0 2px rgba(255,255,255,.4)}",
    ".head b{color:#fff;font-weight:700}",
    ".body{display:grid;gap:8px;max-height:min(46vh,340px);padding:9px 13px 11px;overflow-y:auto}",
    "ul{margin:0;padding:0;list-style:none;display:grid;gap:5px}",
    "li{position:relative;padding-left:14px;font:400 13px/1.4 system-ui,'Segoe UI',sans-serif}",
    "li::before{content:'';position:absolute;left:1px;top:.55em;width:4px;height:4px;border-radius:50%;background:rgba(255,255,255,.92);box-shadow:0 1px 1px rgba(0,0,0,.4)}",
    ".v{font:700 9px/1 ui-monospace,'DejaVu Sans Mono',monospace;letter-spacing:.12em;color:rgba(255,255,255,.8)}",
    ".foot{display:flex;align-items:center;gap:6px;padding:8px 13px 9px;border-top:1px solid rgba(255,255,255,.28);font:400 11px/1 system-ui,'Segoe UI',sans-serif;color:rgba(255,255,255,.86)}",
    "kbd{font:700 9px/1 ui-monospace,'DejaVu Sans Mono',monospace;padding:3px 5px;border-radius:4px;background:rgba(255,255,255,.20);border:1px solid rgba(255,255,255,.55);text-shadow:none}",
    "</style>",
    '<div class="stem"></div>',
    '<div class="card"><div class="head"><i></i><b>Changelog</b></div><div class="body"></div>',
    '<div class="foot"><kbd>]</kbd> opens this any time</div></div>'
  ].join("");
  document.documentElement.appendChild(host);
  var body = root.querySelector(".body");
  var stem = root.querySelector(".stem");
  var pages = [];
  var esc = function (s) {
    return String(s).replace(/[&<>"]/g, function (c) {
      return { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c];
    });
  };
  function paint() {
    var many = pages.length > 1;
    var html = "";
    for (var i = 0; i < pages.length; i++) {
      var page = pages[i];
      if (!page || !page.lines || !page.lines.length) continue;
      if (many) html += '<div class="v">' + esc(page.v) + "</div>";
      html += "<ul>";
      for (var j = 0; j < page.lines.length; j++) html += "<li>" + esc(page.lines[j]) + "</li>";
      html += "</ul>";
    }
    body.innerHTML = html;
  }
  function shown() { return host.style.display !== "none"; }
  function setShown(on) {
    if (on && !pages.length) return;
    host.style.display = on ? "block" : "none";
    if (!on) return;
    // The stem is the link from the pill down to the card. With no pill there is nothing
    // above to hang from, so the card simply sits under the top edge on its own.
    stem.classList.toggle("gone", !document.getElementById("pokem-update"));
    paint();
  }
  window.__pokemLog = function (data) {
    pages = Array.isArray(data) ? data : [];
    if (!pages.length) setShown(false);
    else if (shown()) paint();
  };
  window.__pokemLogToggle = function () { setShown(!shown()); };
  // Only outside a field: a trainer typing a name is not asking for this. The listener
  // sits on the window in the capture phase, because the game's own handlers are on the
  // document and a key that reaches them would already have been swallowed.
  function inField(el) {
    return el && (el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.isContentEditable);
  }
  window.addEventListener("keydown", function (e) {
    if (e.ctrlKey || e.altKey || e.metaKey || e.repeat) return;
    if ((e.key === "]" || e.code === "BracketRight") && !inField(e.target)) {
      e.preventDefault();
      e.stopPropagation();
      setShown(!shown());
    } else if (e.key === "Escape" && shown()) {
      setShown(false);
    }
  }, true);
  // A click anywhere else puts it away, including on the game's own buttons.
  document.addEventListener("mousedown", function (e) {
    if (!shown()) return;
    var path = e.composedPath ? e.composedPath() : [];
    if (path.indexOf(host) === -1) setShown(false);
  }, true);
  // The pill is ours too, and it is the one thing on screen that talks about updates, so
  // its other button asks for these.
  document.addEventListener("contextmenu", function (e) {
    var path = e.composedPath ? e.composedPath() : [];
    for (var i = 0; i < path.length; i++) {
      var el = path[i];
      if (el && el.id === "pokem-update") {
        e.preventDefault();
        setShown(!shown());
        return;
      }
    }
  }, true);
})();
"##;

fn update_state_json(version: &str) -> String {
    let phase = UPDATE_PHASE
        .lock()
        .map(|held| held.clone())
        .unwrap_or(UpdatePhase::Idle);
    let (state, percent, detail) = match phase {
        UpdatePhase::Idle => ("available", 0, String::new()),
        UpdatePhase::Downloading(percent) => ("downloading", percent, String::new()),
        UpdatePhase::Ready => ("ready", 100, String::new()),
        UpdatePhase::Failed(reason) => ("failed", 0, reason),
        UpdatePhase::Unsupported => ("unsupported", 0, String::new()),
    };
    serde_json::json!({
        "state": state,
        "percent": percent,
        "version": safe_version(version),
        "detail": detail,
        "release": RELEASE_PAGE,
    })
    .to_string()
}

/// Put the pill into the game page and tell it where things stand. Both scripts are
/// queued in order, so the pill exists before the first paint.
fn ensure_update_pill(frame: &mut Frame, state: &str) {
    let url = CefString::from(&frame.url()).to_string();
    let source = CefString::from(url.as_str());
    let seed = CefString::from(format!("window.__pokemUpdateState = {state};").as_str());
    frame.execute_java_script(Some(&seed), Some(&source), 0);
    let pill = CefString::from(UPDATE_PILL_JS);
    frame.execute_java_script(Some(&pill), Some(&source), 0);
    let paint = CefString::from(
        format!("window.__pokemUpdate && window.__pokemUpdate({state});").as_str(),
    );
    frame.execute_java_script(Some(&paint), Some(&source), 0);
}

fn paint_update() {
    let Some(version) = UPDATE_READY.lock().ok().and_then(|held| held.clone()) else {
        return;
    };
    let Some(browser) = BROWSER.lock().ok().and_then(|held| held.clone()) else {
        return;
    };
    let Some(mut frame) = browser.main_frame() else { return };
    let url = CefString::from(&frame.url()).to_string();
    let state = update_state_json(&version);
    if is_splash_url(&url) {
        let script = CefString::from(
            format!("window.__pokemUpdate && window.__pokemUpdate({state});").as_str(),
        );
        let source = CefString::from(url.as_str());
        frame.execute_java_script(Some(&script), Some(&source), 0);
    } else if is_game_url(&url) {
        ensure_update_pill(&mut frame, &state);
    }
}

enum UpdateError {
    Unsupported,
    Failed(String),
}

/// Download and check the newer build, then leave it staged. Nothing is renamed until
/// the game is closing or the player asks for the restart, so the running copy is never
/// touched while a renderer might still be started from it.
fn download_update() -> Result<update::Target, UpdateError> {
    let target = update::target().ok_or(UpdateError::Unsupported)?;
    let progress = |percent: u8| set_phase(UpdatePhase::Downloading(percent));

    // A local file stands in for the network, so the whole path can be exercised
    // without spending data.
    if let Some(source) = std::env::var_os("POKEM_UPDATE_FILE") {
        update::copy(&std::path::PathBuf::from(source), &target.part, &progress)
            .map_err(UpdateError::Failed)?;
        update::unpack(&target).map_err(UpdateError::Failed)?;
        return Ok(target);
    }

    let release = update::fetch_release(RELEASE_API)
        .ok_or_else(|| UpdateError::Failed("the release list could not be read".to_owned()))?;
    let asset = release
        .asset(target.asset)
        .ok_or_else(|| UpdateError::Failed(format!("{} is not in the release", target.asset)))?;
    // The log says which release this copy came from, so "it keeps downloading the one I
    // have" can be answered with a file instead of a guess.
    update::log_line(&format!(
        "downloading {} from {} ({} bytes)",
        asset.name, release.tag, asset.size
    ));
    if debug_echo() {
        eprintln!("update: {} offers {} ({} bytes)", release.tag, asset.name, asset.size);
    }
    let checksums = release
        .asset("SHA256SUMS")
        .ok_or_else(|| UpdateError::Failed("the release has no SHA256SUMS".to_owned()))?;
    let text = update::fetch_text(&checksums.url)
        .ok_or_else(|| UpdateError::Failed("SHA256SUMS could not be read".to_owned()))?;
    let expected = update::parse_checksums(&text, target.asset)
        .ok_or_else(|| UpdateError::Failed("no checksum for this build".to_owned()))?;

    update::download(&asset.url, &target.part, asset.size, &progress)
        .map_err(UpdateError::Failed)?;
    let actual = update::sha256_file(&target.part)
        .map(|bytes| update::hex(&bytes))
        .map_err(|error| UpdateError::Failed(error.to_string()))?;
    if actual != expected {
        let _ = std::fs::remove_file(&target.part);
        return Err(UpdateError::Failed(
            "the download did not match its checksum".to_owned(),
        ));
    }
    update::record_hash(&target, &expected);
    update::unpack(&target).map_err(UpdateError::Failed)?;
    update::record_tag(&target, &release.tag);
    update::log_line(&format!("{} is staged and ready", release.tag));
    Ok(target)
}

fn start_update() {
    let Some(offered) = UPDATE_READY.lock().ok().and_then(|held| held.clone()) else {
        return;
    };
    if UPDATE_BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    // A copy checked for this same release by an earlier try is installed as it stands.
    // Without this, a swap that failed once means the whole download again, which is a
    // poor thing to ask of anyone on a slow or metered line.
    let staged = update::target().filter(|target| {
        target.staging.exists() && update::staged_tag(target).as_deref() == Some(offered.as_str())
    });
    if let Some(target) = staged {
        if let Ok(mut held) = UPDATE_STAGED.lock() {
            *held = Some(target);
        }
        update::log_line(&format!("{offered} is already staged, not downloading it again"));
        set_phase(UpdatePhase::Ready);
        UPDATE_BUSY.store(false, Ordering::SeqCst);
        return;
    }
    set_phase(UpdatePhase::Downloading(0));
    std::thread::spawn(move || {
        match download_update() {
            Ok(target) => {
                if let Ok(mut held) = UPDATE_STAGED.lock() {
                    *held = Some(target);
                }
                set_phase(UpdatePhase::Ready);
            }
            Err(UpdateError::Unsupported) => set_phase(UpdatePhase::Unsupported),
            Err(UpdateError::Failed(message)) => {
                if debug_echo() {
                    eprintln!("update failed: {message}");
                }
                set_phase(UpdatePhase::Failed(message));
            }
        }
        UPDATE_BUSY.store(false, Ordering::SeqCst);
    });
}

fn restart_now() {
    let Some(target) = UPDATE_STAGED.lock().ok().and_then(|held| held.clone()) else {
        return;
    };
    // Windows cannot move the folder it is running from, so the swap is handed to a
    // script that waits for this process to end and starts the new build afterwards.
    if target.kind == update::Kind::WindowsDir {
        if let Err(error) = update::install_at_exit(&target, true) {
            if debug_echo() {
                eprintln!("update install failed: {error}");
            }
            set_phase(UpdatePhase::Failed(error));
            return;
        }
        if debug_echo() {
            eprintln!("the swap waits for this process to exit");
        }
        // Quitting right after this runs the same swap again from a second script,
        // which would move the copy that just arrived. The script owns it now.
        if let Ok(mut held) = UPDATE_STAGED.lock() {
            *held = None;
        }
    } else {
        // A second click after a swap that already landed has nothing to move; it only
        // needs the window to close so the new build can start.
        if target.staging.exists() {
            if let Err(error) = update::install(&target) {
                if debug_echo() {
                    eprintln!("update install failed: {error}");
                }
                set_phase(UpdatePhase::Failed(error));
                return;
            }
            update::mark_backup(&target);
        }
        if let Err(error) = update::spawn(&target) {
            if debug_echo() {
                eprintln!("could not start the new build: {error}");
            }
            set_phase(UpdatePhase::Failed(error));
            return;
        }
    }
    // Quitting the message loop from inside a console callback leaves CEF running here.
    // Closing the game window does work: its own client ends the loop on the way out.
    let closed = BROWSER
        .lock()
        .ok()
        .and_then(|held| held.clone())
        .and_then(|browser| browser.host())
        .map(|host| host.try_close_browser())
        .unwrap_or(0);
    if closed == 0 {
        if debug_echo() {
            eprintln!("the window did not close, quitting the loop instead");
        }
        quit_message_loop();
    }
}

/// A checked copy that was left behind by a quit still belongs on disk. The next start
/// puts it in place before CEF loads anything.
fn install_on_quit() {
    let Some(target) = UPDATE_STAGED.lock().ok().and_then(|held| held.clone()) else {
        return;
    };
    // Windows keeps the folder locked while this process runs, so quitting only leaves
    // the script that swaps it and starts nothing: the next launch is the player's.
    if target.kind == update::Kind::WindowsDir {
        if let Err(error) = update::install_at_exit(&target, false) {
            if debug_echo() {
                eprintln!("update install failed: {error}");
            }
        } else if let Ok(mut held) = UPDATE_STAGED.lock() {
            // The script has it from here: a second pass would move the new copy aside.
            *held = None;
        }
        return;
    }
    if update::install(&target).is_ok() {
        update::mark_backup(&target);
    }
}

fn startup_update() {
    let Some(target) = update::target() else { return };
    update::finish_previous(&target);
    if !target.staging.exists() {
        return;
    }
    if target.kind == update::Kind::WindowsDir {
        // The folder cannot be renamed while this build is running, so a copy left from
        // an earlier attempt is not thrown away: it is kept and tried again when the game
        // closes, without making anyone download it a second time.
        if let Ok(mut held) = UPDATE_STAGED.lock() {
            *held = Some(target);
        }
        return;
    }
    let staged_ok = if target.kind == update::Kind::AppImage {
        match update::staged_hash(&target) {
            Some(expected) => update::sha256_file(&target.staging)
                .map(|bytes| update::hex(&bytes) == expected)
                .unwrap_or(false),
            None => true,
        }
    } else {
        true
    };
    if staged_ok && update::install(&target).is_ok() {
        update::mark_backup(&target);
        if debug_echo() {
            eprintln!("installed the staged update on start");
        }
    } else {
        update::remove_any(&target.staging);
        let _ = std::fs::remove_file(update::with_suffix(&target.staging, ".sha256"));
        let _ = std::fs::remove_file(update::with_suffix(&target.staging, ".tag"));
    }
}

fn main() {
    // macOS ships CEF as a framework that has to be loaded by hand before any other CEF
    // call. The main app finds it beside the executable; helper processes sit deeper in
    // the bundle and resolve it from there.
    #[cfg(target_os = "macos")]
    let _cef_loader = {
        let helper = std::env::args().any(|arg| arg == "--type" || arg.starts_with("--type="));
        let exe = std::env::current_exe().expect("current executable");
        cef::library_loader::LibraryLoader::new(&exe, helper)
    };

    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    let args = args::Args::new();
    let Some(cmd_line) = args.as_cmd_line() else {
        return;
    };
    run_main(args.as_main_args(), &cmd_line);
}

fn run_main(main_args: &MainArgs, cmd_line: &CommandLine) {
    let type_switch = CefString::from("type");
    let is_browser_process = cmd_line.has_switch(Some(&type_switch)) != 1;

    // The same app goes to every process CEF starts. A helper handed no app has no
    // render handler, and then nothing can run before a page's first script, which is
    // where the game looks for its launcher.
    let mut app = LauncherApp::new();
    let ret = execute_process(Some(main_args), Some(&mut app), std::ptr::null_mut());
    if !is_browser_process {
        return;
    }
    assert_eq!(ret, -1, "browser process should not initialize CEF");

    if let Some(cmd) = command_line_get_global() {
        let name = CefString::from("autoplay-policy");
        let value = CefString::from("no-user-gesture-required");
        cmd.append_switch_with_value(Some(&name), Some(&value));

        // A covered window otherwise loses its timers, and with them its place online;
        // the game expects to keep playing while the player looks at something else.
        let occluded = CefString::from("disable-backgrounding-occluded-windows");
        cmd.append_switch(Some(&occluded));

        // On a machine with two GPUs Chromium may pick the integrated one and leave the
        // game on it.
        let gpu = CefString::from("force_high_performance_gpu");
        cmd.append_switch(Some(&gpu));
    }

    let cache = cache_dir();

    // One window, one profile. A second launch asks the running instance to come forward
    // and stops here, before CEF is initialized, so two builds cannot share a profile.
    let mut instance = one_instance::acquire(&instance_socket());
    // A restart after an update starts while the old process is still letting go of the
    // socket. Give it a few seconds instead of mistaking it for a second copy.
    if instance.is_none() && std::env::var_os("POKEM_WAIT_INSTANCE").is_some() {
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(200));
            instance = one_instance::acquire(&instance_socket());
            if instance.is_some() {
                break;
            }
        }
    }
    if instance.is_none() {
        eprintln!("pokem-online is already running, bringing it to the front");
        return;
    }
    // An older build holds the profile without holding our socket.
    if let Some(pid) = profile_holder(&cache) {
        eprintln!("pokem-online is already running (pid {pid})");
        return;
    }
    clear_stale_singleton(&cache);

    // A checked copy from the last session goes in before CEF starts, so a quit that
    // was cut short still lands the update.
    startup_update();

    spawn_presence();

    // POKEM_UA is only for testing what the site does with a different agent.
    let user_agent = std::env::var("POKEM_UA").unwrap_or_else(|_| user_agent());
    // A devtools protocol port, for driving the page from outside. Loopback only, and
    // only when it is asked for: a debug port is a hole in the browser.
    let debug_port = std::env::var("POKEM_DEBUG_PORT")
        .ok()
        .and_then(|p| p.parse::<i32>().ok())
        .unwrap_or(0);
    let settings = Settings {
        no_sandbox: 1,
        cache_path: CefString::from(cache.as_str()),
        user_agent: CefString::from(user_agent.as_str()),
        remote_debugging_port: debug_port,
        ..Default::default()
    };

    assert_eq!(
        initialize(Some(main_args), Some(&settings), Some(&mut app), std::ptr::null_mut()),
        1,
        "CEF failed to initialize"
    );

    // Now there is a UI thread for the raise task to run on.
    if let Some(instance) = instance.as_mut() {
        instance.listen();
    }

    spawn_update_check(cache.clone());
    load_wiki();
    load_watched();
    load_pass();
    load_opts();
    // The changelog is small and it is read on the splash, so it is asked for straight
    // away instead of waiting on a release to appear.
    pull_changelog();
    if WIKI_NAMES.lock().map(|held| held.is_none()).unwrap_or(false) {
        pull_wiki();
    }

    run_message_loop();
    shutdown();
}

fn cache_dir() -> String {
    cache_base().join("pokem-online").to_string_lossy().into_owned()
}

#[cfg(target_os = "windows")]
fn cache_base() -> std::path::PathBuf {
    std::env::var("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir())
}

#[cfg(target_os = "macos")]
fn cache_base() -> std::path::PathBuf {
    std::env::var("HOME")
        .map(|home| std::path::PathBuf::from(home).join("Library").join("Caches"))
        .unwrap_or_else(|_| std::env::temp_dir())
}

#[cfg(target_os = "linux")]
fn cache_base() -> std::path::PathBuf {
    std::env::var("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|_| {
            std::env::var("HOME").map(|home| std::path::PathBuf::from(home).join(".cache"))
        })
        .unwrap_or_else(|_| std::env::temp_dir())
}

/// Where the running instance answers. It lives in the cache root rather than inside the
/// profile, because Chromium clears its own lock files in there.
fn instance_socket() -> std::path::PathBuf {
    cache_base().join("pokem-online.sock")
}

/// One launcher per user, whatever build it came from.
///
/// Chromium's own profile lock is not enough: it panics the process instead of saying
/// anything useful, and two builds that reach CEF at the same moment can both get in. The
/// first instance holds a socket or a mutex instead, and a second launch asks it to come
/// forward and stops before CEF is initialized.
#[cfg(unix)]
mod one_instance {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};

    use super::{post_task, ThreadId};

    /// What a second launch sends. The payload is never read; the connection is the
    /// request.
    const RAISE: &[u8] = b"raise\n";

    pub struct Guard {
        listener: Option<UnixListener>,
        path: PathBuf,
    }

    /// Bind the socket, or poke whichever instance already holds it and return None.
    pub fn acquire(path: &Path) -> Option<Guard> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(listener) = UnixListener::bind(path) {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            return Some(Guard { listener: Some(listener), path: path.to_path_buf() });
        }
        if let Ok(mut stream) = UnixStream::connect(path) {
            let _ = stream.write_all(RAISE);
            return None;
        }
        // Nobody answered, so the file is left over from a crash.
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path).ok()?;
        Some(Guard { listener: Some(listener), path: path.to_path_buf() })
    }

    impl Guard {
        /// Start answering. Called once CEF is up, because raising the window is a task
        /// for the UI thread and there is no UI thread before that.
        pub fn listen(&mut self) {
            let Some(listener) = self.listener.take() else { return };
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    if stream.is_err() {
                        continue;
                    }
                    let mut task = super::RaiseWindow::new();
                    post_task(ThreadId::UI, Some(&mut task));
                }
            });
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(windows)]
mod one_instance {
    use std::ffi::c_void;
    use std::path::Path;

    const ERROR_ALREADY_EXISTS: u32 = 183;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(attributes: *const c_void, owner: i32, name: *const u16) -> *mut c_void;
        fn GetLastError() -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    pub struct Guard {
        handle: *mut c_void,
    }

    /// A named kernel mutex. Windows releases it when the process ends, so a crash cannot
    /// leave a lock behind, and there is nothing to poke, so a second launch just leaves.
    pub fn acquire(_path: &Path) -> Option<Guard> {
        let name: Vec<u16> = "Local\\pokem-online-launcher\0".encode_utf16().collect();
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            // Without a lock the launcher should still start rather than refuse forever.
            return Some(Guard { handle });
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe { CloseHandle(handle) };
            return None;
        }
        Some(Guard { handle })
    }

    impl Guard {
        pub fn listen(&mut self) {}
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                unsafe { CloseHandle(self.handle) };
            }
        }
    }
}

/// The pid in Chromium's `<host>-<pid>` lock link.
#[cfg(target_os = "linux")]
fn singleton_pid(cache: &str) -> Option<u32> {
    std::fs::read_link(std::path::Path::new(cache).join("SingletonLock"))
        .ok()?
        .to_string_lossy()
        .rsplit('-')
        .next()?
        .parse()
        .ok()
}

/// Whether that pid is still a launcher and not just a recycled number.
#[cfg(target_os = "linux")]
fn launcher_alive(pid: u32) -> bool {
    let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) else {
        return false;
    };
    cmdline
        .split(|byte| *byte == 0)
        .any(|arg| arg.ends_with(b"pokem-online"))
}

/// A launcher that already owns the profile without holding our socket, which is how an
/// older build looks.
#[cfg(target_os = "linux")]
fn profile_holder(cache: &str) -> Option<u32> {
    singleton_pid(cache).filter(|pid| launcher_alive(*pid))
}

#[cfg(not(target_os = "linux"))]
fn profile_holder(_cache: &str) -> Option<u32> {
    None
}

/// Chromium leaves a SingletonLock symlink (`<host>-<pid>`) behind when the browser
/// process dies without a clean shutdown, and on this build it keeps refusing the
/// profile afterwards instead of noticing the pid is gone. Clear it once we know no live
/// launcher owns the profile.
#[cfg(target_os = "linux")]
fn clear_stale_singleton(cache: &str) {
    if singleton_pid(cache).is_none() {
        return;
    }
    let root = std::path::Path::new(cache);
    for name in ["SingletonLock", "SingletonCookie", "SingletonSocket"] {
        let _ = std::fs::remove_file(root.join(name));
    }
}

#[cfg(not(target_os = "linux"))]
fn clear_stale_singleton(_cache: &str) {}

/// The size the window had last time, and whether it was maximised. The position is
/// deliberately not kept: a screen that has been unplugged since cannot strand it.
#[derive(Clone, Copy)]
struct Shape {
    width: i32,
    height: i32,
    maximized: bool,
}

impl Default for Shape {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            maximized: false,
        }
    }
}

fn shape_file() -> std::path::PathBuf {
    std::path::PathBuf::from(cache_dir()).join("window.json")
}

fn read_shape() -> Shape {
    let mut shape = Shape::default();
    let Ok(text) = std::fs::read_to_string(shape_file()) else {
        return shape;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return shape;
    };
    let number = |key: &str| value.get(key).and_then(serde_json::Value::as_i64);
    if let Some(width) = number("width") {
        shape.width = (width as i32).clamp(640, 10_000);
    }
    if let Some(height) = number("height") {
        shape.height = (height as i32).clamp(400, 10_000);
    }
    shape.maximized = value
        .get("maximized")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    shape
}

/// A maximised window reports the maximised bounds, so keep the last normal size and
/// only record the flag while it is maximised.
fn keep_shape(window: &mut Window) {
    let mut shape = read_shape();
    shape.maximized = window.is_maximized() == 1;
    if !shape.maximized {
        let bounds = window.bounds();
        shape.width = bounds.width;
        shape.height = bounds.height;
    }
    let text = format!(
        "{{\"width\":{},\"height\":{},\"maximized\":{}}}",
        shape.width, shape.height, shape.maximized
    );
    let _ = std::fs::write(shape_file(), text);
}

/// The wiki window's shape, kept in its own file so it never fights the game's.
struct WikiShape {
    width: i32,
    height: i32,
    x: i32,
    y: i32,
    /// False until the window has been placed once, so the first open centres itself
    /// instead of landing in a corner.
    placed: bool,
    maximized: bool,
}

impl Default for WikiShape {
    fn default() -> Self {
        Self {
            width: 900,
            height: 900,
            x: 0,
            y: 0,
            placed: false,
            maximized: false,
        }
    }
}

fn wiki_shape_file() -> std::path::PathBuf {
    std::path::PathBuf::from(cache_dir()).join("wiki-window.json")
}

fn read_wiki_shape() -> WikiShape {
    let mut shape = WikiShape::default();
    let Ok(text) = std::fs::read_to_string(wiki_shape_file()) else {
        return shape;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return shape;
    };
    let number = |key: &str| value.get(key).and_then(serde_json::Value::as_i64);
    if let Some(width) = number("width") {
        shape.width = (width as i32).clamp(480, 10_000);
    }
    if let Some(height) = number("height") {
        shape.height = (height as i32).clamp(400, 10_000);
    }
    if let (Some(x), Some(y)) = (number("x"), number("y")) {
        // Wayland does not tell a client where it was placed, so a saved 0,0 is the
        // compositor's business, not a position to restore.
        if x != 0 || y != 0 {
            shape.x = x as i32;
            shape.y = y as i32;
            shape.placed = true;
        }
    }
    shape.maximized = value
        .get("maximized")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    shape
}

/// A maximised window reports the maximised bounds, so keep the last normal size and
/// only record the flag while it is maximised.
fn keep_wiki_shape(window: &mut Window) {
    let mut shape = read_wiki_shape();
    shape.maximized = window.is_maximized() == 1;
    if !shape.maximized {
        let bounds = window.bounds();
        shape.width = bounds.width.clamp(480, 10_000);
        shape.height = bounds.height.clamp(400, 10_000);
        // Only a position the window actually has is worth keeping. On Wayland the
        // client never learns where the compositor put it, so it reads back as 0,0.
        if bounds.x != 0 || bounds.y != 0 {
            shape.x = bounds.x;
            shape.y = bounds.y;
            shape.placed = true;
        }
    }
    let mut value = serde_json::json!({
        "width": shape.width,
        "height": shape.height,
        "maximized": shape.maximized,
    });
    if shape.placed {
        value["x"] = serde_json::json!(shape.x);
        value["y"] = serde_json::json!(shape.y);
    }
    let _ = std::fs::write(wiki_shape_file(), value.to_string());
}

/// The game names its maps `world:<slug>` where the slug is the area itself, so the
/// region has to come from the slug. Route numbers are unique across generations, so
/// those are exact; towns are matched by name.
fn region_name(region: &str) -> Option<&'static str> {
    let id = region.strip_prefix("world:").unwrap_or(region);
    let id = id.split(['#', '/']).next().unwrap_or(id).to_ascii_lowercase();

    if let Some(rest) = id.strip_prefix("route") {
        let digits: String = rest.chars().filter(char::is_ascii_digit).collect();
        if let Ok(number) = digits.parse::<u32>() {
            return match number {
                1..=25 => Some("Kanto"),
                29..=46 => Some("Johto"),
                101..=134 => Some("Hoenn"),
                201..=230 => Some("Sinnoh"),
                _ => None,
            };
        }
    }

    const KANTO: &[&str] = &[
        "kanto", "pallet", "pallet-town", "viridian", "viridian-city", "pewter",
        "pewter-city", "cerulean", "cerulean-city", "vermilion", "vermilion-city",
        "celadon", "celadon-city", "lavender", "lavender-town", "fuchsia", "fuchsia-city",
        "saffron", "saffron-city", "cinnabar", "cinnabar-island", "indigo", "indigo-plateau",
        "rock-tunnel", "cave-rock-tunnel", "cave-digletts", "cave-mt-moon", "cave-moon-crags",
        "cave-cinnabar-gym", "cave-lavender-catacomb", "gym-celadon", "gym-fuchsia",
        "gym-saffron", "gym-pewter", "gym-cerulean", "gym-vermilion", "gym-viridian",
    ];
    const JOHTO: &[&str] = &[
        "johto", "new-bark", "cherrygrove", "violet", "violet-city", "azalea",
        "azalea-town", "goldenrod", "goldenrod-city", "ecruteak", "ecruteak-city", "olivine",
        "olivine-city", "cianwood", "cianwood-city", "mahogany", "mahogany-town", "blackthorn",
        "blackthorn-city", "mt-silver", "cave-mt-silver", "cave-mt-silver-dng-2",
        "cave-mt-silver-dng-3", "cave-slowpoke-well", "cave-union", "cave-ice-path",
        "cave-dragon-holy-land", "cave-silver-mine", "cave-silvers-summit", "cave-rage-depths",
        "gym-blackthorn", "gym-violet", "gym-azalea", "gym-goldenrod", "gym-ecruteak",
        "gym-olivine", "gym-cianwood", "gym-mahogany",
    ];
    const SEVII: &[&str] = &[
        "sevii", "sevii-knot", "sevii-quest", "sevii-tanoby", "sevii-one-island",
        "sevii-two-island", "sevii-three-island", "sevii-four-island", "sevii-five-island",
        "sevii-six-island", "sevii-seven-island", "cave-tanoby-chambers", "southern-island",
        "one-island", "two-island", "three-island", "four-island", "five-island",
        "six-island", "seven-island", "knot-island", "boon-island", "kin-island",
        "mt-ember", "cave-icefall", "cave-lost-cave", "cave-monean", "cave-dotted-hole",
        "cave-pattern-bush", "cave-altering-cave", "cave-outcast-island", "cave-green-path",
        "cave-water-path", "cave-ruin-valley", "cave-tanoby-key", "cave-five-isle-meadow",
        "cave-memorial-pillar", "cave-three-isle-port", "cave-resort-gorgeous",
        "cave-rocket-warehouse",
    ];
    const HOENN: &[&str] = &[
        "hoenn", "littleroot", "littleroot-town", "rustboro", "rustboro-city", "mauville",
        "mauville-city", "fallarbor", "fallarbor-town", "fortree", "fortree-city",
        "lilycove", "lilycove-city", "mossdeep", "mossdeep-city", "pacifidlog",
        "pacifidlog-town", "sootopolis", "sootopolis-city", "slateport", "slateport-city",
        "ever-grande", "ever-grande-city", "chimney", "mt-chimney", "cave-new-mauville",
        "cave-sky-pillar", "gym-fortree", "gym-mossdeep", "gym-rustboro", "gym-mauville",
        "gym-lavaridge", "gym-petalburg", "gym-dewford", "gym-sootopolis",
    ];
    const SINNOH: &[&str] = &[
        "sinnoh", "twinleaf", "twinleaf-town", "jubilife", "jubilife-city", "oreburgh",
        "oreburgh-city", "eterna", "eterna-city", "canalave", "canalave-city",
        "gym-oreburgh", "gym-eterna", "gym-jubilife",
    ];

    let id = id.as_str();
    if KANTO.contains(&id) {
        Some("Kanto")
    } else if JOHTO.contains(&id) {
        Some("Johto")
    } else if SEVII.contains(&id) {
        Some("Sevii Islands")
    } else if HOENN.contains(&id) {
        Some("Hoenn")
    } else if SINNOH.contains(&id) {
        Some("Sinnoh")
    } else {
        None
    }
}

/// `world:new-bark` reads as "New Bark", which is the game's own area slug. Used when
/// the page has not filled `#where` yet.
fn place_from_slug(region: &str) -> Option<String> {
    let id = region.strip_prefix("world:").unwrap_or(region);
    let id = id.split('#').next().unwrap_or(id);
    if id.is_empty() {
        return None;
    }
    let mut out = String::new();
    for word in id.split(['-', '_']).filter(|w| !w.is_empty() && !w.eq_ignore_ascii_case("cave")) {
        if !out.is_empty() {
            out.push(' ');
        }
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// The game's own words for what the player is doing, from its `/api/presence` beats.
/// `solo` and `online` only describe whether you share a channel, so the only one worth
/// putting on the card is the Battle Tower.
fn activity_word(activity: &str) -> Option<&'static str> {
    match activity {
        "tower" => Some("Battle Tower"),
        _ => None,
    }
}

/// Discord rejects details and state over 128 characters, and a stray long place name
/// would drop the whole card, so trim on a character boundary.
fn clip(text: &str) -> String {
    const LIMIT: usize = 120;
    if text.chars().count() <= LIMIT {
        return text.to_string();
    }
    text.chars().take(LIMIT - 1).collect::<String>() + "…"
}

/// The card's second line without the badges: the game writes "ArisXyn · Trainer Lv 20 ·
/// 13 badges", and the launcher shows the name and the level only.
fn without_badges(state: &str) -> String {
    let parts: Vec<&str> = state.split(" · ").collect();
    if parts.len() >= 3 {
        parts[..parts.len() - 1].join(" · ")
    } else {
        state.to_string()
    }
}

/// The game uploads its party card to `api.pokem.onl`, where every one of them answers
/// with the text "[object Object]" instead of a picture; the same card on the site's own
/// host is a PNG. Swapping the host is all it takes to show it.
fn card_address(url: &str) -> String {
    match url.strip_prefix("https://api.pokem.onl/") {
        Some(rest) => format!("https://pokem.onl/{rest}"),
        None => url.to_string(),
    }
}

/// The one button on every card: the launcher's own invite, whatever the player's account
/// is, so someone who arrives from a status credits the launcher that showed it.
const INVITE_URL: &str = "https://pokem.onl/?ref=ArisXyn";
/// The small icon beside the picture, the game's own.
const GAME_ICON: &str = "https://pokem.onl/icon-192.png";

/// The card's words and picture. A `None` state means that line is left off: the title
/// screen has no trainer to name yet.
fn card_lines(
    bridge: Option<&LauncherPresence>,
    snapshot: &Snapshot,
    started: i64,
) -> (String, Option<String>, String, Option<String>, i64) {
    let region = snapshot.region.as_deref().and_then(region_name);

    if let Some(card) = bridge.filter(|card| !card.details.is_empty()) {
        let state = without_badges(&card.state);
        let hover = region
            .map(str::to_owned)
            .or_else(|| card.image_text.clone())
            .unwrap_or_else(|| APP_NAME.to_string());
        return (
            clip(&card.details),
            (!state.is_empty()).then(|| clip(&state)),
            clip(&hover),
            card.image.as_deref().map(card_address),
            if card.since > 0 { card.since / 1000 } else { started },
        );
    }

    // No bridge yet (an older game, or the world still loading): the HUD is all we have.
    let place = snapshot
        .place
        .clone()
        .or_else(|| snapshot.region.as_deref().and_then(place_from_slug))
        .filter(|p| Some(p.as_str()) != region);
    let details = snapshot
        .activity
        .as_deref()
        .and_then(activity_word)
        .map(str::to_owned)
        .or(place)
        .or_else(|| snapshot.name.clone())
        .unwrap_or_else(|| APP_NAME.to_string());
    let hover = region
        .map(str::to_owned)
        .unwrap_or_else(|| APP_NAME.to_string());
    (
        clip(&details),
        snapshot.name.clone().map(|name| clip(&name)),
        hover,
        None,
        started,
    )
}

fn spawn_presence() {
    let (tx, rx) = mpsc::channel::<PresenceMsg>();
    let initial = tx.clone();
    let _ = PRESENCE_TX.set(tx);

    std::thread::spawn(move || {
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let mut client: Option<DiscordIpcClient> = None;
        let mut probe = Snapshot::default();
        let mut bridge: Option<LauncherPresence> = None;
        let mut bridge_heard = false;
        let mut muted = false;
        let mut said = String::new();

        // Discord shows the card as soon as it gets an activity, so the first one goes
        // out before the page has reported anything: the splash is already on screen.
        let _ = initial.send(PresenceMsg::Probe(Snapshot::default()));

        // A quiet channel just means the page has not reported in a while: wait for the
        // next message rather than ending the thread, which would kill presence for good.
        loop {
            let mut msg = match rx.recv_timeout(Duration::from_secs(30)) {
                Ok(msg) => msg,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };

            // A newer message of either kind may already be queued; only the last of each
            // matters, and only the card they add up to is worth sending.
            loop {
                match msg {
                    PresenceMsg::Probe(snapshot) => probe = snapshot,
                    PresenceMsg::Bridge(card) => {
                        bridge = card;
                        bridge_heard = true;
                    }
                }
                match rx.try_recv() {
                    Ok(newer) => msg = newer,
                    Err(_) => break,
                }
            }

            if client.is_none() {
                let mut fresh = DiscordIpcClient::new(APP_ID);
                if fresh.connect().is_ok() {
                    client = Some(fresh);
                }
            }
            let Some(ipc) = client.as_mut() else {
                continue;
            };

            // The game's Discord status is a setting of its own; off, it sends nothing, so
            // the card goes away rather than freezing on the last thing it said.
            if bridge_heard && bridge.is_none() {
                if muted {
                    continue;
                }
                if ipc.clear_activity().is_ok() {
                    said.clear();
                    muted = true;
                } else {
                    client = None;
                }
                continue;
            }
            muted = false;

            let (details, state, hover, image, since) = card_lines(bridge.as_ref(), &probe, started);
            let key = format!("{details}\u{1}{state:?}\u{1}{hover}\u{1}{image:?}\u{1}{since}");
            if key == said {
                continue;
            }

            let mut card = activity::Activity::new()
                .details(&details)
                .timestamps(activity::Timestamps::new().start(since))
                .buttons(vec![activity::Button::new("Play pokem.onl", INVITE_URL)]);
            if let Some(state) = state.as_deref() {
                card = card.state(state);
            }
            card = card.assets(match image.as_deref() {
                Some(image) => activity::Assets::new()
                    .large_image(image)
                    .large_text(&hover)
                    .small_image(GAME_ICON)
                    .small_text(APP_NAME),
                None => activity::Assets::new()
                    .large_image("logo")
                    .large_text(&hover),
            });

            // A dropped socket (Discord restarting) shows up here; reconnect on the next
            // message rather than spinning.
            if ipc.set_activity(card).is_err() {
                client = None;
            } else {
                if debug_echo() {
                    let second = state.as_deref().unwrap_or("-");
                    let picture = image.as_deref().unwrap_or("-");
                    eprintln!("presence: {details} | {second} | {hover} | {picture}");
                }
                said = key;
            }
        }
    });
}

wrap_render_process_handler! {
    struct LauncherRenderProcessHandler {}

    impl RenderProcessHandler {
        /// The game's page, as its first script starts: hand it the launcher bridge
        /// before it has a chance to decide there is none.
        fn on_context_created(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _context: Option<&mut V8Context>,
        ) {
            let Some(frame) = frame else { return };
            let url = CefString::from(&frame.url()).to_string();
            if !url.starts_with("https://pokem.onl") {
                return;
            }
            let bridge = CefString::from(BRIDGE_JS);
            let source = CefString::from(GAME_URL);
            frame.execute_java_script(Some(&bridge), Some(&source), 0);
        }
    }
}

wrap_app! {
    struct LauncherApp {}

    impl App {
        fn on_before_command_line_processing(
            &self,
            _process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            // The frame test on Wayland: CEF's frameless path only removes the
            // standard frame on X11 today (upstream issue 4273), so the test run
            // takes XWayland to show the true frameless look. Test flag only.
            if frame_test() {
                let Some(command_line) = command_line else { return };
                let ozone = CefString::from("ozone-platform");
                let x11 = CefString::from("x11");
                command_line.append_switch_with_value(Some(&ozone), Some(&x11));
            }
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(LauncherProcessHandler::new(RefCell::new(None)))
        }

        fn render_process_handler(&self) -> Option<RenderProcessHandler> {
            Some(LauncherRenderProcessHandler::new())
        }
    }
}

wrap_browser_process_handler! {
    struct LauncherProcessHandler {
        client: RefCell<Option<Client>>,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            *self.client.borrow_mut() = Some(LauncherClient::new());
            let mut client = self.client.borrow().clone();
            let mut settings = BrowserSettings::default();
            settings.background_color = 0xff_ee_3b_2b;
            // The hover bubble in the corner is a browser affordance: the launcher is a
            // window on the game, not a browser, and the game never needs it.
            settings.chrome_status_bubble = State::DISABLED;

            let url = CefString::from(splash_url().as_str());
            // Chrome style keeps its own title bar on this desktop even when
            // frameless, so the test window and its game browser take Alloy,
            // the style CEF's frameless sample runs in. Normal launches keep
            // the style they always had.
            let runtime_style = if frame_test() {
                RuntimeStyle::ALLOY
            } else {
                RuntimeStyle::DEFAULT
            };
            let mut view_delegate = LauncherBrowserViewDelegate::new(runtime_style);
            let browser_view = browser_view_create(
                client.as_mut(),
                Some(&url),
                Some(&settings),
                None,
                None,
                Some(&mut view_delegate),
            );

            let shape = read_shape();
            let show_state = if shape.maximized {
                ShowState::MAXIMIZED
            } else {
                ShowState::NORMAL
            };

            // The frame test's top strip is a second, small browser stacked above
            // the game browser, so no page the game loads can swap it away.
            let frame_view = if frame_test() {
                let frame_client = client.clone();
                frame_strip_view(frame_client, "main", "POKEM ONLINE", "LAUNCHER", true)
            } else {
                None
            };

            let mut window_delegate = LauncherWindowDelegate::new(
                RefCell::new(browser_view),
                RefCell::new(frame_view),
                runtime_style,
                show_state,
                Size {
                    width: shape.width,
                    height: shape.height,
                },
                true,
            );
            window_create_top_level(Some(&mut window_delegate));

            // POKEM_WIKI opens the wiki beside the game, so the second window can be
            // checked from a terminal instead of by pressing F1.
            if std::env::var_os("POKEM_WIKI").is_some() {
                if debug_echo() {
                    eprintln!("POKEM_WIKI set, queueing the wiki window");
                }
                let mut task = ShowWiki::new(WIKI_URL.to_string());
                post_task(ThreadId::UI, Some(&mut task));
            }
        }
    }
}

wrap_window_delegate! {
    struct LauncherWindowDelegate {
        browser_view: RefCell<Option<BrowserView>>,
        frame_view: RefCell<Option<BrowserView>>,
        runtime_style: RuntimeStyle,
        initial_show_state: ShowState,
        size: Size,
        persist: bool,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            self.size.clone()
        }
    }

    impl PanelDelegate {}

    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let browser_view = self.browser_view.borrow();
            let (Some(window), Some(browser_view)) = (window, browser_view.as_ref()) else {
                return;
            };
            // The browser view has to follow every resize, so let the window lay it out
            // as a fill. Without a layout the page keeps its old size inside a window
            // that has grown, which is what fullscreen looked like.
            let mut view = View::from(browser_view);
            let stacked = frame_test()
                && self
                    .frame_view
                    .borrow()
                    .as_ref()
                    .map(|frame_view| {
                        // Two stacked areas: our strip on top at its own height, the
                        // game below it taking every other pixel. The game's page
                        // swaps happen inside its own area, so the strip page above
                        // is never replaced.
                        let mut stack = BoxLayoutSettings::default();
                        stack.horizontal = 0;
                        stack.main_axis_alignment = AxisAlignment::START;
                        stack.cross_axis_alignment = AxisAlignment::STRETCH;
                        let layout = window.set_to_box_layout(Some(&stack));
                        let mut frame = View::from(frame_view);
                        // The game browser joins the window first, the strip
                        // second: CEF refuses a Chrome style browser joining a
                        // chrome window that already has a profile, which is
                        // what the strip's join would otherwise look like.
                        window.add_child_view(Some(&mut view));
                        window.add_child_view_at(Some(&mut frame), 0);
                        if let Some(layout) = layout {
                            layout.set_flex_for_view(Some(&mut view), 1);
                        }
                        true
                    })
                    .unwrap_or(false);
            if !stacked {
                window.set_to_fill_layout();
                window.add_child_view(Some(&mut view));
            }
            let title = CefString::from(APP_NAME);
            window.set_title(Some(&title));
            if let Some(mut icon) = load_icon() {
                window.set_window_icon(Some(&mut icon));
                window.set_window_app_icon(Some(&mut icon));
            }
            // The frame test's bar is the window's top strip: that strip drags, the
            // buttons at its right end do not.
            if frame_test() {
                let width = window.bounds().width;
                window.set_draggable_regions(Some(&[
                    DraggableRegion {
                        bounds: Rect { x: 0, y: 0, width, height: 46 },
                        draggable: 1,
                    },
                    DraggableRegion {
                        bounds: Rect { x: width - 150, y: 0, width: 150, height: 46 },
                        draggable: 0,
                    },
                ]));
            }
            if debug_echo() {
                let bounds = window.bounds();
                eprintln!("window {}x{}", bounds.width, bounds.height);
            }
            // High priority so the game's own key handling cannot swallow them.
            window.set_accelerator(CMD_FULLSCREEN, KEY_F11, 0, 0, 0, 1);
            window.set_accelerator(CMD_RELOAD, KEY_F5, 0, 0, 0, 1);
            // F1 is free in the game, so it carries the wiki.
            window.set_accelerator(CMD_WIKI, KEY_F1, 0, 0, 0, 1);
            // End, because M opens the map and Ctrl+M is easy to miss mid fight.
            window.set_accelerator(CMD_MUTE, KEY_END, 0, 0, 0, 1);
            if let Some(browser) = browser_view.browser() {
                if let Ok(mut held) = BROWSER.lock() {
                    *held = Some(browser);
                }
            }
            if self.initial_show_state != ShowState::HIDDEN {
                window.show();
            }
            // Held for the raise task, which is how a second launch finds this window.
            if self.persist {
                if let Ok(mut held) = WINDOW.lock() {
                    *held = Some(window.clone());
                }
            }
            // The check can land before the window exists; then this is the first chance.
            if let Some(version) = UPDATE_READY.lock().ok().and_then(|held| held.clone()) {
                apply_update_notice(&version);
            }
        }

        fn on_window_closing(&self, window: Option<&mut Window>) {
            // Only the game's own window owns the saved shape; a stray popup must not
            // overwrite it.
            if let (true, Some(window)) = (self.persist, window) {
                keep_shape(window);
            }
        }

        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
            *self.browser_view.borrow_mut() = None;
            if let Ok(mut held) = BROWSER.lock() {
                *held = None;
            }
            if self.persist {
                if let Ok(mut held) = WINDOW.lock() {
                    *held = None;
                }
            }
        }

        fn on_accelerator(&self, window: Option<&mut Window>, command_id: i32) -> i32 {
            let Some(window) = window else { return 0 };
            match command_id {
                CMD_FULLSCREEN => {
                    let fullscreen = window.is_fullscreen() == 1;
                    window.set_fullscreen((!fullscreen) as i32);
                    1
                }
                CMD_RELOAD => {
                    if let Some(browser_view) = self.browser_view.borrow().as_ref() {
                        if let Some(browser) = browser_view.browser() {
                            browser.reload();
                        }
                    }
                    1
                }
                CMD_WIKI => {
                    // Its own window, in this process, so it opens at once and the game
                    // keeps running behind it.
                    let map = WHERE.lock().ok().and_then(|held| held.clone());
                    open_wiki(&wiki_url_for(map.as_deref()));
                    1
                }
                CMD_MUTE => {
                    toggle_mute();
                    1
                }
                _ => 0,
            }
        }

        // CEF's C++ defaults answer true here, but a Rust delegate that leaves these
        // alone answers false, and a window that cannot be resized or maximised is
        // exactly what that looks like.
        fn can_resize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_maximize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_minimize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_close(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn is_frameless(&self, _window: Option<&mut Window>) -> i32 {
            frame_test() as i32
        }

        fn initial_show_state(&self, _window: Option<&mut Window>) -> ShowState {
            self.initial_show_state
        }

        fn window_runtime_style(&self) -> RuntimeStyle {
            self.runtime_style
        }
    }
}

wrap_browser_view_delegate! {
    struct FrameBrowserViewDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            // A zero width reads as no size at all to CEF, and a sizeless strip
            // gets sized to the whole window instead of its 46px.
            Size { width: 1, height: 46 }
        }
    }

    impl BrowserViewDelegate {
        // A window holds one Chrome style browser at most, and the game is that
        // one. The strip takes Alloy, the same split CEF's overlay browser uses.
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_browser_view_delegate! {
    struct LauncherBrowserViewDelegate {
        runtime_style: RuntimeStyle,
    }

    impl ViewDelegate {}

    impl BrowserViewDelegate {
        fn on_popup_browser_view_created(
            &self,
            _browser_view: Option<&mut BrowserView>,
            popup_browser_view: Option<&mut BrowserView>,
            _is_devtools: i32,
        ) -> i32 {
            let mut window_delegate = LauncherWindowDelegate::new(
                RefCell::new(popup_browser_view.cloned()),
                RefCell::new(None),
                self.runtime_style,
                ShowState::NORMAL,
                Size {
                    width: 1024,
                    height: 768,
                },
                false,
            );
            window_create_top_level(Some(&mut window_delegate));
            1
        }

        fn browser_runtime_style(&self) -> RuntimeStyle {
            self.runtime_style
        }
    }
}

/// Open the wiki in a window of its own. It runs in this process, so it costs a fraction
/// of a second instead of starting the player's browser, and the game keeps running
/// behind it.
fn open_wiki(url: &str) {
    if debug_echo() {
        eprintln!("open_wiki: {url}");
    }
    // Already open: bring it forward and point it at the map you are on now.
    let existing = match WIKI_WINDOW.lock() {
        Ok(mut held) => {
            // A window the compositor closed without telling us is not worth showing.
            if held.as_ref().map(|window| window.is_closed() != 0).unwrap_or(false) {
                *held = None;
                if let Ok(mut browser) = WIKI_BROWSER.lock() {
                    *browser = None;
                }
            }
            held.clone()
        }
        Err(_) => None,
    };
    if let Some(window) = existing {
        if let Ok(browser) = WIKI_BROWSER.lock() {
            if let Some(browser) = browser.as_ref() {
                if let Some(frame) = browser.main_frame() {
                    let url = CefString::from(url);
                    frame.load_url(Some(&url));
                }
            }
        }
        window.show();
        window.activate();
        window.bring_to_top();
        return;
    }

    let mut client = WikiClient::new();
    let mut settings = BrowserSettings::default();
    settings.background_color = 0xff_ff_ff_ff;
    settings.chrome_status_bubble = State::DISABLED;
    let runtime_style = if frame_test() {
        RuntimeStyle::ALLOY
    } else {
        RuntimeStyle::DEFAULT
    };
    let url = CefString::from(url);
    let mut view_delegate = WikiBrowserViewDelegate::new(runtime_style);
    let browser_view = browser_view_create(
        Some(&mut client),
        Some(&url),
        Some(&settings),
        None,
        None,
        Some(&mut view_delegate),
    );
    let frame_view = if frame_test() {
        let frame_client = client.clone();
        frame_strip_view(Some(frame_client), "wiki", "POKEM ONLINE", "WIKI", true)
    } else {
        None
    };
    let mut window_delegate = WikiWindowDelegate::new(
        RefCell::new(browser_view),
        RefCell::new(frame_view),
        runtime_style,
    );
    window_create_top_level(Some(&mut window_delegate));
}

wrap_browser_view_delegate! {
    struct WikiBrowserViewDelegate {
        runtime_style: RuntimeStyle,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            let shape = read_wiki_shape();
            Size {
                width: shape.width,
                height: shape.height,
            }
        }
    }

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            self.runtime_style
        }
    }
}

/// One strip browser for a framed window: the shared slate page with this
/// window's title, subtitle and button choice in its query.
fn frame_strip_view(
    mut client: Option<Client>,
    win: &str,
    title: &str,
    sub: &str,
    buttons: bool,
) -> Option<BrowserView> {
    let mut settings = BrowserSettings::default();
    settings.background_color = 0xff_18_1b_28;
    settings.chrome_status_bubble = State::DISABLED;
    let query = format!(
        "?win={}&t={}&s={}&buttons={}",
        encode_query(win),
        encode_query(title),
        encode_query(sub),
        if buttons { "all" } else { "none" }
    );
    let url = CefString::from(format!("{}{query}", frame_url()).as_str());
    let mut delegate = FrameBrowserViewDelegate::new();
    browser_view_create(
        client.as_mut(),
        Some(&url),
        Some(&settings),
        None,
        None,
        Some(&mut delegate),
    )
}

wrap_window_delegate! {
    struct WikiWindowDelegate {
        browser_view: RefCell<Option<BrowserView>>,
        frame_view: RefCell<Option<BrowserView>>,
        runtime_style: RuntimeStyle,
    }

    impl ViewDelegate {}

    impl PanelDelegate {}

    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let browser_view = self.browser_view.borrow();
            let (Some(window), Some(browser_view)) = (window, browser_view.as_ref()) else {
                return;
            };
            let mut view = View::from(browser_view);
            let stacked = frame_test()
                && self.frame_view.borrow().as_ref().map(|frame_view| {
                    let mut stack = BoxLayoutSettings::default();
                    stack.horizontal = 0;
                    stack.main_axis_alignment = AxisAlignment::START;
                    stack.cross_axis_alignment = AxisAlignment::STRETCH;
                    let layout = window.set_to_box_layout(Some(&stack));
                    let mut frame = View::from(frame_view);
                    window.add_child_view(Some(&mut view));
                    window.add_child_view_at(Some(&mut frame), 0);
                    if let Some(layout) = layout {
                        layout.set_flex_for_view(Some(&mut view), 1);
                    }
                    true
                }).unwrap_or(false);
            if !stacked {
                window.set_to_fill_layout();
                window.add_child_view(Some(&mut view));
            }
            if frame_test() {
                let width = window.bounds().width;
                window.set_draggable_regions(Some(&[
                    DraggableRegion {
                        bounds: Rect { x: 0, y: 0, width, height: 46 },
                        draggable: 1,
                    },
                    DraggableRegion {
                        bounds: Rect { x: width - 150, y: 0, width: 150, height: 46 },
                        draggable: 0,
                    },
                ]));
            }
            let title = CefString::from("Pokem Online · Wiki");
            window.set_title(Some(&title));
            if let Some(mut icon) = load_icon() {
                window.set_window_icon(Some(&mut icon));
                window.set_window_app_icon(Some(&mut icon));
            }
            window.set_accelerator(CMD_FULLSCREEN, KEY_F11, 0, 0, 0, 1);
            window.set_accelerator(CMD_RELOAD, KEY_F5, 0, 0, 0, 1);
            // The game is usually playing behind the wiki, so mute works here too.
            window.set_accelerator(CMD_MUTE, KEY_END, 0, 0, 0, 1);

            // Where he left it last time, or centred the first time. A maximised window
            // takes its own bounds, so leave those alone.
            let shape = read_wiki_shape();
            if !shape.maximized {
                if shape.placed {
                    window.set_bounds(Some(&Rect {
                        x: shape.x,
                        y: shape.y,
                        width: shape.width,
                        height: shape.height,
                    }));
                } else {
                    window.center_window(Some(&Size {
                        width: shape.width,
                        height: shape.height,
                    }));
                }
            }

            if let Some(browser) = browser_view.browser() {
                if let Ok(mut held) = WIKI_BROWSER.lock() {
                    *held = Some(browser);
                }
            }
            if let Ok(mut held) = WIKI_WINDOW.lock() {
                *held = Some(window.clone());
            }
            window.show();
            window.activate();
        }

        fn on_window_closing(&self, window: Option<&mut Window>) {
            if let Some(window) = window {
                keep_wiki_shape(window);
            }
        }

        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
            *self.browser_view.borrow_mut() = None;
            if let Ok(mut held) = WIKI_WINDOW.lock() {
                *held = None;
            }
            if let Ok(mut held) = WIKI_BROWSER.lock() {
                *held = None;
            }
        }

        fn on_accelerator(&self, window: Option<&mut Window>, command_id: i32) -> i32 {
            let Some(window) = window else { return 0 };
            match command_id {
                CMD_FULLSCREEN => {
                    let fullscreen = window.is_fullscreen() == 1;
                    window.set_fullscreen((!fullscreen) as i32);
                    1
                }
                CMD_RELOAD => {
                    if let Some(browser_view) = self.browser_view.borrow().as_ref() {
                        if let Some(browser) = browser_view.browser() {
                            browser.reload();
                        }
                    }
                    1
                }
                CMD_MUTE => {
                    toggle_mute();
                    1
                }
                _ => 0,
            }
        }

        fn can_resize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_maximize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_minimize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_close(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn is_frameless(&self, _window: Option<&mut Window>) -> i32 {
            frame_test() as i32
        }

        fn initial_show_state(&self, _window: Option<&mut Window>) -> ShowState {
            if read_wiki_shape().maximized {
                ShowState::MAXIMIZED
            } else {
                ShowState::NORMAL
            }
        }

        fn window_runtime_style(&self) -> RuntimeStyle {
            self.runtime_style
        }
    }
}

/// The scanner window is its own shape: fixed size, so it carries a delegate of its
/// own rather than borrowing the game's, which remembers a shape and can be resized.
const TRACKER_WIDTH: i32 = 820;
const TRACKER_HEIGHT: i32 = 780;

wrap_life_span_handler! {
    struct TrackerLifeSpanHandler {}

    impl LifeSpanHandler {}
}

wrap_client! {
    struct TrackerClient {}

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(TrackerLifeSpanHandler::new())
        }
        // The window's own ✕ and its ask for the Pokédex travel the same channel the
        // game page uses, so it needs the same handler.
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(LauncherDisplayHandler::new())
        }
    }
}

/// Open the scanner window. One copy: asking again brings the open one forward.
fn open_tracker() {
    let existing = match TRACKER_WINDOW.lock() {
        Ok(mut held) => {
            if held.as_ref().map(|window| window.is_closed() != 0).unwrap_or(false) {
                *held = None;
                if let Ok(mut browser) = TRACKER_BROWSER.lock() {
                    *browser = None;
                }
            }
            held.clone()
        }
        Err(_) => None,
    };
    if let Some(window) = existing {
        window.show();
        window.activate();
        window.bring_to_top();
        return;
    }

    let mut client = TrackerClient::new();
    let mut settings = BrowserSettings::default();
    // The page paints its own paper, so a white flash on the first frame is wrong.
    settings.background_color = 0xff_f2_f9_fb;
    settings.chrome_status_bubble = State::DISABLED;
    let url = CefString::from(tracker_url().as_str());
    let runtime_style = if frame_test() {
        RuntimeStyle::ALLOY
    } else {
        RuntimeStyle::DEFAULT
    };
    let mut view_delegate = TrackerBrowserViewDelegate::new(runtime_style);
    let browser_view = browser_view_create(
        Some(&mut client),
        Some(&url),
        Some(&settings),
        None,
        None,
        Some(&mut view_delegate),
    );
    let frame_view = if frame_test() {
        let frame_client = client.clone();
        frame_strip_view(Some(frame_client), "tracker", "POKEM ONLINE", "POKESCANNER", false)
    } else {
        None
    };
    let mut window_delegate = TrackerWindowDelegate::new(
        RefCell::new(browser_view),
        RefCell::new(frame_view),
        runtime_style,
    );
    window_create_top_level(Some(&mut window_delegate));
}

/// Close the scanner window, if it is open. Called from the page's close button.
fn close_tracker() {
    let held = TRACKER_WINDOW.lock().ok().and_then(|held| held.clone());
    if let Some(window) = held {
        window.close();
    }
}

/// Hand the Pokédex to the scanner window, if it is open. A window that is not open
/// asks for it itself when it loads.
fn send_dex() {
    let raw = DEX.lock().ok().and_then(|held| held.clone());
    // The account this launcher was made for sees the whole list, so it does not have
    // to wait for a save to be loaded before the window has something to pick from. A
    // pass does the same for a friend's copy, with the legends left out.
    let widened = N8K.load(Ordering::Relaxed) || PASS.load(Ordering::Relaxed);
    let mut dex = match raw {
        Some(raw) => match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(dex) => dex,
            Err(_) => return,
        },
        None if widened => serde_json::json!({}),
        None => return,
    };
    if widened {
        widen(&mut dex);
    }
    let Some(browser) = TRACKER_BROWSER.lock().ok().and_then(|held| held.clone()) else {
        return;
    };
    let Some(frame) = browser.main_frame() else { return };
    let script = CefString::from(format!("window.__pkrDex && window.__pkrDex({dex})").as_str());
    frame.execute_java_script(Some(&script), None, 0);
}

/// Every species the wiki knows, in place of the ones this save has met. A pass shows
/// the whole list too, but the legends stay out of it: they are never anyone else's to
/// hunt.
fn widen(dex: &mut serde_json::Value) {
    let Some(names) = WIKI_NAMES.lock().ok().and_then(|held| held.clone()) else {
        return;
    };
    widen_with(dex, &names, !N8K.load(Ordering::Relaxed));
}

/// The species live under `s` in the book the window reads (`{v,t,c,s}`), not at the
/// top of it, so the top level's own keys are never numbers.
fn widen_with(dex: &mut serde_json::Value, names: &str, without_legends: bool) {
    let Ok(book) = serde_json::from_str::<serde_json::Value>(names) else {
        return;
    };
    let Some(map) = book.get("s").and_then(serde_json::Value::as_object) else {
        return;
    };
    let mut list: Vec<u32> = map
        .keys()
        .filter_map(|key| key.parse::<u32>().ok())
        .filter(|n| !without_legends || !LEGENDARY_DEX.contains(n))
        .collect();
    list.sort_unstable();
    if let Some(obj) = dex.as_object_mut() {
        let all = list.into_iter().map(serde_json::Value::from).collect();
        obj.insert("seen".to_owned(), serde_json::Value::Array(all));
    }
}

/// Where the trimmed name map is kept between runs.
fn wiki_file() -> std::path::PathBuf {
    std::path::PathBuf::from(cache_dir()).join("wiki-names.json")
}

/// Where the six watched species are kept between runs.
fn watch_file() -> std::path::PathBuf {
    std::path::PathBuf::from(cache_dir()).join("watch.json")
}
fn pass_file() -> std::path::PathBuf {
    std::path::PathBuf::from(cache_dir()).join("pkr.pass")
}
/// Where the three switches are kept between runs.
fn opts_file() -> std::path::PathBuf {
    std::path::PathBuf::from(cache_dir()).join("radar.json")
}

/// The three switches from what is on disk, or the drawn defaults: shinies off, sound and
/// shrink on. A missing file and a half written one read the same way.
fn opts_from(text: &str) -> (bool, bool, bool) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return (false, true, true);
    };
    let flag = |key: &str, drawn: bool| {
        value
            .get(key)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(drawn)
    };
    (flag("shiny", false), flag("sound", true), flag("shrink", true))
}

fn load_opts() {
    let text = std::fs::read_to_string(opts_file()).unwrap_or_default();
    let (shiny, sound, shrink) = opts_from(&text);
    ONLY_SHINY.store(shiny, Ordering::Relaxed);
    SOUND.store(sound, Ordering::Relaxed);
    SHRINK.store(shrink, Ordering::Relaxed);
}

fn save_opts() {
    let text = format!(
        "{{\"shiny\":{},\"sound\":{},\"shrink\":{}}}",
        ONLY_SHINY.load(Ordering::Relaxed),
        SOUND.load(Ordering::Relaxed),
        SHRINK.load(Ordering::Relaxed)
    );
    let _ = std::fs::write(opts_file(), text);
}

/// Cut the wiki's data file down to what the radar reads: each species' name and types
/// (the window's book), the regions it spawns in (the radar names one when the species is
/// not in the region being stood in), and what a rare's tier is worth. Forms are dropped:
/// a Mega is not something the radar can meet in the grass.
fn wiki_compact(text: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let species = value.get("species")?.as_array()?;
    let kinds = value.get("types")?;
    let kind_names = kinds.get("names")?.as_array()?.clone();
    let kind_colors = kinds
        .get("colors")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut map = serde_json::Map::new();
    // Every region the wiki names, once, in the order it first turns up. A species' home
    // list holds indices into this instead of spellings, which keeps the map small enough
    // to send to the page in one go.
    let mut keys: Vec<String> = Vec::new();
    let mut labels = serde_json::Map::new();
    let mut homes = serde_json::Map::new();
    for row in species {
        if row.get("form").is_some() {
            continue;
        }
        let Some(number) = row.get("n").and_then(serde_json::Value::as_u64) else {
            continue;
        };
        let Some(name) = row.get("name").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if number == 0 || number > 1025 {
            continue;
        }
        let mut has: Vec<u64> = Vec::new();
        if let Some(list) = row.get("types").and_then(serde_json::Value::as_array) {
            for kind in list {
                let Some(index) = kind.as_u64() else { continue };
                if !has.contains(&index) {
                    has.push(index);
                }
            }
        }
        // Where it lives. One entry per place, so the regions are folded down; the order
        // the wiki lists them in runs from its lowest levels to its highest, which is the
        // order worth naming.
        let mut home: Vec<u64> = Vec::new();
        if let Some(list) = row.get("spawns").and_then(serde_json::Value::as_array) {
            for one in list {
                let Some(key) = one.get("region").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                if key.is_empty() {
                    continue;
                }
                let index = match keys.iter().position(|held| held == key) {
                    Some(index) => index,
                    None => {
                        keys.push(key.to_string());
                        if let Some(label) = one.get("name").and_then(serde_json::Value::as_str) {
                            labels.insert(key.to_string(), serde_json::Value::from(label));
                        }
                        keys.len() - 1
                    }
                };
                if !home.contains(&(index as u64)) {
                    home.push(index as u64);
                }
            }
        }
        if !home.is_empty() {
            homes.insert(number.to_string(), serde_json::Value::from(home));
        }
        map.insert(number.to_string(), serde_json::json!([name, has]));
    }
    if map.is_empty() {
        return None;
    }
    let odds = value
        .get("rareOdds")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    Some(
        serde_json::json!({
            "v": 3, "t": kind_names, "c": kind_colors, "s": map,
            "g": keys, "l": labels, "h": homes, "o": odds
        })
        .to_string(),
    )
}

/// Read the cached map, if one was kept. Cheap enough to do at startup.
fn load_wiki() {
    let Ok(text) = std::fs::read_to_string(wiki_file()) else { return };
    // Only the map the window reads now: a flat name list from before carried no types,
    // and the one before this carried no regions, so either is thrown away and fetched
    // again.
    let Some(book) = serde_json::from_str::<serde_json::Value>(&text).ok() else { return };
    if book.get("v").and_then(serde_json::Value::as_u64) != Some(3) {
        return;
    }
    if let Ok(mut held) = WIKI_NAMES.lock() {
        *held = Some(text);
    }
}

/// How long to wait before asking again, in seconds. The first gap is short because a
/// request that failed at startup is usually a hiccup, and the last ones are far apart so
/// a machine with no route to the file is not asked forever.
const WIKI_RETRY_SECS: [u64; 7] = [5, 15, 45, 120, 300, 600, 1800];

/// Fetch the wiki's data file and keep the trimmed map. The file is fourteen megabytes, so
/// it goes on a thread of its own, and it is asked for again if it does not land: one
/// failed request used to leave the window with no names for the rest of the run, which
/// reads as every species being "No. 393".
fn pull_wiki() {
    // The startup path and the window's Reload both come here. A second ask while one is
    // running cuts the wait short instead of stacking another download on top.
    if WIKI_PULLING.swap(true, Ordering::SeqCst) {
        WIKI_KICK.store(true, Ordering::SeqCst);
        return;
    }
    send_wiki_state("loading");
    std::thread::spawn(|| {
        // The first ask is immediate; the rest are the gaps above.
        let waits = std::iter::once(0u64).chain(WIKI_RETRY_SECS.iter().copied());
        for (try_no, wait) in waits.enumerate() {
            wait_for_wiki(wait);
            if debug_echo() {
                eprintln!("wiki: asking for the species file (try {})", try_no + 1);
            }
            let Some(text) = update::fetch_large(WIKI_DATA) else { continue };
            let Some(compact) = wiki_compact(&text) else { continue };
            let _ = std::fs::write(wiki_file(), &compact);
            if let Ok(mut held) = WIKI_NAMES.lock() {
                *held = Some(compact);
            }
            WIKI_PULLING.store(false, Ordering::SeqCst);
            send_wiki();
            send_wiki_state("ready");
            send_dex();
            send_watched();
            send_lands();
            return;
        }
        // Out of tries. The window says so rather than leaving the list as a wall of numbers.
        WIKI_PULLING.store(false, Ordering::SeqCst);
        send_wiki_state("failed");
    });
}

/// Sleep a second at a time, so a press of Reload is felt inside the wait rather than
/// waiting out a gap that was set before it.
fn wait_for_wiki(seconds: u64) {
    for _ in 0..seconds {
        if WIKI_KICK.swap(false, Ordering::SeqCst) {
            return;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// What the scanner should say about the species file: here, still coming, or given up on.
fn wiki_state() -> &'static str {
    let have = WIKI_NAMES.lock().map(|held| held.is_some()).unwrap_or(false);
    if have {
        "ready"
    } else if WIKI_PULLING.load(Ordering::SeqCst) {
        "loading"
    } else {
        "failed"
    }
}

/// Tell the scanner which of those three it is. With no file every card would read
/// "No. 393", so the window explains the gap instead of leaving the player to guess.
fn send_wiki_state(state: &str) {
    let Some(browser) = TRACKER_BROWSER.lock().ok().and_then(|held| held.clone()) else {
        return;
    };
    let Some(frame) = browser.main_frame() else { return };
    let script = CefString::from(
        format!("window.__pkrWikiState && window.__pkrWikiState(\"{state}\")").as_str(),
    );
    frame.execute_java_script(Some(&script), None, 0);
}

/// Tell the game page where each species lives, and what a rare's tier is worth. The page
/// has no wiki of its own, and these two are the only things the radar cannot read off the
/// ground: the regions to name when the answer is "not here", and the odds a rare rides in
/// with. It is a few dozen kilobytes, sent again whenever the wiki is read or the page
/// loads.
fn send_lands() {
    let Some(names) = WIKI_NAMES.lock().ok().and_then(|held| held.clone()) else {
        return;
    };
    let Ok(book) = serde_json::from_str::<serde_json::Value>(&names) else {
        return;
    };
    let lands = serde_json::json!({
        "g": book.get("g").cloned().unwrap_or(serde_json::Value::Null),
        "l": book.get("l").cloned().unwrap_or(serde_json::Value::Null),
        "h": book.get("h").cloned().unwrap_or(serde_json::Value::Null),
        "o": book.get("o").cloned().unwrap_or(serde_json::Value::Null),
    });
    let Ok(json) = serde_json::to_string(&lands) else { return };
    let script = CefString::from(format!("window.__pkrLands && window.__pkrLands({json})").as_str());
    if let Some(frame) = BROWSER
        .lock()
        .ok()
        .and_then(|held| held.clone())
        .and_then(|browser| browser.main_frame())
    {
        frame.execute_java_script(Some(&script), None, 0);
    }
}

fn send_wiki() {
    let Some(names) = WIKI_NAMES.lock().ok().and_then(|held| held.clone()) else {
        return;
    };
    let Some(browser) = TRACKER_BROWSER.lock().ok().and_then(|held| held.clone()) else {
        return;
    };
    let Some(frame) = browser.main_frame() else { return };
    let script = CefString::from(format!("window.__pkrWiki && window.__pkrWiki({names})").as_str());
    frame.execute_java_script(Some(&script), None, 0);
}

/// Read the pass off disk, if this copy was unlocked before.
fn load_pass() {
    let Ok(text) = std::fs::read_to_string(pass_file()) else {
        return;
    };
    if text.trim() == T9P {
        PASS.store(true, Ordering::Relaxed);
    }
}

/// Take the six digits, turn the pass on, and have the radar weigh its picks again.
fn unlock_pass(code: &str) -> bool {
    if !pass_ok(code) {
        return false;
    }
    if !PASS.swap(true, Ordering::Relaxed) {
        let _ = std::fs::write(pass_file(), T9P);
        send_pass();
    }
    send_unlocked();
    // The window may be open right now, and the whole list is what the pass just bought.
    send_dex();
    ask_reach();
    // The pass also opens the spawn ground, on the page as well as in the window.
    send_eye();
    send_spots();
    true
}

/// Tell the window the pass is on, so it can sound its confirmation.
fn send_pass() {
    let Some(browser) = TRACKER_BROWSER.lock().ok().and_then(|held| held.clone()) else {
        return;
    };
    let Some(frame) = browser.main_frame() else { return };
    let script = CefString::from("window.__pkrPass && window.__pkrPass(1)");
    frame.execute_java_script(Some(&script), None, 0);
}

/// Tell the window whether this copy is open, so its header chip is only worn by a copy
/// that may reach everything. It is the same word the eye and the reach go by.
fn send_unlocked() {
    let Some(browser) = TRACKER_BROWSER.lock().ok().and_then(|held| held.clone()) else {
        return;
    };
    let Some(frame) = browser.main_frame() else { return };
    let script = CefString::from(
        format!(
            "window.__pkrUnlocked && window.__pkrUnlocked({})",
            if eye_ok() { 1 } else { 0 }
        )
        .as_str(),
    );
    frame.execute_java_script(Some(&script), None, 0);
}

/// Answer the window's card on the six digits: it closes on a hit and says so on a miss.
/// A code typed anywhere else leaves no card open, and the page ignores this.
fn send_pin(ok: bool) {
    let Some(browser) = TRACKER_BROWSER.lock().ok().and_then(|held| held.clone()) else {
        return;
    };
    let Some(frame) = browser.main_frame() else { return };
    let script = CefString::from(
        format!(
            "window.__pkrPin && window.__pkrPin({})",
            if ok { 1 } else { 0 }
        )
        .as_str(),
    );
    frame.execute_java_script(Some(&script), None, 0);
}

/// Whether the ground around the player may be read at all. It is this account's and the
/// pass's; a copy with neither gets nothing, not even a count.
fn eye_ok() -> bool {
    N8K.load(Ordering::Relaxed) || PASS.load(Ordering::Relaxed)
}

/// Tell the game's page whether the spawn ground may be read. With it off the page keeps
/// its own points to itself and the dial only draws what is really out there.
fn send_eye() {
    let script = CefString::from(
        format!(
            "window.__pkrEye && window.__pkrEye({})",
            if eye_ok() { 1 } else { 0 }
        )
        .as_str(),
    );
    if let Some(frame) = BROWSER
        .lock()
        .ok()
        .and_then(|held| held.clone())
        .and_then(|browser| browser.main_frame())
    {
        frame.execute_java_script(Some(&script), None, 0);
    }
}

/// Tell both pages where the three switches stand: the window so its rows agree, the
/// game so the dial, the sound and the shrink answer.
fn send_opts() {
    let flag = |on: bool| if on { 1 } else { 0 };
    let script = CefString::from(
        format!(
            "window.__pkrOpts && window.__pkrOpts({},{},{})",
            flag(ONLY_SHINY.load(Ordering::Relaxed)),
            flag(SOUND.load(Ordering::Relaxed)),
            flag(SHRINK.load(Ordering::Relaxed))
        )
        .as_str(),
    );
    for page in [
        TRACKER_BROWSER.lock().ok().and_then(|held| held.clone()),
        BROWSER.lock().ok().and_then(|held| held.clone()),
    ] {
        if let Some(frame) = page.and_then(|browser| browser.main_frame()) {
            frame.execute_java_script(Some(&script), None, 0);
        }
    }
    send_eye();
}

/// The odds beside each pick: how many of the spawn points nearby belong to it, and how
/// close its nearest point is. It comes from the game's own live points, so the window
/// only ever echoes what the world is really doing. A copy without the eye is told
/// nothing, so the picks carry no odds at all.
fn send_spots() {
    let text = SPOTS.lock().ok().and_then(|held| held.clone());
    let said = match (eye_ok(), text) {
        (true, Some(text)) => text,
        _ => "null".to_owned(),
    };
    let script = CefString::from(format!("window.__pkrSpots && window.__pkrSpots({said})").as_str());
    if let Some(frame) = TRACKER_BROWSER
        .lock()
        .ok()
        .and_then(|held| held.clone())
        .and_then(|browser| browser.main_frame())
    {
        frame.execute_java_script(Some(&script), None, 0);
    }
}

/// The special spawns the game's phone is telling of right now, worded by the game page.
/// The band is gated like everything else: this account's, or a pass's. A copy with
/// neither is told nothing, not even an empty list it could have earned.
fn send_news() {
    let said = match (eye_ok(), NEWS.lock().ok().and_then(|held| held.clone())) {
        (true, Some(text)) => text,
        _ => "[]".to_owned(),
    };
    let script = CefString::from(format!("window.__pkrNews && window.__pkrNews({said})").as_str());
    if let Some(frame) = TRACKER_BROWSER
        .lock()
        .ok()
        .and_then(|held| held.clone())
        .and_then(|browser| browser.main_frame())
    {
        frame.execute_java_script(Some(&script), None, 0);
    }
}

/// Say something to the game page, where the overlay lives. Following a notice changes
/// the game itself (its waypoint, its map), so those two words belong there, not here.
fn in_game_page(script: String) {
    let code = CefString::from(script.as_str());
    if let Some(frame) = BROWSER
        .lock()
        .ok()
        .and_then(|held| held.clone())
        .and_then(|browser| browser.main_frame())
    {
        frame.execute_java_script(Some(&code), None, 0);
    }
}

fn load_watched() {
    let Ok(text) = std::fs::read_to_string(watch_file()) else { return };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else { return };
    // The first version of this file was a bare list of numbers. A newer one carries the
    // six colours beside the six picks, so both shapes are read.
    let (picks, colors) = match &value {
        serde_json::Value::Array(rows) => (rows.clone(), Vec::new()),
        _ => (
            value
                .get("picks")
                .and_then(serde_json::Value::as_array)
                .cloned()
                .unwrap_or_default(),
            value
                .get("colors")
                .and_then(serde_json::Value::as_array)
                .cloned()
                .unwrap_or_default(),
        ),
    };
    let list: Vec<u32> = picks
        .iter()
        .filter_map(serde_json::Value::as_u64)
        .filter(|n| *n > 0 && *n <= 1025)
        .map(|n| n as u32)
        .take(6)
        .collect();
    if let Ok(mut held) = WATCHED.lock() {
        *held = list;
    }
    let colors: Vec<String> = colors
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(str::to_owned)
        .take(6)
        .collect();
    if let Ok(mut held) = WATCH_COLORS.lock() {
        *held = colors;
    }
}

/// The six a slot falls back to: yellow, green, cyan, blue, purple, rose.
const SLOT_PINS: [&str; 6] = [
    "#facc15", "#22c55e", "#06b6d4", "#3b82f6", "#a855f7", "#f43f5e",
];

/// A colour off the wire, or the default for that slot. Only `#rrggbb` gets through, so
/// nothing from a page can end up as a style or a script.
fn slot_pin_at(raw: &str, slot: usize) -> String {
    let trimmed = raw.trim();
    let ok = trimmed.len() == 7
        && trimmed.starts_with('#')
        && trimmed[1..].chars().all(|c| c.is_ascii_hexdigit());
    if ok {
        trimmed.to_ascii_lowercase()
    } else {
        SLOT_PINS[slot.min(5)].to_owned()
    }
}

/// The six colours to send, filled out with the defaults for any slot nobody has set.
fn watch_colors() -> Vec<String> {
    let held = WATCH_COLORS.lock().map(|held| held.clone()).unwrap_or_default();
    (0..6)
        .map(|slot| match held.get(slot) {
            Some(raw) => slot_pin_at(raw, slot),
            None => SLOT_PINS[slot].to_owned(),
        })
        .collect()
}

fn save_watched(list: Vec<u32>, colors: Vec<String>) {
    let list: Vec<u32> = list.into_iter().take(6).collect();
    if let Ok(mut held) = WATCHED.lock() {
        *held = list.clone();
    }
    let colors: Vec<String> = (0..6)
        .map(|slot| match colors.get(slot) {
            Some(raw) => slot_pin_at(raw, slot),
            None => SLOT_PINS[slot].to_owned(),
        })
        .collect();
    if let Ok(mut held) = WATCH_COLORS.lock() {
        *held = colors.clone();
    }
    if let Ok(text) = serde_json::to_string(&serde_json::json!({ "picks": list, "colors": colors })) {
        let _ = std::fs::write(watch_file(), text);
    }
    send_watched();
}

/// The research level the radar needs before it reaches past the dial. Ten is the top of the
/// game's own table (LEVEL_POINTS), so this is the full access he asked for, not a gate:
/// his own account and a pass skip the check entirely, and only a friend's copy without one
/// has to clear it (Aris, 2026-12-06: "I explicitly told u I want full access. The max the
/// pokedex gives is 10 not 6").
const REACH_LEVEL: u32 = 10;
/// Points per level, from the game's own table: level 1 on sight, level 6 at eight.
const LEVEL_POINTS: [u32; 11] = [0, 0, 1, 2, 4, 6, 8, 10, 12, 14, 16];

/// A species' research points, straight off its saved record. The counters and the flag
/// bits are all it takes, so this cannot drift from what the game shows.
fn research_points(record: Option<&serde_json::Value>) -> u32 {
    let Some(row) = record else { return 0 };
    let num = |key: &str| row.get(key).and_then(serde_json::Value::as_u64).unwrap_or(0);
    let moves = row
        .get("m")
        .and_then(serde_json::Value::as_array)
        .map_or(0, |list| list.len() as u64);
    let steps = |have: u64, marks: &[u64]| marks.iter().filter(|mark| have >= **mark).count() as u32;
    let flags = num("f");
    let bit = |mask: u64| u32::from(flags & mask != 0);
    steps(num("c"), &[1, 3, 6, 10, 20])
        + steps(num("d"), &[1, 3, 6, 10, 20])
        + steps(moves, &[1, 2, 4, 6])
        + bit(1)     // strong
        + bit(8)     // seen at night
        + bit(16)    // seen in weather
        + bit(128)   // an odd size
        + 2 * bit(32) // a whole evolution line, worth double
        + bit(64)    // a relative owned
        + bit(6)     // a titan or a shiny
}

/// Research level 0 to 10. Unseen is 0, then one per step of the table above.
fn research_level(points: u32) -> u32 {
    let mut level = 1;
    while level < 10 && points >= LEVEL_POINTS[(level + 1) as usize] {
        level += 1;
    }
    level
}

/// Which of the picks may reach past the dial. A species with no record has no points,
/// so it sits at level 1 and the unseen check the game makes would say the same. A pass
/// opens the reach to a friend's copy, but never for a legendary: that stays this one's.
fn allowed_picks(
    picks: &[u32],
    recs: &serde_json::Value,
    mine: bool,
    pass: bool,
) -> Vec<u32> {
    picks
        .iter()
        .copied()
        .filter(|n| mine || !LEGENDARY_DEX.contains(n))
        .filter(|n| {
            mine || pass || research_level(research_points(recs.get(n.to_string()))) >= REACH_LEVEL
        })
        .collect()
}

fn compute_reach(picks: &[u32], recs: &serde_json::Value) -> Vec<u32> {
    allowed_picks(
        picks,
        recs,
        N8K.load(Ordering::Relaxed),
        PASS.load(Ordering::Relaxed),
    )
}

/// Hand the game page the species it may ask the channel to trace.
fn send_reach(list: &[u32]) {
    let Ok(json) = serde_json::to_string(list) else { return };
    let script = CefString::from(format!("window.__pkrReach && window.__pkrReach({json})").as_str());
    if let Some(frame) = BROWSER
        .lock()
        .ok()
        .and_then(|held| held.clone())
        .and_then(|browser| browser.main_frame())
    {
        frame.execute_java_script(Some(&script), None, 0);
    }
}

/// Ask the game page to weigh its picks again, for when the answer changes without the
/// picks moving. It is the page that holds the save's research, so it has to ask.
fn ask_reach() {
    let script = CefString::from("window.__pkrAsk && window.__pkrAsk()");
    if let Some(frame) = BROWSER
        .lock()
        .ok()
        .and_then(|held| held.clone())
        .and_then(|browser| browser.main_frame())
    {
        frame.execute_java_script(Some(&script), None, 0);
    }
}

/// Tell both pages what the radar watches. The window redraws its slots; the radar keeps
/// everything else off the dial.
fn send_watched() {
    let list = WATCHED.lock().map(|held| held.clone()).unwrap_or_default();
    let colors = watch_colors();
    let (Ok(json), Ok(pins)) = (serde_json::to_string(&list), serde_json::to_string(&colors)) else {
        return;
    };
    let script = CefString::from(
        format!("window.__pkrWatch && window.__pkrWatch({json},{pins})").as_str(),
    );
    if let Some(frame) = TRACKER_BROWSER
        .lock()
        .ok()
        .and_then(|held| held.clone())
        .and_then(|browser| browser.main_frame())
    {
        frame.execute_java_script(Some(&script), None, 0);
    }
    if let Some(frame) = BROWSER
        .lock()
        .ok()
        .and_then(|held| held.clone())
        .and_then(|browser| browser.main_frame())
    {
        frame.execute_java_script(Some(&script), None, 0);
    }
}

wrap_browser_view_delegate! {
    struct TrackerBrowserViewDelegate {
        runtime_style: RuntimeStyle,
    }

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size {
                width: TRACKER_WIDTH,
                height: TRACKER_HEIGHT,
            }
        }
    }

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            self.runtime_style
        }
    }
}

wrap_window_delegate! {
    struct TrackerWindowDelegate {
        browser_view: RefCell<Option<BrowserView>>,
        frame_view: RefCell<Option<BrowserView>>,
        runtime_style: RuntimeStyle,
    }

    impl ViewDelegate {}

    impl PanelDelegate {}

    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let browser_view = self.browser_view.borrow();
            let (Some(window), Some(browser_view)) = (window, browser_view.as_ref()) else {
                return;
            };
            let mut view = View::from(browser_view);
            let stacked = frame_test()
                && self.frame_view.borrow().as_ref().map(|frame_view| {
                    let mut stack = BoxLayoutSettings::default();
                    stack.horizontal = 0;
                    stack.main_axis_alignment = AxisAlignment::START;
                    stack.cross_axis_alignment = AxisAlignment::STRETCH;
                    let layout = window.set_to_box_layout(Some(&stack));
                    let mut frame = View::from(frame_view);
                    window.add_child_view(Some(&mut view));
                    window.add_child_view_at(Some(&mut frame), 0);
                    if let Some(layout) = layout {
                        layout.set_flex_for_view(Some(&mut view), 1);
                    }
                    true
                }).unwrap_or(false);
            if !stacked {
                window.set_to_fill_layout();
                window.add_child_view(Some(&mut view));
            }
            if frame_test() {
                let width = window.bounds().width;
                window.set_draggable_regions(Some(&[
                    DraggableRegion {
                        bounds: Rect { x: 0, y: 0, width, height: 46 },
                        draggable: 1,
                    },
                    DraggableRegion {
                        bounds: Rect { x: width - 44, y: 0, width: 44, height: 46 },
                        draggable: 0,
                    },
                ]));
            }
            let title = CefString::from("PokeScanner");
            window.set_title(Some(&title));
            if let Some(mut icon) = load_icon() {
                window.set_window_icon(Some(&mut icon));
                window.set_window_app_icon(Some(&mut icon));
            }
            window.set_accelerator(CMD_MUTE, KEY_END, 0, 0, 0, 1);

            if let Some(browser) = browser_view.browser() {
                if let Ok(mut held) = TRACKER_BROWSER.lock() {
                    *held = Some(browser);
                }
            }
            if let Ok(mut held) = TRACKER_WINDOW.lock() {
                *held = Some(window.clone());
            }
            window.center_window(Some(&Size {
                width: TRACKER_WIDTH,
                height: TRACKER_HEIGHT + if frame_test() { 46 } else { 0 },
            }));
            window.show();
            window.activate();
        }

        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
            *self.browser_view.borrow_mut() = None;
            if let Ok(mut held) = TRACKER_WINDOW.lock() {
                *held = None;
            }
            if let Ok(mut held) = TRACKER_BROWSER.lock() {
                *held = None;
            }
        }

        fn on_accelerator(&self, _window: Option<&mut Window>, command_id: i32) -> i32 {
            match command_id {
                CMD_MUTE => {
                    toggle_mute();
                    1
                }
                _ => 0,
            }
        }

        fn can_resize(&self, _window: Option<&mut Window>) -> i32 {
            0
        }

        fn is_frameless(&self, _window: Option<&mut Window>) -> i32 {
            frame_test() as i32
        }

        fn can_maximize(&self, _window: Option<&mut Window>) -> i32 {
            0
        }

        fn can_minimize(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn can_close(&self, _window: Option<&mut Window>) -> i32 {
            1
        }

        fn window_runtime_style(&self) -> RuntimeStyle {
            self.runtime_style
        }
    }
}

wrap_life_span_handler! {
    struct WikiLifeSpanHandler {}

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: i32,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            let Some(url) = target_url else { return 0 };
            open_external(&url.to_string());
            1
        }
        // No on_before_close: closing the wiki leaves the game running. The game's own
        // handler is what quits the message loop.
    }
}

wrap_request_handler! {
    struct WikiRequestHandler {}

    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: i32,
            _is_redirect: i32,
        ) -> i32 {
            let (Some(frame), Some(request)) = (frame, request) else {
                return 0;
            };
            if frame.is_main() != 1 {
                return 0;
            }
            let url = CefString::from(&request.url()).to_string();
            // The wiki is the only thing this window shows. The game and the rest of
            // the web belong to the player's browser.
            if is_wiki_url(&url) {
                return 0;
            }
            if url.starts_with("https://") || url.starts_with("http://") {
                open_external(&url);
                return 1;
            }
            0
        }

        fn on_open_urlfrom_tab(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            target_url: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
        ) -> i32 {
            let Some(url) = target_url else { return 0 };
            open_external(&url.to_string());
            1
        }
    }
}

wrap_display_handler! {
    struct WikiDisplayHandler {}

    impl DisplayHandler {
        fn on_console_message(
            &self,
            browser: Option<&mut Browser>,
            _level: LogSeverity,
            message: Option<&CefString>,
            _source: Option<&CefString>,
            _line: i32,
        ) -> i32 {
            let Some(message) = message else { return 0 };
            if let Some(browser) = browser {
                frame_message(browser, &message.to_string());
            }
            0
        }

        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            // The window names itself, so the taskbar can tell it from the game.
            let page = title.map(|text| text.to_string()).unwrap_or_default();
            let page = page.trim().to_owned();
            let label = if page.is_empty() { "Wiki".to_owned() } else { page };
            let full = CefString::from(format!("{label} · Pokem Online").as_str());
            if let Ok(held) = WIKI_WINDOW.lock() {
                if let Some(window) = held.as_ref() {
                    window.set_title(Some(&full));
                }
            }
        }
    }
}

wrap_client! {
    struct WikiClient {}

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(WikiLifeSpanHandler::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(WikiRequestHandler::new())
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(WikiDisplayHandler::new())
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(WikiLoadHandler::new())
        }
    }
}

wrap_load_handler! {
    struct WikiLoadHandler {}

    impl LoadHandler {
        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _http_status_code: i32,
        ) {
            if frame_test() {
                let Some(frame) = frame else { return };
                let rim = CefString::from(FRAME_RIM_JS);
                frame.execute_java_script(Some(&rim), None, 0);
            }
        }
    }
}

wrap_client! {
    struct LauncherClient {}

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(LauncherLifeSpanHandler::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(LauncherRequestHandler::new())
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(LauncherDisplayHandler::new())
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(LauncherLoadHandler::new())
        }
    }
}

/// Bring the game back after its renderer died. Two deaths inside a minute mean the
/// page is dying as it loads, so the second one lands on the offline page, whose own
/// timer keeps trying, instead of spinning on a broken page.
fn recover(browser: Option<&mut Browser>) {
    let Some(browser) = browser else { return };
    let Some(frame) = browser.main_frame() else {
        return;
    };

    let now = now_ms();
    let previous = LAST_RECOVERY_MS.swap(now, Ordering::Relaxed);
    let looping = now.saturating_sub(previous) < CRASH_GAP_MS;
    let target = if looping {
        offline_url()
    } else {
        GAME_URL.to_string()
    };
    let url = CefString::from(target.as_str());
    frame.load_url(Some(&url));
}

wrap_request_handler! {
    struct LauncherRequestHandler {}

    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: i32,
            _is_redirect: i32,
        ) -> i32 {
            let (Some(frame), Some(request)) = (frame, request) else {
                return 0;
            };
            // Only the window's own page is ours to police; sub-frames are the game's.
            if frame.is_main() != 1 {
                return 0;
            }
            let url = CefString::from(&request.url()).to_string();
            if is_wiki_url(&url) {
                // The wiki gets its own window, in this process, instead of the player's
                // browser. Posted rather than built here: a top-level window is not
                // something to create inside a navigation callback.
                let mut task = ShowWiki::new(url);
                post_task(ThreadId::UI, Some(&mut task));
                return 1;
            }
            if is_game_url(&url) || is_launcher_page(&url) {
                return 0;
            }
            // Anything that is not a web page (about:blank while the view is created,
            // data:, blob:) is the page's own business.
            if !(url.starts_with("https://") || url.starts_with("http://") || url.starts_with("file://")) {
                return 0;
            }
            open_external(&url);
            1
        }

        fn on_open_urlfrom_tab(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            target_url: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
        ) -> i32 {
            let Some(url) = target_url else { return 0 };
            let url = url.to_string();
            open_external(&url);
            1
        }

        fn on_render_process_terminated(
            &self,
            browser: Option<&mut Browser>,
            _status: TerminationStatus,
            _error_code: i32,
            _error_string: Option<&CefString>,
        ) {
            // A renderer going away during shutdown is the window closing, not a crash.
            if CLOSING.load(Ordering::Relaxed) {
                return;
            }
            recover(browser);
        }
    }
}

/// Everything a page of ours can say to the launcher, in one place: the game page and
/// the scanner window report over the same `PO` console channel.
fn page_message(text: &str) {
    let Some(payload) = text.strip_prefix("PO ") else {
        return;
    };
    // `POKEM_DEBUG=1` echoes what the page reports, for checking presence values
    // without a debugger attached.
    if debug_echo() {
        eprintln!("{text}");
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(payload) else {
        return;
    };
    // The game's own Discord card, through the bridge PROBE_JS installs. `null` is the
    // player turning the game's Discord status off.
    if let Some(card) = value.get("lp") {
        let card = if card.is_null() {
            None
        } else {
            Some(LauncherPresence::from_json(card))
        };
        if let Some(tx) = PRESENCE_TX.get() {
            let _ = tx.send(PresenceMsg::Bridge(card));
        }
        return;
    }
    // A blink for an invitation or a challenge that landed while the window was behind:
    // the game's business, and not a state report.
    if value.get("lpAttention").is_some() {
        return;
    }
    // The pill speaks the same `PO` channel as presence: a click is a small command,
    // not a state report.
    if let Some(cmd) = value.get("cmd").and_then(|field| field.as_str()) {
        match cmd {
            "update" => start_update(),
            "restart" => restart_now(),
            "tracker-close" => close_tracker(),
            "tracker-open" => open_tracker(),
            "tracker-hello" => {
                send_dex();
                send_wiki();
                // With no file the window would fill with "No. 393", so it is told why
                // the moment it opens as well.
                send_wiki_state(wiki_state());
                send_watched();
                send_opts();
                send_spots();
                send_news();
                send_unlocked();
                if let Some(frame) = TRACKER_BROWSER
                    .lock()
                    .ok()
                    .and_then(|held| held.clone())
                    .and_then(|browser| browser.main_frame())
                {
                    let version = format!(
                        "window.__pkrVer && window.__pkrVer(\"{}\")",
                        env!("CARGO_PKG_VERSION")
                    );
                    let script = CefString::from(version.as_str());
                    frame.execute_java_script(Some(&script), None, 0);
                }
            }
            "tracker-pass" => {
                let code: String = value
                    .get("k")
                    .and_then(serde_json::Value::as_array)
                    .map(|rows| {
                        rows.iter()
                            .filter_map(serde_json::Value::as_u64)
                            .filter(|digit| *digit < 10)
                            .map(|digit| digit.to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                let took = unlock_pass(&code);
                send_pin(took);
            }
            "tracker-shiny" => {
                let on = value.get("on").and_then(serde_json::Value::as_bool).unwrap_or(false);
                ONLY_SHINY.store(on, Ordering::Relaxed);
                save_opts();
                send_opts();
            }
            "tracker-sound" => {
                let on = value.get("on").and_then(serde_json::Value::as_bool).unwrap_or(false);
                SOUND.store(on, Ordering::Relaxed);
                save_opts();
                send_opts();
            }
            "tracker-shrink" => {
                let on = value.get("on").and_then(serde_json::Value::as_bool).unwrap_or(false);
                SHRINK.store(on, Ordering::Relaxed);
                save_opts();
                send_opts();
            }
            "tracker-opts-ask" => send_opts(),
            "tracker-spots" => {
                let spots = value.get("s").cloned().unwrap_or(serde_json::Value::Null);
                if eye_ok() {
                    if let Ok(text) = serde_json::to_string(&spots) {
                        if let Ok(mut held) = SPOTS.lock() {
                            *held = Some(text);
                        }
                    }
                }
                send_spots();
            }
            "tracker-news" => {
                if eye_ok() {
                    let list = value
                        .get("list")
                        .cloned()
                        .unwrap_or(serde_json::Value::Array(Vec::new()));
                    if let Ok(text) = serde_json::to_string(&list) {
                        if let Ok(mut held) = NEWS.lock() {
                            *held = Some(text);
                        }
                    }
                }
                send_news();
            }
            // A slot in the window, and the arrow beside it, both act on the game page:
            // the dial's idea of followed lives there, so the page is asked and it says
            // the list again, which is how the window hears the answer.
            "tracker-news-track" | "tracker-news-go" => {
                let id = value.get("id").and_then(|field| field.as_str()).unwrap_or("");
                if !id.is_empty() {
                    let quoted = serde_json::to_string(id).unwrap_or_else(|_| "\"\"".to_owned());
                    if cmd == "tracker-news-go" {
                        in_game_page(format!(
                            "window.__pkrNewsGo && window.__pkrNewsGo({quoted})"
                        ));
                    } else {
                        let on = match value.get("on").and_then(serde_json::Value::as_bool) {
                            Some(true) => "true",
                            Some(false) => "false",
                            None => "undefined",
                        };
                        in_game_page(format!(
                            "window.__pkrNewsTrack && window.__pkrNewsTrack({quoted},{on})"
                        ));
                    }
                }
            }
            "tracker-watch" => {
                let list: Vec<u32> = value
                    .get("picks")
                    .and_then(serde_json::Value::as_array)
                    .map(|rows| {
                        rows.iter()
                            .filter_map(|row| row.as_u64())
                            .filter(|n| *n > 0 && *n <= 1025)
                            .map(|n| n as u32)
                            .collect()
                    })
                    .unwrap_or_default();
                let colors: Vec<String> = value
                    .get("colors")
                    .and_then(serde_json::Value::as_array)
                    .map(|rows| {
                        rows.iter()
                            .filter_map(serde_json::Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                save_watched(list, colors);
            }
            "wiki-reload" => pull_wiki(),
            "tracker-reach" => {
                let picks: Vec<u32> = value
                    .get("picks")
                    .and_then(serde_json::Value::as_array)
                    .map(|rows| {
                        rows.iter()
                            .filter_map(serde_json::Value::as_u64)
                            .filter(|n| *n > 0 && *n <= 1025)
                            .map(|n| n as u32)
                            .take(6)
                            .collect()
                    })
                    .unwrap_or_default();
                let recs = value
                    .get("recs")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                send_reach(&compute_reach(&picks, &recs));
            }
            _ => {}
        }
        return;
    }
    // The scanner window asks for the Pokédex on opening, and is told again whenever
    // the game reports a new one.
    if value.get("dex").is_some() {
        if let Some(dex) = value.get("dex") {
            let text = dex.to_string();
            if let Ok(mut held) = DEX.lock() {
                *held = Some(text);
            }
            send_dex();
        }
        return;
    }
    let field = |name: &str| {
        value
            .get(name)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    if let Some(who) = field("name") {
        if v3q(&who) && !N8K.swap(true, Ordering::Relaxed) {
            send_dex();
            ask_reach();
            send_eye();
            send_unlocked();
        }
    }
    let snapshot = Snapshot {
        name: field("name"),
        place: field("place"),
        region: field("region"),
        activity: field("activity"),
    };
    // Kept for the wiki key, which wants the map rather than the floor.
    if let Ok(mut held) = WHERE.lock() {
        *held = field("map");
    }
    if let Some(tx) = PRESENCE_TX.get() {
        let _ = tx.send(PresenceMsg::Probe(snapshot));
    }
}

/// A frame strip button, answered by the browser that sent it: CEF already knows
/// which window that browser lives in, so no name guessing. Returns true when the
/// message was a frame command. Minimise and maximise are window actions; close
/// means hide for every window except the main one, whose close quits, exactly
/// like the system buttons always behaved.
fn frame_message(browser: &mut Browser, text: &str) -> bool {
    if !frame_test() {
        return false;
    }
    let Some(payload) = text.strip_prefix("PO ") else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(payload) else {
        return false;
    };
    let Some(cmd) = value.get("cmd").and_then(|field| field.as_str()) else {
        return false;
    };
    if !matches!(cmd, "frame-min" | "frame-max" | "frame-close") {
        return false;
    }
    let Some(view) = browser_view_get_for_browser(Some(browser)) else {
        return true;
    };
    let Some(window) = view.window() else {
        return true;
    };
    match cmd {
        "frame-min" => window.minimize(),
        "frame-max" => {
            if window.is_maximized() != 0 {
                window.restore();
            } else {
                window.maximize();
            }
        }
        _ => {
            let mut mine = View::from(&window);
            let is_main = WINDOW
                .lock()
                .ok()
                .and_then(|held| held.clone())
                .map(|main| main.is_same(Some(&mut mine)))
                .unwrap_or(0)
                == 1;
            if is_main {
                window.close();
            } else {
                window.hide();
            }
        }
    }
    true
}

wrap_display_handler! {
    struct LauncherDisplayHandler {}

    impl DisplayHandler {
        fn on_console_message(
            &self,
            browser: Option<&mut Browser>,
            _level: LogSeverity,
            message: Option<&CefString>,
            _source: Option<&CefString>,
            _line: i32,
        ) -> i32 {
            let Some(message) = message else { return 0 };
            if let Some(browser) = browser {
                if frame_message(browser, &message.to_string()) {
                    return 0;
                }
            }
            page_message(&message.to_string());
            0
        }
    }
}

wrap_load_handler! {
    struct LauncherLoadHandler {}

    impl LoadHandler {
        fn on_load_end(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _http_status_code: i32,
        ) {
            let Some(frame) = frame else { return };
            if frame.is_main() != 1 {
                return;
            }
            let url = CefString::from(&frame.url()).to_string();
            if is_frame_url(&url) {
                return;
            }
            // A load always has a live browser behind it, unlike the window creation
            // callback, so this is the handle the notice task should use.
            if let Some(browser) = browser.as_ref().map(|held| (*held).clone()) {
                if let Ok(mut held) = BROWSER.lock() {
                    *held = Some(browser);
                }
            }
            // The check can land before the splash does, so this is where the pill is
            // asked to appear on a launch where the cache already had the answer.
            if is_splash_url(&url) {
                if frame_test() {
                    // The mockup rim, on the splash too: the same edge line the
                    // strip wears, drawn around the whole window.
                    let show = CefString::from("window.__pokemFrame && window.__pokemFrame()");
                    frame.execute_java_script(Some(&show), None, 0);
                }
                if let Some(version) = UPDATE_READY.lock().ok().and_then(|held| held.clone()) {
                    apply_update_notice(&version);
                }
                return;
            }
            if !url.starts_with("https://pokem.onl") {
                return;
            }
            let script_url = CefString::from(GAME_URL);
            if frame_test() {
                let rim = CefString::from(FRAME_RIM_JS);
                frame.execute_java_script(Some(&rim), Some(&script_url), 0);
            }
            let probe = CefString::from(PROBE_JS);
            frame.execute_java_script(Some(&probe), Some(&script_url), 0);
            let files_help = CefString::from(
                FILES_HELP_JS.replace("__FILES_HELP__", FILES_HELP_URL).as_str(),
            );
            frame.execute_java_script(Some(&files_help), Some(&script_url), 0);
            let wiki_links = CefString::from(WIKI_LINKS_JS);
            frame.execute_java_script(Some(&wiki_links), Some(&script_url), 0);
            // The pricing card goes in before the radar, so the scanner's save hook finds
            // its receiver the moment it is installed: the numbers first, then the
            // arithmetic, then the panel that uses both.
            let pricing = CefString::from(
                format!(
                    "window.__pczData={PRICING_DATA};\n{PRICING_MATH_JS}\n{PRICING_OVERLAY_JS}"
                )
                .as_str(),
            );
            frame.execute_java_script(Some(&pricing), Some(&script_url), 0);
            if std::env::var("POKEM_PRICING").is_ok()
                && !PRICING_OPENED.swap(true, Ordering::SeqCst)
            {
                let on = CefString::from("window.__pczSet && window.__pczSet(1)");
                frame.execute_java_script(Some(&on), Some(&script_url), 0);
            }
            let radar = CefString::from(TRACKER_OVERLAY_JS);
            frame.execute_java_script(Some(&radar), Some(&script_url), 0);
            // The changelog's layer goes in with the rest of ours, and is then told about
            // anything newer than this copy straight away: `]` has to work whether or not
            // an update is waiting.
            let log = CefString::from(CHANGELOG_JS);
            frame.execute_java_script(Some(&log), Some(&script_url), 0);
            let top = UPDATE_READY.lock().ok().and_then(|held| held.clone());
            let news = CefString::from(game_news_js(top.as_deref()).as_str());
            frame.execute_java_script(Some(&news), Some(&script_url), 0);
            // The strip goes in last: it only dresses what is already on the page, so it gains
            // nothing from being first, and being later means it still wins against their sheet
            // if that one arrives after this. `{:?}` hands the stylesheet over as one JS string,
            // which is why the file is kept plain ASCII.
            let hud = CefString::from(
                format!(
                    "(function(){{var s=document.getElementById('pmphud-css');\
                     if(!s){{s=document.createElement('style');s.id='pmphud-css';\
                     document.head.appendChild(s);}}s.textContent={:?};\
                     document.documentElement.classList.add('pmphud');}})();",
                    HUD_CSS
                )
                .as_str(),
            );
            frame.execute_java_script(Some(&hud), Some(&script_url), 0);
            // The skin's switch goes in after the sheet: it reads pmp.hud, puts the class on or takes it
            // off, and owns the one row in Settings that does it.
            let hud_settings = CefString::from(HUD_SETTINGS_JS);
            frame.execute_java_script(Some(&hud_settings), Some(&script_url), 0);
            // The layout goes in after the sheet and the switch: it gathers the HUD into its corners,
            // sets the screen-size scale every piece is drawn at, and puts the menu's shelf headings in.
            let hud_layout = CefString::from(HUD_LAYOUT_JS);
            frame.execute_java_script(Some(&hud_layout), Some(&script_url), 0);
            // The Pokédex skin goes in after everything else: its sheet first (the frame and the
            // two fonts inlined as data URIs), then the page that wears it over the game's own
            // dex window. It reads the game's own story and dex, and never fetches a thing.
            let dex_css = POKEDEX_CSS
                .replace("__FRAME__", &data_uri("image/png", POKEDEX_FRAME))
                .replace("__FONT_SPACE__", &data_uri("font/woff2", POKEDEX_FONT_SPACE))
                .replace("__FONT_HANKEN__", &data_uri("font/woff2", POKEDEX_FONT_HANKEN));
            let dex = CefString::from(
                format!(
                    "(function(){{var s=document.getElementById('pkdx-css');\
                     if(!s){{s=document.createElement('style');s.id='pkdx-css';\
                     document.head.appendChild(s);}}s.textContent={:?};}})();\n{}",
                    dex_css, POKEDEX_JS
                )
                .as_str(),
            );
            frame.execute_java_script(Some(&dex), Some(&script_url), 0);
            // `POKEM_DEBUG=1` also turns on the radar's own log, so the trace rows and
            // every change of what is drawn land in the same stream as presence.
            if debug_echo() {
                let dbg = CefString::from("window.__pkrDbg = 1");
                frame.execute_java_script(Some(&dbg), Some(&script_url), 0);
            }
            send_watched();
            // A fresh page has heard nothing: its three switches and whether it may read
            // the spawn ground are told here, or a copy that only has the pass sits locked
            // until the window is opened.
            send_opts();
            // The wiki's region table, if this copy has one: the radar names a region off
            // it, and has nothing to say without it.
            send_lands();

            // Testing hook: turn the radar on and open its window at load, instead of
            // reaching for Shift+] and then the menu key.
            if std::env::var("POKEM_TRACKER").is_ok() && !TRACKER_OPENED.swap(true, Ordering::SeqCst) {
                let on = CefString::from("window.__pkrSet && window.__pkrSet(1)");
                frame.execute_java_script(Some(&on), Some(&script_url), 0);
                open_tracker();
            }

            // The check may land after the splash is gone, and a reload brings the page
            // back without the pill, so the game page asks for it again here.
            if let Some(version) = UPDATE_READY.lock().ok().and_then(|held| held.clone()) {
                apply_update_notice(&version);
            }

            // A console that runs in the page, for testing the site's own API with the
            // session the page already has. Devtools is a second window, so it exists only
            // when POKEM_DEVTOOLS=1 asks for it.
            if std::env::var("POKEM_DEVTOOLS").is_ok() && !DEVTOOLS_OPENED.swap(true, Ordering::SeqCst) {
                if let Some(host) = browser.as_ref().and_then(|b| b.host()) {
                    host.show_dev_tools(None, None, None, None);
                }
            }
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            _error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            let Some(frame) = frame else { return };
            if frame.is_main() != 1 {
                return;
            }
            // -3 ERR_ABORTED means a newer load replaced this one, which is not a failure.
            if error_code == Errorcode::ABORTED {
                return;
            }
            let failed = failed_url.map(|url| url.to_string()).unwrap_or_default();
            // The retry page asking for the game again is the retry page's business; it
            // already has its own timer and reloading it here would only reset that.
            if is_launcher_page(&failed) {
                return;
            }
            let url = CefString::from(offline_url().as_str());
            frame.load_url(Some(&url));
        }
    }
}

wrap_life_span_handler! {
    struct LauncherLifeSpanHandler {}

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: i32,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: i32,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            let Some(url) = target_url else { return 0 };
            let url = url.to_string();
            // One window is the whole point, so no popup is ever allowed; a link the
            // page wanted in a new window goes to the player's browser instead.
            open_external(&url);
            1
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            CLOSING.store(true, Ordering::Relaxed);
            // A checked update is renamed into place now. The running image keeps its
            // own inode, so this is the moment that costs nothing.
            install_on_quit();
            quit_message_loop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(json: &str) -> serde_json::Value {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn research_points_match_the_games_own_table() {
        assert_eq!(research_points(None), 0);
        assert_eq!(research_points(Some(&record(r#"{"c":1,"d":0,"m":[],"f":0}"#))), 1);
        assert_eq!(research_points(Some(&record(r#"{"c":6,"d":0,"m":[],"f":0}"#))), 3);
        assert_eq!(research_points(Some(&record(r#"{"c":20,"d":20,"m":[1,2,4,6],"f":0}"#))), 13);
        assert_eq!(research_points(Some(&record(r#"{"c":0,"d":0,"m":[],"f":32}"#))), 2);
        assert_eq!(
            research_points(Some(&record(r#"{"c":0,"d":0,"m":[],"f":6}"#))),
            1,
            "a titan and a shiny are the same task"
        );
        assert_eq!(research_points(Some(&record(r#"{"c":0,"d":0,"m":[],"f":255}"#))), 8);
    }

    #[test]
    fn the_level_bar_is_the_games_own() {
        assert_eq!(research_level(0), 1, "seen is already level one");
        assert_eq!(research_level(1), 2);
        assert_eq!(research_level(7), 5);
        assert_eq!(research_level(8), 6, "eight points is the reach");
        assert_eq!(research_level(16), 10);
        assert_eq!(research_level(99), 10, "ten is the top");
    }

    #[test]
    fn only_an_earned_pick_reaches_past_the_dial() {
        // 25 is fully researched (20 points, the top level): the reach is the top of the
        // game's own table now, so a copy without a pass has to have filled the page.
        let recs = serde_json::json!({
            "25": {"c": 20, "d": 20, "m": [1, 2, 4, 6], "f": 254},
            "16": {"c": 1, "d": 0, "m": [], "f": 0}
        });
        assert_eq!(compute_reach(&[25], &recs), vec![25]);
        assert_eq!(compute_reach(&[16], &recs), Vec::<u32>::new());
        assert_eq!(compute_reach(&[16, 25, 19], &recs), vec![25], "no record is no reach");
    }

    #[test]
    fn the_pass_takes_only_its_own_six_digits() {
        // Written as bytes so the digits themselves never sit in the file.
        let right = String::from_utf8(vec![54, 52, 50, 50, 49, 54]).unwrap();
        let wrong = String::from_utf8(vec![54, 52, 50, 50, 49, 55]).unwrap();
        assert!(pass_ok(&right));
        assert!(!pass_ok(&wrong));
        assert!(!pass_ok(&right[..5]));
        assert!(!pass_ok(&format!("{right}0")));
        assert!(!pass_ok("64a216"));
        assert!(!pass_ok(""));
    }

    #[test]
    fn the_three_switches_come_back_as_they_were_left() {
        assert_eq!(opts_from(""), (false, true, true), "a fresh copy is as drawn");
        assert_eq!(
            opts_from(r#"{"shiny":true,"sound":false,"shrink":false}"#),
            (true, false, false)
        );
        assert_eq!(
            opts_from(r#"{"shrink":false}"#),
            (false, true, false),
            "only the switch that was set moves"
        );
        assert_eq!(opts_from("not json at all"), (false, true, true));
    }

    #[test]
    fn a_pass_opens_the_reach_but_never_for_a_legend() {
        // 25 is fully researched (20 points, the top level): the reach is the top of the
        // game's own table now, so a copy without a pass has to have filled the page.
        let recs = serde_json::json!({
            "25": {"c": 20, "d": 20, "m": [1, 2, 4, 6], "f": 254},
            "16": {"c": 1, "d": 0, "m": [], "f": 0}
        });
        // Another trainer's copy, no pass: earned only, and a legend never.
        assert_eq!(allowed_picks(&[25, 16, 150], &recs, false, false), vec![25]);
        // With the pass: anything but a legend, earned or not.
        assert_eq!(allowed_picks(&[25, 16, 150, 386], &recs, false, true), vec![25, 16]);
        // The owner answers to nothing: every pick reaches.
        assert_eq!(allowed_picks(&[150, 16], &recs, true, false), vec![150, 16]);
    }

    #[test]
    fn the_wiki_is_cut_down_to_its_names_and_kinds() {
        let sample = r##"{
            "types":{"names":["Normal","Fire","Water"],"colors":["#a8a878","#f08030","#6890f0"]},
            "rareOdds":[0.04,0.005],
            "species":[
            {"n":1,"name":"Bulbasaur","types":[2,2],"genus":"Seed Pokemon","spawns":[
                {"region":"kanto","name":"Kanto","place":"Route 1"},
                {"region":"pewter","name":"Pewter","place":"Route 2"},
                {"region":"kanto","name":"Kanto","place":"Viridian Forest"}]},
            {"n":2,"name":"Ivysaur","form":{"base":1,"region":"mega"},"types":[2]},
            {"n":1025,"name":"Pecharunt","types":[3,7]},
            {"n":10322,"name":"Mega Tatsugiri","form":{"base":978,"region":"mega"},"types":[11]}
        ]}"##;
        let map = wiki_compact(sample).expect("a name map");
        let value: serde_json::Value = serde_json::from_str(&map).unwrap();
        assert_eq!(value["v"], 3);
        assert_eq!(value["t"][1], "Fire");
        assert_eq!(value["c"][2], "#6890f0");
        assert_eq!(value["s"]["1"][0], "Bulbasaur");
        assert_eq!(value["s"]["1"][1], serde_json::json!([2]), "a twin type is said once");
        assert_eq!(value["s"]["1025"][1], serde_json::json!([3, 7]));
        assert!(value["s"].get("2").is_none(), "a form is not met in the grass");
        assert!(value["s"].get("10322").is_none());
        // Where it lives: each region once, in the order the wiki lists it, and each
        // species' homes are indices into that list.
        assert_eq!(value["g"], serde_json::json!(["kanto", "pewter"]));
        assert_eq!(value["l"]["kanto"], "Kanto");
        assert_eq!(value["h"]["1"], serde_json::json!([0, 1]), "two places, one region");
        assert!(value["h"].get("1025").is_none(), "a species with no ground has no homes");
        assert_eq!(value["o"], serde_json::json!([0.04, 0.005]));
    }

    #[test]
    fn the_whole_list_comes_out_of_the_books_species() {
        let mut dex = serde_json::json!({ "seen": [1, 4, 7], "caught": [4] });
        let book = r#"{"c":[],"s":{"4":["Charmander",[10]],"7":["Squirtle",[11]]},"t":[],"v":2}"#;
        widen_with(&mut dex, book, false);
        assert_eq!(dex["seen"], serde_json::json!([4, 7]), "the book's species, not its own keys");
        assert_eq!(dex["caught"], serde_json::json!([4]), "what was caught is left alone");
    }

    #[test]
    fn a_pass_shows_the_whole_list_but_never_a_legend() {
        let book = r#"{"c":[],"s":{"4":["Charmander",[10]],"150":["Mewtwo",[14]],"386":["Deoxys",[14]]},"t":[],"v":2}"#;
        let mut dex = serde_json::json!({ "seen": [4] });
        widen_with(&mut dex, book, true);
        assert_eq!(dex["seen"], serde_json::json!([4]), "the legends are not in it");
        widen_with(&mut dex, book, false);
        assert_eq!(
            dex["seen"],
            serde_json::json!([4, 150, 386]),
            "the owner still gets every one"
        );
    }

    #[test]
    fn a_page_that_is_not_the_wikis_gives_no_map() {
        assert!(wiki_compact("<html>not found</html>").is_none());
        assert!(wiki_compact(r#"{"species":[]}"#).is_none());
        assert!(wiki_compact(r#"{"stamp":"x"}"#).is_none());
    }

    #[test]
    fn a_stranger_does_not_open_the_whole_list() {
        assert!(!v3q(""));
        assert!(!v3q("someone else"));
        assert!(!v3q("ariss"));
    }

    #[test]
    fn the_window_starts_after_the_running_build() {
        let book = r#"{
            "0.5.20": ["old"],
            "0.5.21": ["mine"],
            "0.5.22": ["newest"],
            "_about": "not a version"
        }"#;
        let mine = Some((0, 5, 21));
        // The splash is owed what it does not have: the build in hand is not new to it.
        let owed: Vec<String> = entries_from(book, mine, Some("0.5.22"), false)
            .into_iter()
            .map(|(v, _)| v)
            .collect();
        assert_eq!(owed, ["0.5.22"]);
        // The game keeps the running build's own words, so `]` still reads after updating.
        let kept: Vec<String> = entries_from(book, mine, Some("0.5.22"), true)
            .into_iter()
            .map(|(v, _)| v)
            .collect();
        assert_eq!(kept, ["0.5.22", "0.5.21"]);
    }

    #[test]
    fn a_copy_that_caught_up_has_nothing_to_read() {
        // Running the newest build, so nothing is past it and the splash card stays away.
        let book = r#"{"0.5.21": ["mine"]}"#;
        let mine = Some((0, 5, 21));
        assert!(entries_from(book, mine, Some("0.5.21"), false).is_empty());
        // The game still has the one entry for the build that was just installed.
        assert_eq!(entries_from(book, mine, Some("0.5.21"), true).len(), 1);
    }

    #[test]
    fn a_copy_several_releases_behind_gets_every_one_of_them() {
        let book = r#"{"0.5.18": ["a"], "0.5.19": ["b"], "0.5.20": ["c"], "0.5.21": ["d"]}"#;
        let list = entries_from(book, Some((0, 5, 18)), Some("0.5.21"), false);
        let order: Vec<&str> = list.iter().map(|(v, _)| v.as_str()).collect();
        assert_eq!(order, ["0.5.21", "0.5.20", "0.5.19"]);
    }

    #[test]
    fn nothing_past_the_newest_release_is_shown() {
        // A tag the repository has but no release for yet must not reach a player.
        let book = r#"{"0.5.21": ["mine"], "0.5.22": ["out"], "0.5.23": ["unreleased"]}"#;
        let list = entries_from(book, Some((0, 5, 21)), Some("0.5.22"), true);
        let order: Vec<&str> = list.iter().map(|(v, _)| v.as_str()).collect();
        assert_eq!(order, ["0.5.22", "0.5.21"]);
    }

    #[test]
    fn the_wiki_is_its_own_page_on_the_game_origin() {
        for url in [
            WIKI_URL,
            "https://pokem.onl/wiki/",
            "https://pokem.onl/wiki/places/kanto",
            "https://pokem.onl/wiki?q=bulbasaur",
        ] {
            assert!(is_wiki_url(url), "{url} should be the wiki");
            assert!(is_game_url(url), "{url} is still the game's origin");
        }
    }

    #[test]
    fn the_wiki_key_opens_the_map_you_are_standing_on() {
        assert_eq!(
            wiki_url_for(Some("Saffron City")),
            "https://pokem.onl/wiki#/place?q=Saffron%20City"
        );
        assert_eq!(
            wiki_url_for(Some("  Pallet Town  ")),
            "https://pokem.onl/wiki#/place?q=Pallet%20Town"
        );
        // The floor name is no longer a fallback: a building is not a place in the wiki's
        // map data, so with no map the key opens the wiki itself.
        assert_eq!(wiki_url_for(None), WIKI_URL);
        assert_eq!(wiki_url_for(Some("   ")), WIKI_URL);
    }

    #[test]
    fn the_user_agent_names_this_build() {
        let ua = user_agent();
        assert!(
            ua.contains(&format!("pokem-online/{}", env!("CARGO_PKG_VERSION"))),
            "{ua}"
        );
    }

    #[test]
    fn only_a_higher_version_counts_as_an_update() {
        // Relative to the version being built, so a bump does not need this test edited.
        let current = version_tuple(env!("CARGO_PKG_VERSION")).expect("the build carries a version");
        let (major, minor, patch) = current;
        let tag = |v: (u32, u32, u32)| format!("v{}.{}.{}", v.0, v.1, v.2);

        assert!(!is_newer(&tag(current)), "the running version is not an update");
        assert!(is_newer(&tag((major, minor + 1, patch))), "a higher minor is an update");
        let older = (major, minor.saturating_sub(1), 0);
        if older < current {
            assert!(!is_newer(&tag(older)), "an older version is not an update");
        }
        assert!(!is_newer("nightly"));
        assert_eq!(version_tuple("v1.2.3-rc1"), Some((1, 2, 3)));
        assert_eq!(version_tuple("0.10.0"), Some((0, 10, 0)));
    }

    #[test]
    fn a_tag_cannot_carry_anything_but_a_version_into_the_notice() {
        assert_eq!(safe_version("v0.2.0"), "v0.2.0");
        assert_eq!(safe_version("v0.2.0\"><img onerror=x>"), "v0.2.0imgonerrorx");
    }

    #[test]
    fn the_pill_belongs_to_the_splash() {
        assert!(is_splash_url(&splash_url()));
        assert!(!is_splash_url(GAME_URL));
        assert!(!is_splash_url(&offline_url()));
    }

    #[test]
    fn a_version_cannot_break_out_of_the_call() {
        let js = splash_notice_js("v0.2.0\";alert(1);\"");
        assert!(js.contains("\"v0.2.0alert1\""), "{js}");
        assert!(!js.contains("alert(1)"), "{js}");
        assert!(js.contains(RELEASE_PAGE), "{js}");
    }

    #[test]
    fn the_wiki_ball_opens_the_species_route() {
        // The number the game puts on each portrait is the national number, which is what
        // the wiki's species route takes.
        assert!(WIKI_LINKS_JS.contains("https://pokem.onl/wiki#/pokemon/"));
        assert!(WIKI_LINKS_JS.contains("canvas[data-dex]"));
        assert!(WIKI_LINKS_JS.contains("a.pkwiki"));
        // The seen-only guard: a met species is `article.dexpage.dx`, an unseen one is a
        // plain section, so the ball cannot land on a species the player has not met.
        assert!(WIKI_LINKS_JS.contains("article.dexpage.dx"));
    }

    #[test]
    fn the_wiki_ball_reaches_a_stalls_pokemon() {
        // A stall's counter rows are the bag's and every shop's markup, so the window has
        // to say which one it is or the ball would land in all of them.
        assert!(WIKI_LINKS_JS.contains(".window[data-win=\"stall\"]"));
        assert!(WIKI_LINKS_JS.contains("ul.wares > li.ware"));
        assert!(WIKI_LINKS_JS.contains("i.w-ico"));
    }

    #[test]
    fn the_wiki_ball_reaches_the_pcs_slots() {
        // The PC's box and its party column are one markup: a filled slot keeps its
        // number on the sprite, so one selector finds both and the number guards the
        // empties and the eggs, which carry a zero instead.
        assert!(WIKI_LINKS_JS.contains(".window .pc .slot.full > canvas[data-icon]"));
        assert!(WIKI_LINKS_JS.contains("a.pkwiki.tile"));
    }

    #[test]
    fn the_pc_ball_keeps_clear_of_the_slots_corners() {
        // A slot's four corners already carry the level, the shiny star, the Strong or
        // Titan mark, the held items and the barren mark. The ball takes the right just
        // above the level, the one place nothing else claims.
        assert!(WIKI_LINKS_JS.contains("a.pkwiki.tile{left:auto;right:2px;top:auto;bottom:14px;}"));
    }

    #[test]
    fn a_stalls_items_are_left_alone() {
        // An item lot carries no id anywhere in the page, only the item's name, and the
        // wiki has no route that takes a name: a link would have to guess. Pokémon only.
        assert!(!WIKI_LINKS_JS.contains("#/item"));
        assert!(!WIKI_LINKS_JS.contains("w-what"));
    }

    #[test]
    fn the_party_bar_is_left_alone() {
        // The bar sits under the world while the player walks; a look-up belongs where a
        // window is open, not on the bar. Removing the surface is the point of the test.
        assert!(!WIKI_LINKS_JS.contains("#party"));
    }

    #[test]
    fn a_place_name_cannot_add_its_own_route() {
        assert_eq!(
            wiki_url_for(Some("A&B#/pokemon/1")),
            "https://pokem.onl/wiki#/place?q=A%26B%23%2Fpokemon%2F1"
        );
    }

    #[test]
    fn a_name_that_merely_starts_with_wiki_is_not_the_wiki() {
        for url in [
            "https://pokem.onl/wikileaks",
            "https://pokem.onl/wik",
            "https://pokem.onl/",
            "https://pokem.onl/wiki.example.test/",
            "https://evil.test/https://pokem.onl/wiki",
        ] {
            assert!(!is_wiki_url(url), "{url} is not the wiki");
        }
    }

    #[test]
    fn a_slot_colour_is_a_plain_hex_or_its_own_default() {
        assert_eq!(slot_pin_at("#22C55E", 1), "#22c55e", "case is folded");
        assert_eq!(slot_pin_at("#a3e635", 6), "#a3e635", "the lime is fine");
        for bad in [
            "red",
            "#12345",
            "#1234567",
            "#gggggg",
            "url(https://evil.test/x.png)",
            "red;background:url(x)",
            "",
        ] {
            assert_eq!(slot_pin_at(bad, 2), SLOT_PINS[2], "{bad} falls back");
        }
    }

    #[test]
    fn the_card_shows_the_trainer_and_the_level_not_the_badges() {
        assert_eq!(without_badges("ArisXyn · Trainer Lv 20 · 13 badges"), "ArisXyn · Trainer Lv 20");
        assert_eq!(
            without_badges("ArisXyn · Entraîneur Nv 20 · 13 badges"),
            "ArisXyn · Entraîneur Nv 20",
            "the words are the game's, the count is not"
        );
        assert_eq!(
            without_badges("Trainer Lv 20 · 13 badges"),
            "Trainer Lv 20 · 13 badges",
            "a nameless card keeps what it has rather than losing its level"
        );
        assert_eq!(without_badges("ArisXyn"), "ArisXyn");
    }

    #[test]
    fn the_party_card_is_read_from_the_host_that_serves_it() {
        let id = "93e7c57a38b003452438fe776b1f50c9c61a848f462008ddd757e98bd8ff99c3";
        assert_eq!(
            card_address(&format!("https://api.pokem.onl/api/party-card/{id}.png")),
            format!("https://pokem.onl/api/party-card/{id}.png"),
            "the api host answers this picture with the word [object Object]"
        );
        let portrait = "https://cdn.jsdelivr.net/gh/PMDCollab/SpriteCollab@abc/portrait/0807/0000/0001/Normal.png";
        assert_eq!(card_address(portrait), portrait, "a lead's portrait is already a URL");
        assert_eq!(card_address("logo"), "logo");
    }

    #[test]
    fn the_card_comes_from_the_game_when_it_can_and_the_hud_when_it_cannot() {
        let snapshot = Snapshot {
            name: Some("ArisXyn".into()),
            place: Some("Pallet Town".into()),
            region: Some("world:kanto".into()),
            activity: None,
        };
        let (details, state, hover, image, since) = card_lines(None, &snapshot, 1700);
        assert_eq!(details, "Pallet Town");
        assert_eq!(state.as_deref(), Some("ArisXyn"));
        assert_eq!(hover, "Kanto", "the hover is the region");
        assert!(image.is_none());
        assert_eq!(since, 1700);

        let bridge = LauncherPresence {
            details: "Climbing the Battle Tower".into(),
            state: "ArisXyn · Trainer Lv 20 · 13 badges".into(),
            image: Some("https://api.pokem.onl/api/party-card/abc.png".into()),
            image_text: Some("Surge, Lv 100".into()),
            since: 1_700_000,
        };
        let (details, state, hover, image, since) =
            card_lines(Some(&bridge), &snapshot, 1700);
        assert_eq!(details, "Climbing the Battle Tower", "doing beats where");
        assert_eq!(state.as_deref(), Some("ArisXyn · Trainer Lv 20"));
        assert_eq!(hover, "Kanto");
        assert_eq!(
            image.as_deref(),
            Some("https://pokem.onl/api/party-card/abc.png")
        );
        assert_eq!(since, 1_700, "the game's own clock, in seconds");
    }

    #[test]
    fn the_title_screen_has_no_trainer_line_and_keeps_its_own_words() {
        let bridge = LauncherPresence {
            details: "Choosing a trainer".into(),
            state: String::new(),
            image: None,
            image_text: None,
            since: 42,
        };
        let (details, state, hover, image, since) =
            card_lines(Some(&bridge), &Snapshot::default(), 1700);
        assert_eq!(details, "Choosing a trainer");
        assert_eq!(state, None, "no empty second line");
        assert_eq!(hover, APP_NAME);
        assert!(image.is_none());
        assert_eq!(since, 0, "42ms is not a clock; the launcher's own start is");
    }
}

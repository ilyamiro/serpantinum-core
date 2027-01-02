//! KWin through a script it runs. KWin has no socket to follow, so a script loaded into it reports
//! the virtual desktops and the windows over D-Bus on every change, as the lists Umbriel sends. The
//! keyboard layouts come from KDE's keyboard service.

use std::io::{self, Write};
use std::net::Shutdown;
use std::os::fd::RawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{Value as Json, json};
use zbus::blocking::fdo::DBusProxy;
use zbus::blocking::{Connection, Proxy};
use zbus::interface;

use super::{Adapter, Lines, Session, State, umbriel};

const SCRIPT: &str = include_str!("kwin.js");
const PLUGIN: &str = "serpantinum-core";
const KWIN: &str = "org.kde.KWin";
const SCRIPTING: &str = "org.kde.kwin.Scripting";
const KEYBOARD: &str = "org.kde.keyboard";
const LAYOUTS: &str = "org.kde.KeyboardLayouts";

/// The connection the script reports to and the script's file, kept while it is loaded
static LOADED: Mutex<Option<(Connection, PathBuf)>> = Mutex::new(None);

/// What the script calls: each report becomes a line for the adapter to read
struct Reports(UnixStream);

#[interface(name = "org.serpantinum.Core.KWin")]
impl Reports {
    fn update(&self, state: &str) {
        let _ = (&self.0).write_all(format!("{state}\n").as_bytes());
    }
}

/// Takes the script out of KWin and closes the connection, which ends the threads; the
/// daemon calls this when it quits, as nothing is dropped then
pub fn unload() {
    if let Some((bus, path)) = LOADED.lock().unwrap().take() {
        let _ = bus.call_method(Some(KWIN), "/Scripting", Some(SCRIPTING), "unloadScript", &(PLUGIN,));
        let _ = std::fs::remove_file(path);
        let _ = bus.close();
    }
}

/// The layout names and the active one, as Umbriel sends them
fn keyboard(bus: &Connection) -> zbus::Result<Json> {
    let call = |method: &str| bus.call_method(Some(KEYBOARD), "/Layouts", Some(LAYOUTS), method, &());
    let layouts: Vec<(String, String, String)> = call("getLayoutsList")?.body().deserialize()?;
    let current: u32 = call("getLayout")?.body().deserialize()?;
    let names: Vec<String> = layouts.into_iter().map(|layout| layout.2).collect();
    Ok(json!({ "names": names, "current_index": current }))
}

pub struct KWin {
    /// The script's reports, then the keyboard layouts
    streams: [Lines; 2],
    state: State,
}

impl KWin {
    pub fn connect(session: &Session) -> io::Result<KWin> {
        let (reports, report_sink) = UnixStream::pair()?;
        let (layouts, layout_sink) = UnixStream::pair()?;
        let bus = Connection::session().map_err(io::Error::other)?;
        let closer = report_sink.try_clone()?;
        bus.object_server().at("/kwin", Reports(report_sink)).map_err(io::Error::other)?;
        let restarts = DBusProxy::new(&bus)
            .and_then(|dbus| dbus.receive_name_owner_changed_with_args(&[(0, KWIN)]))
            .map_err(io::Error::other)?;
        let service = Proxy::new(&bus, KEYBOARD, "/Layouts", LAYOUTS).map_err(io::Error::other)?;
        let changes = service.receive_all_signals().map_err(io::Error::other)?;
        let name = bus.unique_name().map(ToString::to_string).unwrap_or_default();
        let path = session.runtime_dir().join("serpantinum-core-kwin.js");
        std::fs::write(&path, SCRIPT.replace("@BUS@", &name))?;
        let call = |method: &str, args: &[&str]| {
            let reply = match args {
                [a, b] => bus.call_method(Some(KWIN), "/Scripting", Some(SCRIPTING), method, &(a, b)),
                [a] => bus.call_method(Some(KWIN), "/Scripting", Some(SCRIPTING), method, &(a,)),
                _ => bus.call_method(Some(KWIN), "/Scripting", Some(SCRIPTING), method, &()),
            };
            reply.map_err(io::Error::other)
        };
        // One left by a daemon that was killed reports to a name that is gone
        call("unloadScript", &[PLUGIN])?;
        let id: i32 = call("loadScript", &[&path.to_string_lossy(), PLUGIN])?.body().deserialize().unwrap_or(-1);
        if id < 0 {
            return Err(io::Error::other("KWin did not load the script"));
        }
        // Not the script's own `run`: KWin reuses script ids, so its object may be another script's
        call("start", &[])?;
        std::thread::spawn(move || {
            for () in std::iter::once(()).chain(changes.map(drop)) {
                if let Ok(layouts) = keyboard(service.connection()) {
                    let _ = (&layout_sink).write_all(format!("{layouts}\n").as_bytes());
                }
            }
        });
        // A KWin that restarts has lost the script: ending the reports makes the daemon connect again
        std::thread::spawn(move || {
            if restarts.into_iter().next().is_some() {
                let _ = closer.shutdown(Shutdown::Both);
            }
        });
        *LOADED.lock().unwrap() = Some((bus, path));
        Ok(KWin::new([Lines::new(reports), Lines::new(layouts)]))
    }

    fn new(streams: [Lines; 2]) -> KWin {
        KWin { streams, state: State { windows: json!([]), ..State::default() } }
    }

    fn take(&mut self, index: usize, report: &Json) {
        if index == 1 {
            self.state.keyboard = umbriel::keyboard(report);
            return;
        }
        self.state.workspaces = umbriel::workspaces(&report["workspaces"]);
        self.state.windows = umbriel::windows(&report["windows"], &report["workspaces"]);
    }
}

impl Drop for KWin {
    fn drop(&mut self) {
        unload();
    }
}

impl Adapter for KWin {
    fn fds(&self) -> Vec<RawFd> {
        self.streams.iter().map(Lines::fd).collect()
    }

    fn read(&mut self, index: usize) -> io::Result<()> {
        for line in self.streams[index].read()? {
            if let Ok(report) = serde_json::from_str::<Json>(&line) {
                self.take(index, &report);
            }
        }
        Ok(())
    }

    fn focus(&self) -> Option<(String, String)> {
        let w = self.state.windows.as_array()?.iter().find(|w| w["active"] == true)?;
        let text = |key: &str| w[key].as_str().unwrap_or_default().to_owned();
        Some((text("app_id"), text("title")))
    }

    fn state(&self) -> State {
        self.state.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_gives_the_desktops_of_each_output_and_the_focused_window() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let (layouts, mut layout_sink) = UnixStream::pair().unwrap();
        let mut kwin = KWin::new([Lines::new(ours), Lines::new(layouts)]);
        assert_eq!(kwin.focus(), None);
        let report = json!({
            "workspaces": [
                {"id": "DP-1:1", "index": 1, "output": "DP-1", "active": false, "focused": false, "occupied": true},
                {"id": "DP-1:2", "index": 2, "output": "DP-1", "active": true, "focused": true, "occupied": false},
                {"id": "DP-2:1", "index": 1, "output": "DP-2", "active": false, "focused": false, "occupied": false},
                {"id": "DP-2:2", "index": 2, "output": "DP-2", "active": true, "focused": false, "occupied": false}],
            "windows": [
                {"id": "{a}", "app_id": "org.kde.dolphin", "title": "Home", "active": false, "output": "DP-1", "workspace": "DP-1:1"},
                {"id": "{b}", "app_id": "kitty", "title": "fish", "active": true, "output": "DP-2", "workspace": ""}]});
        theirs.write_all(format!("{report}\n").as_bytes()).unwrap();
        kwin.read(0).unwrap();
        let state = kwin.state();
        assert_eq!(state.workspaces["activeIndex"], 1);
        assert_eq!(state.workspaces["focusedOutput"], "DP-1");
        assert_eq!(state.workspaces["countByOutput"], json!({"DP-1": 2, "DP-2": 2}));
        assert_eq!(state.workspaces["occupiedByOutput"], json!({"DP-1": {"0": true}, "DP-2": {}}));
        assert_eq!(state.windows[0]["workspace_index"], 0);
        assert_eq!(state.windows[1]["workspace_index"], -1);
        assert_eq!(kwin.focus(), Some(("kitty".to_owned(), "fish".to_owned())));
        assert_eq!(state.keyboard, Json::Null);
        layout_sink.write_all(b"{\"names\":[\"English (US)\",\"Hebrew\"],\"current_index\":1}\n").unwrap();
        kwin.read(1).unwrap();
        assert_eq!(
            kwin.state().keyboard,
            json!({"layout": "Hebrew", "layouts": ["English (US)", "Hebrew"], "index": 1})
        );
        assert_eq!(kwin.state().windows, state.windows);
    }
}

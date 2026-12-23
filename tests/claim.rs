//! `notifications claim` on a private session bus that starts a stand-in daemon on demand, as it
//! does mako. The daemon is this test binary under another name. Skipped without dbus-daemon, unless
//! SERPANTINUM_REQUIRE_DBUS is set, as it is in CI.

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use zbus::blocking::connection::Builder;
use zbus::blocking::fdo::DBusProxy;
use zbus::blocking::{Connection, MessageIterator};
use zbus::fdo::{RequestNameFlags, RequestNameReply};
use zbus::names::{BusName, WellKnownName};

const NAME: &str = "org.freedesktop.Notifications";
const TIMEOUT: Duration = Duration::from_secs(10);

/// The daemon: owns the name until it is stopped, or exits when the name is taken
#[test]
#[ignore = "run by the bus of the other tests"]
fn daemon() {
    let conn = Connection::session().unwrap();
    if take(&conn) {
        MessageIterator::from(conn).for_each(drop);
    }
}

fn take(conn: &Connection) -> bool {
    matches!(
        conn.request_name_with_flags(NAME, RequestNameFlags::DoNotQueue.into()),
        Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner)
    )
}

struct Bus {
    child: Child,
    address: String,
    /// Kept open, since the daemon the bus starts writes there too
    _stdout: BufReader<ChildStdout>,
    _dir: tempfile::TempDir,
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A bus that starts `daemon` when the name is asked for
fn bus(daemon: &str) -> Option<Bus> {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join(daemon);
    std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    let write = |name: &str, text: String| std::fs::write(dir.path().join(name), text).unwrap();
    let exec = format!("{} --ignored --exact daemon", program.display());
    write("daemon.service", format!("[D-BUS Service]\nName={NAME}\nExec={exec}\n"));
    let dir_path = dir.path().display();
    write(
        "bus.conf",
        format!(
            "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN\" \
             \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\"><busconfig><type>session</type>\
             <listen>unix:dir={dir_path}</listen><servicedir>{dir_path}</servicedir><policy context=\"default\">\
             <allow send_destination=\"*\" eavesdrop=\"true\"/><allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>"
        ),
    );
    let child = Command::new("dbus-daemon")
        .arg(format!("--config-file={}", dir.path().join("bus.conf").display()))
        .args(["--nofork", "--print-address=1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        assert!(std::env::var_os("SERPANTINUM_REQUIRE_DBUS").is_none(), "dbus-daemon is missing");
        return None;
    };
    let mut address = String::new();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    stdout.read_line(&mut address).unwrap();
    Some(Bus { child, address: address.trim().to_owned(), _stdout: stdout, _dir: dir })
}

impl Bus {
    fn connect(&self) -> Connection {
        Builder::address(self.address.as_str()).unwrap().build().unwrap()
    }

    fn start_daemon(&self) {
        let proxy = self.connect();
        let name = WellKnownName::from_static_str(NAME).unwrap();
        DBusProxy::new(&proxy).unwrap().start_service_by_name(name, 0).unwrap();
    }

    fn owner(&self) -> Option<u32> {
        let conn = self.connect();
        DBusProxy::new(&conn).unwrap().get_connection_unix_process_id(BusName::from_static_str(NAME).unwrap()).ok()
    }

    /// Takes the name as Quickshell does: at once, or whenever its owner leaves
    fn shell(&self) -> Connection {
        let conn = self.connect();
        let follower = conn.clone();
        let proxy = DBusProxy::new(&conn).unwrap();
        let changes = proxy.receive_name_owner_changed_with_args(&[(0, NAME)]).unwrap();
        if !take(&conn) {
            thread::spawn(move || {
                for change in changes {
                    if change.args().is_ok_and(|a| a.new_owner().is_none()) && take(&follower) {
                        break;
                    }
                }
            });
        }
        conn
    }

    fn claim(&self, pid: u32) -> Child {
        let mut command = Command::new(env!("CARGO_BIN_EXE_serpantinum-core"));
        command.args(["notifications", "claim", &pid.to_string()]);
        command.env("DBUS_SESSION_BUS_ADDRESS", &self.address).stderr(Stdio::piped()).spawn().unwrap()
    }
}

/// What the claim wrote, once it has exited successfully
fn finish(mut claim: Child) -> String {
    let (sender, receiver) = mpsc::channel();
    let mut stderr = claim.stderr.take().unwrap();
    thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        let _ = sender.send(text);
    });
    let Ok(text) = receiver.recv_timeout(TIMEOUT) else {
        let _ = claim.kill();
        panic!("the claim did not end");
    };
    assert!(claim.wait().unwrap().success(), "{text}");
    text
}

fn line(claim: &mut Child) -> String {
    let stderr = claim.stderr.as_mut().unwrap();
    let mut line = Vec::new();
    // One byte at a time, so nothing after the line is lost
    let mut byte = [0];
    while stderr.read_exact(&mut byte).is_ok() && byte != *b"\n" {
        line.extend(byte);
    }
    String::from_utf8(line).unwrap()
}

#[test]
fn a_standalone_daemon_gives_way_to_the_shell() {
    let Some(bus) = bus("mako") else { return };
    bus.start_daemon();
    let _shell = bus.shell();
    assert_ne!(bus.owner(), Some(std::process::id()));
    assert!(finish(bus.claim(std::process::id())).contains("stopping mako"));
    assert_eq!(bus.owner(), Some(std::process::id()));
}

#[test]
fn nothing_happens_when_the_shell_owns_the_name() {
    let Some(bus) = bus("mako") else { return };
    let _shell = bus.shell();
    assert_eq!(finish(bus.claim(std::process::id())), "");
}

#[test]
fn a_daemon_started_again_before_the_shell_waits_is_stopped_again() {
    let Some(bus) = bus(".dunst-wrapped") else { return };
    bus.start_daemon();
    let mut claim = bus.claim(std::process::id());
    assert!(line(&mut claim).contains("stopping dunst"));
    // Blocks until the daemon owns the name again
    while bus.owner().is_some() {
        thread::yield_now();
    }
    bus.start_daemon();
    assert!(line(&mut claim).contains("stopping dunst"));
    let _shell = bus.shell();
    finish(claim);
    assert_eq!(bus.owner(), Some(std::process::id()));
}

#[test]
fn any_other_owner_is_left_alone() {
    let Some(bus) = bus("plasmashell") else { return };
    bus.start_daemon();
    let daemon = bus.owner().unwrap();
    let mut claim = bus.claim(std::process::id());
    assert!(line(&mut claim).contains("plasmashell"));
    assert_eq!(bus.owner(), Some(daemon));
    let _shell = bus.shell();
    assert!(Path::new(&format!("/proc/{daemon}")).exists());
    // SAFETY: the daemon is this test's own, started by its bus
    unsafe { libc::kill(daemon as libc::pid_t, libc::SIGTERM) };
    finish(claim);
    assert_eq!(bus.owner(), Some(std::process::id()));
}

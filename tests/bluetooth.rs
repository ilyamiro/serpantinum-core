use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use zbus::blocking::connection::Builder;
use zbus::blocking::{Connection, Proxy};
use zbus::message::Header;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue};

const NOTIFY_SERVER: &str = "org.freedesktop.Notifications";
const NOTIFY_PATH: &str = "/org/freedesktop/Notifications";
const BLUEZ_BUS: &str = "org.bluez";
const BLUEZ_PATH: &str = "/org/bluez";
const AGENT_PATH: &str = "/org/serpantinum/agent";
const AGENT_IFACE: &str = "org.bluez.Agent1";
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum BlueZError {
    #[zbus(error)]
    ZBus(zbus::Error),
    AlreadyExists(String),
    DoesNotExist(String),
}

#[derive(Debug, Clone)]
struct Notification {
    id: u32,
    app: String,
    replaces: u32,
    summary: String,
    body: String,
    actions: Vec<String>,
    hints: HashMap<String, OwnedValue>,
    expire: i32,
}

#[derive(Default)]
struct NotifLog {
    sent: Mutex<Vec<Notification>>,
    closed: Mutex<Vec<u32>>,
}

struct FakeNotifications {
    next: u32,
    log: Arc<NotifLog>,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl FakeNotifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &mut self,
        app: String,
        replaces: u32,
        _icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        expire: i32,
    ) -> u32 {
        self.next += 1;
        let id = self.next;
        self.log.sent.lock().unwrap().push(Notification { id, app, replaces, summary, body, actions, hints, expire });
        id
    }

    fn close_notification(&self, id: u32) {
        self.log.closed.lock().unwrap().push(id);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ManagerCall {
    Register { sender: String, path: String, capability: String },
    Unregister { sender: String, path: String },
    RequestDefault { sender: String, path: String },
}

#[derive(Default)]
struct BlueZLog {
    calls: Mutex<Vec<ManagerCall>>,
    registered: Mutex<Option<(String, String)>>,
    default_agent: Mutex<Option<(String, String)>>,
    fail_first_already_exists: AtomicBool,
}

struct FakeAgentManager {
    log: Arc<BlueZLog>,
}

#[zbus::interface(name = "org.bluez.AgentManager1")]
impl FakeAgentManager {
    fn register_agent(
        &self,
        #[zbus(header)] header: Header<'_>,
        agent: OwnedObjectPath,
        capability: String,
    ) -> Result<(), BlueZError> {
        let sender = header.sender().map(|s| s.to_string()).unwrap_or_default();
        self.log.calls.lock().unwrap().push(ManagerCall::Register {
            sender: sender.clone(),
            path: agent.to_string(),
            capability,
        });
        if self.log.fail_first_already_exists.swap(false, Ordering::SeqCst) {
            return Err(BlueZError::AlreadyExists("already exists".into()));
        }
        *self.log.registered.lock().unwrap() = Some((sender, agent.to_string()));
        Ok(())
    }

    fn unregister_agent(&self, #[zbus(header)] header: Header<'_>, agent: OwnedObjectPath) -> Result<(), BlueZError> {
        let sender = header.sender().map(|s| s.to_string()).unwrap_or_default();
        self.log
            .calls
            .lock()
            .unwrap()
            .push(ManagerCall::Unregister { sender: sender.clone(), path: agent.to_string() });
        let mut reg = self.log.registered.lock().unwrap();
        if reg.as_ref().is_some_and(|(s, p)| s == &sender && p == agent.as_str()) {
            *reg = None;
            let mut def = self.log.default_agent.lock().unwrap();
            if def.as_ref().is_some_and(|(s, p)| s == &sender && p == agent.as_str()) {
                *def = None;
            }
            Ok(())
        } else {
            Err(BlueZError::DoesNotExist("not registered".into()))
        }
    }

    fn request_default_agent(
        &self,
        #[zbus(header)] header: Header<'_>,
        agent: OwnedObjectPath,
    ) -> Result<(), BlueZError> {
        let sender = header.sender().map(|s| s.to_string()).unwrap_or_default();
        self.log
            .calls
            .lock()
            .unwrap()
            .push(ManagerCall::RequestDefault { sender: sender.clone(), path: agent.to_string() });
        if self.log.registered.lock().unwrap().as_ref().is_some_and(|(s, p)| s == &sender && p == agent.as_str()) {
            *self.log.default_agent.lock().unwrap() = Some((sender, agent.to_string()));
            Ok(())
        } else {
            Err(BlueZError::DoesNotExist("not registered".into()))
        }
    }
}

struct FakeDevice {
    alias: String,
    name: String,
    address: String,
    trusted: bool,
}

#[zbus::interface(name = "org.bluez.Device1")]
impl FakeDevice {
    #[zbus(property)]
    fn alias(&self) -> &str {
        &self.alias
    }

    #[zbus(property)]
    fn name(&self) -> &str {
        &self.name
    }

    #[zbus(property)]
    fn address(&self) -> &str {
        &self.address
    }

    #[zbus(property)]
    fn trusted(&self) -> bool {
        self.trusted
    }
}

struct Bus {
    daemon: Child,
    address: String,
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

fn spawn_bus() -> Option<Bus> {
    let mut daemon = Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address=1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut address = String::new();
    BufReader::new(daemon.stdout.take()?).read_line(&mut address).ok()?;
    Some(Bus { daemon, address: address.trim().to_string() })
}

struct GuardedChild(Child);

impl Drop for GuardedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Harness {
    session: Bus,
    system: Bus,
    children: Vec<GuardedChild>,
}

impl Harness {
    fn new() -> Option<Self> {
        let session = spawn_bus()?;
        let system = spawn_bus()?;
        Some(Self { session, system, children: Vec::new() })
    }

    fn start_notifications(&self) -> (Connection, Arc<NotifLog>) {
        let log = Arc::new(NotifLog::default());
        let server = FakeNotifications { next: 0, log: Arc::clone(&log) };
        let conn = Builder::address(self.session.address.as_str())
            .unwrap()
            .name(NOTIFY_SERVER)
            .unwrap()
            .serve_at(NOTIFY_PATH, server)
            .unwrap()
            .build()
            .unwrap();
        (conn, log)
    }

    fn start_bluez(
        &self,
        devices: Vec<(&str, FakeDevice)>,
        fail_first_already_exists: bool,
    ) -> (Connection, Arc<BlueZLog>) {
        let log = Arc::new(BlueZLog::default());
        log.fail_first_already_exists.store(fail_first_already_exists, Ordering::SeqCst);
        let manager = FakeAgentManager { log: Arc::clone(&log) };
        let mut builder = Builder::address(self.system.address.as_str())
            .unwrap()
            .name(BLUEZ_BUS)
            .unwrap()
            .serve_at(BLUEZ_PATH, manager)
            .unwrap();
        for (path, dev) in devices {
            builder = builder.serve_at(path, dev).unwrap();
        }
        (builder.build().unwrap(), log)
    }

    fn spawn_daemon(&mut self, extra_env: &[(&str, &str)]) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_serpantinum-core"));
        cmd.env("DBUS_SESSION_BUS_ADDRESS", &self.session.address)
            .env("DBUS_SYSTEM_BUS_ADDRESS", &self.system.address)
            .env_remove("XDG_CURRENT_DESKTOP")
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        self.children.push(GuardedChild(cmd.spawn().unwrap()));
        let conn = Builder::address(self.session.address.as_str()).unwrap().build().unwrap();
        wait_until("daemon takes org.serpantinum.Core", || {
            zbus::blocking::fdo::DBusProxy::new(&conn)
                .ok()
                .and_then(|p| p.name_has_owner("org.serpantinum.Core".try_into().unwrap()).ok())
                .unwrap_or(false)
        });
    }

    fn spawn_agent_client(&self, extra_env: &[(&str, &str)]) -> GuardedChild {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_serpantinum-core"));
        cmd.args(["bluetooth", "agent"])
            .env("DBUS_SESSION_BUS_ADDRESS", &self.session.address)
            .env("DBUS_SYSTEM_BUS_ADDRESS", &self.system.address)
            .env_remove("XDG_CURRENT_DESKTOP")
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        GuardedChild(cmd.spawn().unwrap())
    }

    fn run_cli(&self, args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_serpantinum-core"))
            .args(args)
            .env("DBUS_SESSION_BUS_ADDRESS", &self.session.address)
            .env("DBUS_SYSTEM_BUS_ADDRESS", &self.system.address)
            .output()
            .unwrap()
    }
}

fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        sleep(Duration::from_millis(15));
    }
}

fn wait_notif(log: &NotifLog, index: usize) -> Notification {
    wait_until("notification", || log.sent.lock().unwrap().len() > index);
    log.sent.lock().unwrap()[index].clone()
}

fn wait_closed(log: &NotifLog, id: u32) {
    wait_until("CloseNotification", || log.closed.lock().unwrap().contains(&id));
}

fn agent_proxy(conn: &Connection, log: &BlueZLog) -> Proxy<'static> {
    wait_until("agent registered", || log.default_agent.lock().unwrap().is_some());
    let (sender, path) = log.default_agent.lock().unwrap().clone().unwrap();
    Proxy::new_owned(conn.clone(), sender, path, AGENT_IFACE).unwrap()
}

fn invoke_action(notif_conn: &Connection, id: u32, action: &str) {
    notif_conn.emit_signal(None::<()>, NOTIFY_PATH, NOTIFY_SERVER, "ActionInvoked", &(id, action)).unwrap();
}

fn close_signal(notif_conn: &Connection, id: u32) {
    notif_conn.emit_signal(None::<()>, NOTIFY_PATH, NOTIFY_SERVER, "NotificationClosed", &(id, 2u32)).unwrap();
}

fn dbus_error_name(err: &zbus::Error) -> Option<&str> {
    match err {
        zbus::Error::MethodError(name, _, _) => Some(name.as_str()),
        _ => None,
    }
}

macro_rules! need_harness {
    () => {
        match Harness::new() {
            Some(h) => h,
            None => {
                assert!(std::env::var_os("SERPANTINUM_REQUIRE_DBUS").is_none(), "dbus-daemon is required");
                eprintln!("no dbus-daemon, skipped");
                return;
            }
        }
    };
}

#[test]
fn registers_on_lease_and_unregisters_when_last_client_leaves() {
    let mut h = need_harness!();
    let (_bluez, bz_log) = h.start_bluez(vec![], false);
    h.spawn_daemon(&[]);

    sleep(Duration::from_millis(150));
    assert!(bz_log.calls.lock().unwrap().is_empty());

    let client1 = h.spawn_agent_client(&[]);
    wait_until("default agent set", || bz_log.default_agent.lock().unwrap().is_some());
    {
        let calls = bz_log.calls.lock().unwrap();
        assert!(calls.iter().any(|c| matches!(
            c,
            ManagerCall::Register { path, capability, .. } if path == AGENT_PATH && capability == "DisplayYesNo"
        )));
        assert!(calls.iter().any(|c| matches!(c, ManagerCall::RequestDefault { path, .. } if path == AGENT_PATH)));
    }

    let client2 = h.spawn_agent_client(&[]);
    sleep(Duration::from_millis(150));
    drop(client1);
    sleep(Duration::from_millis(200));
    assert!(bz_log.registered.lock().unwrap().is_some());

    drop(client2);
    wait_until("agent unregistered", || bz_log.registered.lock().unwrap().is_none());
    assert!(
        bz_log
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| matches!(c, ManagerCall::Unregister { path, .. } if path == AGENT_PATH))
    );

    let _client3 = h.spawn_agent_client(&[]);
    wait_until("agent re-registered", || bz_log.default_agent.lock().unwrap().is_some());
}

#[test]
fn recovers_from_already_exists_on_registration() {
    let mut h = need_harness!();
    let (_bluez, bz_log) = h.start_bluez(vec![], true);
    h.spawn_daemon(&[]);
    let _client = h.spawn_agent_client(&[]);

    wait_until("registered after retry", || bz_log.default_agent.lock().unwrap().is_some());
    let calls = bz_log.calls.lock().unwrap();
    let register_count = calls.iter().filter(|c| matches!(c, ManagerCall::Register { .. })).count();
    let unregister_count = calls.iter().filter(|c| matches!(c, ManagerCall::Unregister { .. })).count();
    assert_eq!(register_count, 2);
    assert_eq!(unregister_count, 1);
}

#[test]
fn reregisters_when_bluez_starts_late_and_restarts() {
    let mut h = need_harness!();
    h.spawn_daemon(&[]);
    let _client = h.spawn_agent_client(&[]);
    sleep(Duration::from_millis(200));

    let (bluez1, log1) = h.start_bluez(vec![], false);
    wait_until("registered on late BlueZ", || log1.default_agent.lock().unwrap().is_some());

    let _ = bluez1.close();
    sleep(Duration::from_millis(150));

    let (_bluez2, log2) = h.start_bluez(vec![], false);
    wait_until("re-registered after BlueZ restart", || log2.default_agent.lock().unwrap().is_some());
}

#[test]
fn request_confirmation_handles_accept_reject_dismiss_and_timeout() {
    let mut h = need_harness!();
    let (notif_conn, notif_log) = h.start_notifications();
    let dev_path = "/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF";
    let (bluez_conn, bz_log) = h.start_bluez(
        vec![(
            dev_path,
            FakeDevice {
                alias: "Pixel 9".into(),
                name: "Pixel".into(),
                address: "AA:BB:CC:DD:EE:FF".into(),
                trusted: false,
            },
        )],
        false,
    );
    h.spawn_daemon(&[("SERPANTINUM_BT_TIMEOUT_MS", "400")]);
    let _client = h.spawn_agent_client(&[]);
    let proxy = agent_proxy(&bluez_conn, &bz_log);
    let dev = ObjectPath::try_from(dev_path).unwrap();

    let call = {
        let proxy = proxy.clone();
        let dev = dev.to_owned();
        std::thread::spawn(move || proxy.call_method("RequestConfirmation", &(&dev, 42u32)))
    };
    let n = wait_notif(&notif_log, 0);
    assert_eq!(n.app, "Bluetooth");
    assert_eq!(n.expire, 0);
    assert_eq!(u8::try_from(&n.hints["urgency"]).unwrap(), 2);
    assert_eq!(<&str>::try_from(&n.hints["image-path"]).unwrap(), "bluetooth");
    assert!(n.summary.contains("Pixel 9"));
    assert!(n.body.contains("000042"));
    assert_eq!(n.actions, vec!["accept", "Accept", "reject", "Reject"]);
    invoke_action(&notif_conn, n.id, "accept");
    assert!(call.join().unwrap().is_ok());
    wait_closed(&notif_log, n.id);

    let call = {
        let proxy = proxy.clone();
        let dev = dev.to_owned();
        std::thread::spawn(move || proxy.call_method("RequestConfirmation", &(&dev, 123456u32)))
    };
    let n = wait_notif(&notif_log, 1);
    invoke_action(&notif_conn, n.id, "reject");
    let err = call.join().unwrap().unwrap_err();
    assert_eq!(dbus_error_name(&err), Some("org.bluez.Error.Rejected"));
    wait_closed(&notif_log, n.id);

    let call = {
        let proxy = proxy.clone();
        let dev = dev.to_owned();
        std::thread::spawn(move || proxy.call_method("RequestConfirmation", &(&dev, 654321u32)))
    };
    let n = wait_notif(&notif_log, 2);
    close_signal(&notif_conn, n.id);
    let err = call.join().unwrap().unwrap_err();
    assert_eq!(dbus_error_name(&err), Some("org.bluez.Error.Rejected"));

    let call = {
        let proxy = proxy.clone();
        let dev = dev.to_owned();
        std::thread::spawn(move || proxy.call_method("RequestConfirmation", &(&dev, 111222u32)))
    };
    let n = wait_notif(&notif_log, 3);
    let err = call.join().unwrap().unwrap_err();
    assert_eq!(dbus_error_name(&err), Some("org.bluez.Error.Rejected"));
    wait_closed(&notif_log, n.id);
}

#[test]
fn cancel_interrupts_pending_prompt_without_blocking() {
    let mut h = need_harness!();
    let (_notif_conn, notif_log) = h.start_notifications();
    let dev_path = "/org/bluez/hci0/dev_11_22_33_44_55_66";
    let (bluez_conn, bz_log) = h.start_bluez(
        vec![(
            dev_path,
            FakeDevice {
                alias: "Phone".into(),
                name: String::new(),
                address: "11:22:33:44:55:66".into(),
                trusted: false,
            },
        )],
        false,
    );
    h.spawn_daemon(&[]);
    let _client = h.spawn_agent_client(&[]);
    let proxy = agent_proxy(&bluez_conn, &bz_log);
    let dev = ObjectPath::try_from(dev_path).unwrap();

    let call = {
        let proxy = proxy.clone();
        let dev = dev.to_owned();
        std::thread::spawn(move || proxy.call_method("RequestConfirmation", &(&dev, 999888u32)))
    };
    let n = wait_notif(&notif_log, 0);

    proxy.call_method("Cancel", &()).unwrap();
    let err = call.join().unwrap().unwrap_err();
    assert_eq!(dbus_error_name(&err), Some("org.bluez.Error.Canceled"));
    wait_closed(&notif_log, n.id);
}

#[test]
fn authorize_request_and_service_respect_trusted_flag() {
    let mut h = need_harness!();
    let (notif_conn, notif_log) = h.start_notifications();
    let untrusted_path = "/org/bluez/hci0/dev_AA_00_00_00_00_01";
    let trusted_path = "/org/bluez/hci0/dev_AA_00_00_00_00_02";
    let (bluez_conn, bz_log) = h.start_bluez(
        vec![
            (
                untrusted_path,
                FakeDevice {
                    alias: String::new(),
                    name: "Bose QC".into(),
                    address: "AA:00:00:00:00:01".into(),
                    trusted: false,
                },
            ),
            (
                trusted_path,
                FakeDevice {
                    alias: "My Headphones".into(),
                    name: "Headphones".into(),
                    address: "AA:00:00:00:00:02".into(),
                    trusted: true,
                },
            ),
        ],
        false,
    );
    h.spawn_daemon(&[]);
    let _client = h.spawn_agent_client(&[]);
    let proxy = agent_proxy(&bluez_conn, &bz_log);

    let trusted = ObjectPath::try_from(trusted_path).unwrap();
    proxy.call_method("AuthorizeService", &(&trusted, "0000110b-0000-1000-8000-00805f9b34fb")).unwrap();
    assert!(notif_log.sent.lock().unwrap().is_empty());

    let untrusted = ObjectPath::try_from(untrusted_path).unwrap();
    let call = {
        let proxy = proxy.clone();
        let dev = untrusted.to_owned();
        std::thread::spawn(move || proxy.call_method("RequestAuthorization", &(&dev,)))
    };
    let n = wait_notif(&notif_log, 0);
    assert!(n.summary.contains("Bose QC"));
    invoke_action(&notif_conn, n.id, "accept");
    assert!(call.join().unwrap().is_ok());

    let call = {
        let proxy = proxy.clone();
        let dev = untrusted.to_owned();
        std::thread::spawn(move || {
            proxy.call_method("AuthorizeService", &(&dev, "0000110b-0000-1000-8000-00805f9b34fb"))
        })
    };
    let n = wait_notif(&notif_log, 1);
    assert!(n.summary.contains("Bose QC"));
    invoke_action(&notif_conn, n.id, "reject");
    let err = call.join().unwrap().unwrap_err();
    assert_eq!(dbus_error_name(&err), Some("org.bluez.Error.Rejected"));
}

#[test]
fn display_passkey_and_pin_code_update_in_place_and_close_on_cancel() {
    let mut h = need_harness!();
    let (_notif_conn, notif_log) = h.start_notifications();
    let dev_path = "/org/bluez/hci0/dev_22_33_44_55_66_77";
    let (bluez_conn, bz_log) = h.start_bluez(
        vec![(
            dev_path,
            FakeDevice {
                alias: "Keychron K2".into(),
                name: String::new(),
                address: "22:33:44:55:66:77".into(),
                trusted: false,
            },
        )],
        false,
    );
    h.spawn_daemon(&[]);
    let _client = h.spawn_agent_client(&[]);
    let proxy = agent_proxy(&bluez_conn, &bz_log);
    let dev = ObjectPath::try_from(dev_path).unwrap();

    proxy.call_method("DisplayPasskey", &(&dev, 7890u32, 0u16)).unwrap();
    let n1 = wait_notif(&notif_log, 0);
    assert_eq!(n1.replaces, 0);
    assert!(n1.actions.is_empty());
    assert!(n1.body.contains("007890"));
    assert!(n1.body.contains("Keychron K2"));

    proxy.call_method("DisplayPasskey", &(&dev, 7890u32, 3u16)).unwrap();
    let n2 = wait_notif(&notif_log, 1);
    assert_eq!(n2.replaces, n1.id);
    assert!(n2.body.contains("007890 (3/6)"));

    proxy.call_method("Cancel", &()).unwrap();
    wait_closed(&notif_log, n2.id);

    proxy.call_method("DisplayPinCode", &(&dev, "4321")).unwrap();
    let n3 = wait_notif(&notif_log, 2);
    assert_eq!(n3.replaces, 0);
    assert!(n3.body.contains("4321"));
}

#[test]
fn pin_and_passkey_requests_reject_with_info_notification() {
    let mut h = need_harness!();
    let (_notif_conn, notif_log) = h.start_notifications();
    let dev_path = "/org/bluez/hci0/dev_12_34_56_78_9A_BC";
    let (bluez_conn, bz_log) = h.start_bluez(
        vec![(
            dev_path,
            FakeDevice {
                alias: String::new(),
                name: String::new(),
                address: "12:34:56:78:9A:BC".into(),
                trusted: false,
            },
        )],
        false,
    );
    h.spawn_daemon(&[]);
    let _client = h.spawn_agent_client(&[]);
    let proxy = agent_proxy(&bluez_conn, &bz_log);
    let dev = ObjectPath::try_from(dev_path).unwrap();

    let err = proxy.call_method("RequestPinCode", &(&dev,)).unwrap_err();
    assert_eq!(dbus_error_name(&err), Some("org.bluez.Error.Rejected"));
    let n1 = wait_notif(&notif_log, 0);
    assert!(n1.actions.is_empty());
    assert!(n1.body.contains("12:34:56:78:9A:BC"));
    assert!(n1.body.contains("bluetoothctl"));

    let fallback_dev = ObjectPath::try_from("/org/bluez/hci0/dev_DE_AD_BE_EF_00_01").unwrap();
    let err = proxy.call_method("RequestPasskey", &(&fallback_dev,)).unwrap_err();
    assert_eq!(dbus_error_name(&err), Some("org.bluez.Error.Rejected"));
    let n2 = wait_notif(&notif_log, 1);
    assert!(n2.body.contains("DE:AD:BE:EF:00:01"));
    assert!(n2.body.contains("bluetoothctl"));
}

#[test]
fn locked_session_rejects_untrusted_requests_and_allows_trusted_service() {
    let mut h = need_harness!();
    let (notif_conn, notif_log) = h.start_notifications();
    let untrusted_path = "/org/bluez/hci0/dev_33_44_55_66_77_88";
    let trusted_path = "/org/bluez/hci0/dev_33_44_55_66_77_99";
    let (bluez_conn, bz_log) = h.start_bluez(
        vec![
            (
                untrusted_path,
                FakeDevice {
                    alias: "Stranger".into(),
                    name: String::new(),
                    address: "33:44:55:66:77:88".into(),
                    trusted: false,
                },
            ),
            (
                trusted_path,
                FakeDevice {
                    alias: "Trusted Mouse".into(),
                    name: String::new(),
                    address: "33:44:55:66:77:99".into(),
                    trusted: true,
                },
            ),
        ],
        false,
    );
    let lock_dir = tempfile::tempdir().unwrap();
    let lock_file = lock_dir.path().join("locked");
    std::fs::write(&lock_file, "").unwrap();

    h.spawn_daemon(&[]);
    let _client = h.spawn_agent_client(&[("QS_RUN_LOCK", lock_dir.path().to_str().unwrap())]);
    let proxy = agent_proxy(&bluez_conn, &bz_log);

    let untrusted = ObjectPath::try_from(untrusted_path).unwrap();
    let trusted = ObjectPath::try_from(trusted_path).unwrap();

    assert_eq!(
        dbus_error_name(&proxy.call_method("RequestConfirmation", &(&untrusted, 123456u32)).unwrap_err()),
        Some("org.bluez.Error.Rejected")
    );
    assert_eq!(
        dbus_error_name(&proxy.call_method("RequestAuthorization", &(&untrusted,)).unwrap_err()),
        Some("org.bluez.Error.Rejected")
    );
    assert_eq!(
        dbus_error_name(&proxy.call_method("AuthorizeService", &(&untrusted, "uuid")).unwrap_err()),
        Some("org.bluez.Error.Rejected")
    );
    proxy.call_method("DisplayPasskey", &(&untrusted, 123456u32, 0u16)).unwrap();
    proxy.call_method("AuthorizeService", &(&trusted, "uuid")).unwrap();
    assert!(notif_log.sent.lock().unwrap().is_empty());

    std::fs::remove_file(&lock_file).unwrap();
    let call = {
        let proxy = proxy.clone();
        let dev = untrusted.to_owned();
        std::thread::spawn(move || proxy.call_method("RequestConfirmation", &(&dev, 555666u32)))
    };
    let n = wait_notif(&notif_log, 0);
    invoke_action(&notif_conn, n.id, "accept");
    assert!(call.join().unwrap().is_ok());
}

#[test]
fn skips_registration_on_gnome_and_kde() {
    let mut h = need_harness!();
    let (_bluez, bz_log) = h.start_bluez(vec![], false);
    h.spawn_daemon(&[]);

    let gnome = h.spawn_agent_client(&[("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")]);
    sleep(Duration::from_millis(250));
    assert!(bz_log.calls.lock().unwrap().is_empty());
    drop(gnome);

    let kde = h.spawn_agent_client(&[("XDG_CURRENT_DESKTOP", "KDE")]);
    sleep(Duration::from_millis(250));
    assert!(bz_log.calls.lock().unwrap().is_empty());
    drop(kde);

    let _hypr = h.spawn_agent_client(&[("XDG_CURRENT_DESKTOP", "Hyprland")]);
    wait_until("registered on Hyprland", || bz_log.default_agent.lock().unwrap().is_some());
}

#[test]
fn rejects_when_no_notification_server_is_running() {
    let mut h = need_harness!();
    let dev_path = "/org/bluez/hci0/dev_99_88_77_66_55_44";
    let (bluez_conn, bz_log) = h.start_bluez(
        vec![(
            dev_path,
            FakeDevice {
                alias: "Headset".into(),
                name: String::new(),
                address: "99:88:77:66:55:44".into(),
                trusted: false,
            },
        )],
        false,
    );
    h.spawn_daemon(&[]);
    let _client = h.spawn_agent_client(&[]);
    let proxy = agent_proxy(&bluez_conn, &bz_log);
    let dev = ObjectPath::try_from(dev_path).unwrap();

    let err = proxy.call_method("RequestConfirmation", &(&dev, 123456u32)).unwrap_err();
    assert_eq!(dbus_error_name(&err), Some("org.bluez.Error.Rejected"));
}

#[test]
fn translates_notifications_and_replaces_same_device_prompt() {
    let mut h = need_harness!();
    let (notif_conn, notif_log) = h.start_notifications();
    let dev_path = "/org/bluez/hci0/dev_44_55_66_77_88_99";
    let (bluez_conn, bz_log) = h.start_bluez(
        vec![(
            dev_path,
            FakeDevice {
                alias: "Clavier".into(),
                name: String::new(),
                address: "44:55:66:77:88:99".into(),
                trusted: false,
            },
        )],
        false,
    );

    let root = tempfile::tempdir().unwrap();
    let langs = root.path().join("assets/languages");
    std::fs::create_dir_all(&langs).unwrap();
    std::fs::write(
        langs.join("fr.json"),
        r#"{
          "network": {
            "bluetooth": {
              "agent": {
                "pair_title": "Associer {name} ?",
                "confirm_body": "Confirmer {code} sur {name}",
                "accept": "Accepter",
                "reject": "Refuser"
              }
            }
          }
        }"#,
    )
    .unwrap();
    let settings = root.path().join("settings.json");
    std::fs::write(&settings, r#"{"general":{"language":"fr"}}"#).unwrap();

    h.spawn_daemon(&[]);
    let _client = h.spawn_agent_client(&[
        ("SERPANTINUM_DIR", root.path().to_str().unwrap()),
        ("QS_SETTINGS", settings.to_str().unwrap()),
    ]);
    let proxy = agent_proxy(&bluez_conn, &bz_log);
    let dev = ObjectPath::try_from(dev_path).unwrap();

    let first = {
        let proxy = proxy.clone();
        let dev = dev.to_owned();
        std::thread::spawn(move || proxy.call_method("RequestConfirmation", &(&dev, 111111u32)))
    };
    let n1 = wait_notif(&notif_log, 0);
    assert_eq!(n1.summary, "Associer Clavier ?");
    assert_eq!(n1.body, "Confirmer 111111 sur Clavier");
    assert_eq!(n1.actions, vec!["accept", "Accepter", "reject", "Refuser"]);

    let second = {
        let proxy = proxy.clone();
        let dev = dev.to_owned();
        std::thread::spawn(move || proxy.call_method("RequestConfirmation", &(&dev, 222222u32)))
    };
    let err = first.join().unwrap().unwrap_err();
    assert_eq!(dbus_error_name(&err), Some("org.bluez.Error.Canceled"));
    wait_closed(&notif_log, n1.id);

    let n2 = wait_notif(&notif_log, 1);
    assert_eq!(n2.body, "Confirmer 222222 sur Clavier");
    invoke_action(&notif_conn, n2.id, "accept");
    assert!(second.join().unwrap().is_ok());
}

#[test]
fn quit_unregisters_and_client_resubscribes_after_daemon_restart() {
    let h = need_harness!();
    let (_bluez, bz_log) = h.start_bluez(vec![], false);
    let _client = h.spawn_agent_client(&[]);

    wait_until("initial register", || bz_log.default_agent.lock().unwrap().is_some());
    let first_sender = bz_log.default_agent.lock().unwrap().clone().unwrap().0;

    let out = h.run_cli(&["quit"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    wait_until("unregistered on quit", || {
        bz_log
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| matches!(c, ManagerCall::Unregister { path, .. } if path == AGENT_PATH))
    });

    wait_until("re-registered by new daemon", || {
        bz_log.default_agent.lock().unwrap().as_ref().is_some_and(|(s, _)| s != &first_sender)
    });

    let _ = h.run_cli(&["quit"]);
}

#[test]
fn release_cancels_pending_and_waits_for_bluez_restart() {
    let mut h = need_harness!();
    let (_notif_conn, notif_log) = h.start_notifications();
    let dev_path = "/org/bluez/hci0/dev_AA_11_BB_22_CC_33";
    let (bluez_conn, bz_log) = h.start_bluez(
        vec![(
            dev_path,
            FakeDevice {
                alias: "Speaker".into(),
                name: String::new(),
                address: "AA:11:BB:22:CC:33".into(),
                trusted: false,
            },
        )],
        false,
    );
    h.spawn_daemon(&[]);
    let _client = h.spawn_agent_client(&[]);
    let proxy = agent_proxy(&bluez_conn, &bz_log);
    let dev = ObjectPath::try_from(dev_path).unwrap();

    let call = {
        let proxy = proxy.clone();
        let dev = dev.to_owned();
        std::thread::spawn(move || proxy.call_method("RequestConfirmation", &(&dev, 444555u32)))
    };
    let n = wait_notif(&notif_log, 0);

    let before_calls = bz_log.calls.lock().unwrap().len();
    proxy.call_method("Release", &()).unwrap();
    let err = call.join().unwrap().unwrap_err();
    assert_eq!(dbus_error_name(&err), Some("org.bluez.Error.Canceled"));
    wait_closed(&notif_log, n.id);

    sleep(Duration::from_millis(200));
    assert_eq!(bz_log.calls.lock().unwrap().len(), before_calls);

    let _ = bluez_conn.close();
    sleep(Duration::from_millis(150));
    let (_bluez2, bz_log2) = h.start_bluez(vec![], false);
    wait_until("re-registered after BlueZ restart", || bz_log2.default_agent.lock().unwrap().is_some());
}

#[test]
fn concurrent_requests_for_different_devices_do_not_cancel_each_other() {
    let mut h = need_harness!();
    let (notif_conn, notif_log) = h.start_notifications();
    let dev_a_path = "/org/bluez/hci0/dev_AA_AA_AA_AA_AA_01";
    let dev_b_path = "/org/bluez/hci0/dev_BB_BB_BB_BB_BB_02";
    let (bluez_conn, bz_log) = h.start_bluez(
        vec![
            (
                dev_a_path,
                FakeDevice {
                    alias: "Device A".into(),
                    name: String::new(),
                    address: "AA:AA:AA:AA:AA:01".into(),
                    trusted: false,
                },
            ),
            (
                dev_b_path,
                FakeDevice {
                    alias: "Device B".into(),
                    name: String::new(),
                    address: "BB:BB:BB:BB:BB:02".into(),
                    trusted: false,
                },
            ),
        ],
        false,
    );
    h.spawn_daemon(&[]);
    let _client = h.spawn_agent_client(&[]);
    let proxy = agent_proxy(&bluez_conn, &bz_log);
    let dev_a = ObjectPath::try_from(dev_a_path).unwrap();
    let dev_b = ObjectPath::try_from(dev_b_path).unwrap();

    let call_a = {
        let proxy = proxy.clone();
        let dev = dev_a.to_owned();
        std::thread::spawn(move || proxy.call_method("RequestConfirmation", &(&dev, 100001u32)))
    };
    let call_b = {
        let proxy = proxy.clone();
        let dev = dev_b.to_owned();
        std::thread::spawn(move || proxy.call_method("RequestConfirmation", &(&dev, 200002u32)))
    };

    wait_until("both notifications arrived", || notif_log.sent.lock().unwrap().len() == 2);
    let sent = notif_log.sent.lock().unwrap().clone();
    let notif_a = sent.iter().find(|n| n.summary.contains("Device A")).unwrap();
    let notif_b = sent.iter().find(|n| n.summary.contains("Device B")).unwrap();

    invoke_action(&notif_conn, notif_b.id, "reject");
    invoke_action(&notif_conn, notif_a.id, "accept");

    assert!(call_a.join().unwrap().is_ok());
    assert_eq!(dbus_error_name(&call_b.join().unwrap().unwrap_err()), Some("org.bluez.Error.Rejected"));
}

#[test]
fn notification_server_disconnect_rejects_prompt_immediately() {
    let mut h = need_harness!();
    let (notif_conn, notif_log) = h.start_notifications();
    let dev_path = "/org/bluez/hci0/dev_CC_CC_CC_CC_CC_03";
    let (bluez_conn, bz_log) = h.start_bluez(
        vec![(
            dev_path,
            FakeDevice {
                alias: "Watch".into(),
                name: String::new(),
                address: "CC:CC:CC:CC:CC:03".into(),
                trusted: false,
            },
        )],
        false,
    );
    h.spawn_daemon(&[]);
    let _client = h.spawn_agent_client(&[]);
    let proxy = agent_proxy(&bluez_conn, &bz_log);
    let dev = ObjectPath::try_from(dev_path).unwrap();

    let call = {
        let proxy = proxy.clone();
        let dev = dev.to_owned();
        std::thread::spawn(move || proxy.call_method("RequestConfirmation", &(&dev, 777888u32)))
    };
    wait_notif(&notif_log, 0);

    let _ = notif_conn.close();
    let err = call.join().unwrap().unwrap_err();
    assert_eq!(dbus_error_name(&err), Some("org.bluez.Error.Rejected"));
}

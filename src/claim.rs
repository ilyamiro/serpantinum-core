//! Hands org.freedesktop.Notifications to the shell. Whoever asks for that name first keeps it, so
//! a notification daemon that started earlier has to exit before the shell, which waits for the
//! name, gets it. Every step follows a change of owner on the bus, never a delay. Once the shell owns
//! the name those daemons exit on their own, and none is disabled for other sessions.

use std::path::Path;

use zbus::blocking::Connection;
use zbus::blocking::fdo::DBusProxy;
use zbus::names::BusName;

const NAME: &str = "org.freedesktop.Notifications";
/// Programs that do nothing but show notifications. Desktops and shells that serve them too, such as
/// plasmashell, gnome-shell or xfce4-notifyd, are not to be stopped.
const STANDALONE: &[&str] = &[
    "deadd-notification-center",
    "dunst",
    "fnott",
    "mako",
    "notification-daemon",
    "notify-osd",
    "swaync",
    "tiramisu",
    "wired",
];

/// A program's name without the dressing of a Nix wrapper, `.mako-wrapped`, or of a file replaced
/// by an upgrade while it runs
fn program(exe: &Path) -> Option<&str> {
    let name = exe.file_name()?.to_str()?;
    let name = name.strip_suffix(" (deleted)").unwrap_or(name);
    Some(name.strip_prefix('.').and_then(|n| n.strip_suffix("-wrapped")).unwrap_or(name))
}

/// Returns once `pid` owns the name
pub fn claim(conn: &Connection, pid: u32) -> Result<(), String> {
    let bus = DBusProxy::new(conn).map_err(|e| e.to_string())?;
    // Followed before the first look, so no change goes unseen
    let changes = bus.receive_name_owner_changed_with_args(&[(0, NAME)]).map_err(|e| e.to_string())?;
    let mut changes = changes.into_iter();
    let name = BusName::from_static_str(NAME).map_err(|e| e.to_string())?;
    loop {
        // An owner that is gone by now is followed by a change
        let owner = bus
            .get_name_owner(name.clone())
            .and_then(|owner| bus.get_connection_unix_process_id(owner.into_inner().into()));
        if let Ok(owner) = owner {
            if owner == pid {
                return Ok(());
            }
            let exe = std::fs::read_link(format!("/proc/{owner}/exe")).unwrap_or_default();
            let program = program(&exe).unwrap_or("an unknown program");
            if STANDALONE.contains(&program) {
                eprintln!("serpantinum-core: stopping {program}, which owns {NAME}");
                // SAFETY: kill has no preconditions; the owner is a positive process id
                unsafe { libc::kill(owner as libc::pid_t, libc::SIGTERM) };
            } else {
                eprintln!("serpantinum-core: {NAME} is owned by {program} (process {owner}), which is left alone");
            }
        }
        changes.next().ok_or("lost the session bus")?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapped_and_replaced_programs_are_recognized() {
        assert_eq!(program(Path::new("/usr/bin/mako")), Some("mako"));
        assert_eq!(program(Path::new("/nix/store/x-mako/bin/.mako-wrapped")), Some("mako"));
        assert_eq!(program(Path::new("/usr/bin/dunst (deleted)")), Some("dunst"));
        assert_eq!(program(Path::new("")), None);
    }
}

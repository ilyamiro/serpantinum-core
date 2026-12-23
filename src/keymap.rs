//! The keyboard layouts in use, as the XKB codes a compositor's config takes. A Wayland compositor
//! sends its keymap to whoever asks for its keyboard, and the keymap's symbols are named after what
//! they were made of: `pc_us(dvorak)_ru_2_inet(evdev)_group(alt_shift_toggle)`. Options are found by
//! their symbols in XKB's own rules. Without a compositor, systemd-localed tells the system's.

use std::collections::HashMap;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::{Value as Json, json};
use wayland_client::protocol::wl_keyboard::{self, KeymapFormat, WlKeyboard};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, Capability, WlSeat};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};

const RULES: &[&str] = &["/usr/share/xkeyboard-config-2", "/usr/share/X11/xkb"];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Keymap {
    pub layout: String,
    /// One for each layout, or empty when no layout has any
    pub variant: String,
    pub options: String,
    /// Symbols that no option is known for
    pub unmatched: Vec<String>,
}

impl Keymap {
    pub fn json(&self) -> Json {
        json!({
            "layout": self.layout,
            "variant": self.variant,
            "options": self.options,
            "unmatched": self.unmatched,
        })
    }
}

pub fn current() -> Option<Keymap> {
    from_wayland().and_then(|keymap| parse(&keymap, &rules())).or_else(from_system)
}

/// XKB's rules, where the options are listed with their symbols
fn rules() -> String {
    let root = std::env::var_os("XKB_CONFIG_ROOT").map(PathBuf::from);
    let roots = root.iter().map(PathBuf::as_path).chain(RULES.iter().map(Path::new));
    roots.filter_map(|root| std::fs::read_to_string(root.join("rules/evdev")).ok()).next().unwrap_or_default()
}

/// `+` and `:`, which a compiled keymap writes as `_`
fn escaped(symbols: &str) -> String {
    symbols.replace(['+', ':'], "_")
}

/// The options in XKB rules by their symbols, of those with one symbols file
fn options(rules: &str) -> HashMap<String, &str> {
    let mut found = HashMap::new();
    let mut column = None;
    for line in rules.lines() {
        let line = line.split("//").next().unwrap_or_default().trim();
        if let Some(header) = line.strip_prefix('!') {
            let of_symbols = header.split_once('=').filter(|(_, result)| result.trim() == "symbols");
            column = of_symbols.and_then(|(keys, _)| keys.split_whitespace().position(|k| k == "option"));
            continue;
        }
        let (Some(column), Some((keys, symbols))) = (column, line.split_once('=')) else { continue };
        let Some(option) = keys.split_whitespace().nth(column) else { continue };
        let symbols = symbols.trim().trim_start_matches('+');
        let symbols = symbols.split_once(':').map_or(symbols, |(symbols, _)| symbols);
        if !symbols.contains('+') {
            found.entry(escaped(symbols)).or_insert(option);
        }
    }
    found
}

/// Reads the layouts and options off the name of a keymap's symbols; `None` unless all of the layouts
/// are understood
pub fn parse(keymap: &str, rules: &str) -> Option<Keymap> {
    let name = Regex::new(r#"xkb_symbols\s+"([^"]*)""#).unwrap().captures(keymap)?[1].to_owned();
    let name = escaped(&name);
    let parts = Regex::new(r"^pc(?:\([^()]*\))?((?:_[A-Za-z0-9]+(?:\([^()]*\))?)+)_inet\([^()]*\)(.*)$").unwrap();
    let parts = parts.captures(&name)?;

    let (mut layouts, mut variants) = (Vec::new(), Vec::new());
    for part in Regex::new(r"_([A-Za-z0-9]+)(?:\(([^()]*)\))?").unwrap().captures_iter(&parts[1]) {
        // A number is the position of the layout before it
        if let Ok(position) = part[1].parse::<usize>() {
            if position != layouts.len() {
                return None;
            }
            continue;
        }
        layouts.push(part[1].to_owned());
        variants.push(part.get(2).map_or("", |v| v.as_str()).to_owned());
    }
    if layouts.is_empty() {
        return None;
    }

    let known = options(rules);
    let (mut options, mut unmatched) = (Vec::new(), Vec::new());
    for part in Regex::new(r"_([^()]+(?:\([^()]*\))?)").unwrap().captures_iter(&parts[2]) {
        // `_1` after symbols that were added to the first layout only leads the next ones
        let symbols = part[1].trim_start_matches(|c: char| c.is_ascii_digit() || c == '_');
        if symbols.is_empty() {
            continue;
        }
        let (list, found) = match known.get(symbols) {
            Some(option) => (&mut options, (*option).to_owned()),
            None => (&mut unmatched, symbols.to_owned()),
        };
        if !list.contains(&found) {
            list.push(found);
        }
    }
    Some(Keymap {
        layout: layouts.join(","),
        variant: if variants.iter().all(String::is_empty) { String::new() } else { variants.join(",") },
        options: options.join(","),
        unmatched,
    })
}

#[derive(Default)]
struct Keyboard {
    asked: bool,
    keymap: Option<String>,
}

impl Dispatch<WlRegistry, ()> for Keyboard {
    fn event(
        _: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global { name, interface, .. } = event
            && interface == "wl_seat"
        {
            registry.bind::<WlSeat, (), Self>(name, 1, qh, ());
        }
    }
}

impl Dispatch<WlSeat, ()> for Keyboard {
    fn event(state: &mut Self, seat: &WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        // Asking a seat without a keyboard for it is a protocol error
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(has) } = event
            && has.contains(Capability::Keyboard)
            && !state.asked
        {
            state.asked = true;
            seat.get_keyboard(qh, ());
        }
    }
}

impl Dispatch<WlKeyboard, ()> for Keyboard {
    fn event(
        state: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Keymap { format: WEnum::Value(KeymapFormat::XkbV1), fd, size } = event {
            let mut text = vec![0; size as usize];
            // The descriptor's position may be shared with other clients, so it is read by offset
            if File::from(fd).read_exact_at(&mut text, 0).is_ok() {
                state.keymap = Some(String::from_utf8_lossy(&text).into_owned());
            }
        }
    }
}

fn from_wayland() -> Option<String> {
    let conn = Connection::connect_to_env().ok()?;
    let mut queue = conn.new_event_queue();
    conn.display().get_registry(&queue.handle(), ());
    let mut keyboard = Keyboard::default();
    // Each round brings what the one before asked for: the seats, their capabilities, the keymap
    for _ in 0..3 {
        queue.roundtrip(&mut keyboard).ok()?;
    }
    keyboard.keymap
}

fn from_system() -> Option<Keymap> {
    let bus = zbus::blocking::Connection::system().ok()?;
    let locale = zbus::blocking::Proxy::new(
        &bus,
        "org.freedesktop.locale1",
        "/org/freedesktop/locale1",
        "org.freedesktop.locale1",
    )
    .ok()?;
    let get = |name| locale.get_property::<String>(name);
    let layout = get("X11Layout").ok().filter(|l| !l.is_empty())?;
    Some(Keymap {
        layout,
        variant: get("X11Variant").unwrap_or_default(),
        options: get("X11Options").unwrap_or_default(),
        unmatched: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVDEV: &str = "\
! $azerty = be fr
! model		=	symbols
  *		=	+inet(evdev)
! layout	option					=	symbols
  *		grp:win_space_toggle			=	+group(win_space_toggle)
 $azerty	caps:digits_row				=	+capslock(digits_row)
! layout[2]	option					=	symbols
  *		grp:win_space_toggle			=	+group(win_space_toggle):2
! option				=	symbols
  grp:alt_shift_toggle			=	+group(alt_shift_toggle)
  ctrl:swapcaps_and_switch_layout	=	+ctrl(swapcaps)+group(lctrl_toggle)
  apple:alupckeys			=	+macintosh_vndr/apple(alupckeys)
  caps:escape				=	+capslock(escape)
! option		=	compat
  grp_led:scroll	=	+grp_led(scroll)
";

    fn read(symbols: &str) -> Option<Keymap> {
        parse(&format!("xkb_keymap {{\nxkb_types \"complete\" {{}};\nxkb_symbols \"{symbols}\" {{\n"), EVDEV)
    }

    fn keymap(layout: &str, variant: &str, options: &str) -> Option<Keymap> {
        Some(Keymap { layout: layout.into(), variant: variant.into(), options: options.into(), unmatched: Vec::new() })
    }

    #[test]
    fn layouts_variants_and_options_are_read() {
        assert_eq!(read("pc_us_inet(evdev)"), keymap("us", "", ""));
        assert_eq!(read("pc+us+ru:2+inet(evdev)"), keymap("us,ru", "", ""));
        assert_eq!(read("pc_us_ru_2_inet(evdev)_group(alt_shift_toggle)"), keymap("us,ru", "", "grp:alt_shift_toggle"));
        assert_eq!(
            read(
                "pc_us(dvorak)_de(nodeadkeys)_2_ru_3_inet(evdev)_group(win_space_toggle)_1_group(win_space_toggle)_2_group(win_space_toggle)_3_capslock(escape)"
            ),
            keymap("us,de,ru", "dvorak,nodeadkeys,", "grp:win_space_toggle,caps:escape")
        );
        assert_eq!(
            read("pc(pc105)_us_inet(evdev)_macintosh_vndr/apple(alupckeys)"),
            keymap("us", "", "apple:alupckeys")
        );
    }

    #[test]
    fn what_no_option_is_known_for_is_told() {
        let found = read("pc_us_inet(evdev)_mystery(one)_capslock(escape)").unwrap();
        assert_eq!((found.options.as_str(), found.unmatched), ("caps:escape", vec!["mystery(one)".to_owned()]));
    }

    #[test]
    fn a_keymap_made_otherwise_is_not_guessed_at() {
        for symbols in ["(unnamed)", "", "pc_inet(evdev)", "pc_us_ru_3_inet(evdev)", "pc_macintosh_vndr/us_inet(evdev)"]
        {
            assert_eq!(read(symbols), None, "{symbols}");
        }
        assert_eq!(parse("xkb_keymap {}", EVDEV), None);
    }
}

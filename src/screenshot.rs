//! Screenshots on KWin, which serves none of the protocols grim captures with: its ScreenShot2
//! interface writes the raw pixels into a pipe and describes them in its reply.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Read};
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::path::Path;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};
use zbus::zvariant::{Fd, OwnedValue, Value};

const KWIN: &str = "org.kde.KWin.ScreenShot2";
const PATH: &str = "/org/kde/KWin/ScreenShot2";

/// What to capture: every output, the one named, or an area in logical pixels
#[derive(Debug, PartialEq)]
pub enum Target<'a> {
    Workspace,
    Output(&'a str),
    Area(i32, i32, u32, u32),
}

/// `X,Y WxH`, as grim takes an area
pub fn parse_geometry(text: &str) -> Option<Target<'static>> {
    let numbers: Vec<i32> = text.split([',', ' ', 'x']).map(str::parse).collect::<Result<_, _>>().ok()?;
    match numbers[..] {
        [x, y, w, h] if w > 0 && h > 0 => Some(Target::Area(x, y, w as u32, h as u32)),
        _ => None,
    }
}

/// The rows KWin sent as tightly packed opaque RGBA; QImage formats 4 to 6 keep blue first
pub fn rgba(data: &[u8], width: usize, height: usize, stride: usize, format: u32) -> Option<Vec<u8>> {
    if stride < width * 4 || data.len() < stride * height {
        return None;
    }
    let mut pixels = Vec::with_capacity(width * height * 4);
    for row in data.chunks(stride).take(height) {
        for p in row[..width * 4].as_chunks::<4>().0 {
            let (red, blue) = if (4..=6).contains(&format) { (p[2], p[0]) } else { (p[0], p[2]) };
            pixels.extend_from_slice(&[red, p[1], blue, 255]);
        }
    }
    Some(pixels)
}

/// Saves the target as a PNG, written fast rather than small, as a screenshot is wanted at once
pub fn capture(target: &Target, file: &Path) -> Result<(), String> {
    let mut fds = [0; 2];
    // SAFETY: fds has room for the two descriptors pipe2 writes
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // SAFETY: both are fresh descriptors nothing else owns
    let (mut read, write) = unsafe { (File::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    // A frame does not fit a pipe, so it is read while KWin writes
    let reader = std::thread::spawn(move || {
        let mut data = Vec::new();
        read.read_to_end(&mut data).map(|_| data)
    });
    let bus = zbus::blocking::Connection::session().map_err(|e| e.to_string())?;
    let options = HashMap::from([("native-resolution", Value::from(true))]);
    let pipe = Fd::from(write.as_fd());
    let reply = match target {
        Target::Workspace => bus.call_method(Some(KWIN), PATH, Some(KWIN), "CaptureWorkspace", &(options, pipe)),
        Target::Output(name) => bus.call_method(Some(KWIN), PATH, Some(KWIN), "CaptureScreen", &(name, options, pipe)),
        Target::Area(x, y, w, h) => {
            bus.call_method(Some(KWIN), PATH, Some(KWIN), "CaptureArea", &(x, y, w, h, options, pipe))
        }
    };
    drop(write);
    let reply = reply.map_err(|e| e.to_string())?;
    let info: HashMap<String, OwnedValue> = reply.body().deserialize().map_err(|e| e.to_string())?;
    let number = |key: &str| match info.get(key).map(|v| &**v) {
        Some(Value::U32(n)) => Some(*n as usize),
        _ => None,
    };
    let (Some(width), Some(height), Some(stride), Some(format)) =
        (number("width"), number("height"), number("stride"), number("format"))
    else {
        return Err("KWin described no image".to_owned());
    };
    let data = reader.join().map_err(|_| "reading the image failed".to_owned())?.map_err(|e| e.to_string())?;
    let pixels = rgba(&data, width, height, stride, format as u32).ok_or("KWin sent less than it described")?;
    let out = BufWriter::new(File::create(file).map_err(|e| e.to_string())?);
    PngEncoder::new_with_quality(out, CompressionType::Fast, FilterType::NoFilter)
        .write_image(&pixels, width as u32, height as u32, ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_area_is_read_as_grim_writes_it() {
        assert_eq!(parse_geometry("10,20 300x200"), Some(Target::Area(10, 20, 300, 200)));
        assert_eq!(parse_geometry("-5,0 1x1"), Some(Target::Area(-5, 0, 1, 1)));
        assert_eq!(parse_geometry("10,20 0x200"), None);
        assert_eq!(parse_geometry("10,20"), None);
        assert_eq!(parse_geometry("a,b cxd"), None);
    }

    #[test]
    fn rows_lose_their_padding_and_become_opaque_rgba() {
        let rows = [1, 2, 3, 0, 4, 5, 6, 0, 9, 9, 9, 9, 7, 8, 9, 0, 10, 11, 12, 0, 9, 9, 9, 9];
        assert_eq!(rgba(&rows, 2, 2, 12, 16), Some(vec![1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255]));
        assert_eq!(rgba(&rows, 2, 1, 12, 4), Some(vec![3, 2, 1, 255, 6, 5, 4, 255]));
        assert_eq!(rgba(&rows, 2, 3, 12, 16), None);
        assert_eq!(rgba(&rows, 4, 1, 12, 16), None);
    }
}

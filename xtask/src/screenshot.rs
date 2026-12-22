//! `cargo xtask screenshot`: captures of the window for review (Q27).
//!
//! It launches `kerux-gui` in bench mode, drives it into each screen with
//! `bench:` ops and captures the window through the OS, in both themes and
//! at 100 % and 150 %, as `target/screenshots/<screen>-<theme>-<scale>.png`:
//!
//! - Windows: `PrintWindow`, which also works behind other windows. The
//!   scale is the app's `scale` op, whatever the monitor's is.
//! - X11: `xwd`, with the scale in `GPUI_X11_SCALE_FACTOR`.
//! - Wayland: `grim`, which captures the whole output and needs a compositor
//!   with `wlr-screencopy` or `ext-image-copy-capture`.
//!   The compositor sets the scale, so there is one round, named `native`.
//!
//! macOS is a manual checklist until a Mac is available.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use crate::perf::app::{BenchApp, NETWORK_OP_TIMEOUT, OP_TIMEOUT};
use crate::perf::{cargo, data_dir, target_dir, with_first_frame};

const USAGE: &str = "usage: cargo xtask screenshot [--no-build]

captures each screen in both themes at 100 % and 150 % to target/screenshots/";

/// Time for a frame to reach the screen, and for hover and focus transitions
/// to end.
const SETTLE: Duration = Duration::from_millis(500);

const THEMES: [&str; 2] = ["light", "dark"];

/// A screen, and the ops that lead to it from the one before.
const SCREENS: [(&str, &[(&str, &str)]); 16] = [
    ("empty", &[]),
    (
        "response",
        &[
            ("send", "{server}/echo?page=2"),
            ("new-tab", ""),
            ("tab", "0"),
        ],
    ),
    ("history", &[("tab", "1"), ("panel", "history")]),
    (
        "collection",
        &[
            ("panel", "collection"),
            ("open", "{examples}"),
            ("scroll-tree", ""),
            ("request", "get-items.toml"),
        ],
    ),
    (
        "body-json",
        &[("request", "users/create-user.toml"), ("section", "body")],
    ),
    (
        "body-multipart",
        &[("request", "users/upload-report.toml"), ("section", "body")],
    ),
    (
        "auth-inherit",
        &[
            ("request", "admin/update-settings.toml"),
            ("section", "auth"),
        ],
    ),
    (
        "auth-api-key",
        &[
            ("request", "admin/upload-archive.toml"),
            ("section", "auth"),
        ],
    ),
    (
        "environments",
        &[("environment", "local"), ("environments", "")],
    ),
    (
        "variables-folder",
        &[("close-dialog", ""), ("variables", "users")],
    ),
    // Its asserts stay when its URL changes, and it has no auth, so nothing
    // is read from the keychain.
    (
        "response-tests",
        &[
            ("close-dialog", ""),
            ("request", "users/delete-user.toml"),
            (
                "send",
                "{server}/respond?status=404&header=Content-Type:application/json\
                 &header=Set-Cookie:sid%3Dabc%3B%20Path%3D/%3B%20HttpOnly\
                 &header=Set-Cookie:theme%3Ddark%3B%20Max-Age%3D86400",
            ),
            ("response", "tests"),
        ],
    ),
    ("response-headers", &[("response", "headers")]),
    ("response-cookies", &[("response", "cookies")]),
    ("response-timings", &[("response", "timings")]),
    ("response-failed", &[("send", "http://kerux-test.invalid/")]),
    (
        "response-not-sent",
        &[("send", "{server}/users/{{user_id}}")],
    ),
];

/// The pixels of a window, as rows of `rgb` bytes.
#[derive(Debug, PartialEq, Eq)]
struct Image {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

pub fn main(args: &[String]) -> ExitCode {
    let build = match args {
        [] => true,
        [arg] if arg == "--no-build" => false,
        [arg] if arg == "-h" || arg == "--help" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(build) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("screenshot: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(build: bool) -> Result<(), String> {
    if build {
        let status = cargo().args(["build", "-p", "kerux-gui"]).status();
        if !status.is_ok_and(|status| status.success()) {
            return Err("the build failed".into());
        }
    }
    let target = target_dir()?;
    let gui = target
        .join("debug")
        .join(format!("kerux-gui{}", std::env::consts::EXE_SUFFIX));
    let out = target.join("screenshots");
    std::fs::create_dir_all(&out).map_err(|err| format!("{}: {err}", out.display()))?;
    let server =
        xtask::server::spawn(0).map_err(|err| format!("cannot start the server: {err}"))?;
    let server = format!("http://{server}");

    let scales: &[Option<u32>] = if on_wayland() {
        &[None]
    } else {
        &[Some(100), Some(150)]
    };
    for &scale in scales {
        capture_all(&gui, &target, &out, &server, scale)?;
    }
    Ok(())
}

fn on_wayland() -> bool {
    cfg!(target_os = "linux")
        && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|display| !display.is_empty())
}

/// Every screen in both themes, in one launch.
fn capture_all(
    gui: &Path,
    target: &Path,
    out: &Path,
    server: &str,
    scale: Option<u32>,
) -> Result<(), String> {
    let data = data_dir(target, "screenshot")?;
    let x11_scale = scale.map(|percent| {
        let factor = f64::from(percent) / 100.;
        ("GPUI_X11_SCALE_FACTOR", factor.to_string())
    });
    let app = BenchApp::launch_with(gui, &data, x11_scale)
        .map_err(|err| format!("cannot launch {}: {err}", gui.display()))?;
    let (mut app, _) = with_first_frame(app)?;
    #[cfg(windows)]
    if let Some(percent) = scale {
        let window = windows::window_of(app.id())?;
        op(&mut app, "scale", &format!("{percent} {window}"))?;
    }
    let scale = scale.map_or("native".to_owned(), |percent| percent.to_string());
    for (screen, ops) in SCREENS {
        for (name, args) in ops {
            let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/basic");
            let args = args
                .replace("{server}", server)
                .replace("{examples}", &examples.display().to_string());
            op(&mut app, name, &args)?;
            if *name == "send" {
                let now = std::time::Instant::now;
                let ended = app.ack_since("ended", now(), NETWORK_OP_TIMEOUT);
                if !ended.is_ack() {
                    return Err(format!("the request did not end: {ended}"));
                }
                // The screens without a response are named for it.
                let received = ended.text("state") == Some("received");
                if received == matches!(screen, "response-failed" | "response-not-sent") {
                    return Err(format!("`{screen}` shows another state: {ended}"));
                }
                if received {
                    let formatted = app.ack_since("formatted", now(), NETWORK_OP_TIMEOUT);
                    if !formatted.is_ack() {
                        return Err(format!("no response was shown: {formatted}"));
                    }
                }
            }
        }
        for theme in THEMES {
            op(&mut app, "theme", theme)?;
            std::thread::sleep(SETTLE);
            let path = out.join(format!("{screen}-{theme}-{scale}.png"));
            capture(&app, &path)?;
            println!("{}", path.display());
        }
    }
    app.quit();
    Ok(())
}

/// Runs a bench op, which has to be answered.
fn op(app: &mut BenchApp, name: &str, args: &str) -> Result<(), String> {
    let reply = app.op(name, args, OP_TIMEOUT);
    // For the others, `failed` is the state of the request on screen.
    let failed = name == "scale" && reply.text("state") == Some("failed");
    if reply.is_ack() && !failed {
        Ok(())
    } else {
        Err(format!("`{name} {args}`: {reply}"))
    }
}

#[cfg(windows)]
fn capture(app: &BenchApp, path: &Path) -> Result<(), String> {
    save(&windows::capture(windows::window_of(app.id())?)?, path)
}

#[cfg(not(windows))]
fn capture(_: &BenchApp, path: &Path) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        return Err("not on macOS: check the screens by hand (Q27)".into());
    }
    if on_wayland() {
        return run_tool(std::process::Command::new("grim").arg(path)).map(drop);
    }
    let dump = run_tool(std::process::Command::new("xwd").args(["-silent", "-name", "Kerux"]))?;
    save(&parse_xwd(&dump)?, path)
}

/// The stdout of a capture tool.
#[cfg(not(windows))]
fn run_tool(command: &mut std::process::Command) -> Result<Vec<u8>, String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let out = command
        .output()
        .map_err(|err| format!("cannot run {name}: {err}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        let why = String::from_utf8_lossy(&out.stderr);
        Err(format!("{name} failed: {}", why.trim()))
    }
}

/// An `xwd` dump: 25 big-endian words of header, a window name, the color
/// map and the rows. Only what X servers use today: 32 bits per pixel, with
/// blue in the low byte.
#[cfg_attr(windows, allow(dead_code))]
fn parse_xwd(dump: &[u8]) -> Result<Image, String> {
    let word = |index: usize| -> Result<usize, String> {
        let bytes = dump.get(index * 4..index * 4 + 4);
        let bytes = bytes.ok_or("the xwd dump is cut short")?;
        Ok(u32::from_be_bytes(bytes.try_into().unwrap()) as usize)
    };
    let (header, width, height) = (word(0)?, word(4)?, word(5)?);
    let (big_endian, bits, stride, colors) = (word(7)? == 1, word(11)?, word(12)?, word(19)?);
    if word(1)? != 7 || bits != 32 || word(14)? != 0xff_0000 || stride < width * 4 {
        return Err("xwd wrote a format this does not read".into());
    }
    let rows = dump.get(header + colors * 12..).unwrap_or_default();
    if width == 0 || rows.len() < stride * height {
        return Err("the xwd dump is cut short".into());
    }
    let rgb = rows
        .chunks_exact(stride)
        .take(height)
        .flat_map(|row| row[..width * 4].as_chunks::<4>().0)
        .flat_map(|p| {
            if big_endian {
                [p[1], p[2], p[3]]
            } else {
                [p[2], p[1], p[0]]
            }
        })
        .collect();
    Ok(Image {
        width: width as u32,
        height: height as u32,
        rgb,
    })
}

/// Writes `image`, unless it is one flat color: a capture that failed.
fn save(image: &Image, path: &Path) -> Result<(), String> {
    let first = &image.rgb[..3];
    if image
        .rgb
        .as_chunks::<3>()
        .0
        .iter()
        .all(|pixel| pixel == first)
    {
        return Err("the capture is blank".into());
    }
    let at = |err: std::io::Error| format!("{}: {err}", PathBuf::from(path).display());
    std::fs::write(path, png(image).map_err(at)?).map_err(at)
}

/// `image` as an 8-bit RGB PNG without row filters.
fn png(image: &Image) -> std::io::Result<Vec<u8>> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8; 4], data: &[u8]| {
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(kind);
        out.extend(data);
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(data);
        out.extend(crc.sum().to_be_bytes());
    };
    let mut header = Vec::new();
    header.extend(image.width.to_be_bytes());
    header.extend(image.height.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]);
    chunk(b"IHDR", &header);
    let mut rows = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    for row in image.rgb.chunks_exact(image.width as usize * 3) {
        rows.write_all(&[0])?;
        rows.write_all(row)?;
    }
    chunk(b"IDAT", &rows.finish()?);
    chunk(b"IEND", &[]);
    Ok(out)
}

#[cfg(windows)]
mod windows {
    use std::mem::{size_of, zeroed};
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, GdiFlush, SelectObject,
    };
    use windows_sys::Win32::Storage::Xps::{PW_CLIENTONLY, PrintWindow};
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClientRect, GetWindowThreadProcessId, IsWindowVisible, PW_RENDERFULLCONTENT,
    };

    use super::Image;

    /// The visible window of a process, as a number.
    pub fn window_of(process: u32) -> Result<isize, String> {
        struct Search {
            process: u32,
            found: isize,
        }
        unsafe extern "system" fn visit(window: HWND, search: LPARAM) -> i32 {
            // SAFETY: `search` is the `Search` below, alive during the call.
            let search = unsafe { &mut *(search as *mut Search) };
            let mut process = 0;
            // SAFETY: `window` comes from the system; `process` is writable.
            let visible = unsafe {
                GetWindowThreadProcessId(window, &mut process);
                IsWindowVisible(window) != 0
            };
            if visible && process == search.process {
                search.found = window as isize;
            }
            i32::from(search.found == 0)
        }
        let mut search = Search { process, found: 0 };
        // SAFETY: `visit` only uses `search` while this call runs.
        unsafe { EnumWindows(Some(visit), &raw mut search as LPARAM) };
        match search.found {
            0 => Err("the app has no visible window".into()),
            window => Ok(window),
        }
    }

    /// The client area, which is the whole window but its borders: the app
    /// draws its own title bar.
    pub fn capture(window: isize) -> Result<Image, String> {
        let window = window as HWND;
        // SAFETY: plain GDI calls on objects created here, deleted at the
        // end; `bits` is the bitmap's memory, read before that.
        unsafe {
            // Physical pixels, whatever the monitor's scale.
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let mut rect: RECT = zeroed();
            GetClientRect(window, &mut rect);
            let (width, height) = (rect.right, rect.bottom);
            if width <= 0 || height <= 0 {
                return Err("the window has no size".into());
            }
            let mut info: BITMAPINFO = zeroed();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative: the first row is the top one.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..zeroed()
            };
            let mut bits = null_mut();
            let dc = CreateCompatibleDC(null_mut());
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() {
                DeleteDC(dc);
                return Err("cannot create a bitmap".into());
            }
            let before = SelectObject(dc, bitmap);
            let printed = PrintWindow(window, dc, PW_CLIENTONLY | PW_RENDERFULLCONTENT);
            GdiFlush();
            let pixels = width as usize * height as usize;
            let rgb = std::slice::from_raw_parts(bits.cast::<[u8; 4]>(), pixels)
                .iter()
                .flat_map(|[b, g, r, _]| [*r, *g, *b])
                .collect();
            SelectObject(dc, before);
            DeleteObject(bitmap);
            DeleteDC(dc);
            if printed == 0 {
                return Err("PrintWindow failed".into());
            }
            Ok(Image {
                width: width as u32,
                height: height as u32,
                rgb,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;

    use super::*;

    #[test]
    fn writes_a_png() {
        let image = Image {
            width: 2,
            height: 2,
            rgb: (0..12).collect(),
        };
        let png = png(&image).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        // IHDR: 2 x 2, 8 bits, RGB; its CRC is the known one.
        assert_eq!(
            &png[8..33],
            b"\0\0\0\x0dIHDR\0\0\0\x02\0\0\0\x02\x08\x02\0\0\0\xfd\xd4\x9a\x73"
        );
        let length = u32::from_be_bytes(png[33..37].try_into().unwrap()) as usize;
        assert_eq!(&png[37..41], b"IDAT");
        let mut rows = Vec::new();
        flate2::read::ZlibDecoder::new(&png[41..41 + length])
            .read_to_end(&mut rows)
            .unwrap();
        assert_eq!(rows, [0, 0, 1, 2, 3, 4, 5, 0, 6, 7, 8, 9, 10, 11]);
        // IEND, always the same 12 bytes.
        assert!(png.ends_with(b"\0\0\0\0IEND\xae\x42\x60\x82"));
    }

    #[test]
    fn reads_an_xwd_dump() {
        let mut words = [0u32; 25];
        words[0] = 104; // the header and a 4-byte name
        words[1] = 7;
        words[4] = 2; // width
        words[5] = 1; // height
        words[11] = 32;
        words[12] = 12; // a row has 4 bytes of padding
        words[14] = 0xff_0000;
        words[19] = 1; // one color of 12 bytes
        let mut dump: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
        dump.extend([b'x'; 4 + 12]);
        dump.extend([3, 2, 1, 0, 6, 5, 4, 0, 9, 9, 9, 9]);
        let image = parse_xwd(&dump).unwrap();
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(image.rgb, [1, 2, 3, 4, 5, 6]);
        parse_xwd(&dump[..dump.len() - 1]).unwrap_err();
        parse_xwd(b"").unwrap_err();
    }
}

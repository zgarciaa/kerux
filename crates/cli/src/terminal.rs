//! Whether stdout takes color.

use std::io::{self, IsTerminal as _};

/// Stdout is a terminal that takes ANSI colors, and `NO_COLOR` is not set
/// (<https://no-color.org>: empty counts as not set).
pub fn stdout_color() -> bool {
    let no_color = std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty());
    !no_color && io::stdout().is_terminal() && takes_ansi()
}

#[cfg(not(windows))]
fn takes_ansi() -> bool {
    std::env::var_os("TERM").is_none_or(|term| term != "dumb")
}

/// A Windows console prints ANSI codes as text until it is told to read
/// them.
#[cfg(windows)]
fn takes_ansi() -> bool {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle as _;

    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleMode(console: *mut c_void, mode: *mut u32) -> i32;
        fn SetConsoleMode(console: *mut c_void, mode: u32) -> i32;
    }

    let console = io::stdout().as_raw_handle();
    let mut mode = 0;
    // SAFETY: stdout's handle stays open for the whole process, and `mode`
    // outlives the call that writes it. Both calls fail on a handle that is
    // not a console (Git Bash's terminal is a pipe, and reads ANSI codes).
    unsafe {
        GetConsoleMode(console, &mut mode) == 0
            || SetConsoleMode(console, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
    }
}

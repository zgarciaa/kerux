//! What can be wrong with a file of a loaded collection: an error that
//! keeps it out of the tree, or a warning that loads it anyway.

use std::fmt;

/// A file that could not be loaded: unreadable, not UTF-8, not TOML, or
/// breaking a rule of the spec. The rest of the collection still loads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileError {
    /// Relative to the collection folder, with `/` separators:
    /// `users/create-user.toml`.
    pub path: String,
    /// Where in the file; `None` when the file could not be read at all.
    pub position: Option<Position>,
    pub message: String,
}

/// A place in a text file, both counted from 1. The column counts
/// characters (Unicode scalar values), not bytes, as editors do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub line: u32,
    pub column: u32,
}

impl Position {
    /// The position of byte `offset` in `text`. An offset past the end, or
    /// inside a character, counts up to the character it falls in.
    pub fn of(text: &str, offset: usize) -> Position {
        let mut offset = offset.min(text.len());
        while !text.is_char_boundary(offset) {
            offset -= 1;
        }
        let before = &text[..offset];
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        Position {
            line: count(before.matches('\n').count() + 1),
            column: count(before[line_start..].chars().count() + 1),
        }
    }
}

impl FileError {
    /// An error about the whole file (it could not be read).
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        FileError {
            path: path.into(),
            position: None,
            message: message.into(),
        }
    }

    /// An error at byte `offset` of the file's `text`.
    pub fn at(
        path: impl Into<String>,
        text: &str,
        offset: usize,
        message: impl Into<String>,
    ) -> Self {
        FileError {
            path: path.into(),
            position: Some(Position::of(text, offset)),
            message: message.into(),
        }
    }
}

impl fmt::Display for FileError {
    /// `users/bad.toml:3:7: message`, as compilers print it, so terminals
    /// and editors turn it into a link.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.position {
            Some(Position { line, column }) => {
                write!(f, "{}:{line}:{column}: {}", self.path, self.message)
            }
            None => write!(f, "{}: {}", self.path, self.message),
        }
    }
}

impl std::error::Error for FileError {}

/// Something that loads but should be fixed, such as a file path that
/// makes the collection non-portable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    /// Relative to the collection folder, with `/` separators.
    pub path: String,
    pub message: String,
}

impl Warning {
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Warning {
            path: path.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: warning: {}", self.path, self.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_lines_and_characters_from_one() {
        let text = "a = 1\nnombre = \"sesión\" x\n";
        assert_eq!(Position::of(text, 0), Position { line: 1, column: 1 });
        assert_eq!(Position::of(text, 4), Position { line: 1, column: 5 });
        // The `x` after a two-byte `ó`: byte 25, character column 19.
        let x = text.find(" x").unwrap() + 1;
        assert_eq!(x, 25);
        assert_eq!(
            Position::of(text, x),
            Position {
                line: 2,
                column: 19
            }
        );
        // Inside `ó`, and past the end.
        let o = text.find('ó').unwrap();
        assert_eq!(Position::of(text, o + 1), Position::of(text, o));
        assert_eq!(Position::of(text, 1000), Position { line: 3, column: 1 });
        // A CRLF file: `\r` is the last character of its line.
        assert_eq!(
            Position::of("a = 1\r\nb", 7),
            Position { line: 2, column: 1 }
        );
    }

    #[test]
    fn errors_print_like_compiler_diagnostics() {
        let at = FileError::at("users/bad.toml", "x\ny = ", 4, "expected a value");
        assert_eq!(at.to_string(), "users/bad.toml:2:3: expected a value");
        let whole = FileError::new("users/bad.toml", "not UTF-8");
        assert_eq!(whole.to_string(), "users/bad.toml: not UTF-8");
        let warning = Warning::new("a.toml", "absolute path");
        assert_eq!(warning.to_string(), "a.toml: warning: absolute path");
    }
}

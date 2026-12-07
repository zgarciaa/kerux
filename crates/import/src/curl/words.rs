//! Splits a command line into words as the shell it was written for does:
//! bash (with `$'…'`, which browsers write) or Windows' `cmd`.

use super::CurlError;

pub(super) struct Words {
    pub words: Vec<String>,
    /// Written for `cmd`, where file paths have `\`.
    pub cmd: bool,
    pub warnings: Vec<String>,
}

/// The words of the first command of `text`. What follows it (`| jq`, a
/// second command) gets a warning.
pub(super) fn split(text: &str) -> Result<Words, CurlError> {
    // A line break is LF in what the command sends, however the clipboard
    // gave it: a CR that is data is written `\r` in bash, and `cmd` drops it.
    let text = text.replace("\r\n", "\n");
    let text = text.trim();
    // The prompt of a documentation page.
    let text = text.strip_prefix("$ ").unwrap_or(text);
    if is_cmd(text) {
        cmd(text)
    } else {
        Bash::new(text).split()
    }
}

/// Whether `text` is for `cmd`: its first quote or caret is a caret that
/// escapes something, or its first continued line ends in one.
fn is_cmd(text: &str) -> bool {
    let Some(at) = text.find(['\'', '"', '^']) else {
        return false;
    };
    let rest = &text[at..];
    if let Some(escaped) = rest.strip_prefix('^') {
        escaped.starts_with(['"', '\n', '&', '|', '<', '>', '^', '%'])
    } else {
        rest.starts_with('"')
            && text
                .lines()
                .find(|line| line.ends_with(['\\', '^']))
                .is_some_and(|line| line.ends_with('^'))
    }
}

fn left_out(after: char) -> String {
    if after == '\n' {
        "only the first command is imported: the lines after it are left out".to_owned()
    } else {
        format!("only the first command is imported: what follows `{after}` is left out")
    }
}

/// Two parsers read a `cmd` line: `cmd.exe` takes the carets out, then the
/// program's C runtime splits it.
///
/// One difference, for what browsers write (they escape the quotes too,
/// `^"…^"`): they double every backslash, but the runtime only halves those
/// before a quote, so curl sends `\\n` where the page sent `\n`. Here every
/// pair is one, as the browser meant.
fn cmd(text: &str) -> Result<Words, CurlError> {
    let doubled = text
        .find('"')
        .is_some_and(|quote| text[..quote].ends_with('^'));
    let mut warnings = Vec::new();
    let mut line = String::with_capacity(text.len());
    let mut quoted = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '^' if !quoted => match chars.next() {
                // A continued line; the character after it is literal, so
                // that two line breaks are one.
                Some('\n') => line.extend(chars.next()),
                next => line.extend(next),
            },
            '\n' | '&' | '|' | '<' | '>' if !quoted => {
                if !chars.as_str().trim().is_empty() {
                    warnings.push(left_out(c));
                }
                break;
            }
            _ => {
                quoted ^= c == '"';
                line.push(c);
            }
        }
    }

    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' if !quoted => words.extend(word.take()),
            '\\' => {
                let mut count = 1;
                while chars.next_if_eq(&'\\').is_some() {
                    count += 1;
                }
                let word = word.get_or_insert_default();
                // Backslashes only escape before a quote.
                if chars.peek() == Some(&'"') {
                    word.extend(std::iter::repeat_n('\\', count / 2));
                    if count % 2 == 1 {
                        word.extend(chars.next());
                    }
                } else {
                    // An odd one is what Chrome puts before `[` in a URL.
                    let count = if doubled { count.div_ceil(2) } else { count };
                    word.extend(std::iter::repeat_n('\\', count));
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                if quoted && chars.next_if_eq(&'"').is_some() {
                    word.push('"');
                } else {
                    quoted = !quoted;
                }
            }
            c => word.get_or_insert_default().push(c),
        }
    }
    if quoted {
        return Err(CurlError::UnclosedQuote('"'));
    }
    words.extend(word);
    Ok(Words {
        words,
        cmd: true,
        warnings,
    })
}

struct Bash<'t> {
    /// What is left to read.
    rest: &'t str,
    words: Vec<String>,
    word: Option<String>,
    /// The next word is the file of a redirection, not an argument.
    redirection: bool,
    /// `$NAME`, `$(…)` or backquotes were seen.
    expansion: bool,
    not_utf8: bool,
}

impl<'t> Bash<'t> {
    fn new(text: &'t str) -> Self {
        Bash {
            rest: text,
            words: Vec::new(),
            word: None,
            redirection: false,
            expansion: false,
            not_utf8: false,
        }
    }

    fn next(&mut self) -> Option<char> {
        let c = self.rest.chars().next()?;
        self.rest = &self.rest[c.len_utf8()..];
        Some(c)
    }

    /// Reads `prefix` if it comes next.
    fn eat(&mut self, prefix: &str) -> bool {
        match self.rest.strip_prefix(prefix) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    /// Reads up to `end`, and `end` itself.
    fn until(&mut self, end: char) -> Result<&'t str, CurlError> {
        let (text, rest) = self
            .rest
            .split_once(end)
            .ok_or(CurlError::UnclosedQuote(end))?;
        self.rest = rest;
        Ok(text)
    }

    fn push(&mut self, text: &str) {
        self.word.get_or_insert_default().push_str(text);
    }

    fn push_char(&mut self, c: char) {
        self.word.get_or_insert_default().push(c);
    }

    fn end_word(&mut self) {
        if let Some(word) = self.word.take()
            && !std::mem::take(&mut self.redirection)
        {
            self.words.push(word);
        }
    }

    fn split(mut self) -> Result<Words, CurlError> {
        let mut warnings = Vec::new();
        while let Some(c) = self.next() {
            match c {
                ' ' | '\t' => self.end_word(),
                '\\' => {
                    if !self.eat("\n")
                        && let Some(c) = self.next()
                    {
                        self.push_char(c);
                    }
                }
                '\'' => {
                    let text = self.until('\'')?;
                    self.push(text);
                }
                '"' => self.double_quoted()?,
                '$' if self.eat("'") => self.ansi_c()?,
                '$' if self.rest.starts_with('"') => {}
                '$' | '`' => self.expansion(c)?,
                '#' if self.word.is_none() => {
                    let end = self.rest.find('\n').unwrap_or(self.rest.len());
                    self.rest = &self.rest[end..];
                }
                '>' | '<' if !self.rest.starts_with('<') => {
                    // `2>` names a file descriptor.
                    if let Some(word) = &self.word
                        && word.bytes().all(|b| b.is_ascii_digit())
                    {
                        self.word = None;
                    }
                    self.end_word();
                    self.rest = self.rest.trim_start_matches(['>', '&', '|', ' ', '\t']);
                    self.redirection = true;
                }
                '\n' | ';' | '|' | '&' | '(' | ')' | '<' => {
                    if !self.rest.trim().is_empty() {
                        warnings.push(left_out(c));
                    }
                    break;
                }
                c => self.push_char(c),
            }
        }
        self.end_word();
        if self.expansion {
            warnings.push(
                "shell variables and commands (`$NAME`, `$(…)`) are left as written".to_owned(),
            );
        }
        if self.not_utf8 {
            warnings.push("bytes that are not UTF-8 are read as Latin-1".to_owned());
        }
        Ok(Words {
            words: self.words,
            cmd: false,
            warnings,
        })
    }

    /// The rest of a `"…"`.
    fn double_quoted(&mut self) -> Result<(), CurlError> {
        self.push("");
        loop {
            match self.next().ok_or(CurlError::UnclosedQuote('"'))? {
                '"' => return Ok(()),
                '\\' => {
                    if self.rest.starts_with(['$', '`', '"', '\\']) {
                        let (c, rest) = self.rest.split_at(1);
                        self.push(c);
                        self.rest = rest;
                    } else if !self.eat("\n") {
                        self.push("\\");
                    }
                }
                c @ ('$' | '`') => self.expansion(c)?,
                c => self.push_char(c),
            }
        }
    }

    /// What bash would replace, kept as written: after `$` or a backquote.
    fn expansion(&mut self, c: char) -> Result<(), CurlError> {
        self.push_char(c);
        if c == '`' {
            let command = self.until('`')?;
            self.push(command);
            self.push("`");
            self.expansion = true;
        } else if self.rest.starts_with('(') {
            let mut depth = 0;
            let end = self.rest.find(|c| {
                depth += i32::from(c == '(') - i32::from(c == ')');
                depth == 0
            });
            let end = end.ok_or(CurlError::UnclosedQuote(')'))? + 1;
            let (command, rest) = self.rest.split_at(end);
            self.push(command);
            self.rest = rest;
            self.expansion = true;
        } else {
            self.expansion |= self
                .rest
                .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '{');
        }
        Ok(())
    }

    /// The rest of a `$'…'`. Its escapes give bytes. Two differences from
    /// bash, for what browsers write: a UTF-16 pair (`\ud83d\ude00`) is one
    /// character, and bytes that are not UTF-8 are Latin-1 (Firefox writes
    /// `é` as `\xe9`).
    fn ansi_c(&mut self) -> Result<(), CurlError> {
        let unclosed = || CurlError::UnclosedQuote('\'');
        let mut out = Vec::new();
        loop {
            let start = self.rest;
            let c = self.next().ok_or_else(unclosed)?;
            if c == '\'' {
                break;
            }
            if c != '\\' {
                push_char(&mut out, c);
                continue;
            }
            let escape = self.next().ok_or_else(unclosed)?;
            let code = match escape {
                'a' => Some(0x07),
                'b' => Some(0x08),
                'e' | 'E' => Some(0x1B),
                'f' => Some(0x0C),
                'n' => Some(0x0A),
                'r' => Some(0x0D),
                't' => Some(0x09),
                'v' => Some(0x0B),
                '\\' | '\'' | '"' | '?' => Some(u32::from(escape)),
                '0'..='7' => {
                    // The first digit is part of the number.
                    self.rest = &start[1..];
                    self.digits(8, 3)
                }
                'x' => self.digits(16, 2),
                'u' => self.digits(16, 4),
                'U' => self.digits(16, 8),
                _ => None,
            };
            match code {
                Some(code) if matches!(escape, 'u' | 'U') => {
                    push_char(&mut out, self.character(code));
                }
                // One byte, as bash takes `\777`.
                Some(code) => out.push((code & 0xFF) as u8),
                // Not an escape: as written.
                None => {
                    out.push(b'\\');
                    push_char(&mut out, escape);
                }
            }
        }
        // `$''` is an empty word.
        self.push("");
        for chunk in out.utf8_chunks() {
            self.push(chunk.valid());
            for &byte in chunk.invalid() {
                self.not_utf8 = true;
                self.push_char(char::from(byte));
            }
        }
        Ok(())
    }

    /// Reads a number of up to `max` digits.
    fn digits(&mut self, radix: u32, max: usize) -> Option<u32> {
        let len = self
            .rest
            .chars()
            .take(max)
            .take_while(|c| c.is_digit(radix))
            .count();
        let (digits, rest) = self.rest.split_at(len);
        let number = u32::from_str_radix(digits, radix).ok()?;
        self.rest = rest;
        Some(number)
    }

    /// The character of a `\u` escape, with the second half of a UTF-16
    /// pair read from what follows.
    fn character(&mut self, code: u32) -> char {
        let rest = self.rest;
        if (0xD800..0xDC00).contains(&code) && self.eat("\\u") {
            if let Some(low @ 0xDC00..0xE000) = self.digits(16, 4) {
                let code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                return char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
            }
            self.rest = rest;
        }
        char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER)
    }
}

fn push_char(out: &mut Vec<u8>, c: char) {
    out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        let words = split(text).unwrap();
        assert_eq!(words.warnings, [""; 0], "{text}");
        words.words
    }

    /// The words of `text`, and how many warnings it gives.
    fn warned(text: &str) -> (Vec<String>, usize) {
        let words = split(text).unwrap();
        (words.words, words.warnings.len())
    }

    #[test]
    fn bash_quotes() {
        assert_eq!(
            words(r#"$ curl 'a "b" \n' "c 'd' \" \\ \n \$x" e\ f'g'"h" '' "" $'' # note"#),
            [
                "curl",
                r#"a "b" \n"#,
                r#"c 'd' " \ \n $x"#,
                "e fgh",
                "",
                "",
                ""
            ]
        );
        assert_eq!(
            words("curl \\\r\n  -H 'a\r\nb' \\\n x"),
            ["curl", "-H", "a\nb", "x"]
        );
        assert_eq!(
            words("curl http://h/#top a#b"),
            ["curl", "http://h/#top", "a#b"]
        );
        for text in [
            "curl 'a",
            "curl \"a",
            "curl $'a\\'",
            "curl \"$(a\"",
            "curl `a",
        ] {
            assert!(
                matches!(split(text), Err(CurlError::UnclosedQuote(_))),
                "{text}"
            );
        }
    }

    #[test]
    fn bash_ansi_c_quotes() {
        assert_eq!(
            words(concat!(
                r#"$'it\'s\041 \u0021\r\n\t\\ \"\x41\xc3\xa9 "#,
                r"\u00e9\ud83d\ude00\U0001F600 \q\[ \x'"
            )),
            ["it's! !\r\n\t\\ \"Aé é😀😀 \\q\\[ \\x"]
        );
        // Firefox: Latin-1 for characters below U+0100.
        assert_eq!(warned(r"$'Jos\xe9\u20ac'"), (vec!["José€".to_owned()], 1));
        assert_eq!(words(r"$'\ud83d!\ud83d\u0041'"), ["\u{FFFD}!\u{FFFD}A"]);
    }

    #[test]
    fn bash_stops_at_the_end_of_the_command() {
        let curl = || vec!["curl".to_owned(), "a".to_owned()];
        for text in [
            "curl a | jq .",
            "curl a; ls",
            "curl a && ls",
            "curl a\ncurl b",
            "curl a <<EOF\nx\nEOF",
        ] {
            assert_eq!(warned(text), (curl(), 1), "{text}");
        }
        for text in [
            "curl a ;",
            "curl a &",
            "curl > out.json a",
            "curl a 2>/dev/null",
            "curl a >out 2>&1",
        ] {
            assert_eq!(warned(text), (curl(), 0), "{text}");
        }
    }

    #[test]
    fn bash_expansions_stay_as_written() {
        assert_eq!(
            warned(r#""Bearer $TOKEN" ${A}b $(cat "a (b)") `id -u`"#),
            (
                ["Bearer $TOKEN", "${A}b", r#"$(cat "a (b)")"#, "`id -u`"]
                    .map(str::to_owned)
                    .to_vec(),
                1
            )
        );
        assert_eq!(words(r#""5 $" a$"#), ["5 $", "a$"]);
    }

    #[test]
    fn cmd_quotes() {
        // With carets: a quote is `\"` (Firefox, and Chrome once) or `""`
        // (Chrome), and a line break is a caret and two.
        assert_eq!(
            words(concat!(
                "curl ^\"http://h/^?a=1^&b=^%^20^\" ^\n",
                "  -d ^\"^{\\^\"a\\^\": ^\"^\"b\\\\^\"^\"^\n\nc^}^\"",
            )),
            ["curl", "http://h/?a=1&b=%20", "-d", "{\"a\": \"b\\\"\nc}"]
        );
        // By hand, and Chrome before it wrote carets.
        assert_eq!(
            words(concat!(
                "curl \"http://h/?a=1&b=2\" ^\r\n",
                " -H \"x: \"\"y\"\" ^\" -F f=@C:\\a\\b.txt \"\"",
            )),
            [
                "curl",
                "http://h/?a=1&b=2",
                "-H",
                "x: \"y\" ^",
                "-F",
                "f=@C:\\a\\b.txt",
                ""
            ]
        );
        assert_eq!(
            warned("curl ^\"a^\" &\r\ncurl ^\"b^\""),
            (vec!["curl".to_owned(), "a".to_owned()], 1)
        );
        assert!(matches!(
            split("curl ^\"a"),
            Err(CurlError::UnclosedQuote('"'))
        ));
    }

    #[test]
    fn the_shell_is_recognized() {
        for text in [
            "curl ^\"http://h^\"",
            "curl -X POST ^\n \"http://h\"",
            "curl \"http://h\" ^\n -H \"a: 'b'\"",
            "curl http://h/?a=1^&b=2",
        ] {
            assert!(is_cmd(text), "{text}");
        }
        for text in [
            "curl http://h",
            "curl 'http://h' -d '^\"a^\"'",
            "curl \"http://h\" \\\n -d 'a ^\n'",
            "curl \"http://h\" -d \"^a\"",
        ] {
            assert!(!is_cmd(text), "{text}");
        }
    }
}

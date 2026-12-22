//! The response viewer (Phase 0, milestone 6): the body pretty-printed from
//! `kerux_core::view::json`'s line index in a virtualized list, so only the
//! lines on screen are laid out, each highlighted on its own.
//!
//! The response is kept once, in an `Arc` shared with the formatting task and
//! the one that checks its tests. The
//! index is built on GPUI's background executor a chunk at a time (see
//! `RequestView::show_body`); the list grows as lines arrive.

use std::ops::Range;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    AnyElement, App, HighlightStyle, Hsla, IntoElement as _, ParentElement as _, Styled as _,
    StyledText, Task, UniformListScrollHandle, div,
};
use kerux_core::Response;
use kerux_core::asserts::TestResult;
use kerux_core::view::json::{Layout, LineIndex, TokenKind};

/// Bytes of one line that are laid out; the rest is cut and marked `…`.
/// The window has no horizontal scrolling yet (Phase 2), so more would only
/// cost layout.
pub(crate) const MAX_LINE_BYTES: usize = 1024;

/// Jumps the bench's `scroll-end` takes to reach the last line, one per
/// frame, each showing a page of lines never laid out before.
pub(crate) const BENCH_SCROLL_STEPS: usize = 20;

/// A response on screen.
pub(crate) struct Viewer {
    pub(crate) response: Arc<Response>,
    /// How the request's asserts went; `None` while they are checked.
    pub(crate) tests: Option<Vec<TestResult>>,
    pub(crate) index: LineIndex,
    pub(crate) scroll: UniformListScrollHandle,
    /// The bench's `first-lines` ack was sent.
    pub(crate) first_lines_shown: bool,
    /// Jumps left of a bench `scroll-end`.
    pub(crate) bench_scroll_left: usize,
    /// Builds the index; dropping the viewer cancels it.
    pub(crate) _format: Task<()>,
}

impl Viewer {
    /// Lines the list shows.
    pub(crate) fn len(&self) -> usize {
        self.index.visible_len()
    }

    /// Line `i` as plain text, for tests.
    #[cfg(test)]
    pub(crate) fn line_text(&self, i: usize) -> String {
        self.index
            .render(&self.response.body, i, MAX_LINE_BYTES)
            .text
    }

    /// A short status of the index: line count, or progress while it builds.
    pub(crate) fn status(&self) -> String {
        let lines = self.len();
        match (self.index.is_complete(), self.index.layout()) {
            (false, _) => format!("{lines} lines · formatting…"),
            (true, Layout::Pretty) => format!("{lines} lines · JSON"),
            (true, Layout::Raw) => format!("{lines} lines · text"),
        }
    }

    /// The elements of the lines in `range`, for the uniform list.
    pub(crate) fn render_lines(&self, range: Range<usize>, cx: &App) -> Vec<AnyElement> {
        let theme = cx.theme();
        let color = |kind: TokenKind| -> Hsla {
            match kind {
                TokenKind::Key => theme.blue,
                TokenKind::String => theme.green,
                TokenKind::Number => theme.magenta,
                TokenKind::Literal => theme.cyan,
                TokenKind::Punctuation => theme.muted_foreground,
            }
        };
        let height = theme.mono_font_size * 1.5;
        range
            .filter(|&i| i < self.len())
            .map(|i| {
                let line = self.index.render(&self.response.body, i, MAX_LINE_BYTES);
                let mut text = line.text;
                if line.truncated {
                    text.push('…');
                }
                let highlights = line.spans.into_iter().map(|(range, kind)| {
                    (
                        range,
                        HighlightStyle {
                            color: Some(color(kind)),
                            ..Default::default()
                        },
                    )
                });
                div()
                    .h(height)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(StyledText::new(text).with_highlights(highlights))
                    .into_any_element()
            })
            .collect()
    }
}

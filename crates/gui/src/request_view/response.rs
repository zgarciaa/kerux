//! The response pane: the summary bar (status, time, size), and the body,
//! headers, cookies, timings and tests as tabs; or why there is no response.
//!
//! What the tabs say is `kerux_core::view::response`; the body is the
//! virtualized [`Viewer`](crate::response_viewer::Viewer). The other tabs lay
//! out all their rows: the HTTP client takes at most 100 headers, and long
//! values are cut.

use std::time::SystemTime;

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    tab::{Tab, TabBar},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, px, uniform_list,
};
use kerux_core::asserts::TestResult;
use kerux_core::view::response::{Summary, cookie_rows, cut, size_rows, tally, timing_rows};

use super::{RequestState, RequestView};
use crate::response_viewer::Viewer;
use crate::theme;

/// A tab of the response pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResponseTab {
    Body,
    Headers,
    Cookies,
    Timings,
    Tests,
}

impl ResponseTab {
    pub(crate) const ALL: [ResponseTab; 5] = [
        ResponseTab::Body,
        ResponseTab::Headers,
        ResponseTab::Cookies,
        ResponseTab::Timings,
        ResponseTab::Tests,
    ];

    /// Its name for the bench ops and the tests' selectors.
    pub(crate) fn id(self) -> &'static str {
        match self {
            ResponseTab::Body => "body",
            ResponseTab::Headers => "headers",
            ResponseTab::Cookies => "cookies",
            ResponseTab::Timings => "timings",
            ResponseTab::Tests => "tests",
        }
    }

    fn label(self, viewer: &Viewer) -> String {
        let counted = |name: &str, n: usize| match n {
            0 => name.to_owned(),
            n => format!("{name} ({n})"),
        };
        match self {
            ResponseTab::Body => "Body".to_owned(),
            ResponseTab::Headers => counted("Headers", viewer.response.headers.len()),
            ResponseTab::Cookies => counted("Cookies", viewer.response.cookies.len()),
            ResponseTab::Timings => "Timings".to_owned(),
            ResponseTab::Tests => match viewer.tests.as_deref() {
                None | Some([]) => "Tests".to_owned(),
                Some(tests) => {
                    let (passed, all) = tally(tests);
                    format!("Tests ({passed}/{all})")
                }
            },
        }
    }
}

impl RequestView {
    /// Shows `tab` of the response, and of the next ones.
    pub(crate) fn show_response_tab(&mut self, tab: ResponseTab, cx: &mut Context<Self>) {
        self.response_tab = tab;
        cx.notify();
    }

    /// The pane under the editor.
    pub(super) fn render_response(&self, cx: &Context<Self>) -> Div {
        let pane = div().flex().flex_col().flex_1().min_h_0().overflow_hidden();
        match &self.viewer {
            Some(viewer) => pane
                .child(self.render_summary(viewer, cx))
                .child(self.render_response_tabs(viewer, cx))
                .child(self.render_response_tab(viewer, cx)),
            None => pane
                .items_center()
                .justify_center()
                .p_3()
                .child(self.render_no_response(cx)),
        }
    }

    /// Nothing sent, waiting, or why nothing came.
    fn render_no_response(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let hint = |text: &'static str| {
            div()
                .text_color(theme.muted_foreground)
                .child(text)
                .into_any_element()
        };
        let problem = |title: &'static str, why: &SharedString| {
            div()
                .id("no-response")
                .debug_selector(|| "no-response".into())
                .flex()
                .flex_col()
                .gap_1()
                .max_w_full()
                .max_h_full()
                .overflow_y_scroll()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.red)
                        .child(Icon::new(IconName::TriangleAlert).small())
                        .child(title),
                )
                .child(div().child(why.clone()))
                .into_any_element()
        };
        match &self.state {
            // `Received` comes with its viewer.
            RequestState::Idle | RequestState::Received => {
                hint("Send a request to see the response here.")
            }
            RequestState::Sending => hint("Sending…"),
            RequestState::Cancelled => hint("Cancelled."),
            RequestState::NotSent(why) => problem("The request was not sent", why),
            RequestState::Failed(why) => problem("No response", why),
        }
    }

    fn render_summary(&self, viewer: &Viewer, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let Summary {
            status,
            class,
            time,
            size,
            notes,
        } = Summary::of(&viewer.response);
        let muted = |text: String| {
            div()
                .flex_none()
                .text_color(theme.muted_foreground)
                .child(text)
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .pt_1()
            .child(
                div()
                    .debug_selector(|| "response-summary".into())
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::status_color(class, cx))
                            .child(status),
                    )
                    .child(muted(time))
                    .child(muted(size))
                    .children(
                        notes
                            .into_iter()
                            .map(|note| div().flex_none().text_color(theme.warning).child(note)),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| "close-button".into())
                    .flex_none()
                    .child(
                        Button::new("close-response")
                            .ghost()
                            .small()
                            .label("Close")
                            .on_click(cx.listener(|this, _, _, cx| this.close_response(cx))),
                    ),
            )
    }

    fn render_response_tabs(&self, viewer: &Viewer, cx: &Context<Self>) -> impl IntoElement {
        let selected = ResponseTab::ALL
            .iter()
            .position(|tab| *tab == self.response_tab)
            .unwrap_or(0);
        div().flex_none().px_3().child(
            TabBar::new("response-tabs")
                .underline()
                .small()
                .selected_index(selected)
                .on_click(cx.listener(|this, index: &usize, _, cx| {
                    this.show_response_tab(ResponseTab::ALL[*index], cx);
                }))
                .children(ResponseTab::ALL.map(|tab| {
                    Tab::new()
                        .label(tab.label(viewer))
                        .prefix(div().debug_selector(move || format!("response-{}", tab.id())))
                })),
        )
    }

    fn render_response_tab(&self, viewer: &Viewer, cx: &Context<Self>) -> AnyElement {
        let response = &viewer.response;
        let rows = match self.response_tab {
            ResponseTab::Body => return self.render_response_body(viewer, cx),
            ResponseTab::Headers if response.headers.is_empty() => {
                empty("The response has no headers.", cx)
            }
            ResponseTab::Headers => table(
                response
                    .headers
                    .iter()
                    .map(|(name, value)| (name.clone(), cut(value), None)),
                cx,
            ),
            ResponseTab::Cookies if response.cookies.is_empty() => {
                empty("The response sets no cookies.", cx)
            }
            ResponseTab::Cookies => table(
                cookie_rows(response, SystemTime::now())
                    .into_iter()
                    .map(|row| (row.name, cut(&row.value), Some(row.attributes))),
                cx,
            ),
            ResponseTab::Timings => {
                let rows = |rows: Vec<(&'static str, String)>| {
                    table(
                        rows.into_iter()
                            .map(|(name, value)| (name.to_owned(), value, None)),
                        cx,
                    )
                };
                let title =
                    |text: &'static str| div().pt_1().font_weight(FontWeight::SEMIBOLD).child(text);
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(title("Time"))
                    .child(rows(timing_rows(response)))
                    .child(title("Size"))
                    .child(rows(size_rows(response)))
            }
            ResponseTab::Tests => match viewer.tests.as_deref() {
                None => empty("Checking…", cx),
                Some([]) => empty("The request has no tests.", cx),
                Some(tests) => render_tests(tests, cx),
            },
        };
        let tab = self.response_tab.id();
        div()
            .id(SharedString::from(format!("response-rows-{tab}")))
            .debug_selector(move || format!("response-rows-{tab}"))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_3()
            .py_2()
            .child(rows)
            .into_any_element()
    }

    fn render_response_body(&self, viewer: &Viewer, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        if viewer.response.body.is_empty() {
            return empty("The response has no body.", cx)
                .px_3()
                .py_2()
                .into_any_element();
        }
        let lines = uniform_list(
            "response-lines",
            viewer.len(),
            cx.processor(|this, range, _, cx| {
                this.viewer
                    .as_ref()
                    .map(|viewer| viewer.render_lines(range, cx))
                    .unwrap_or_default()
            }),
        )
        .track_scroll(&viewer.scroll)
        .size_full();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px_3()
            .child(
                div()
                    .flex_none()
                    .py_1()
                    .text_color(theme.muted_foreground)
                    .child(viewer.status()),
            )
            .child(
                div()
                    .debug_selector(|| "response-lines".into())
                    .flex_1()
                    .min_h_0()
                    .font_family(theme.mono_font_family.clone())
                    .text_size(theme.mono_font_size)
                    .child(lines),
            )
            .into_any_element()
    }
}

fn empty(text: &'static str, cx: &Context<RequestView>) -> Div {
    div().text_color(cx.theme().muted_foreground).child(text)
}

/// Rows of a name, its value and what else is known of it. Long values wrap.
fn table(
    rows: impl Iterator<Item = (String, String, Option<String>)>,
    cx: &Context<RequestView>,
) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .children(rows.map(|(name, value, more)| {
            div()
                .flex()
                .gap_3()
                .py_1()
                .border_b_1()
                .border_color(theme.border)
                .child(
                    div()
                        .w(px(180.))
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child(name),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .font_family(theme.mono_font_family.clone())
                                .text_size(theme.mono_font_size)
                                .child(value),
                        )
                        .when_some(more, |cell, more| {
                            cell.child(div().text_color(theme.muted_foreground).child(more))
                        }),
                )
        }))
}

fn render_tests(tests: &[TestResult], cx: &Context<RequestView>) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .children(tests.iter().enumerate().map(|(index, test)| {
            let (icon, color, outcome) = if test.passed() {
                (IconName::CircleCheck, theme.green, "passed")
            } else {
                (IconName::CircleX, theme.red, "failed")
            };
            div()
                .debug_selector(move || format!("test-{outcome}-{index}"))
                .flex()
                .items_start()
                .gap_2()
                .py_1()
                .child(
                    div()
                        .flex_none()
                        .pt(px(2.))
                        .text_color(color)
                        .child(Icon::new(icon).small()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(test.name.clone())
                        .when_some(test.failure.as_ref(), |row, failure| {
                            row.child(div().text_color(theme.red).child(failure.to_string()))
                        }),
                )
        }))
}

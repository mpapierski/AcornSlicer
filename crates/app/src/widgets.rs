//! Small styled building blocks shared by the panels.

use gpui::{Div, ElementId, FontWeight, Hsla, Rgba, SharedString, Stateful, div, prelude::*, px, rgb};

/// Title bar with the mode tabs.
pub const TOP_BG: u32 = 0x232326;
pub const PANEL_BG: u32 = 0x2b2b2f;
/// Section headers in the side panel.
pub const HEADER_BG: u32 = 0x333338;
pub const FIELD_BG: u32 = 0x1e1e21;
pub const PANEL_BORDER: u32 = 0x3c3c42;
pub const TEXT: u32 = 0xe4e4e7;
pub const TEXT_DIM: u32 = 0x9b9ba3;
/// Active tabs, primary buttons, the selection.
pub const ACCENT: u32 = 0x2fa860;
pub const ACCENT_HOVER: u32 = 0x38b86b;
pub const WARN: u32 = 0xe5a050;

pub fn rgba(hex: u32, alpha: f32) -> Hsla {
    let mut c: Rgba = rgb(hex);
    c.a = alpha;
    c.into()
}

pub fn button(id: &'static str, label: &'static str, primary: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px_4()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .when(primary, |d| {
            d.bg(rgb(ACCENT))
                .text_color(rgb(0xffffff))
                .font_weight(FontWeight::MEDIUM)
                .hover(|s| s.bg(rgb(ACCENT_HOVER)))
        })
        .when(!primary, |d| d.bg(rgb(0x3a3a40)).hover(|s| s.bg(rgb(0x45454c))))
        .active(|s| s.opacity(0.8))
        .child(label)
}

/// A mode tab in the title bar: filled with the accent when active.
pub fn tab(id: &'static str, label: &'static str, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .h_full()
        .px_6()
        .cursor_pointer()
        .font_weight(FontWeight::MEDIUM)
        .when(active, |d| d.bg(rgb(ACCENT)).text_color(rgb(0xffffff)))
        .when(!active, |d| {
            d.bg(rgb(0x3a3a40))
                .text_color(rgb(TEXT_DIM))
                .hover(|s| s.text_color(rgb(TEXT)).bg(rgb(0x45454c)))
        })
        .child(label)
}

/// A tab inside a panel: accent text and underline when active.
pub fn sub_tab(id: impl Into<ElementId>, label: &'static str, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .pb_1()
        .cursor_pointer()
        .border_b_2()
        .when(active, |d| {
            d.border_color(rgb(ACCENT)).text_color(rgb(ACCENT)).font_weight(FontWeight::SEMIBOLD)
        })
        .when(!active, |d| {
            d.border_color(gpui::transparent_black()).text_color(rgb(TEXT_DIM)).hover(|s| s.text_color(rgb(TEXT)))
        })
        .child(label)
}

/// A square button with a short label, for the tool strips over the view.
pub fn tool_button(id: impl Into<ElementId>, label: &'static str, enabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(36.))
        .h(px(32.))
        .px_2()
        .rounded_md()
        .text_xs()
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(rgb(0x45454c))).active(|s| s.opacity(0.8)))
        .when(!enabled, |d| d.opacity(0.35))
        .child(label)
}

pub fn small_button(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .px_1p5()
        .rounded_sm()
        .text_xs()
        .text_color(rgb(TEXT_DIM))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0x3a4048)).text_color(rgb(TEXT)))
        .child(label)
}

/// A square −/+ button for steppers.
pub fn step_button(id: impl Into<ElementId>, label: &'static str, enabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(22.))
        .rounded_md()
        .border_1()
        .border_color(rgb(0x3a4048))
        .bg(rgb(0x2a2f36))
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(rgb(0x343a42))).active(|s| s.opacity(0.8)))
        .when(!enabled, |d| d.opacity(0.4))
        .child(label)
}

/// A titled block inside a side column.
pub fn section(title: &'static str) -> Div {
    div().flex().flex_col().gap_2().p_3().child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(TEXT_DIM))
            .child(title.to_uppercase()),
    )
}

/// A group of settings: a bold title with a rule after it.
pub fn settings_group(title: &'static str) -> Div {
    div().flex().flex_col().gap_1p5().px_3().pt_3().pb_1().child(
        div()
            .flex()
            .items_center()
            .gap_2()
            .mb_1()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().flex_1().h_px().bg(rgb(PANEL_BORDER))),
    )
}

/// A section header in the side panel: a toggle mark, the title, and
/// anything else on the right. Click it to fold the section.
pub fn panel_header(
    id: &'static str,
    title: &'static str,
    open: bool,
    extra: Option<gpui::AnyElement>,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .h(px(38.))
        .px_3()
        .bg(rgb(HEADER_BG))
        .border_b_1()
        .border_color(rgb(PANEL_BORDER))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0x3a3a40)))
        .child(div().w(px(12.)).text_xs().text_color(rgb(TEXT_DIM)).child(if open { "▾" } else { "▸" }))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
        .child(div().flex_1())
        .children(extra)
}

/// One side of a two-way pill switch.
pub fn scope_pill(id: &'static str, label: &'static str, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px_2p5()
        .py_0p5()
        .rounded_full()
        .cursor_pointer()
        .when(active, |d| d.bg(rgb(ACCENT)).text_color(rgb(0xffffff)))
        .when(!active, |d| d.text_color(rgb(TEXT_DIM)).hover(|s| s.text_color(rgb(TEXT))))
        .child(label)
}

/// A row for the pills of a choice. Theirs are the names, so each row needs a name of its own.
pub fn pills(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_wrap()
        .gap_1()
        .text_xs()
        .rounded_md()
        .bg(rgb(FIELD_BG))
        .p(px(3.))
}

/// A fixed-width side column.
pub fn column() -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(250.))
        .h_full()
        .bg(rgb(PANEL_BG))
        .border_color(rgb(PANEL_BORDER))
}

pub fn prop_row(label: &'static str, value: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .justify_between()
        .child(div().text_color(rgb(TEXT_DIM)).child(label))
        .child(value.into())
}

pub fn hint(text: impl Into<SharedString>) -> Div {
    div().text_xs().text_color(rgb(TEXT_DIM)).child(text.into())
}

pub fn group_thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn thousands() {
        assert_eq!(super::group_thousands(0), "0");
        assert_eq!(super::group_thousands(999), "999");
        assert_eq!(super::group_thousands(1234567), "1,234,567");
    }
}

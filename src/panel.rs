use gpui_kit::{
    assets::IconName,
    component::{
        Disableable, Icon, Sizable,
        button::{Button, ButtonCustomVariant, ButtonVariants},
        spinner::Spinner,
    },
    prelude::*,
    *,
};
use std::borrow::Cow;

pub const WIDTH: f32 = 420.;
pub const MINT: u32 = 0x1fd1a5;
const YELLOW: u32 = 0xf4c430;
const WHITE: u32 = 0xfafafa;
const INK: u32 = 0x050505;

pub fn fonts(cx: &App) {
    let _ = cx.text_system().add_fonts(vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/Geist-Medium.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/Geist-SemiBold.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/GeistMono-Regular.ttf").as_slice()),
    ]);
}

pub fn white(alpha: f32) -> Hsla {
    hsla(0., 0., 1., alpha)
}
pub fn shade() -> Hsla {
    hsla(0., 0., 0., if cfg!(windows) { 0.45 } else { 0. })
}
pub fn column() -> Div {
    div().flex().flex_col()
}
pub fn row() -> Div {
    div().flex().items_center()
}
pub fn icon(name: IconName, size: f32) -> Icon {
    Icon::new(name).with_size(px(size)).flex_none()
}
pub fn spinner(size: f32) -> Spinner {
    Spinner::new()
        .icon(IconName::LoaderCircle)
        .with_size(px(size))
        .ease(|t| t)
}
pub fn mono(text: impl Into<SharedString>, size: f32) -> Div {
    div()
        .font_family("Geist Mono")
        .font_weight(FontWeight::NORMAL)
        .text_size(px(size))
        .text_color(white(0.72))
        .flex_none()
        .child(text.into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Paint {
    White,
    Yellow,
    Glass,
}
fn painted(id: impl Into<ElementId>, paint: Paint, cx: &App) -> Button {
    let (color, ink, hover, press): (Hsla, Hsla, Hsla, Hsla) = match paint {
        Paint::White => (
            rgb(WHITE).into(),
            rgb(INK).into(),
            rgb(0xe4e4e4).into(),
            rgb(0xcfcfcf).into(),
        ),
        Paint::Yellow => (
            rgb(YELLOW).into(),
            rgb(INK).into(),
            rgb(0xffd552).into(),
            rgb(0xd9ad22).into(),
        ),
        Paint::Glass => (white(0.14), white(1.), white(0.22), white(0.3)),
    };
    Button::new(id)
        .custom(
            ButtonCustomVariant::new(cx)
                .color(color)
                .foreground(ink)
                .hover(hover)
                .active(press),
        )
        .bg(color)
        .text_color(ink)
        .tab_stop(true)
}
fn words(text: impl Into<SharedString>, size: f32) -> Div {
    row()
        .gap(px(8.))
        .text_size(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    paint: Paint,
    cx: &App,
) -> Button {
    let label = label.into();
    painted(id, paint, cx)
        .accessibility_label(label.clone())
        .rounded(px(17.))
        .h(px(34.))
        .px(px(16.))
        .child(words(label, 14.))
}
pub fn power(cx: &App) -> Button {
    painted("quit", Paint::Glass, cx)
        .accessibility_label("Quit")
        .rounded(px(22.))
        .h(px(44.))
        .px(px(20.))
        .child(icon(IconName::Power, 17.))
        .child(words("Quit", 15.))
}
pub fn wide(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    paint: Paint,
    front: Option<AnyElement>,
    back: Option<AnyElement>,
    cx: &App,
) -> Button {
    let label = label.into();
    painted(id, paint, cx)
        .accessibility_label(label.clone())
        .rounded(px(22.))
        .h(px(44.))
        .flex_1()
        .child(
            row()
                .gap(px(8.))
                .children(front)
                .child(words(label, 15.))
                .children(back),
        )
}
pub fn round(
    id: impl Into<ElementId>,
    name: IconName,
    label: &'static str,
    size: f32,
    busy: bool,
    cx: &App,
) -> Button {
    let glyph = if size > 40. { 19. } else { 17. };
    painted(id, Paint::Glass, cx)
        .accessibility_label(label)
        .tooltip(label)
        .rounded(px(size / 2.))
        .size(px(size))
        .p_0()
        .child(if busy {
            spinner(glyph).into_any_element()
        } else {
            icon(name, glyph).into_any_element()
        })
}
pub fn faded(button: Button, off: bool) -> Button {
    button.disabled(off).when(off, |b| b.opacity(0.4))
}

pub fn circle(content: impl IntoElement, lit: bool, size: f32) -> Div {
    row()
        .justify_center()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .bg(if lit { white(1.) } else { white(0.13) })
        .when(lit, |c| c.text_color(rgb(INK)))
        .child(content)
}
pub fn data(parts: Vec<String>, alpha: f32) -> Div {
    row()
        .gap(px(10.))
        .h(px(18.))
        .min_w_0()
        .overflow_hidden()
        .children(
            parts
                .into_iter()
                .map(|p| mono(p, 12.5).text_color(white(alpha))),
        )
}
pub fn entry(badge: Div, name: impl Into<SharedString>, parts: Vec<String>, alpha: f32) -> Div {
    row()
        .relative()
        .h(px(72.))
        .px(px(12.))
        .gap(px(13.))
        .child(badge)
        .child(
            column()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(px(16.))
                        .line_height(px(21.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name.into()),
                )
                .when(!parts.is_empty(), |c| c.child(data(parts, alpha))),
        )
}
pub fn hero(
    name: IconName,
    title: impl Into<SharedString>,
    parts: Vec<String>,
    done: f32,
    trailing: AnyElement,
) -> Div {
    let done = done.clamp(0., 1.);
    let rest = white(0.12);
    let mint = Hsla::from(rgb(MINT)).opacity(0.62);
    let fill: Background = if done <= 0. {
        rest.into()
    } else if done >= 1. {
        mint.into()
    } else {
        linear_gradient(
            90.,
            linear_color_stop(mint, done),
            linear_color_stop(rest, done + 0.0005),
        )
    };
    div().rounded(px(20.)).bg(fill).child(
        entry(circle(icon(name, 21.), true, 42.), title, parts, 0.88)
            .h(px(96.))
            .pl(px(14.))
            .pr(px(18.))
            .child(trailing),
    )
}
pub fn percent(n: u64) -> AnyElement {
    div()
        .flex_none()
        .text_size(px(32.))
        .line_height(px(38.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(format!("{n}%"))
        .into_any_element()
}
pub fn hairline(left: f32) -> Div {
    div()
        .absolute()
        .top_0()
        .left(px(left))
        .right(px(12.))
        .h(px(1.))
        .bg(white(0.12))
}
pub fn list(rows: Vec<Div>) -> Div {
    column().children(
        rows.into_iter()
            .enumerate()
            .map(|(i, r)| if i > 0 { r.child(hairline(67.)) } else { r }),
    )
}
pub fn state(text: impl Into<SharedString>) -> Div {
    div().flex_none().text_size(px(14.)).child(text.into())
}
pub fn tick() -> Div {
    div().pr(px(6.)).child(icon(IconName::Check, 20.))
}

pub fn tile() -> Div {
    column().rounded(px(20.)).bg(white(0.1))
}
pub fn setting(
    name: IconName,
    label: impl Into<SharedString>,
    detail: Option<String>,
    first: bool,
) -> Div {
    row()
        .relative()
        .h(px(54.))
        .gap(px(13.))
        .pl(px(16.))
        .pr(px(12.))
        .child(icon(name, 19.))
        .child(
            column()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(px(15.))
                        .line_height(px(19.))
                        .child(label.into()),
                )
                .children(detail.map(|d| mono(d, 12.).line_height(px(16.)).truncate())),
        )
        .when(!first, |r| r.child(hairline(48.)))
}
pub fn facts(lines: Vec<(IconName, SharedString)>) -> Div {
    tile()
        .py(px(7.))
        .children(lines.into_iter().map(|(i, text)| {
            row()
                .h(px(34.))
                .px(px(14.))
                .gap(px(12.))
                .text_size(px(13.5))
                .child(icon(i, 18.))
                .child(div().flex_1().min_w_0().truncate().child(text))
        }))
}
pub fn note(name: IconName, color: u32, text: impl Into<SharedString>) -> Div {
    tile()
        .flex_row()
        .gap(px(12.))
        .px(px(14.))
        .py(px(13.))
        .text_size(px(14.))
        .line_height(px(19.))
        .child(icon(name, 19.).text_color(rgb(color)))
        .child(div().flex_1().min_w_0().child(text.into()))
}
pub fn warning(text: impl Into<SharedString>) -> Div {
    note(IconName::TriangleAlert, YELLOW, text)
}
pub fn heading(title: impl Into<SharedString>, close: Button) -> Div {
    let title = title.into();
    row()
        .h(px(44.))
        .mb(px(4.))
        .pl(px(12.))
        .pr(px(4.))
        .gap(px(12.))
        .child(
            div()
                .id("title")
                .role(Role::Heading)
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(18.))
                .line_height(px(24.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(close)
}
pub fn section(name: IconName, title: &'static str) -> Div {
    row()
        .gap(px(10.))
        .px(px(12.))
        .pt(px(16.))
        .pb(px(10.))
        .text_size(px(15.))
        .line_height(px(20.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(icon(name, 19.))
        .child(title)
}
pub fn steps() -> Div {
    let step = |name, text: &'static str| {
        tile()
            .flex_1()
            .h(px(92.))
            .items_center()
            .justify_center()
            .gap(px(10.))
            .text_size(px(13.5))
            .line_height(px(17.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(icon(name, 23.))
            .child(text)
    };
    row()
        .gap(px(8.))
        .child(step(IconName::Plug, "Plug In"))
        .child(step(IconName::LockOpen, "Unlock"))
        .child(step(IconName::Check, "Tap Trust"))
}
pub fn link(end: AnyElement, title: &'static str) -> Div {
    column()
        .items_center()
        .child(
            row()
                .pt(px(26.))
                .child(circle(icon(IconName::Laptop, 32.), false, 68.))
                .child(div().w(px(84.)).h(px(3.)).bg(white(0.35)))
                .child(circle(end, true, 68.)),
        )
        .child(
            div()
                .id("empty")
                .role(Role::Heading)
                .pt(px(18.))
                .pb(px(22.))
                .text_size(px(21.))
                .line_height(px(28.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
}
pub fn boxes(digits: &str) -> Div {
    let at = digits.len();
    row().gap(px(8.)).children((0..6).map(|i| {
        row()
            .flex_1()
            .justify_center()
            .h(px(60.))
            .rounded(px(16.))
            .bg(white(0.12))
            .border(px(1.5))
            .border_color(if i == at { white(1.) } else { white(0.) })
            .text_size(px(26.))
            .line_height(px(32.))
            .font_weight(FontWeight::SEMIBOLD)
            .children(digits.get(i..i + 1).map(str::to_owned))
    }))
}
pub fn field(content: impl IntoElement, focused: bool) -> Div {
    row()
        .h(px(48.))
        .px(px(16.))
        .rounded(px(16.))
        .bg(white(0.12))
        .border(px(1.5))
        .border_color(if focused { white(1.) } else { white(0.) })
        .text_size(px(15.))
        .child(content)
}

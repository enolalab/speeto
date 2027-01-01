use crate::icons::{icon, Icon};
use crate::state::{
    self, translation, App, Draft, DraftField, ExportTab, ImportTab, Layer, Message, Modal, Page,
    ProjectFilter, QuickStartTab,
};
use iced::font::Weight;
use iced::widget::{
    button, checkbox, column, container, horizontal_rule, image, opaque, pick_list, progress_bar,
    row, scrollable, slider, stack, text, text_editor, text_input, Column, Space,
};
use iced::{
    alignment, color, Background, Border, Color, ContentFit, Element, Fill, Font, Length, Theme,
};
use iced_video_player::VideoPlayer;
use localizer_core::export::count_warnings;
use localizer_core::model::*;

const BG: Color = color!(0x101114);
const RAIL: Color = color!(0x141519);
const PANEL: Color = color!(0x181a1e);
const ELEVATED: Color = color!(0x21242a);
const HOVER: Color = color!(0x2a2e36);
const LINE: Color = color!(0x262930);
const LINE_STRONG: Color = color!(0x363a44);
const MUTED: Color = color!(0xababaf);
const SUBTLE: Color = color!(0x77777a);
const TEXT: Color = color!(0xf2f0f4);
const ACCENT: Color = color!(0xd0f77d);
const ON_PRIMARY: Color = color!(0x141f00);
const AMBER: Color = color!(0xefbf80);
const BAD: Color = color!(0xffa9b4);
const INFO: Color = color!(0xbbc7db);
const DARK_GREEN: Color = color!(0x253500);
const DARK_AMBER: Color = color!(0x452b00);
const DARK_BAD: Color = color!(0x551d28);
const DARK_INFO: Color = color!(0x263141);
type Ui<'a> = Element<'a, Message>;

pub fn theme() -> Theme {
    static THEME: std::sync::OnceLock<Theme> = std::sync::OnceLock::new();
    THEME
        .get_or_init(|| {
            Theme::custom(
                "Speeto".into(),
                iced::theme::Palette {
                    background: BG,
                    text: TEXT,
                    primary: ACCENT,
                    success: ACCENT,
                    danger: BAD,
                },
            )
        })
        .clone()
}

#[derive(Clone, Copy)]
enum Button {
    Primary,
    Secondary,
    Flat,
    Selected,
    Danger,
}

fn border(color: Color, radius: f32) -> Border {
    Border {
        color,
        width: 1.0,
        radius: radius.into(),
    }
}

fn painted(background: Color, edge: Color, radius: f32) -> container::Style {
    container::Style {
        background: Some(background.into()),
        border: border(edge, radius),
        text_color: Some(TEXT),
        ..Default::default()
    }
}

fn card<'a>(content: impl Into<Ui<'a>>) -> container::Container<'a, Message> {
    container(content)
        .width(Fill)
        .style(|_| painted(PANEL, LINE, 12.0))
}

fn progress_style(_: &Theme) -> progress_bar::Style {
    progress_bar::Style {
        background: LINE.into(),
        bar: ACCENT.into(),
        border: Border {
            radius: 999.0.into(),
            ..Default::default()
        },
    }
}

fn elapsed_label(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

fn progress_percent(job: &Job, value: f32) -> u32 {
    let total = state::STEPS.len() as f32;
    if job.completed_steps >= state::STEPS.len() {
        100
    } else if job.status == Status::Running {
        ((value / total) * 100.0).clamp(1.0, 99.0).round() as u32
    } else {
        ((job.completed_steps as f32 / total) * 100.0).round() as u32
    }
}

fn running_step_label(app: &App, job: &Job) -> String {
    let completed = job.completed_steps.min(state::STEPS.len());
    if app.is_job_pending(&job.id) && completed == 0 {
        if app.live_provider() {
            app.tr("Đang khởi tạo máy ảo Google Colab GPU…").into()
        } else {
            app.tr("Đang khởi tạo phiên mô phỏng…").into()
        }
    } else if let Some(step) = state::STEPS.get(completed) {
        app.tr_args(
            "Bước {0}/{1}: {2}",
            &[&(completed + 1), &state::STEPS.len(), &app.tr(step)],
        )
    } else {
        app.tr("Đang hoàn tất…").into()
    }
}

fn scrolled<'a>(content: impl Into<Ui<'a>>) -> scrollable::Scrollable<'a, Message> {
    scrollable(content).style(|theme, status| {
        let mut style = scrollable::default(theme, status);
        let rail = scrollable::Rail {
            background: None,
            border: Border::default(),
            scroller: scrollable::Scroller {
                color: color!(0x49505c),
                border: Border {
                    radius: 6.0.into(),
                    ..Default::default()
                },
            },
        };
        style.vertical_rail = rail;
        style.horizontal_rail = rail;
        style
    })
}

fn label<'a>(
    content: impl iced::widget::text::IntoFragment<'a>,
    size: u16,
    color: Color,
) -> iced::widget::Text<'a> {
    text(content)
        .size(size)
        .color(color)
        .shaping(iced::widget::text::Shaping::Advanced)
}

fn bold<'a>(
    content: impl iced::widget::text::IntoFragment<'a>,
    size: u16,
    color: Color,
) -> iced::widget::Text<'a> {
    label(content, size, color).font(Font {
        weight: Weight::Bold,
        ..Font::with_name("Plus Jakarta Sans")
    })
}

fn mono<'a>(
    content: impl iced::widget::text::IntoFragment<'a>,
    size: u16,
    color: Color,
) -> iced::widget::Text<'a> {
    text(content)
        .size(size)
        .color(color)
        .font(Font::MONOSPACE)
        .shaping(iced::widget::text::Shaping::Advanced)
}

fn button_fg(kind: Button) -> Color {
    match kind {
        Button::Primary => ON_PRIMARY,
        Button::Selected => ACCENT,
        Button::Danger => BAD,
        Button::Flat => MUTED,
        Button::Secondary => TEXT,
    }
}

fn button_style(kind: Button, status: button::Status) -> button::Style {
    let (base, edge) = match kind {
        Button::Primary => (ACCENT, ACCENT),
        Button::Secondary => (ELEVATED, LINE_STRONG),
        Button::Flat => (Color::TRANSPARENT, Color::TRANSPARENT),
        Button::Selected => (DARK_GREEN, color!(0x43543b)),
        Button::Danger => (DARK_BAD, color!(0x68414d)),
    };
    let background = match status {
        button::Status::Hovered | button::Status::Pressed if matches!(kind, Button::Primary) => {
            color!(0xe1fba5)
        }
        button::Status::Hovered | button::Status::Pressed => HOVER,
        button::Status::Disabled => base.scale_alpha(0.42),
        _ => base,
    };
    button::Style {
        background: Some(background.into()),
        border: border(edge, 8.0),
        text_color: TEXT,
        ..Default::default()
    }
}

fn command<'a>(
    title: impl iced::widget::text::IntoFragment<'a>,
    action: Option<Message>,
    kind: Button,
) -> button::Button<'a, Message> {
    button(bold(title, 12, button_fg(kind)).wrapping(text::Wrapping::None))
        .padding([9, 14])
        .on_press_maybe(action)
        .style(move |_: &Theme, status| button_style(kind, status))
}

fn command_icon<'a>(
    icon_kind: Icon,
    title: impl iced::widget::text::IntoFragment<'a>,
    action: Option<Message>,
    kind: Button,
) -> button::Button<'a, Message> {
    let fg = button_fg(kind);
    button(
        row![
            icon(icon_kind, 15.0, fg),
            bold(title, 12, fg).wrapping(text::Wrapping::None),
        ]
        .spacing(7)
        .align_y(alignment::Vertical::Center),
    )
    .padding([9, 14])
    .on_press_maybe(action)
    .style(move |_: &Theme, status| button_style(kind, status))
}

fn action<'a>(
    title: impl iced::widget::text::IntoFragment<'a>,
    message: Message,
    kind: Button,
) -> button::Button<'a, Message> {
    command(title, Some(message), kind)
}

fn icon_button<'a>(
    icon_kind: Icon,
    on_press: Option<Message>,
    kind: Button,
) -> button::Button<'a, Message> {
    let fg = if on_press.is_some() {
        button_fg(kind)
    } else {
        SUBTLE
    };
    button(
        container(icon(icon_kind, 15.0, fg))
            .width(18)
            .height(18)
            .center_x(18)
            .center_y(18),
    )
    .padding(6)
    .on_press_maybe(on_press)
    .style(move |_: &Theme, status| button_style(kind, status))
}

fn segmented_tabs<'a>(items: Vec<(Icon, &'a str, bool, Message)>) -> Ui<'a> {
    let mut tabs = row![].spacing(4).align_y(alignment::Vertical::Center);
    for (icon_kind, title_text, active, msg) in items {
        let fg = if active { ACCENT } else { MUTED };
        let kind = if active {
            Button::Selected
        } else {
            Button::Flat
        };
        tabs = tabs.push(
            button(
                row![
                    icon(icon_kind, 14.0, fg),
                    bold(title_text, 12, fg).wrapping(text::Wrapping::None),
                ]
                .spacing(6)
                .align_y(alignment::Vertical::Center),
            )
            .padding([7, 12])
            .on_press(msg)
            .style(move |_: &Theme, status| button_style(kind, status)),
        );
    }
    container(tabs)
        .padding(4)
        .style(|_| painted(BG, LINE, 9.0))
        .into()
}

fn badge<'a>(content: impl iced::widget::text::IntoFragment<'a>, fg: Color, bg: Color) -> Ui<'a> {
    container(bold(content, 10, fg).wrapping(text::Wrapping::None))
        .padding([4, 8])
        .style(move |_| painted(bg, bg, 5.0))
        .into()
}

fn pill<'a>(content: impl iced::widget::text::IntoFragment<'a>, fg: Color, bg: Color) -> Ui<'a> {
    container(bold(content, 11, fg).wrapping(text::Wrapping::None))
        .padding([4, 10])
        .style(move |_| painted(bg, fg.scale_alpha(0.22), 999.0))
        .into()
}

fn pill_icon<'a>(
    icon_kind: Icon,
    content: impl iced::widget::text::IntoFragment<'a>,
    fg: Color,
    bg: Color,
) -> Ui<'a> {
    container(
        row![
            icon(icon_kind, 13.0, fg),
            bold(content, 11, fg).wrapping(text::Wrapping::None),
        ]
        .spacing(5)
        .align_y(alignment::Vertical::Center),
    )
    .padding([4, 10])
    .style(move |_| painted(bg, fg.scale_alpha(0.24), 999.0))
    .into()
}

fn select_style(
    _: &Theme,
    status: iced::widget::pick_list::Status,
) -> iced::widget::pick_list::Style {
    iced::widget::pick_list::Style {
        text_color: TEXT,
        placeholder_color: MUTED,
        handle_color: MUTED,
        background: BG.into(),
        border: border(
            if matches!(status, iced::widget::pick_list::Status::Active) {
                LINE
            } else {
                color!(0x536a3b)
            },
            7.0,
        ),
    }
}

fn menu_style(_: &Theme) -> iced::overlay::menu::Style {
    iced::overlay::menu::Style {
        background: PANEL.into(),
        border: border(LINE, 7.0),
        text_color: TEXT,
        selected_text_color: ACCENT,
        selected_background: DARK_GREEN.into(),
    }
}

fn input<'a>(
    placeholder: &str,
    value: &str,
    edit: impl Fn(String) -> Message + 'a,
) -> iced::widget::TextInput<'a, Message> {
    text_input(placeholder, value)
        .size(13)
        .padding(10)
        .on_input(edit)
        .style(|_, status| iced::widget::text_input::Style {
            background: BG.into(),
            border: border(
                if matches!(status, iced::widget::text_input::Status::Focused) {
                    ACCENT
                } else {
                    LINE
                },
                7.0,
            ),
            icon: MUTED,
            placeholder: MUTED,
            value: TEXT,
            selection: DARK_GREEN,
        })
}

fn title<'a>(
    title: impl iced::widget::text::IntoFragment<'a>,
    subtitle: impl iced::widget::text::IntoFragment<'a>,
) -> Column<'a, Message> {
    column![bold(title, 15, TEXT), label(subtitle, 11, MUTED)].spacing(4)
}

fn status(app: &App, job: &Job) -> Ui<'static> {
    match job.status {
        Status::Draft => pill(app.tr("Bản nháp"), MUTED, ELEVATED),
        Status::Queued => pill(app.tr("Đang chờ lượt"), INFO, DARK_INFO),
        Status::Running => pill_icon(Icon::Sync, app.tr("Đang xử lý"), ACCENT, DARK_GREEN),
        Status::Paused => pill_icon(Icon::Pause, app.tr("Đã tạm dừng"), AMBER, DARK_AMBER),
        Status::Interrupted => pill_icon(Icon::Warning, app.tr("Bị gián đoạn"), AMBER, DARK_AMBER),
        Status::Review => pill_icon(Icon::Flag, app.tr("Cần rà soát"), AMBER, DARK_AMBER),
        Status::Completed => {
            pill_icon(Icon::CheckCircle, app.tr("Đã hoàn tất"), ACCENT, DARK_GREEN)
        }
        Status::Cancelling => {
            pill_icon(Icon::Sync, app.tr("Đang xác minh dừng"), AMBER, DARK_AMBER)
        }
        Status::Cancelled => pill(app.tr("Đã hủy"), BAD, DARK_BAD),
        Status::Failed => pill_icon(Icon::Warning, app.tr("Xử lý lỗi"), BAD, DARK_BAD),
    }
}

fn clock(value: u64) -> String {
    let seconds = value / 1000;
    if seconds >= 3600 {
        format!(
            "{:02}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

fn notice<'a>(message: impl iced::widget::text::IntoFragment<'a>, error: bool) -> Ui<'a> {
    let (fg, bg) = if error {
        (BAD, DARK_BAD)
    } else {
        (ACCENT, DARK_GREEN)
    };
    container(label(message, 12, fg))
        .width(Fill)
        .padding(11)
        .style(move |_| painted(bg, fg.scale_alpha(0.28), 8.0))
        .into()
}

fn cover() -> image::Handle {
    static COVER: std::sync::OnceLock<image::Handle> = std::sync::OnceLock::new();
    COVER
        .get_or_init(|| {
            image::Handle::from_bytes(include_bytes!("../../../assets/orbit.webp").as_slice())
        })
        .clone()
}

fn rail(app: &App) -> Ui<'_> {
    let active = |page| {
        if app.page == page || (page == Page::Projects && app.page == Page::Detail) {
            Button::Selected
        } else {
            Button::Flat
        }
    };
    let queued = app.queued_count();
    let tabs = [
        (Page::Projects, Icon::FolderOpen, app.tr("Dự án")),
        (Page::Queue, Icon::PlaylistPlay, app.tr("Hàng đợi")),
        (Page::Glossary, Icon::MenuBook, app.tr("Từ điển")),
        (Page::Settings, Icon::Settings, app.tr("Cài đặt")),
    ];
    let mut rail = column![
        row![
            container(icon(Icon::Subtitles, 20.0, ACCENT))
                .width(36)
                .height(36)
                .center_x(36)
                .center_y(36)
                .style(|_| painted(DARK_GREEN, ACCENT.scale_alpha(0.28), 9.0)),
            column![
                bold("Speeto", 18, TEXT),
                label(app.tr("Lecture Studio"), 11, MUTED)
            ]
            .spacing(1)
        ]
        .spacing(10)
        .align_y(alignment::Vertical::Center),
        Space::with_height(12),
        command_icon(
            Icon::Add,
            app.tr("Nhập video"),
            Some(Message::Import),
            Button::Primary
        )
        .width(Fill),
        Space::with_height(6),
    ]
    .spacing(6);
    for (page, nav_icon, name) in tabs {
        let kind = active(page);
        let fg = button_fg(kind);
        let mut inner = row![
            icon(nav_icon, 16.0, fg),
            bold(name, 12, fg).wrapping(text::Wrapping::None),
            Space::with_width(Fill),
        ]
        .spacing(9)
        .align_y(alignment::Vertical::Center);
        if page == Page::Queue && queued > 0 {
            inner = inner.push(pill(queued.to_string(), INFO, DARK_INFO));
        }
        rail = rail.push(
            button(inner)
                .width(Fill)
                .padding([9, 12])
                .on_press(Message::Go(page))
                .style(move |_: &Theme, status| button_style(kind, status)),
        );
    }
    if !app.jobs.is_empty() {
        rail = rail
            .push(Space::with_height(6))
            .push(horizontal_rule(1))
            .push(label(app.tr("DỰ ÁN GẦN ĐÂY"), 10, SUBTLE));
        for job in app.jobs.iter().take(4) {
            let symbol = if state::is_sample(job) { "◈" } else { "▣" };
            let name: String = job.settings.title.chars().take(21).collect();
            let selected = app.selected.as_deref() == Some(&job.id) && app.page == Page::Detail;
            rail = rail.push(
                action(
                    format!("{symbol}  {name}"),
                    Message::Open(job.id.clone()),
                    if selected {
                        Button::Secondary
                    } else {
                        Button::Flat
                    },
                )
                .width(Fill),
            );
        }
    }
    rail = rail
        .push(Space::with_height(Fill))
        .push(
            command_icon(
                Icon::HelpOutline,
                app.tr("Trợ giúp & Thiết lập"),
                Some(Message::OpenOnboarding),
                Button::Flat,
            )
            .width(Fill),
        )
        .push(
            card(
                column![
                    bold(app.tr("Lưu trữ cục bộ"), 11, TEXT),
                    label(app.tr("●  Hoạt động"), 10, ACCENT)
                ]
                .spacing(4),
            )
            .padding(11),
        );
    container(rail)
        .width(220)
        .height(Fill)
        .padding([22, 16])
        .style(|_| painted(RAIL, LINE, 0.0))
        .into()
}

fn detail_stepper<'a>(app: &'a App, job: &'a Job, compact: bool) -> Ui<'a> {
    let stage = match job.status {
        Status::Draft => 0usize,
        Status::Review | Status::Completed => 2usize,
        _ => 1usize,
    };
    let stage_items = [
        (0usize, app.tr("1. Thiết lập")),
        (1usize, app.tr("2. Xử lý")),
        (2usize, app.tr("3. Rà soát & Xuất")),
    ];
    let pad_y = if compact { 4 } else { 6 };
    let pad_x = if compact { 10 } else { 13 };
    let font_px = if compact { 11 } else { 12 };
    let mut stepper = row![].spacing(6).align_y(alignment::Vertical::Center);
    for (idx, label_text) in stage_items {
        let is_done = idx < stage;
        let is_active = idx == stage;
        let (fg, bg, edge) = if is_active {
            (ACCENT, DARK_GREEN, ACCENT.scale_alpha(0.5))
        } else if is_done {
            (ACCENT, ELEVATED, LINE)
        } else {
            (SUBTLE, PANEL, LINE)
        };
        let chip_content: Ui<'_> = if is_done {
            row![
                icon(Icon::CheckCircle, 12.0, fg),
                bold(label_text, font_px, fg).wrapping(text::Wrapping::None)
            ]
            .spacing(4)
            .align_y(alignment::Vertical::Center)
            .into()
        } else {
            bold(label_text, font_px, fg)
                .wrapping(text::Wrapping::None)
                .into()
        };
        stepper = stepper.push(
            container(chip_content)
                .padding([pad_y, pad_x])
                .style(move |_| painted(bg, edge, 999.0)),
        );
        if idx < 2 {
            stepper = stepper.push(icon(Icon::ChevronRight, 13.0, SUBTLE));
        }
    }
    stepper.into()
}

fn topbar(app: &App) -> Ui<'_> {
    let mut items = row![].spacing(10).align_y(alignment::Vertical::Center);
    if app.size.width < 900.0 {
        items = items.push(action("☰", Message::Menu, Button::Flat));
    }
    let context: Ui<'_> = match app.page {
        Page::Projects => bold(app.tr("Dự án"), 14, TEXT).into(),
        Page::Queue => bold(app.tr("Hàng đợi"), 14, TEXT).into(),
        Page::Glossary => bold(app.tr("Từ điển"), 14, TEXT).into(),
        Page::Settings => bold(app.tr("Cài đặt"), 14, TEXT).into(),
        Page::Detail => {
            if let Some(job) = app.job() {
                let short_title: String = if job.settings.title.chars().count() > 36 {
                    let prefix: String = job.settings.title.chars().take(35).collect();
                    format!("{prefix}…")
                } else {
                    job.settings.title.clone()
                };
                let mut crumbs = row![
                    button(bold(app.tr("Dự án"), 12, MUTED))
                        .padding([4, 6])
                        .on_press(Message::Go(Page::Projects))
                        .style(|_: &Theme, status| button_style(Button::Flat, status)),
                    icon(Icon::ChevronRight, 14.0, SUBTLE),
                    bold(short_title, 13, TEXT).wrapping(text::Wrapping::None),
                ]
                .spacing(4)
                .align_y(alignment::Vertical::Center);
                if app.size.width >= 1120.0 {
                    crumbs = crumbs
                        .push(Space::with_width(14))
                        .push(detail_stepper(app, job, true));
                }
                crumbs.into()
            } else {
                bold(app.tr("Dự án"), 14, TEXT).into()
            }
        }
    };
    let live = app.live_provider();
    let colab_authed = app.tools.as_ref().is_some_and(|t| t.colab.authenticated);
    let (pill_label, pill_fg, pill_bg) = if live && colab_authed {
        (app.tr("● Colab GPU"), ACCENT, DARK_GREEN)
    } else if live {
        (app.tr("● Colab · Cần đăng nhập"), AMBER, DARK_AMBER)
    } else {
        (app.tr("◇ Colab mô phỏng"), INFO, DARK_INFO)
    };
    let status_pill = button(pill(pill_label, pill_fg, pill_bg))
        .padding(0)
        .on_press(Message::Go(Page::Settings))
        .style(|_: &Theme, _| button::Style {
            background: None,
            ..Default::default()
        });
    items = items
        .push(context)
        .push(Space::with_width(Fill))
        .push(status_pill)
        .push(icon_button(
            Icon::HelpOutline,
            Some(Message::Help),
            Button::Flat,
        ));
    container(items)
        .width(Fill)
        .height(48)
        .padding([0, 22])
        .center_y(48)
        .style(|_| painted(RAIL, LINE, 0.0))
        .into()
}

fn background_bar<'a>(app: &'a App, job: &'a Job) -> Ui<'a> {
    let value = app.progress_value(job);
    let pct = progress_percent(job, value);
    let queued = app.queued_count();
    let step = if queued > 0 {
        app.tr_args(
            "{0} · Còn {1} video chờ trong batch",
            &[&running_step_label(app, job), &queued],
        )
    } else {
        running_step_label(app, job)
    };
    let elapsed = elapsed_label(app.step_elapsed_secs());
    let mut top = row![
        badge(
            if queued > 0 {
                "●  Batch"
            } else {
                app.tr("●  Chạy nền")
            },
            ACCENT,
            DARK_GREEN
        ),
        column![bold(&job.settings.title, 12, TEXT), label(step, 11, MUTED)]
            .spacing(2)
            .width(Fill),
        bold(format!("{pct}%"), 12, ACCENT).wrapping(text::Wrapping::None),
        label(elapsed, 11, MUTED).wrapping(text::Wrapping::None),
    ]
    .spacing(10)
    .align_y(alignment::Vertical::Center);
    if queued > 0 {
        top = top.push(command(
            app.tr("Dừng hàng đợi"),
            (!app.busy).then_some(Message::ClearQueue),
            Button::Secondary,
        ));
    }
    top = top.push(action(
        app.tr("Xem tiến độ →"),
        Message::Open(job.id.clone()),
        Button::Secondary,
    ));
    let content = column![
        top,
        progress_bar(0.0..=state::STEPS.len() as f32, value)
            .height(6)
            .style(progress_style),
    ]
    .spacing(8);
    container(content)
        .width(Fill)
        .padding([10, 24])
        .style(|_| painted(PANEL, DARK_GREEN, 0.0))
        .into()
}

fn youtube_bar<'a>(app: &'a App, title_text: &'a str, current: usize, total: usize) -> Ui<'a> {
    let total_f = total.max(1) as f32;
    let wave = ((app.pulse as f32 * 0.4).sin() + 1.0) * 0.15;
    let progress = ((current.saturating_sub(1) as f32) + 0.25 + wave).min(total_f);
    let content = column![
        row![
            badge("⬇  YouTube", AMBER, DARK_AMBER),
            column![
                bold(title_text, 12, TEXT),
                label(
                    app.tr_args(
                        "Đang tải và nhập video {0} / {1} trong nền…",
                        &[&current, &total]
                    ),
                    11,
                    MUTED
                ),
            ]
            .spacing(2)
            .width(Fill),
            bold(format!("{current}/{total}"), 12, AMBER).wrapping(text::Wrapping::None),
        ]
        .spacing(10)
        .align_y(alignment::Vertical::Center),
        progress_bar(0.0..=total_f, progress)
            .height(5)
            .style(progress_style),
    ]
    .spacing(7);
    container(content)
        .width(Fill)
        .padding([9, 24])
        .style(|_| painted(PANEL, DARK_AMBER, 0.0))
        .into()
}

fn batch_export_bar<'a>(app: &'a App, title_text: &'a str, current: usize, total: usize) -> Ui<'a> {
    let total_f = total.max(1) as f32;
    let item_fraction = app.export_item_fraction();
    let wave = if item_fraction == 0.0 {
        ((app.pulse as f32 * 0.4).sin() + 1.0) * 0.02
    } else {
        0.0
    };
    let progress = ((current.saturating_sub(1) as f32) + item_fraction + wave).min(total_f);
    let pct = app.export_overall_percent();
    let elapsed = elapsed_label(app.export_elapsed_secs());
    let queued = app.export_queue_len();
    let subtitle = if total <= 1 {
        app.tr_args(
            "Đang xuất MP4 · Dải đen {0}% · Cỡ chữ {1} · Sub dài {2}",
            &[&app.pad_pct, &app.font_size, &app.max_line],
        )
    } else {
        app.tr_args(
            "Đang xuất MP4 {0} / {1} · Dải đen {2}% · Cỡ chữ {3} · Sub dài {4}",
            &[
                &current,
                &total,
                &app.pad_pct,
                &app.font_size,
                &app.max_line,
            ],
        )
    };
    let right_meta = if total <= 1 {
        elapsed
    } else {
        format!("{current}/{total} · {elapsed}")
    };
    let mut top = row![
        badge(app.tr("⬇  Xuất MP4"), INFO, DARK_INFO),
        column![bold(title_text, 12, TEXT), label(subtitle, 11, MUTED),]
            .spacing(2)
            .width(Fill),
        column![
            bold(format!("{pct}%"), 12, INFO).wrapping(text::Wrapping::None),
            label(right_meta, 10, MUTED).wrapping(text::Wrapping::None),
        ]
        .align_x(alignment::Horizontal::Right)
        .spacing(1),
    ]
    .spacing(10)
    .align_y(alignment::Vertical::Center);
    if queued > 0 {
        top = top.push(command(
            app.tr("Dừng hàng đợi"),
            Some(Message::CancelBatchExport),
            Button::Secondary,
        ));
    }
    let content = column![
        top,
        progress_bar(0.0..=total_f, progress)
            .height(5)
            .style(progress_style),
    ]
    .spacing(7);
    container(content)
        .width(Fill)
        .padding([9, 24])
        .style(|_| painted(PANEL, DARK_INFO, 0.0))
        .into()
}

fn wrap_sample_subtitle(text: &str, max_line: usize) -> String {
    let max_line = max_line.clamp(12, 80);
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let word_len = word.chars().count();
        let cur_len = current.chars().count();
        if current.is_empty() {
            current.push_str(word);
        } else if cur_len + 1 + word_len <= max_line {
            current.push(' ');
            current.push_str(word);
        } else {
            lines.push(std::mem::take(&mut current));
            current.push_str(word);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.len() > 2 {
        let tail = lines[1..].join(" ");
        format!("{}\n{tail}", lines[0])
    } else {
        lines.join("\n")
    }
}

fn subtitle_preview_box<'a>(app: &'a App, width: f32) -> Ui<'a> {
    let media_h = (width * 9.0 / 16.0).round();
    let bar_h = if app.pad_pct > 0 {
        (media_h * app.pad_pct as f32 / 100.0).round().max(12.0)
    } else {
        0.0
    };
    let sample = wrap_sample_subtitle(
        app.tr("Độ dốc âm chỉ ra hướng giảm nhanh nhất của hàm mất mát."),
        app.max_line as usize,
    );
    let px = (app.font_size as f32 * media_h / 720.0).round().max(9.0) as u16;
    let pad_x = (24.0 * media_h / 720.0).round().max(8.0) as u16;
    let slide = stack![
        container(
            column![
                label("GRADIENT DESCENT", 9, color!(0x89a4d1)),
                bold("θ := θ − α ∇J(θ)", 15, color!(0xe8edf7)),
            ]
            .spacing(3)
            .align_x(alignment::Horizontal::Center),
        )
        .width(width)
        .height(media_h)
        .center_x(width)
        .center_y(media_h)
        .style(|_| painted(color!(0x151821), color!(0x151821), 0.0)),
        container(badge("16:9", INFO, color!(0x1e2533)))
            .width(width)
            .padding(6)
            .align_x(alignment::Horizontal::Right),
    ];
    let frame: Ui<'a> = if bar_h >= 1.0 {
        let bar = container(label(sample, px, TEXT).align_x(alignment::Horizontal::Center))
            .width(width)
            .height(bar_h)
            .padding([0, pad_x])
            .center_x(width)
            .center_y(bar_h)
            .style(|_| painted(color!(0x000000), color!(0x000000), 0.0));
        column![slide, bar].spacing(0).into()
    } else {
        stack![
            slide,
            container(
                container(label(sample, px, TEXT).align_x(alignment::Horizontal::Center))
                    .padding([2, 7])
                    .max_width((width - 2.0 * pad_x as f32).max(100.0))
                    .style(|_| container::Style {
                        background: Some(Color::from_rgba8(0, 0, 0, 0.65).into()),
                        border: Border {
                            radius: 4.0.into(),
                            ..Default::default()
                        },
                        text_color: Some(TEXT),
                        ..Default::default()
                    }),
            )
            .width(width)
            .height(media_h)
            .center_x(width)
            .align_y(alignment::Vertical::Bottom)
            .padding(iced::Padding {
                top: 0.0,
                right: 8.0,
                bottom: 8.0,
                left: 8.0,
            }),
        ]
        .into()
    };
    container(frame)
        .clip(true)
        .style(|_| painted(BG, LINE_STRONG, 8.0))
        .into()
}

fn subtitle_style_controls<'a>(app: &'a App) -> Ui<'a> {
    column![
        row![
            label(app.tr("Dải đen"), 11, MUTED).width(52),
            slider(0..=30u32, app.pad_pct, Message::PadRatio)
                .on_release(Message::SaveSubtitleStyle)
                .step(1u32)
                .width(Fill),
            label(format!("{}%", app.pad_pct), 11, TEXT).width(40),
            label(app.tr("Cỡ chữ"), 11, MUTED).width(48),
            slider(12..=36u32, app.font_size, Message::FontSize)
                .on_release(Message::SaveSubtitleStyle)
                .step(1u32)
                .width(Fill),
            label(format!("{}", app.font_size), 11, TEXT).width(30),
        ]
        .spacing(6)
        .align_y(alignment::Vertical::Center),
        row![
            label(app.tr("Sub dài"), 11, MUTED).width(52),
            slider(16..=60u32, app.max_line, Message::MaxLine)
                .on_release(Message::SaveSubtitleStyle)
                .step(1u32)
                .width(Fill),
            label(format!("{}", app.max_line), 11, TEXT).width(40),
        ]
        .spacing(6)
        .align_y(alignment::Vertical::Center),
    ]
    .spacing(4)
    .into()
}

fn heading<'a>(name: &'a str, description: &'a str) -> Column<'a, Message> {
    column![bold(name, 22, TEXT), label(description, 12, MUTED)].spacing(4)
}

fn project_list(app: &App, queue: bool) -> Ui<'_> {
    if queue {
        queue_page(app)
    } else {
        projects_page(app)
    }
}

fn project_matches_filter(job: &Job, filter: ProjectFilter) -> bool {
    match filter {
        ProjectFilter::All => true,
        ProjectFilter::NeedsReview => job.status == Status::Review,
        ProjectFilter::Active => matches!(
            job.status,
            Status::Running
                | Status::Queued
                | Status::Paused
                | Status::Interrupted
                | Status::Cancelling
                | Status::Draft
        ),
        ProjectFilter::Completed => job.status == Status::Completed,
    }
}

fn projects_page(app: &App) -> Ui<'_> {
    let eligible_count = app.batch_eligible_jobs().len();
    let export_eligible_count = app.batch_export_eligible_jobs().len();
    let mut top_actions = row![heading(
        app.tr("Danh sách bài giảng"),
        app.tr("Mở tác vụ đã lưu, nhập nhiều video hoặc dán danh sách phát YouTube.")
    )
    .width(Fill)]
    .spacing(9)
    .align_y(alignment::Vertical::Center);
    if export_eligible_count > 0 {
        top_actions = top_actions.push(command_icon(
            Icon::Download,
            app.tr_args("Xuất MP4 hàng loạt ({0})", &[&export_eligible_count]),
            (!app.busy && app.export_active.is_none()).then_some(Message::OpenBatchExport),
            Button::Secondary,
        ));
    }
    if eligible_count > 0 {
        top_actions = top_actions.push(command_icon(
            Icon::PlaylistPlay,
            app.tr_args("Chạy hàng loạt ({0})", &[&eligible_count]),
            (!app.busy).then_some(Message::OpenBatch),
            Button::Selected,
        ));
    }
    top_actions = top_actions.push(command_icon(
        Icon::Add,
        app.tr("Nhập video / YouTube"),
        Some(Message::Import),
        Button::Primary,
    ));

    let count_all = app.jobs.len();
    let count_review = app
        .jobs
        .iter()
        .filter(|j| project_matches_filter(j, ProjectFilter::NeedsReview))
        .count();
    let count_active = app
        .jobs
        .iter()
        .filter(|j| project_matches_filter(j, ProjectFilter::Active))
        .count();
    let count_done = app
        .jobs
        .iter()
        .filter(|j| project_matches_filter(j, ProjectFilter::Completed))
        .count();
    let filters = [
        (
            ProjectFilter::All,
            app.tr_args("Tất cả ({0})", &[&count_all]),
        ),
        (
            ProjectFilter::NeedsReview,
            app.tr_args("Cần rà soát ({0})", &[&count_review]),
        ),
        (
            ProjectFilter::Active,
            app.tr_args("Đang chạy / Chờ ({0})", &[&count_active]),
        ),
        (
            ProjectFilter::Completed,
            app.tr_args("Đã hoàn tất ({0})", &[&count_done]),
        ),
    ];
    let mut filter_bar = row![].spacing(8).align_y(alignment::Vertical::Center);
    for (id, label_text) in filters {
        let selected = app.project_filter == id;
        filter_bar = filter_bar.push(command(
            label_text,
            Some(Message::ProjectFilter(id)),
            if selected {
                Button::Selected
            } else {
                Button::Secondary
            },
        ));
    }

    let search_box = container(
        row![
            icon(Icon::Search, 15.0, SUBTLE),
            input(app.tr("Tìm dự án…"), &app.search, Message::Search).width(Fill),
        ]
        .spacing(6)
        .align_y(alignment::Vertical::Center),
    )
    .width(if app.size.width >= 980.0 {
        Length::Fixed(280.0)
    } else {
        Fill
    });

    let toolbar: Ui<'_> = if app.size.width >= 980.0 {
        row![search_box, Space::with_width(Fill), filter_bar]
            .spacing(12)
            .align_y(alignment::Vertical::Center)
            .into()
    } else {
        column![search_box, filter_bar].spacing(8).into()
    };

    let mut body = column![top_actions, toolbar].spacing(13);
    let query = app.search.trim().to_lowercase();
    let mut visible = false;

    for job in &app.jobs {
        if !project_matches_filter(job, app.project_filter) {
            continue;
        }
        if !format!(
            "{} {} {}",
            job.settings.title,
            app.tr(&job.settings.domain),
            job.media.file_name
        )
        .to_lowercase()
        .contains(&query)
        {
            continue;
        }
        visible = true;
        let is_sample_job = state::is_sample(job);
        let thumbnail: Ui<'_> = if is_sample_job {
            image(cover())
                .width(76)
                .height(46)
                .content_fit(ContentFit::Cover)
                .into()
        } else {
            container(icon(Icon::Subtitles, 18.0, ACCENT))
                .width(46)
                .height(46)
                .center_x(46)
                .center_y(46)
                .style(|_| painted(DARK_GREEN, ACCENT.scale_alpha(0.24), 9.0))
                .into()
        };

        let meta_line = format!(
            "{}  ·  {}  ·  {}",
            language_pair(app, &job.settings),
            clock(job.media.duration_ms),
            job.media.file_name
        );
        let primary_cta_label = match job.status {
            Status::Review => app.tr("Rà soát"),
            Status::Running => app.tr("Xem tiến độ"),
            Status::Draft => app.tr("Cấu hình"),
            Status::Paused | Status::Interrupted => app.tr("Tiếp tục"),
            _ if is_sample_job => app.tr("Mở bài mẫu"),
            _ => app.tr("Mở"),
        };

        let mut header = row![
            thumbnail,
            column![
                row![
                    bold(&job.settings.title, 14, TEXT),
                    if is_sample_job {
                        pill_icon(Icon::Science, app.tr("0 CU · Bài mẫu"), INFO, DARK_INFO)
                    } else {
                        status(app, job)
                    },
                    if job.status == Status::Review && count_warnings(job) > 0 {
                        pill_icon(
                            Icon::Warning,
                            app.tr_args("{0} cảnh báo", &[&count_warnings(job)]),
                            AMBER,
                            DARK_AMBER,
                        )
                    } else {
                        Space::with_width(0).into()
                    },
                ]
                .spacing(8)
                .align_y(alignment::Vertical::Center),
                mono(meta_line, 11, MUTED),
            ]
            .spacing(4)
            .width(Fill),
        ]
        .spacing(12)
        .align_y(alignment::Vertical::Center);

        if job.status == Status::Queued {
            header = header.push(command(
                app.tr("Bỏ khỏi hàng đợi"),
                (!app.busy).then_some(Message::DequeueJob(job.id.clone())),
                Button::Secondary,
            ));
        }
        if app.can_retry(job) {
            header = header.push(command_icon(
                Icon::Refresh,
                app.tr("Thử lại"),
                (!app.busy).then_some(Message::Retry(job.id.clone())),
                Button::Primary,
            ));
        }
        if app.can_delete(job) {
            header = header.push(icon_button(
                Icon::Trash,
                (!app.busy).then_some(Message::RequestDelete(job.id.clone())),
                Button::Flat,
            ));
        }
        header = header.push(action(
            primary_cta_label,
            Message::Open(job.id.clone()),
            if job.status == Status::Review {
                Button::Selected
            } else {
                Button::Secondary
            },
        ));

        let item: Ui<'_> = if job.status == Status::Running {
            let value = app.progress_value(job);
            let pct = progress_percent(job, value);
            let step = running_step_label(app, job);
            let elapsed = elapsed_label(app.step_elapsed_secs());
            column![
                header,
                row![
                    label(step, 11, MUTED),
                    Space::with_width(Fill),
                    mono(format!("{pct}%"), 11, ACCENT),
                    mono(elapsed, 11, SUBTLE),
                ]
                .spacing(8)
                .align_y(alignment::Vertical::Center),
                progress_bar(0.0..=state::STEPS.len() as f32, value)
                    .height(6)
                    .style(progress_style),
            ]
            .spacing(8)
            .into()
        } else if job.status == Status::Failed {
            let err_text = job
                .message
                .as_deref()
                .map(|m| app.tr(m).to_string())
                .unwrap_or_else(|| {
                    app.tr_args(
                        "Đã dừng sau {0}/{1} bước checkpoint.",
                        &[&job.completed_steps, &state::STEPS.len()],
                    )
                });
            column![
                header,
                container(
                    row![
                        icon(Icon::Warning, 14.0, BAD),
                        label(err_text, 11, BAD).width(Fill),
                        if job.prepared && job.completed_steps > 0 {
                            Ui::<'_>::from(mono(
                                format!("{}/{}", job.completed_steps, state::STEPS.len()),
                                10,
                                BAD,
                            ))
                        } else {
                            Space::with_width(0).into()
                        },
                    ]
                    .spacing(8)
                    .align_y(alignment::Vertical::Center),
                )
                .width(Fill)
                .padding([7, 11])
                .style(|_| painted(DARK_BAD, BAD.scale_alpha(0.32), 7.0)),
            ]
            .spacing(9)
            .into()
        } else {
            header.into()
        };

        let edge = if job.status == Status::Failed {
            BAD.scale_alpha(0.35)
        } else if is_sample_job {
            ACCENT.scale_alpha(0.32)
        } else {
            LINE
        };
        body = body.push(
            container(item)
                .width(Fill)
                .padding(14)
                .style(move |_| painted(PANEL, edge, 12.0)),
        );
    }

    if !visible {
        body = body.push(
            card(title(
                app.tr("Không tìm thấy dự án"),
                app.tr("Nhập một tệp media hoặc thử bộ lọc khác."),
            ))
            .padding(24),
        );
    }
    body.into()
}

fn queue_page(app: &App) -> Ui<'_> {
    let eligible_count = app.batch_eligible_jobs().len();
    let queued_count = app.queued_count();
    let mut top_actions = row![heading(
        app.tr("Hàng đợi xử lý tuần tự"),
        app.tr("Các bài giảng chạy nối tiếp trên GPU Colab để không lãng phí compute units.")
    )
    .width(Fill)]
    .spacing(9)
    .align_y(alignment::Vertical::Center);
    if queued_count > 0 {
        top_actions = top_actions.push(command(
            app.tr_args("Dừng hàng đợi ({0})", &[&queued_count]),
            (!app.busy).then_some(Message::ClearQueue),
            Button::Secondary,
        ));
    }
    if eligible_count > 0 {
        top_actions = top_actions.push(command_icon(
            Icon::PlaylistPlay,
            app.tr_args("Chạy hàng loạt ({0})", &[&eligible_count]),
            (!app.busy).then_some(Message::OpenBatch),
            Button::Selected,
        ));
    }
    top_actions = top_actions.push(command_icon(
        Icon::Add,
        app.tr("Nhập video / YouTube"),
        Some(Message::Import),
        Button::Primary,
    ));

    let mut body = column![top_actions].spacing(18);
    let running: Vec<&Job> = app
        .jobs
        .iter()
        .filter(|j| j.status == Status::Running)
        .collect();
    let up_next: Vec<&Job> = app
        .jobs
        .iter()
        .filter(|j| j.status == Status::Queued)
        .collect();
    let attention: Vec<&Job> = app
        .jobs
        .iter()
        .filter(|j| {
            matches!(
                j.status,
                Status::Draft
                    | Status::Paused
                    | Status::Interrupted
                    | Status::Cancelling
                    | Status::Failed
                    | Status::Cancelled
            )
        })
        .collect();

    let has_items = !running.is_empty() || !up_next.is_empty() || !attention.is_empty();
    if !running.is_empty() {
        let mut sec = column![label(app.tr("ĐANG CHẠY"), 10, SUBTLE)].spacing(8);
        for job in running {
            let value = app.progress_value(job);
            let pct = progress_percent(job, value);
            let step = running_step_label(app, job);
            let elapsed = elapsed_label(app.step_elapsed_secs());
            let mut controls = row![].spacing(8).align_y(alignment::Vertical::Center);
            if app.selected.as_deref() == Some(&job.id) && !app.busy {
                controls = controls.push(command_icon(
                    Icon::Pause,
                    app.tr("Tạm dừng"),
                    Some(Message::Act(Action::Pause)),
                    Button::Secondary,
                ));
            }
            controls = controls.push(action(
                app.tr("Mở không gian"),
                Message::Open(job.id.clone()),
                Button::Secondary,
            ));
            let mut step_strip = row![].spacing(5).align_y(alignment::Vertical::Center);
            for (step_idx, step_name) in state::STEPS.iter().enumerate() {
                let done = step_idx < job.completed_steps;
                let active = step_idx == job.completed_steps;
                let (fg, bg, edge) = if done {
                    (ACCENT, DARK_GREEN, ACCENT.scale_alpha(0.3))
                } else if active {
                    (TEXT, ELEVATED, ACCENT.scale_alpha(0.65))
                } else {
                    (SUBTLE, BG, LINE)
                };
                step_strip = step_strip.push(
                    container(
                        mono(format!("{}. {}", step_idx + 1, app.tr(step_name)), 10, fg)
                            .wrapping(text::Wrapping::None),
                    )
                    .padding([4, 7])
                    .style(move |_| painted(bg, edge, 6.0)),
                );
            }
            sec = sec.push(
                container(
                    column![
                        row![
                            column![
                                row![
                                    bold(&job.settings.title, 15, TEXT),
                                    pill_icon(Icon::Sync, app.tr("Đang xử lý"), ACCENT, DARK_GREEN),
                                ]
                                .spacing(8)
                                .align_y(alignment::Vertical::Center),
                                mono(
                                    format!(
                                        "{}  ·  {}  ·  {}",
                                        language_pair(app, &job.settings),
                                        clock(job.media.duration_ms),
                                        elapsed
                                    ),
                                    11,
                                    MUTED,
                                ),
                            ]
                            .spacing(4)
                            .width(Fill),
                            controls,
                        ]
                        .spacing(12)
                        .align_y(alignment::Vertical::Center),
                        scrolled(step_strip).width(Fill),
                        row![
                            label(step, 12, MUTED),
                            Space::with_width(Fill),
                            mono(format!("{pct}%"), 12, ACCENT),
                        ]
                        .align_y(alignment::Vertical::Center),
                        progress_bar(0.0..=state::STEPS.len() as f32, value)
                            .height(7)
                            .style(progress_style),
                    ]
                    .spacing(10),
                )
                .width(Fill)
                .padding(16)
                .style(|_| painted(ELEVATED, ACCENT.scale_alpha(0.35), 12.0)),
            );
        }
        body = body.push(sec);
    }

    if !up_next.is_empty() {
        let mut sec = column![label(
            app.tr_args("TIẾP THEO ({0})", &[&up_next.len()]),
            10,
            SUBTLE
        )]
        .spacing(8);
        for (idx, job) in up_next.iter().enumerate() {
            sec = sec.push(
                card(
                    row![
                        container(mono(format!("#{}", idx + 1), 12, INFO))
                            .padding([5, 9])
                            .style(|_| painted(DARK_INFO, LINE, 7.0)),
                        column![
                            bold(&job.settings.title, 13, TEXT),
                            mono(
                                format!(
                                    "{}  ·  {}",
                                    language_pair(app, &job.settings),
                                    clock(job.media.duration_ms)
                                ),
                                11,
                                MUTED,
                            ),
                        ]
                        .spacing(3)
                        .width(Fill),
                        command(
                            app.tr("Bỏ khỏi hàng đợi"),
                            (!app.busy).then_some(Message::DequeueJob(job.id.clone())),
                            Button::Secondary,
                        ),
                        action(app.tr("Mở"), Message::Open(job.id.clone()), Button::Flat),
                    ]
                    .spacing(12)
                    .align_y(alignment::Vertical::Center),
                )
                .padding(13),
            );
        }
        body = body.push(sec);
    }

    if !attention.is_empty() {
        let mut sec = column![label(app.tr("CẦN XỬ LÝ"), 10, SUBTLE)].spacing(8);
        for job in attention {
            let mut row_ui = row![column![
                row![bold(&job.settings.title, 13, TEXT), status(app, job)]
                    .spacing(8)
                    .align_y(alignment::Vertical::Center),
                mono(
                    format!(
                        "{}  ·  {}",
                        language_pair(app, &job.settings),
                        clock(job.media.duration_ms)
                    ),
                    11,
                    MUTED,
                ),
            ]
            .spacing(3)
            .width(Fill),]
            .spacing(10)
            .align_y(alignment::Vertical::Center);
            if app.can_retry(job) {
                row_ui = row_ui.push(command_icon(
                    Icon::Refresh,
                    app.tr("Thử lại"),
                    (!app.busy).then_some(Message::Retry(job.id.clone())),
                    Button::Primary,
                ));
            }
            if app.can_delete(job) {
                row_ui = row_ui.push(icon_button(
                    Icon::Trash,
                    (!app.busy).then_some(Message::RequestDelete(job.id.clone())),
                    Button::Flat,
                ));
            }
            row_ui = row_ui.push(action(
                app.tr("Mở"),
                Message::Open(job.id.clone()),
                Button::Secondary,
            ));
            let card_body: Ui<'_> = if job.status == Status::Failed {
                let err_text = job
                    .message
                    .as_deref()
                    .map(|m| app.tr(m).to_string())
                    .unwrap_or_else(|| {
                        app.tr_args(
                            "Đã dừng sau {0}/{1} bước checkpoint.",
                            &[&job.completed_steps, &state::STEPS.len()],
                        )
                    });
                column![
                    row_ui,
                    container(
                        row![
                            icon(Icon::Warning, 14.0, BAD),
                            label(err_text, 11, BAD).width(Fill),
                        ]
                        .spacing(7)
                        .align_y(alignment::Vertical::Center),
                    )
                    .width(Fill)
                    .padding([6, 10])
                    .style(|_| painted(DARK_BAD, BAD.scale_alpha(0.3), 7.0)),
                ]
                .spacing(8)
                .into()
            } else {
                row_ui.into()
            };
            sec = sec.push(card(card_body).padding(13));
        }
        body = body.push(sec);
    }

    if !has_items {
        body = body.push(
            card(title(
                app.tr("Hàng đợi đang trống"),
                app.tr("Nhập một tệp media hoặc chạy hàng loạt nhiều bài giảng từ trang Dự án."),
            ))
            .padding(24),
        );
    }
    body.into()
}

fn glossary(app: &App) -> Ui<'_> {
    let query = app.search.trim().to_lowercase();
    let mut page = column![
        row![
            heading(
                app.tr("Từ điển"),
                app.tr("Tạo và quản lý các bộ từ điển dùng chung cho bài giảng và chạy hàng loạt.")
            ),
            Space::with_width(Fill),
            command_icon(
                Icon::Add,
                app.tr("Tạo bộ từ điển"),
                (!app.busy).then_some(Message::NewGlossary),
                Button::Primary
            ),
        ]
        .align_y(alignment::Vertical::Center),
        input(
            app.tr("Tìm bộ từ điển hoặc thuật ngữ…"),
            &app.search,
            Message::Search
        )
        .width(340),
    ]
    .spacing(14);

    let matching_glossaries: Vec<&Glossary> = app
        .glossaries
        .iter()
        .filter(|g| {
            if query.is_empty() {
                return true;
            }
            g.name.to_lowercase().contains(&query)
                || g.domain.to_lowercase().contains(&query)
                || app.tr(&g.domain).to_lowercase().contains(&query)
                || g.entries.iter().any(|entry| {
                    entry.source.to_lowercase().contains(&query)
                        || entry.target.to_lowercase().contains(&query)
                })
        })
        .collect();

    let mut left = column![label(app.tr("BỘ TỪ ĐIỂN ĐÃ LƯU"), 10, MUTED)].spacing(8);
    if app.glossaries.is_empty() {
        left = left.push(
            card(title(
                app.tr("Chưa có bộ từ điển nào"),
                app.tr("Tạo bộ từ điển đầu tiên để tái sử dụng cho nhiều bài giảng và batch."),
            ))
            .padding(18),
        );
    } else if matching_glossaries.is_empty() {
        left = left.push(
            card(title(
                app.tr("Không tìm thấy bộ từ điển phù hợp."),
                app.tr("Thử từ khóa khác hoặc tạo bộ từ điển mới."),
            ))
            .padding(16),
        );
    } else {
        for g in matching_glossaries {
            let active = app.selected_glossary.as_deref() == Some(g.id.as_str());
            let meta = app.tr_args(
                "{0} · {1} thuật ngữ",
                &[&app.tr(&g.domain), &g.entries.len()],
            );
            let item = button(
                row![
                    column![bold(&g.name, 13, TEXT), label(meta, 11, MUTED)]
                        .spacing(3)
                        .width(Fill),
                    icon(
                        Icon::ChevronRight,
                        15.0,
                        if active { ACCENT } else { SUBTLE }
                    ),
                ]
                .spacing(8)
                .align_y(alignment::Vertical::Center),
            )
            .width(Fill)
            .padding([11, 13])
            .on_press(Message::SelectGlossary(g.id.clone()))
            .style(move |_: &Theme, status| {
                let (bg, edge) = if active {
                    (DARK_GREEN, color!(0x43543b))
                } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
                    (color!(0x22252b), LINE)
                } else {
                    (PANEL, LINE)
                };
                button::Style {
                    background: Some(bg.into()),
                    border: border(edge, 10.0),
                    text_color: TEXT,
                    ..Default::default()
                }
            });
            left = left.push(item);
        }
    }

    let right: Ui<'_> = if let Some(selected) = app.selected_glossary() {
        let count_text = app.tr_args(
            "{0} · {1} thuật ngữ",
            &[&app.tr(&selected.domain), &selected.entries.len()],
        );
        let header = card(
            row![
                title(&selected.name, count_text).width(Fill),
                command(
                    app.tr("Đổi tên"),
                    (!app.busy).then_some(Message::RenameGlossary(selected.id.clone())),
                    Button::Secondary
                ),
                command(
                    app.tr("Xóa bộ từ điển"),
                    (!app.busy).then_some(Message::RequestDeleteGlossary(selected.id.clone())),
                    Button::Danger
                ),
            ]
            .spacing(8)
            .align_y(alignment::Vertical::Center),
        )
        .padding(14);

        let term_actions = if app.editing_term.is_some() {
            row![
                Space::with_width(Fill),
                command(
                    app.tr("Hủy"),
                    (!app.busy).then_some(Message::CancelEditGlossaryTerm),
                    Button::Secondary
                ),
                command(
                    app.tr("✓  Lưu thuật ngữ"),
                    (!app.busy
                        && !app.term_source.trim().is_empty()
                        && !app.term_target.trim().is_empty())
                    .then_some(Message::SaveGlossaryTerm),
                    Button::Primary
                ),
            ]
            .spacing(8)
        } else {
            row![
                Space::with_width(Fill),
                command(
                    app.tr("＋  Thêm thuật ngữ"),
                    (!app.busy
                        && !app.term_source.trim().is_empty()
                        && !app.term_target.trim().is_empty())
                    .then_some(Message::SaveGlossaryTerm),
                    Button::Primary
                ),
            ]
            .spacing(8)
        };

        let term_form = card(
            column![
                row![
                    field(
                        app.tr("Thuật ngữ gốc"),
                        input(
                            app.tr("Nhập thuật ngữ nguồn…"),
                            &app.term_source,
                            Message::TermSource
                        )
                        .on_submit(Message::SaveGlossaryTerm)
                    ),
                    field(
                        app.tr("Bản dịch ưu tiên"),
                        input(
                            app.tr("Nhập bản dịch ưu tiên…"),
                            &app.term_target,
                            Message::TermTarget
                        )
                        .on_submit(Message::SaveGlossaryTerm)
                    ),
                ]
                .spacing(10),
                term_actions,
            ]
            .spacing(10),
        )
        .padding(14);

        let meta_matches = !query.is_empty()
            && (selected.name.to_lowercase().contains(&query)
                || selected.domain.to_lowercase().contains(&query)
                || app.tr(&selected.domain).to_lowercase().contains(&query));
        let matching_entries: Vec<(usize, &GlossaryEntry)> = selected
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                query.is_empty()
                    || entry.source.to_lowercase().contains(&query)
                    || entry.target.to_lowercase().contains(&query)
            })
            .collect();
        let display_entries: Vec<(usize, &GlossaryEntry)> =
            if matching_entries.is_empty() && meta_matches {
                selected.entries.iter().enumerate().collect()
            } else {
                matching_entries
            };

        let mut entry_list = column![container(
            row![
                label(app.tr("THUẬT NGỮ NGUỒN"), 10, SUBTLE).width(Fill),
                Space::with_width(14),
                label(app.tr("BẢN DỊCH ĐÍCH"), 10, SUBTLE).width(Fill),
                label(app.tr("QUY TẮC"), 10, SUBTLE).width(96),
                label(app.tr("THAO TÁC"), 10, SUBTLE).width(68),
            ]
            .spacing(8)
            .align_y(alignment::Vertical::Center),
        )
        .width(Fill)
        .padding([6, 10])
        .style(|_| painted(ELEVATED, LINE, 7.0)),]
        .spacing(6)
        .width(Fill);
        if selected.entries.is_empty() {
            entry_list = entry_list.push(label(
                app.tr("Bộ từ điển này chưa có thuật ngữ nào."),
                12,
                MUTED,
            ));
        } else if display_entries.is_empty() {
            entry_list = entry_list.push(label(app.tr("Chưa tìm thấy thuật ngữ"), 12, MUTED));
        } else {
            for (orig_idx, entry) in display_entries {
                let is_editing = app.editing_term == Some(orig_idx);
                entry_list = entry_list.push(
                    container(
                        row![
                            bold(&entry.source, 13, TEXT).width(Fill),
                            label("→", 12, SUBTLE),
                            bold(&entry.target, 13, ACCENT).width(Fill),
                            container(
                                if entry
                                    .source
                                    .trim()
                                    .eq_ignore_ascii_case(entry.target.trim())
                                {
                                    pill(app.tr("Giữ nguyên"), INFO, DARK_INFO)
                                } else {
                                    pill(app.tr("Dịch"), ACCENT, DARK_GREEN)
                                }
                            )
                            .width(96),
                            icon_button(
                                Icon::Edit,
                                (!app.busy).then_some(Message::EditGlossaryTerm(orig_idx)),
                                if is_editing {
                                    Button::Selected
                                } else {
                                    Button::Flat
                                },
                            ),
                            icon_button(
                                Icon::Trash,
                                (!app.busy).then_some(Message::DeleteGlossaryTerm(orig_idx)),
                                Button::Flat,
                            ),
                        ]
                        .spacing(8)
                        .align_y(alignment::Vertical::Center),
                    )
                    .width(Fill)
                    .padding([8, 12])
                    .style(move |_| {
                        if is_editing {
                            painted(DARK_GREEN, color!(0x43543b), 8.0)
                        } else {
                            painted(BG, LINE, 8.0)
                        }
                    }),
                );
            }
        }

        let char_count = selected.render_text().chars().count();
        let entries_card = card(
            column![
                scrolled(entry_list)
                    .width(Fill)
                    .height(Length::Fixed(310.0)),
                horizontal_rule(1),
                label(
                    app.tr_args(
                        "Độ dài: {0} / {1} ký tự",
                        &[&char_count, &MAX_GLOSSARY_CHARS],
                    ),
                    11,
                    MUTED
                ),
            ]
            .spacing(10),
        )
        .padding(14);

        column![header, term_form, entries_card]
            .spacing(12)
            .width(Fill)
            .into()
    } else if !app.glossaries.is_empty() {
        card(title(
            app.tr("Chọn bộ từ điển"),
            app.tr("Chọn bộ từ điển ở bên trái để xem và chỉnh sửa thuật ngữ."),
        ))
        .padding(24)
        .into()
    } else {
        card(title(
            app.tr("Chưa có bộ từ điển nào"),
            app.tr("Thêm thuật ngữ trong phần thiết lập bài giảng."),
        ))
        .padding(24)
        .into()
    };

    let manager: Ui<'_> = if app.size.width >= 1040.0 {
        row![left.width(300), right].spacing(16).into()
    } else {
        column![left, right].spacing(14).into()
    };
    page = page.push(manager);

    let project_glossaries: Vec<(&Job, usize)> = app
        .jobs
        .iter()
        .filter_map(|job| {
            let count = parse_glossary_entries(&job.settings.glossary).len();
            (count > 0).then_some((job, count))
        })
        .collect();
    if !project_glossaries.is_empty() {
        let mut section = column![
            horizontal_rule(1),
            heading(
                app.tr("Thuật ngữ đang dùng trong dự án"),
                app.tr("Lưu thuật ngữ từ dự án thành bộ từ điển dùng chung.")
            ),
        ]
        .spacing(10);
        for (job, count) in project_glossaries {
            let meta = app.tr_args(
                "{0} · {1} thuật ngữ",
                &[&app.tr(&job.settings.domain), &count],
            );
            section = section.push(
                card(
                    row![
                        title(&job.settings.title, meta).width(Fill),
                        command(
                            app.tr("Lưu thành bộ từ điển"),
                            (!app.busy).then_some(Message::SaveJobGlossary(job.id.clone())),
                            Button::Selected
                        ),
                        action(
                            app.tr("Mở dự án"),
                            Message::Open(job.id.clone()),
                            Button::Secondary
                        ),
                    ]
                    .spacing(8)
                    .align_y(alignment::Vertical::Center),
                )
                .padding(12),
            );
        }
        page = page.push(section);
    }

    page.into()
}

fn settings(app: &App) -> Ui<'_> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum MissingStep {
        Ffmpeg,
        ColabInstall,
        ColabLogin,
        DriveWarmup,
        None,
    }

    let health = app.health.as_ref();
    let tools = app.tools.as_ref();
    let colab_status = tools.map(|t| &t.colab);
    let colab_cli =
        health.is_some_and(|health| health.colab_cli) || colab_status.is_some_and(|c| c.installed);
    let colab_installed = colab_status.is_some_and(|c| c.installed) || colab_cli;
    let colab_authed = colab_status.is_some_and(|c| c.authenticated);
    let live = app.live_provider();
    let idle = !app.busy && app.tools_busy.is_none();

    let drive = tools.map(|t| &t.drive);
    let rclone_installed = drive.is_some_and(|d| d.rclone_installed);
    let drive_connected = drive.is_some_and(|d| d.connected);
    let drive_has_wheels = drive.is_some_and(|d| d.has_wheels);
    let selected_model_slug = app
        .prefs
        .llm_model
        .repo_id()
        .rsplit('/')
        .next()
        .unwrap_or_else(|| app.prefs.llm_model.repo_id());
    let selected_model_cached = drive.is_some_and(|d| {
        d.cached_models
            .iter()
            .any(|m| m.eq_ignore_ascii_case(selected_model_slug))
    });
    let drive_cache_ready = drive_connected && drive_has_wheels && selected_model_cached;
    let ffmpeg_ready = health.is_some_and(|h| h.ffmpeg && h.ffprobe)
        || tools.is_some_and(|t| t.ffmpeg_installed && t.ffprobe_installed);
    let yt_ready = health.is_some_and(|h| h.yt_dlp) || tools.is_some_and(|t| t.yt_dlp_installed);
    let hf_configured = tools.is_some_and(|t| t.hf.configured);

    let missing_step = if !ffmpeg_ready {
        MissingStep::Ffmpeg
    } else if live && !colab_installed {
        MissingStep::ColabInstall
    } else if live && !colab_authed {
        MissingStep::ColabLogin
    } else if live && drive_connected && !drive_cache_ready {
        MissingStep::DriveWarmup
    } else {
        MissingStep::None
    };
    let required_missing_count = usize::from(!ffmpeg_ready)
        + usize::from(live && !colab_installed)
        + usize::from(live && colab_installed && !colab_authed);

    // Header Row with inline status pill
    let title_pill = if required_missing_count > 0 {
        pill_icon(
            Icon::Warning,
            app.tr_args("Còn {0} bước", &[&required_missing_count]),
            AMBER,
            DARK_AMBER,
        )
    } else {
        pill_icon(
            Icon::CheckCircle,
            app.tr("Tất cả sẵn sàng"),
            ACCENT,
            DARK_GREEN,
        )
    };
    let header_row = row![
        row![bold(app.tr("Cài đặt"), 24, TEXT), title_pill]
            .spacing(10)
            .align_y(alignment::Vertical::Center),
        Space::with_width(Fill),
        command(
            app.tr("Thiết lập nhanh"),
            idle.then_some(Message::OpenOnboarding),
            Button::Secondary,
        ),
        command_icon(
            Icon::Refresh,
            app.tr("Kiểm tra lại"),
            idle.then_some(Message::Health),
            Button::Secondary,
        ),
    ]
    .spacing(8)
    .align_y(alignment::Vertical::Center);

    let mut page = column![header_row].spacing(14).max_width(1040);

    if let Some(busy_msg) = &app.tools_busy {
        page = page.push(notice(app.tr(busy_msg), false));
    }

    // Compact 1-line Readiness Banner
    let banner: Ui<'_> = if required_missing_count > 0 {
        let banner_text = match missing_step {
            MissingStep::Ffmpeg => app.tr_args(
                "Còn {0} bước bắt buộc trước khi dịch thật: tải FFmpeg / FFprobe bên dưới.",
                &[&required_missing_count],
            ),
            MissingStep::ColabInstall => app.tr_args(
                "Còn {0} bước bắt buộc trước khi dịch thật: cài đặt Google Colab CLI bên dưới.",
                &[&required_missing_count],
            ),
            _ => app.tr_args(
                "Còn {0} bước bắt buộc trước khi dịch thật: đăng nhập Google Colab bên dưới.",
                &[&required_missing_count],
            ),
        };
        container(
            row![
                icon(Icon::PendingActions, 18.0, AMBER),
                label(banner_text, 12, TEXT).width(Fill),
            ]
            .spacing(10)
            .align_y(alignment::Vertical::Center),
        )
        .width(Fill)
        .padding([12, 16])
        .style(|_| painted(PANEL, AMBER.scale_alpha(0.38), 10.0))
        .into()
    } else {
        let cu_summary = colab_status
            .and_then(|c| c.balance_cu.as_deref())
            .map(|b| format!(" ({b})"))
            .unwrap_or_default();
        let mode_text = if live {
            format!("Colab GPU{cu_summary}")
        } else {
            app.tr("Mô phỏng · 0 CU").to_string()
        };
        let cache_summary = if drive_cache_ready {
            app.tr("Đã cache trên Drive")
        } else if drive_connected {
            app.tr("Thiếu cache trên Drive")
        } else {
            app.tr("Chưa nối Drive")
        };
        container(
            row![
                icon(Icon::Verified, 18.0, ACCENT),
                label(
                    app.tr_args(
                        "Sẵn sàng dịch: {0} · {1} · {2}",
                        &[&mode_text, &selected_model_slug, &cache_summary],
                    ),
                    12,
                    TEXT,
                )
                .width(Fill),
            ]
            .spacing(10)
            .align_y(alignment::Vertical::Center),
        )
        .width(Fill)
        .padding([12, 16])
        .style(|_| painted(PANEL, ACCENT.scale_alpha(0.34), 10.0))
        .into()
    };
    page = page.push(banner);

    // LEFT COLUMN (7/12): Required to translate + Optional speedups
    let sim_card = button(
        column![
            row![
                bold(
                    app.tr("Mô phỏng · 0 CU"),
                    12,
                    if !live { ACCENT } else { TEXT }
                )
                .width(Fill),
                icon(
                    if !live {
                        Icon::CheckCircle
                    } else {
                        Icon::RadioUnchecked
                    },
                    15.0,
                    if !live { ACCENT } else { SUBTLE },
                ),
            ]
            .align_y(alignment::Vertical::Center),
            label(app.tr("Dùng thử với bài giảng mẫu."), 11, MUTED),
        ]
        .spacing(4),
    )
    .width(Fill)
    .padding(12)
    .on_press_maybe((!app.busy).then_some(Message::SetLiveProvider(false)))
    .style(move |_: &Theme, status| button::Style {
        background: Some(
            if !live {
                DARK_GREEN
            } else if matches!(status, button::Status::Hovered) {
                HOVER
            } else {
                ELEVATED
            }
            .into(),
        ),
        border: border(
            if !live {
                ACCENT.scale_alpha(0.65)
            } else {
                LINE_STRONG
            },
            9.0,
        ),
        text_color: TEXT,
        ..Default::default()
    });

    let live_card = button(
        column![
            row![
                bold(
                    app.tr("Colab · GPU thật"),
                    12,
                    if live { ACCENT } else { TEXT }
                )
                .width(Fill),
                icon(
                    if live {
                        Icon::CheckCircle
                    } else {
                        Icon::RadioUnchecked
                    },
                    15.0,
                    if live { ACCENT } else { SUBTLE },
                ),
            ]
            .align_y(alignment::Vertical::Center),
            label(app.tr("Whisper + Gemma 4 trên GPU Colab."), 11, MUTED),
        ]
        .spacing(4),
    )
    .width(Fill)
    .padding(12)
    .on_press_maybe((!app.busy && colab_cli).then_some(Message::SetLiveProvider(true)))
    .style(move |_: &Theme, status| button::Style {
        background: Some(
            if live {
                DARK_GREEN
            } else if matches!(status, button::Status::Hovered) && colab_cli {
                HOVER
            } else {
                ELEVATED
            }
            .into(),
        ),
        border: border(
            if live {
                ACCENT.scale_alpha(0.65)
            } else {
                LINE_STRONG
            },
            9.0,
        ),
        text_color: TEXT,
        ..Default::default()
    });

    let ffmpeg_meta = match tools.and_then(|t| t.ffmpeg_version.as_deref()) {
        Some(ver) if ffmpeg_ready => format!("v{ver} · Local"),
        _ if ffmpeg_ready => "Local".to_string(),
        _ => app.tr("Chưa cài đặt").to_string(),
    };
    let ffmpeg_row = row![
        column![
            row![
                bold("FFmpeg & FFprobe", 13, TEXT),
                pill_icon(
                    if ffmpeg_ready {
                        Icon::CheckCircle
                    } else {
                        Icon::Warning
                    },
                    if ffmpeg_ready {
                        app.tr("Sẵn sàng")
                    } else {
                        app.tr("Chưa cài đặt")
                    },
                    if ffmpeg_ready { ACCENT } else { AMBER },
                    if ffmpeg_ready { DARK_GREEN } else { DARK_AMBER },
                ),
            ]
            .spacing(8)
            .align_y(alignment::Vertical::Center),
            mono(ffmpeg_meta, 11, MUTED),
        ]
        .spacing(3)
        .width(Fill),
        command_icon(
            Icon::Download,
            if ffmpeg_ready {
                app.tr("Cập nhật FFmpeg")
            } else {
                app.tr("Tải FFmpeg / FFprobe")
            },
            idle.then_some(Message::InstallFfmpeg),
            if missing_step == MissingStep::Ffmpeg {
                Button::Primary
            } else {
                Button::Secondary
            },
        ),
    ]
    .spacing(10)
    .align_y(alignment::Vertical::Center);

    let (colab_pill_icon, colab_pill_text, colab_pill_fg, colab_pill_bg) = if !colab_installed {
        (Icon::Warning, app.tr("Chưa cài đặt"), AMBER, DARK_AMBER)
    } else if !colab_authed {
        (Icon::Warning, app.tr("Cần đăng nhập"), AMBER, DARK_AMBER)
    } else {
        (Icon::CheckCircle, app.tr("Sẵn sàng"), ACCENT, DARK_GREEN)
    };
    let mut colab_title_row = row![
        bold("Google Colab", 13, TEXT),
        pill_icon(
            colab_pill_icon,
            colab_pill_text,
            colab_pill_fg,
            colab_pill_bg
        ),
    ]
    .spacing(8)
    .align_y(alignment::Vertical::Center);
    if let Some(new_ver) = colab_status.and_then(|c| c.update_available.as_deref()) {
        colab_title_row = colab_title_row.push(pill(
            app.tr_args("Có bản mới {0}", &[&new_ver]),
            INFO,
            DARK_INFO,
        ));
    }
    let colab_detail: Ui<'_> = if let Some(c) = colab_status {
        if c.installed && c.authenticated {
            let email = c.email.as_deref().unwrap_or("");
            let mut line = row![label(email, 11, MUTED)]
                .spacing(6)
                .align_y(alignment::Vertical::Center);
            if let Some(balance) = &c.balance_cu {
                line = line.push(mono(format!("· {balance}"), 11, ACCENT));
            }
            line.into()
        } else if c.installed {
            label(app.tr("Kết nối Google để bật GPU L4 hoặc T4."), 11, MUTED).into()
        } else {
            label(app.tr("Cài đặt tự động, không cần sudo."), 11, MUTED).into()
        }
    } else {
        label(app.tr("Đang kiểm tra trạng thái…"), 11, MUTED).into()
    };
    let mut colab_actions = row![].spacing(6).align_y(alignment::Vertical::Center);
    if !colab_installed {
        colab_actions = colab_actions.push(command_icon(
            Icon::Download,
            app.tr("Cài đặt Colab CLI"),
            idle.then_some(Message::InstallColab),
            if missing_step == MissingStep::ColabInstall {
                Button::Primary
            } else {
                Button::Secondary
            },
        ));
    } else {
        colab_actions = colab_actions.push(command_icon(
            Icon::Login,
            if colab_authed {
                app.tr("Đổi tài khoản")
            } else {
                app.tr("Đăng nhập Google")
            },
            idle.then_some(Message::StartColabLogin),
            if missing_step == MissingStep::ColabLogin {
                Button::Primary
            } else {
                Button::Secondary
            },
        ));
        if colab_status.is_some_and(|c| c.update_available.is_some()) {
            colab_actions = colab_actions.push(command(
                app.tr("Cập nhật"),
                idle.then_some(Message::InstallColab),
                Button::Secondary,
            ));
        }
        if colab_authed {
            colab_actions = colab_actions.push(command_icon(
                Icon::Logout,
                app.tr("Đăng xuất"),
                idle.then_some(Message::LogoutColab),
                Button::Danger,
            ));
        }
    }

    let mut required_col = column![
        row![
            bold(app.tr("Bắt buộc để dịch"), 15, TEXT).width(Fill),
            label(
                if colab_status.is_some_and(|c| !c.sessions.is_empty()) {
                    app.tr("Runtime & GPU đang chạy")
                } else {
                    app.tr("Runtime & công cụ lõi")
                },
                11,
                SUBTLE,
            ),
        ]
        .align_y(alignment::Vertical::Center),
        row![sim_card, live_card].spacing(10),
        horizontal_rule(1),
        ffmpeg_row,
        horizontal_rule(1),
        row![
            column![colab_title_row, colab_detail]
                .spacing(3)
                .width(Fill),
            colab_actions,
        ]
        .spacing(10)
        .align_y(alignment::Vertical::Center),
    ]
    .spacing(12);

    if let Some(c) = colab_status.filter(|c| !c.sessions.is_empty()) {
        for sess in &c.sessions {
            let meta = if sess.shape.is_empty() {
                sess.hardware.clone()
            } else {
                format!("{} · {}", sess.hardware, sess.shape)
            };
            required_col = required_col.push(
                container(
                    row![
                        icon(Icon::Memory, 15.0, ACCENT),
                        bold(app.tr("GPU đang hoạt động"), 12, TEXT),
                        mono(format!("[{}] {}", sess.name, meta), 11, MUTED).width(Fill),
                        command_icon(
                            Icon::StopCircle,
                            app.tr("Tắt GPU"),
                            (idle && !sess.orphaned)
                                .then_some(Message::StopColabSession(sess.name.clone())),
                            Button::Danger,
                        ),
                    ]
                    .spacing(8)
                    .align_y(alignment::Vertical::Center),
                )
                .width(Fill)
                .padding([9, 12])
                .style(|_| painted(ELEVATED, LINE_STRONG, 8.0)),
            );
        }
    }

    // Left Card 2: Optional speedups
    let drive_pill = if drive_cache_ready {
        pill_icon(Icon::CheckCircle, app.tr("Đủ cache"), ACCENT, DARK_GREEN)
    } else if drive_connected {
        pill_icon(Icon::CheckCircle, app.tr("Đã kết nối"), ACCENT, DARK_GREEN)
    } else {
        pill_icon(Icon::Bolt, app.tr("Tăng tốc khởi động"), INFO, DARK_INFO)
    };
    let mut drive_block = column![row![column![
        row![bold(app.tr("Google Drive Cache"), 13, TEXT), drive_pill]
            .spacing(8)
            .align_y(alignment::Vertical::Center),
        label(
            if drive_connected {
                if let Some(d) = drive.filter(|d| !d.cached_models.is_empty()) {
                    app.tr_args("Model đã cache: {0}", &[&d.cached_models.join(", ")])
                } else {
                    app.tr("Chưa có model cache trên Drive").to_string()
                }
            } else {
                app.tr("Tiết kiệm thời gian tải model mỗi lần mở Colab.")
                    .to_string()
            },
            11,
            MUTED,
        ),
    ]
    .spacing(3)
    .width(Fill),],]
    .spacing(8);
    if let Some(d) = drive.filter(|d| d.connected) {
        if let (Some(total), Some(used), Some(free)) = (d.total_bytes, d.used_bytes, d.free_bytes) {
            let total_s = localizer_core::tools::format_bytes(total);
            let used_s = localizer_core::tools::format_bytes(used);
            let free_s = localizer_core::tools::format_bytes(free);
            drive_block = drive_block.push(mono(
                app.tr_args(
                    "Dung lượng: {0} / {1} (trống {2})",
                    &[&used_s, &total_s, &free_s],
                ),
                11,
                SUBTLE,
            ));
        }
    }
    let mut drive_toggle = checkbox(
        app.tr("Dùng Google Drive làm bộ nhớ đệm khi chạy Colab (model, wheels, checkpoint)"),
        app.prefs.drive_enabled,
    )
    .size(15)
    .text_size(12)
    .text_shaping(text::Shaping::Advanced);
    if drive_connected && idle {
        drive_toggle = drive_toggle.on_toggle(Message::DriveEnabled);
    }
    drive_block = drive_block.push(drive_toggle);
    drive_block = drive_block.push(
        row![
            input("Speeto", &app.drive_folder_input, Message::DriveFolderInput)
                .on_submit(Message::SaveDriveFolder)
                .width(Fill),
            command(
                app.tr("Lưu thư mục"),
                idle.then_some(Message::SaveDriveFolder),
                Button::Secondary,
            ),
        ]
        .spacing(8)
        .align_y(alignment::Vertical::Center),
    );
    let mut drive_actions = row![].spacing(6).align_y(alignment::Vertical::Center);
    if !rclone_installed {
        drive_actions = drive_actions.push(command_icon(
            Icon::Download,
            app.tr("Cài đặt rclone"),
            idle.then_some(Message::InstallRclone),
            Button::Secondary,
        ));
    }
    if !drive_connected {
        drive_actions = drive_actions.push(command(
            app.tr("Kết nối Google Drive"),
            idle.then_some(Message::ConnectGoogleDrive),
            Button::Secondary,
        ));
    } else {
        drive_actions = drive_actions
            .push(command(
                if drive_cache_ready {
                    app.tr("Đồng bộ lại")
                } else {
                    app.tr("Nạp model còn thiếu lên Drive")
                },
                (idle && colab_authed).then_some(Message::WarmDriveCache),
                if missing_step == MissingStep::DriveWarmup {
                    Button::Primary
                } else {
                    Button::Secondary
                },
            ))
            .push(command(
                app.tr("Cập nhật rclone"),
                idle.then_some(Message::InstallRclone),
                Button::Secondary,
            ))
            .push(command(
                app.tr("Ngắt kết nối"),
                idle.then_some(Message::DisconnectGoogleDrive),
                Button::Danger,
            ));
    }
    drive_block = drive_block.push(drive_actions);

    let hf_pill = if hf_configured {
        let masked = tools.and_then(|t| t.hf.masked.as_deref()).unwrap_or("••••");
        let label_txt = match tools.and_then(|t| t.hf.username.as_deref()) {
            Some(user) => app.tr_args("Đã lưu ({0}) · @{1}", &[&masked, &user]),
            None => app.tr_args("Đã lưu ({0})", &[&masked]),
        };
        pill_icon(Icon::CheckCircle, label_txt, ACCENT, DARK_GREEN)
    } else {
        pill(app.tr("Tùy chọn"), INFO, DARK_INFO)
    };
    let mut hf_actions = row![command_icon(
        Icon::Key,
        app.tr("Lưu"),
        (idle && !app.hf_token_input.trim().is_empty()).then_some(Message::SaveHfToken),
        Button::Secondary,
    )]
    .spacing(6);
    if hf_configured {
        hf_actions = hf_actions
            .push(command(
                app.tr("Kiểm tra token"),
                idle.then_some(Message::VerifyHfToken),
                Button::Secondary,
            ))
            .push(command(
                app.tr("Xóa token"),
                idle.then_some(Message::ClearHfToken),
                Button::Danger,
            ));
    }
    let hf_block = column![
        row![bold(app.tr("Hugging Face Token"), 13, TEXT), hf_pill]
            .spacing(8)
            .align_y(alignment::Vertical::Center),
        label(
            app.tr("OS Keyring · Chỉ cần nếu chưa cache trên Drive."),
            11,
            MUTED,
        ),
        row![
            input("hf_...", &app.hf_token_input, Message::HfTokenInput)
                .secure(true)
                .on_submit(Message::SaveHfToken)
                .width(Fill),
            hf_actions,
        ]
        .spacing(8)
        .align_y(alignment::Vertical::Center),
    ]
    .spacing(8);

    let yt_meta = match tools.and_then(|t| t.yt_dlp_version.as_deref()) {
        Some(ver) if yt_ready => format!("v{ver} · YouTube"),
        _ => app.tr("Chỉ cần cho link YouTube.").to_string(),
    };
    let yt_block = row![
        column![
            row![
                bold("YouTube (yt-dlp)", 13, TEXT),
                if yt_ready {
                    pill_icon(Icon::CheckCircle, app.tr("Sẵn sàng"), ACCENT, DARK_GREEN)
                } else {
                    pill(app.tr("Khi cần"), INFO, DARK_INFO)
                },
            ]
            .spacing(8)
            .align_y(alignment::Vertical::Center),
            mono(yt_meta, 11, MUTED),
        ]
        .spacing(3)
        .width(Fill),
        command_icon(
            Icon::Download,
            if yt_ready {
                app.tr("Cập nhật yt-dlp")
            } else {
                app.tr("Cài đặt yt-dlp")
            },
            idle.then_some(Message::InstallYtDlp),
            Button::Secondary,
        ),
    ]
    .spacing(10)
    .align_y(alignment::Vertical::Center);

    let optional_col = column![
        row![
            bold(app.tr("Tùy chọn tăng tốc"), 15, TEXT).width(Fill),
            label(
                if drive_cache_ready && yt_ready {
                    app.tr("Đã cấu hình")
                } else {
                    app.tr("Không bắt buộc")
                },
                11,
                SUBTLE,
            ),
        ]
        .align_y(alignment::Vertical::Center),
        horizontal_rule(1),
        drive_block,
        horizontal_rule(1),
        hf_block,
        horizontal_rule(1),
        yt_block,
    ]
    .spacing(12);

    let left_col = column![
        card(required_col).padding(18),
        card(optional_col).padding(18)
    ]
    .spacing(14);

    // RIGHT COLUMN (5/12): Model & GPU + Languages
    let cache_strip: Ui<'_> = if selected_model_cached {
        container(
            row![
                icon(Icon::CloudDone, 16.0, ACCENT),
                label(app.tr("Đã cache trên Drive"), 11, TEXT).width(Fill),
                pill_icon(Icon::CheckCircle, app.tr("Đã cache"), ACCENT, DARK_GREEN),
            ]
            .spacing(8)
            .align_y(alignment::Vertical::Center),
        )
        .width(Fill)
        .padding([9, 12])
        .style(|_| painted(ELEVATED, ACCENT.scale_alpha(0.28), 8.0))
        .into()
    } else {
        container(
            row![
                icon(
                    Icon::CloudOff,
                    16.0,
                    if drive_connected { AMBER } else { SUBTLE },
                ),
                label(app.tr("Lần chạy đầu sẽ tự tải"), 11, MUTED).width(Fill),
                pill(
                    app.tr("Chưa cache"),
                    if drive_connected { AMBER } else { INFO },
                    if drive_connected {
                        DARK_AMBER
                    } else {
                        DARK_INFO
                    },
                ),
            ]
            .spacing(8)
            .align_y(alignment::Vertical::Center),
        )
        .width(Fill)
        .padding([9, 12])
        .style(|_| painted(ELEVATED, LINE, 8.0))
        .into()
    };

    let model_card = card(
        column![
            bold(app.tr("Model & GPU"), 15, TEXT),
            horizontal_rule(1),
            field(
                app.tr("Model AI mặc định"),
                dropdown(
                    LlmModelPreset::ALL,
                    Some(app.prefs.llm_model),
                    Message::DefaultLlmModel,
                ),
            ),
            field(
                app.tr("Thứ tự ưu tiên GPU"),
                dropdown(
                    ColabGpuOrder::ALL,
                    Some(app.prefs.colab_gpu),
                    Message::DefaultColabGpu,
                ),
            ),
            cache_strip,
        ]
        .spacing(12),
    )
    .padding(18);

    let lang_card = card(
        column![
            bold(app.tr("Ngôn ngữ"), 15, TEXT),
            horizontal_rule(1),
            field(
                app.tr("Ngôn ngữ giao diện"),
                dropdown(Language::ALL, Some(app.prefs.ui_lang), Message::UiLanguage),
            ),
            language_fields(
                app,
                app.tr("Đầu vào"),
                app.tr("Đầu ra"),
                app.prefs.default_source_lang,
                app.prefs.default_target_lang,
                Message::DefaultSourceLanguage,
                Message::DefaultTargetLanguage,
            ),
        ]
        .spacing(12),
    )
    .padding(18);

    let cc_preview_card = card(
        column![
            bold(app.tr("Phụ đề & Dải đen mặc định"), 15, TEXT),
            label(
                app.tr("Áp dụng chung cho toàn bộ batch và xuất MP4."),
                11,
                MUTED,
            ),
            container(subtitle_preview_box(app, 280.0))
                .width(Fill)
                .center_x(Fill),
            subtitle_style_controls(app),
        ]
        .spacing(10),
    )
    .padding(18);

    let help_card = card(
        column![
            bold(app.tr("Trợ giúp & Thiết lập nhanh"), 14, TEXT),
            row![
                command(
                    app.tr("Mở hướng dẫn ban đầu"),
                    idle.then_some(Message::OpenOnboarding),
                    Button::Secondary,
                ),
                command(app.tr("Phím tắt"), Some(Message::Help), Button::Flat,),
            ]
            .spacing(8),
        ]
        .spacing(10),
    )
    .padding(16);

    let right_col = column![model_card, lang_card, cc_preview_card, help_card].spacing(14);

    let grid: Ui<'_> = if app.size.width >= 1080.0 {
        row![
            left_col.width(Length::FillPortion(7)),
            right_col.width(Length::FillPortion(5)),
        ]
        .spacing(14)
        .align_y(alignment::Vertical::Top)
        .into()
    } else {
        column![left_col, right_col].spacing(14).into()
    };

    page = page.push(grid);
    page.into()
}

fn media_details<'a>(app: &'a App, job: &'a Job) -> Ui<'a> {
    let values = column![
        title(app.tr("Tệp nguồn"), &job.media.file_name),
        horizontal_rule(1),
        row![
            label(app.tr("Thời lượng"), 12, MUTED),
            Space::with_width(Fill),
            bold(clock(job.media.duration_ms), 12, TEXT)
        ],
        row![
            label(app.tr("Track âm thanh"), 12, MUTED),
            Space::with_width(Fill),
            bold(job.media.audio_tracks.to_string(), 12, TEXT)
        ],
        row![
            label(app.tr("Phụ đề đã kiểm tra"), 12, MUTED),
            Space::with_width(Fill),
            bold(job.tracks.len().to_string(), 12, TEXT)
        ],
        label(
            if job.prepared {
                app.tr("●  Âm thanh đã lưu trên thiết bị")
            } else {
                app.tr("Trích âm thanh trước khi bắt đầu xử lý.")
            },
            11,
            if job.prepared { ACCENT } else { MUTED }
        ),
    ]
    .spacing(12);
    card(values).padding(17).into()
}

fn field<'a>(title: &'a str, content: impl Into<Ui<'a>>) -> Ui<'a> {
    column![bold(title, 12, TEXT), content.into()]
        .spacing(5)
        .width(Fill)
        .into()
}

fn dropdown<'a, T>(
    options: impl Into<Vec<T>>,
    selected: Option<T>,
    on_select: impl Fn(T) -> Message + 'a,
) -> Ui<'a>
where
    T: Clone + PartialEq + ToString + 'a,
{
    pick_list(options.into(), selected, on_select)
        .width(Fill)
        .text_size(12)
        .style(select_style)
        .text_shaping(text::Shaping::Advanced)
        .menu_style(menu_style)
        .into()
}

#[derive(Clone, PartialEq)]
struct LocalizedChoice<T>(T, &'static str);

impl<T> std::fmt::Display for LocalizedChoice<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.1)
    }
}

fn context_picker<'a>(
    app: &App,
    options: &[&'static str],
    selected: &str,
    on_select: impl Fn(String) -> Message + 'a,
) -> Ui<'a> {
    let options: Vec<_> = options
        .iter()
        .map(|&value| LocalizedChoice(value, app.tr(value)))
        .collect();
    let selected = options.iter().find(|choice| choice.0 == selected).cloned();
    dropdown(options, selected, move |choice| on_select(choice.0.into()))
}

#[derive(Clone, PartialEq, Eq)]
struct GlossaryChoice {
    id: String,
    label: String,
}

impl std::fmt::Display for GlossaryChoice {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.label)
    }
}

fn glossary_picker_row<'a>(
    app: &App,
    has_text: bool,
    on_pick: impl Fn(String) -> Message + 'a,
    on_clear: Message,
    show_manage: bool,
) -> Ui<'a> {
    let options: Vec<GlossaryChoice> = app
        .glossaries
        .iter()
        .map(|g| GlossaryChoice {
            id: g.id.clone(),
            label: app.tr_args("{0} · {1} thuật ngữ", &[&g.name, &g.entries.len()]),
        })
        .collect();
    let mut controls = row![].spacing(8).align_y(alignment::Vertical::Center);
    if !options.is_empty() {
        controls = controls.push(
            pick_list(options, None::<GlossaryChoice>, move |choice| {
                on_pick(choice.id)
            })
            .placeholder(app.tr("Chọn nhanh bộ từ điển…"))
            .width(Fill)
            .text_size(12)
            .style(select_style)
            .text_shaping(text::Shaping::Advanced)
            .menu_style(menu_style),
        );
    }
    if has_text {
        controls = controls.push(command(
            app.tr("Xóa trắng"),
            (!app.busy).then_some(on_clear),
            Button::Flat,
        ));
    }
    if show_manage {
        controls = controls.push(action(
            app.tr("Quản lý"),
            Message::Go(Page::Glossary),
            Button::Secondary,
        ));
    }
    controls.into()
}

fn source_label(app: &App, source: SourceLanguage) -> &'static str {
    source
        .as_language()
        .map_or(app.tr("Tự nhận diện"), Language::label)
}

fn language_fields<'a>(
    app: &App,
    input_label: &'static str,
    output_label: &'static str,
    source: SourceLanguage,
    target: Language,
    on_source: impl Fn(SourceLanguage) -> Message + 'a,
    on_target: impl Fn(Language) -> Message + 'a,
) -> Ui<'a> {
    let choices = SourceLanguage::ALL.map(|value| LocalizedChoice(value, source_label(app, value)));
    row![
        field(
            input_label,
            dropdown(
                choices,
                Some(LocalizedChoice(source, source_label(app, source))),
                move |choice| on_source(choice.0),
            )
        ),
        field(
            output_label,
            dropdown(Language::ALL, Some(target), on_target)
        ),
    ]
    .spacing(11)
    .into()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Track {
    id: Option<String>,
    title: String,
}

impl std::fmt::Display for Track {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.title)
    }
}

fn draft_form<'a>(app: &'a App, job: &'a Job, draft: &'a Draft) -> Ui<'a> {
    let valid = draft.validated().is_some();
    let settings = &draft.settings;
    let restricted = matches!(settings.privacy, Privacy::Restricted)
        || matches!(settings.profile, Profile::LocalOnly);
    let mut form = column![
        row![
            badge(
                if draft.confirm {
                    app.tr("✓  Thiết lập bài giảng")
                } else {
                    app.tr("1  Thiết lập bài giảng")
                },
                ACCENT,
                DARK_GREEN
            ),
            badge(
                app.tr("2  Xác nhận và chạy"),
                if draft.confirm { ACCENT } else { MUTED },
                if draft.confirm { DARK_GREEN } else { PANEL }
            )
        ]
        .spacing(9),
        horizontal_rule(1),
    ]
    .spacing(13);
    let track = job
        .tracks
        .iter()
        .find(|track| Some(track.id.as_str()) == settings.subtitle_id.as_deref());
    let live = app.live_provider();
    if draft.confirm {
        form = form
            .push(title(
                app.tr("Xác nhận trước khi chạy"),
                app.tr("Kiểm tra dữ liệu và giới hạn của tác vụ này."),
            ))
            .push(label(language_pair(app, settings), 12, TEXT))
            .push(notice(
                if live {
                    app.tr("Chế độ Google Colab CLI sẽ gửi dữ liệu đã chọn lên máy ảo GPU Google Colab và tiêu tốn Compute Units (CU).")
                } else {
                    app.tr("Chế độ mô phỏng giữ dữ liệu trên máy. Mức sử dụng của tác vụ là 0 CU.")
                },
                false,
            ))
            .push(title(
                if live {
                    app.tr("Dữ liệu gửi lên Google Colab")
                } else {
                    app.tr("Dữ liệu dự kiến của luồng Colab")
                },
                if track.is_some() {
                    app.tr("Phụ đề đã chọn và ngữ cảnh dự án")
                } else if live {
                    app.tr("Âm thanh FLAC 16 kHz mono và ngữ cảnh dự án")
                } else {
                    app.tr("Âm thanh trích xuất và ngữ cảnh dự án")
                },
            ))
            .push(title(
                if app.prefs.drive_enabled {
                    app.tr_args("Google Drive đã bật · {0}", &[&app.prefs.drive_folder])
                } else {
                    app.tr("Google Drive đã tắt").to_string()
                },
                app.tr("Video gốc và checkpoint được giữ cục bộ."),
            ))
            .push(title(
                if live {
                    app.tr("Phiên Google Colab GPU")
                } else {
                    app.tr("Chi phí Colab thật")
                },
                if live {
                    app.tr("Tự động chọn L4 / T4 và dừng phiên ngay sau khi lưu kết quả.")
                } else {
                    app.tr("Chế độ mô phỏng dùng 0 CU. Đổi sang Colab CLI trong Cài đặt để chạy GPU thật.")
                },
            ))
            .push(
                row![
                    field(
                        app.tr("Giới hạn thời gian (phút)"),
                        input("1–180", &draft.minutes, |value| Message::Field(
                            DraftField::Minutes(value)
                        ))
                    ),
                    field(
                        app.tr("Ngân sách dự kiến (CU)"),
                        input("0–100", &draft.budget, |value| Message::Field(
                            DraftField::Budget(value)
                        ))
                    ),
                ]
                .spacing(11),
            )
            .push(
                checkbox(
                    app.tr("Lồng giọng đọc bằng giọng mẫu (thay audio gốc khi xuất MP4)"),
                    settings.dub_voice,
                )
                .size(17)
                .text_shaping(text::Shaping::Advanced)
                .on_toggle(|value| Message::Field(DraftField::DubVoice(value))),
            )
            .push(
                checkbox(
                    app.tr("Tạo bản biên tập bài giảng (Rewrite — tốn thêm thời gian GPU)"),
                    settings.rewrite_enabled,
                )
                .size(17)
                .text_shaping(text::Shaping::Advanced)
                .on_toggle(|value| Message::Field(DraftField::Rewrite(value))),
            );
        if settings.dub_voice && !matches!(settings.target_lang, Language::Vi | Language::En) {
            form = form.push(notice(
                app.tr("Lồng giọng hiện chỉ hỗ trợ đích tiếng Việt hoặc tiếng Anh. Hãy đổi ngôn ngữ đích hoặc tắt lồng giọng."),
                true,
            ));
        }
        let other_running = app
            .running_job()
            .is_some_and(|running| running.id != job.id);
        let pending = app.is_job_pending(&job.id);
        if restricted {
            form = form.push(notice(
                if live {
                    app.tr("Dữ liệu hạn chế cần model chạy tại máy và không được phép gửi lên Google Colab.")
                } else {
                    app.tr("Dữ liệu hạn chế cần model chạy tại máy. Luồng này dùng mô phỏng Colab.")
                },
                true,
            ));
        }
        if other_running {
            form = form.push(notice(
                app.tr("Một tác vụ khác đang chạy nền. Hãy chờ hoàn tất hoặc tạm dừng tác vụ đó trước khi khởi chạy phiên mới."),
                false,
            ));
        }
        form = form
            .push(
                checkbox(
                    if live {
                        app.tr("Tôi đồng ý gửi dữ liệu đã chọn lên Google Colab để xử lý.")
                    } else {
                        app.tr("Tôi đồng ý chạy tác vụ mô phỏng với cấu hình trên.")
                    },
                    settings.simulated_consent,
                )
                .size(17)
                .text_shaping(text::Shaping::Advanced)
                .on_toggle(|value| Message::Field(DraftField::Consent(value))),
            )
            .push(
                row![
                    Space::with_width(Fill),
                    action(app.tr("Quay lại"), Message::Back, Button::Secondary),
                    command(
                        if pending {
                            app.tr("Đang khởi chạy…")
                        } else if live {
                            app.tr("Chạy trên Colab →")
                        } else {
                            app.tr("Chạy mô phỏng →")
                        },
                        (valid
                            && !app.busy
                            && !pending
                            && !other_running
                            && !restricted
                            && settings.simulated_consent)
                            .then_some(Message::Start),
                        Button::Primary
                    )
                ]
                .spacing(8),
            );
    } else {
        let privacy_options = [
            app.tr("Công khai"),
            app.tr("Nội bộ"),
            app.tr("Bảo mật"),
            app.tr("Hạn chế · chỉ xử lý cục bộ"),
        ];
        let privacy = match settings.privacy {
            Privacy::Public => 0,
            Privacy::Internal => 1,
            Privacy::Confidential => 2,
            Privacy::Restricted => 3,
        };
        let mut tracks = vec![Track {
            id: None,
            title: app.tr("Dùng nhận dạng âm thanh").into(),
        }];
        tracks.extend(job.tracks.iter().map(|track| Track {
            id: Some(track.id.clone()),
            title: app.tr_args("{0} · {1} đoạn", &[&track.label, &track.cue_count]),
        }));
        let selected = tracks
            .iter()
            .find(|track| track.id == settings.subtitle_id)
            .cloned();
        form = form
            .push(title(
                app.tr("Thiết lập bài giảng"),
                app.tr("Chọn ngữ cảnh và người học để định hướng bản dịch."),
            ))
            .push(language_fields(
                app,
                app.tr("Ngôn ngữ đầu vào"),
                app.tr("Ngôn ngữ đầu ra"),
                settings.source_lang,
                settings.target_lang,
                |value| Message::Field(DraftField::SourceLanguage(value)),
                |value| Message::Field(DraftField::TargetLanguage(value)),
            ))
            .push(field(
                app.tr("Tên dự án"),
                input("", &settings.title, |value| {
                    Message::Field(DraftField::Title(value))
                }),
            ))
            .push(
                row![
                    field(
                        app.tr("Chủ đề"),
                        context_picker(app, &state::DOMAINS, &settings.domain, |value| {
                            Message::Field(DraftField::Domain(value))
                        })
                    ),
                    field(
                        app.tr("Đối tượng học"),
                        context_picker(app, &state::AUDIENCES, &settings.audience, |value| {
                            Message::Field(DraftField::Audience(value))
                        })
                    ),
                ]
                .spacing(11),
            )
            .push(field(
                app.tr("Chất lượng xử lý"),
                row![
                    action(
                        app.tr("Tiết kiệm"),
                        Message::Field(DraftField::Profile(Profile::Economy)),
                        if matches!(settings.profile, Profile::Economy) {
                            Button::Selected
                        } else {
                            Button::Secondary
                        }
                    ),
                    action(
                        app.tr("Cân bằng"),
                        Message::Field(DraftField::Profile(Profile::Balanced)),
                        if matches!(settings.profile, Profile::Balanced) {
                            Button::Selected
                        } else {
                            Button::Secondary
                        }
                    ),
                    action(
                        app.tr("Chuyên sâu"),
                        Message::Field(DraftField::Profile(Profile::Expert)),
                        if matches!(settings.profile, Profile::Expert) {
                            Button::Selected
                        } else {
                            Button::Secondary
                        }
                    ),
                ]
                .spacing(7),
            ))
            .push(field(
                app.tr("Phân loại dữ liệu"),
                pick_list(
                    privacy_options,
                    Some(privacy_options[privacy]),
                    move |value| {
                        let index = privacy_options
                            .iter()
                            .position(|option| *option == value)
                            .unwrap_or(1);
                        Message::Field(DraftField::Privacy(
                            [
                                Privacy::Public,
                                Privacy::Internal,
                                Privacy::Confidential,
                                Privacy::Restricted,
                            ][index],
                        ))
                    },
                )
                .text_size(12)
                .style(select_style)
                .text_shaping(text::Shaping::Advanced)
                .menu_style(menu_style)
                .width(Fill),
            ))
            .push(
                row![
                    title(
                        app.tr("Phụ đề nguồn"),
                        app.tr("Kiểm tra mẫu trước khi tái sử dụng.")
                    ),
                    Space::with_width(Fill),
                    command(
                        app.tr("+ Thêm SRT/VTT"),
                        (!app.busy).then_some(Message::Attach),
                        Button::Secondary
                    )
                ]
                .align_y(alignment::Vertical::Center),
            )
            .push(
                pick_list(tracks, selected, |track: Track| {
                    Message::Field(DraftField::Subtitle(track.id))
                })
                .width(Fill)
                .text_size(12)
                .style(select_style)
                .text_shaping(text::Shaping::Advanced)
                .menu_style(menu_style),
            );
        if let Some(track) = track {
            let mut sample = column![bold(
                app.tr_args("Độ phủ theo thời gian · {0}%", &[&track.coverage]),
                12,
                ACCENT
            )]
            .spacing(6);
            for cue in &track.sample {
                sample = sample.push(label(
                    format!("{}    {}", clock(cue.start_ms), cue.text),
                    11,
                    MUTED,
                ));
            }
            form = form.push(card(sample).padding(10));
        }
        form = form.push(field(
            app.tr("Bộ từ điển áp dụng"),
            glossary_picker_row(
                app,
                !draft.glossary.text().trim().is_empty(),
                Message::ApplyGlossaryToDraft,
                Message::ClearDraftGlossary,
                true,
            ),
        ));
        form = form.push(action(
            if live {
                app.tr("⌄  Từ điển dự án")
            } else {
                app.tr("⌄  Từ điển và tùy chọn mô phỏng")
            },
            Message::Advanced,
            Button::Flat,
        ));
        if draft.advanced {
            form = form.push(field(
                app.tr("Từ điển dự án"),
                text_editor(&draft.glossary)
                    .placeholder(app.tr("centripetal force → lực hướng tâm"))
                    .height(90)
                    .padding(9)
                    .size(12)
                    .on_action(Message::GlossaryEdit),
            ));
            if !live {
                let scenarios = [
                    app.tr("Chạy đến bước rà soát"),
                    app.tr("Mất kết nối sau checkpoint"),
                    app.tr("Chờ xác minh phiên đã dừng"),
                ];
                let choice = [Scenario::Normal, Scenario::Disconnect, Scenario::Cleanup];
                let index = choice
                    .iter()
                    .position(|value| *value == settings.scenario)
                    .unwrap_or_default();
                form = form.push(field(
                    app.tr("Kịch bản mô phỏng"),
                    pick_list(scenarios, Some(scenarios[index]), move |value| {
                        let index = scenarios
                            .iter()
                            .position(|option| *option == value)
                            .unwrap_or_default();
                        Message::Field(DraftField::Scenario(choice[index]))
                    })
                    .text_size(12)
                    .style(select_style)
                    .text_shaping(text::Shaping::Advanced)
                    .menu_style(menu_style)
                    .width(Fill),
                ));
            }
        }
        form = form.push(row![
            Space::with_width(Fill),
            command(
                if app.busy {
                    app.tr("Đang chuẩn bị…")
                } else {
                    app.tr("Chuẩn bị và tiếp tục →")
                },
                (valid && !app.busy).then_some(Message::Prepare),
                Button::Primary
            )
        ]);
    }
    let main = card(form).padding(20);
    if app.size.width >= 1180.0 {
        row![main, container(media_details(app, job)).width(310)]
            .spacing(17)
            .into()
    } else {
        column![main, media_details(app, job)].spacing(14).into()
    }
}

fn processing<'a>(app: &'a App, job: &'a Job) -> Ui<'a> {
    let completed = job.completed_steps.min(state::STEPS.len());
    let pending = app.is_job_pending(&job.id);
    let value = app.progress_value(job);
    let pct = progress_percent(job, value);
    let elapsed = elapsed_label(app.step_elapsed_secs());
    let subtitle = if job.status == Status::Running && pending && completed == 0 {
        if app.live_provider() {
            app.tr_args("Đang kết nối Google Colab GPU… · {0}", &[&elapsed])
        } else {
            app.tr_args("Đang khởi tạo phiên mô phỏng… · {0}", &[&elapsed])
        }
    } else if job.status == Status::Running {
        app.tr_args(
            "Đã lưu {0} / {1} bước · Bước hiện tại: {2}",
            &[&completed, &state::STEPS.len(), &elapsed],
        )
    } else {
        app.tr_args("Đã lưu {0} / {1} bước", &[&completed, &state::STEPS.len()])
    };
    let mut details = column![
        row![
            title(app.tr("Tiến độ xử lý"), subtitle),
            Space::with_width(Fill),
            badge(
                format!("{pct}%"),
                if job.status == Status::Running || completed > 0 {
                    ACCENT
                } else {
                    MUTED
                },
                if job.status == Status::Running || completed > 0 {
                    DARK_GREEN
                } else {
                    LINE
                }
            ),
        ]
        .align_y(alignment::Vertical::Center),
        progress_bar(0.0..=state::STEPS.len() as f32, value)
            .height(10)
            .style(progress_style),
    ]
    .spacing(9);
    if job.status == Status::Running {
        details = details.push(label(
            app.tr("Tác vụ đang chạy nền — bạn có thể chuyển sang Dự án, Hàng đợi, Từ điển hoặc Cài đặt bất cứ lúc nào."),
            12,
            MUTED,
        ));
    }
    for (index, step) in state::STEPS.iter().enumerate() {
        let done = index < completed;
        let failed_step = index == completed && job.status == Status::Failed;
        let running = index == completed && job.status == Status::Running;
        let step_status = if done {
            app.tr("Đã lưu").to_string()
        } else if failed_step {
            app.tr("Bị gián đoạn").to_string()
        } else if running && pending && completed == 0 {
            if app.live_provider() {
                app.tr_args("Đang kết nối GPU · {0}", &[&elapsed])
            } else {
                app.tr_args("Đang khởi tạo · {0}", &[&elapsed])
            }
        } else if running {
            app.tr_args("Đang chạy · {0}", &[&elapsed])
        } else {
            app.tr("Chờ xử lý").to_string()
        };
        let step_icon = if done {
            Icon::CheckCircle
        } else if failed_step {
            Icon::Warning
        } else if running {
            Icon::Sync
        } else {
            Icon::RadioUnchecked
        };
        let step_fg = if failed_step {
            BAD
        } else if done || running {
            ACCENT
        } else {
            SUBTLE
        };
        let step_bg = if failed_step {
            DARK_BAD
        } else if running {
            ELEVATED
        } else {
            PANEL
        };
        let step_edge = if failed_step {
            BAD.scale_alpha(0.45)
        } else if running {
            ACCENT.scale_alpha(0.45)
        } else {
            LINE
        };
        details = details.push(
            container(
                row![
                    icon(step_icon, 16.0, step_fg),
                    bold(
                        format!("{}. {}", index + 1, app.tr(step)),
                        13,
                        if done || running || failed_step {
                            TEXT
                        } else {
                            MUTED
                        }
                    ),
                    Space::with_width(Fill),
                    mono(step_status, 11, step_fg)
                ]
                .align_y(alignment::Vertical::Center)
                .spacing(10),
            )
            .width(Fill)
            .padding([10, 14])
            .style(move |_| painted(step_bg, step_edge, 10.0)),
        );
    }
    if let Some(message) = &job.message {
        details = details.push(notice(app.tr(message), job.status == Status::Failed));
    }
    let can_control = !app.busy && !pending;
    let mut controls = row![Space::with_width(Fill)].spacing(8);
    if job.cleanup == Cleanup::Pending {
        controls = controls.push(command(
            if pending {
                app.tr("Đang xác minh…")
            } else {
                app.tr("Xác minh phiên đã dừng")
            },
            can_control.then_some(Message::Act(Action::Reconcile)),
            Button::Primary,
        ));
    } else if job.status == Status::Queued {
        controls = controls.push(command(
            app.tr("Bỏ khỏi hàng đợi"),
            can_control.then_some(Message::DequeueJob(job.id.clone())),
            Button::Secondary,
        ));
    } else if job.status == Status::Failed && job.prepared {
        controls = controls.push(command_icon(
            Icon::Refresh,
            if pending {
                app.tr("Đang thử lại…")
            } else {
                app.tr("Thử lại")
            },
            can_control.then_some(Message::Act(Action::Resume)),
            Button::Primary,
        ));
    } else if matches!(job.status, Status::Interrupted | Status::Paused) {
        controls = controls.push(command(
            if pending {
                app.tr("Đang kết nối lại…")
            } else {
                app.tr("Tiếp tục từ checkpoint")
            },
            can_control.then_some(Message::Act(Action::Resume)),
            Button::Primary,
        ));
    } else if job.status == Status::Running {
        controls = controls.push(command(
            if pending && completed == 0 {
                app.tr("Đang khởi tạo…")
            } else if pending {
                app.tr("Đang xử lý…")
            } else {
                app.tr("Tạm dừng")
            },
            can_control.then_some(Message::Act(Action::Pause)),
            Button::Secondary,
        ));
    }
    if matches!(
        job.status,
        Status::Running | Status::Paused | Status::Interrupted
    ) {
        controls = controls.push(command(
            app.tr("Hủy tác vụ"),
            can_control.then_some(Message::Cancel),
            Button::Secondary,
        ));
    }
    let summary = card(
        column![
            title(
                app.tr("Đã lưu trên thiết bị"),
                completed
                    .checked_sub(1)
                    .map(|index| app.tr_args(
                        "Đã lưu đến bước {0} · {1}",
                        &[&completed, &app.tr(state::STEPS[index])]
                    ))
                    .unwrap_or_else(|| app.tr("Chưa có checkpoint.").into())
            ),
            horizontal_rule(1),
            label(
                app.tr_args(
                    "Phiên xử lý · {0}",
                    &[&app.tr(app
                        .health
                        .as_ref()
                        .map(|health| health.provider.as_str())
                        .unwrap_or(app.tr("Colab mô phỏng")))]
                ),
                12,
                TEXT,
            ),
            label(
                if app.live_provider() {
                    app.tr("Môi trường · Google Colab GPU")
                } else {
                    app.tr("CU đã dùng · 0 CU")
                },
                12,
                ACCENT,
            ),
            label(
                app.tr_args(
                    "Giới hạn · {0} phút / {1} CU",
                    &[&job.settings.max_minutes, &job.settings.max_cu]
                ),
                12,
                MUTED
            ),
            label(
                if app.prefs.drive_enabled {
                    app.tr_args("Google Drive đã bật · {0}", &[&app.prefs.drive_folder])
                } else {
                    app.tr("Google Drive đã tắt").to_string()
                },
                12,
                if app.prefs.drive_enabled {
                    ACCENT
                } else {
                    MUTED
                }
            )
        ]
        .spacing(10),
    )
    .padding(17);
    let main = card(details.push(controls)).padding(20);
    if app.size.width >= 1180.0 {
        row![main, summary.width(318)].spacing(16).into()
    } else {
        column![main, summary].spacing(15).into()
    }
}

fn player<'a>(app: &'a App, job: &'a Job) -> Ui<'a> {
    let height = if app.fullscreen {
        (app.size.height - 53.0).max(160.0)
    } else {
        ((app.size.width
            - if app.size.width >= 1180.0 {
                595.0
            } else {
                270.0
            })
            / 2.15)
            .clamp(235.0, 505.0)
    };
    let mut frame: Column<'a, Message> = column![].width(Fill).spacing(4);
    // Match exported MP4 geometry exactly: total_h = media_h * (1 + pad_ratio),
    // and scale subtitle size/margins against the 720p reference frame height.
    let pad_ratio = if app.captions && app.pad_pct > 0 {
        app.pad_pct as f32 / 100.0
    } else {
        0.0
    };
    let media_h = (height / (1.0 + pad_ratio)).max(60.0);
    let bar_h = if pad_ratio > 0.0 {
        (height - media_h).max(0.0)
    } else {
        0.0
    };
    let aspect = app
        .player
        .as_ref()
        .and_then(|player| player.video.as_ref())
        .map(|video| {
            let (w, h) = video.size();
            if w > 0 && h > 0 {
                w as f32 / h as f32
            } else {
                16.0 / 9.0
            }
        })
        .unwrap_or(16.0 / 9.0);
    let frame_w = media_h * aspect;
    let media: Ui<'a> =
        if let Some(video) = app.player.as_ref().and_then(|player| player.video.as_ref()) {
            container(
                VideoPlayer::new(video)
                    .on_end_of_stream(Message::Ended)
                    .on_error(|error| Message::PlaybackError(error.to_string())),
            )
            .center_x(Fill)
            .center_y(media_h)
            .into()
        } else if state::is_sample(job) {
            let intro = column![
                bold("ORBITAL MECHANICS", 11, color!(0xc2d6f5)),
                bold(
                    "The Gravity\nof Orbits.",
                    if app.size.width < 1000.0 { 42 } else { 61 },
                    TEXT
                ),
                label("MOTION IN SPACE", 10, color!(0xc2d6f5)),
            ]
            .spacing(9);
            stack![
                image(cover())
                    .width(Fill)
                    .height(media_h)
                    .content_fit(ContentFit::Cover),
                container(intro)
                    .padding([24, 42])
                    .width(Fill)
                    .height(media_h)
                    .align_y(alignment::Vertical::Center),
                container(command(
                    if app.loading_player {
                        app.tr("Đang mở…")
                    } else {
                        app.tr("▶  Phát video mẫu")
                    },
                    (!app.loading_player).then_some(Message::Play),
                    Button::Secondary
                ))
                .center_x(Fill)
                .center_y(media_h)
                .padding([0, 28])
                .align_x(alignment::Horizontal::Right),
                container(badge(
                    format!(
                        "●  {} · {}",
                        app.tr("Nguồn"),
                        job.settings.source_lang.code()
                    ),
                    ACCENT,
                    color!(0x182130)
                ))
                .align_x(alignment::Horizontal::Right)
                .width(Fill)
                .padding(13),
            ]
            .into()
        } else {
            container(
                column![
                    bold(if job.media.video { "▣" } else { "♪" }, 32, ACCENT),
                    label(
                        format!(
                            "{} · {}",
                            if job.media.video {
                                app.tr("Video nguồn")
                            } else {
                                app.tr("Track âm thanh")
                            },
                            job.settings.source_lang.code()
                        ),
                        12,
                        MUTED
                    ),
                    command(
                        if app.loading_player {
                            app.tr("Đang mở…")
                        } else {
                            app.tr("▶  Phát")
                        },
                        (!app.loading_player).then_some(Message::Play),
                        Button::Secondary
                    ),
                ]
                .align_x(alignment::Horizontal::Center)
                .spacing(10),
            )
            .center_x(Fill)
            .center_y(media_h)
            .style(|_| painted(color!(0x11151d), LINE, 0.0))
            .into()
        };
    let video_with_caption: Ui<'a> = if app.captions && bar_h >= 1.0 {
        let caption = localizer_core::export::active_subtitle_cue(
            job,
            app.position as u64,
            app.max_line as usize,
        );
        let px = (app.font_size as f32 * media_h / 720.0).round().max(8.0) as u16;
        let pad_x = (32.0 * media_h / 720.0).round() as u16;
        let bar = container(
            container(
                label(caption.map(|cue| cue.text).unwrap_or_default(), px, TEXT)
                    .align_x(alignment::Horizontal::Center),
            )
            .width(Fill)
            .max_width(frame_w)
            .height(bar_h)
            .padding([0, pad_x])
            .center_x(Fill)
            .center_y(bar_h)
            .style(|_| painted(color!(0x000000), color!(0x000000), 0.0)),
        )
        .width(Fill)
        .center_x(Fill);
        column![media, bar].spacing(0).width(Fill).into()
    } else if app.captions {
        let caption = localizer_core::export::active_subtitle_cue(
            job,
            app.position as u64,
            app.max_line as usize,
        );
        if let Some(caption) = caption {
            let px = (app.font_size as f32 * media_h / 720.0).round().max(8.0) as u16;
            let pad_x = (32.0 * media_h / 720.0).round();
            let margin_v = (24.0 * media_h / 720.0).round();
            stack![
                media,
                container(
                    container(label(caption.text, px, TEXT).align_x(alignment::Horizontal::Center))
                        .padding([2, 8])
                        .max_width((frame_w - 2.0 * pad_x).max(120.0))
                        .style(|_| container::Style {
                            background: Some(Color::from_rgba8(0, 0, 0, 0.55).into()),
                            border: Border {
                                radius: 4.0.into(),
                                ..Default::default()
                            },
                            text_color: Some(TEXT),
                            ..Default::default()
                        })
                )
                .width(Fill)
                .height(height)
                .center_x(Fill)
                .align_y(alignment::Vertical::Bottom)
                .padding(iced::Padding {
                    top: 0.0,
                    right: pad_x,
                    bottom: margin_v,
                    left: pad_x,
                })
            ]
            .into()
        } else {
            media
        }
    } else {
        media
    };
    frame = frame.push(video_with_caption);
    if app.captions {
        frame = frame.push(
            container(
                column![
                    subtitle_style_controls(app),
                    label(
                        app.tr("Áp dụng chung cho toàn bộ batch và xuất MP4."),
                        10,
                        SUBTLE
                    ),
                ]
                .spacing(3),
            )
            .width(Fill)
            .padding([8, 12])
            .style(|_| painted(ELEVATED, LINE, 8.0)),
        );
    }
    let playing = app.player.as_ref().is_some_and(|player| !player.paused());
    let controls = row![
        command(
            if playing { "Ⅱ" } else { "▶" },
            (!app.loading_player).then_some(Message::Play),
            Button::Selected
        ),
        label(
            format!(
                "{}  /  {}",
                clock(app.position as u64),
                clock(job.media.duration_ms)
            ),
            11,
            MUTED
        ),
        slider(
            0..=job.media.duration_ms as u32,
            app.position.min(job.media.duration_ms as u32),
            Message::Seek
        )
        .step(100u32)
        .width(Fill),
        action(
            "CC",
            Message::Captions,
            if app.captions {
                Button::Selected
            } else {
                Button::Flat
            }
        ),
        command(
            if app.player.as_ref().is_some_and(|player| player.muted()) {
                app.tr("Bật tiếng")
            } else {
                app.tr("Tắt tiếng")
            },
            app.player.is_some().then_some(Message::Mute),
            Button::Flat
        ),
        command(
            format!(
                "{}×",
                app.player.as_ref().map_or(1.0, |player| player.rate())
            ),
            app.player.is_some().then_some(Message::Rate),
            Button::Flat
        ),
        action(
            if app.fullscreen {
                app.tr("Thu nhỏ")
            } else {
                app.tr("Toàn màn hình")
            },
            Message::Fullscreen,
            Button::Flat
        ),
    ]
    .spacing(7)
    .align_y(alignment::Vertical::Center);
    frame = frame.push(container(controls).padding([8, 10]));
    card(frame).clip(true).into()
}

fn source_readout(app: &App) -> Option<Ui<'_>> {
    let seg = app.selected_segment()?;
    Some(
        card(
            column![
                bold(
                    format!("{} · {}", app.tr("Nguồn"), clock(seg.start_ms)),
                    10,
                    MUTED
                ),
                label(&seg.source, 12, TEXT),
            ]
            .spacing(6),
        )
        .padding(12)
        .into(),
    )
}

fn right_review<'a>(app: &'a App, job: &'a Job) -> Ui<'a> {
    let warnings = count_warnings(job);
    let reviewed = job.findings.len() - warnings;
    let mut qa = column![
        row![
            title(
                app.tr("Kiểm tra chất lượng"),
                app.tr("Đối chiếu với nội dung gốc")
            ),
            Space::with_width(Fill),
            badge(warnings.to_string(), AMBER, DARK_AMBER)
        ],
        row![
            label(app.tr("Đã rà soát"), 11, MUTED),
            Space::with_width(Fill),
            bold(format!("{reviewed} / {}", job.findings.len()), 11, TEXT)
        ],
        progress_bar(0.0..=job.findings.len().max(1) as f32, reviewed as f32).height(5),
        row![
            action(
                app.tr_args("Cần xử lý  {0}", &[&warnings]),
                Message::Resolved(false),
                if app.resolved {
                    Button::Flat
                } else {
                    Button::Secondary
                }
            ),
            action(
                app.tr("Tất cả"),
                Message::Resolved(true),
                if app.resolved {
                    Button::Secondary
                } else {
                    Button::Flat
                }
            )
        ]
        .spacing(7),
    ]
    .spacing(10);
    let mut seen = false;
    for finding in &job.findings {
        let Some(seg) = job
            .segments
            .iter()
            .find(|segment| segment.id == finding.segment_id)
        else {
            continue;
        };
        if seg.reviewed && !app.resolved {
            continue;
        }
        seen = true;
        let active = app.segment.as_deref() == Some(&seg.id);
        let foreground = if seg.reviewed {
            ACCENT
        } else if finding.level == "info" {
            color!(0xa3bdf8)
        } else {
            AMBER
        };
        let item = button(
            column![
                row![
                    bold(if seg.reviewed { "✓" } else { "⊙" }, 13, foreground),
                    bold(app.tr(&finding.title), 12, TEXT)
                ]
                .spacing(7),
                label(app.tr(&finding.detail), 11, MUTED),
                container(mono(clock(seg.start_ms), 11, foreground))
                    .padding([3, 7])
                    .style(move |_| painted(if active { DARK_AMBER } else { ELEVATED }, LINE, 5.0)),
            ]
            .spacing(5),
        )
        .width(Fill)
        .padding(10)
        .on_press(Message::Finding(seg.id.clone()))
        .style(move |_, state| button::Style {
            background: Some(Background::Color(if state == button::Status::Hovered {
                color!(0x39322a)
            } else if active {
                color!(0x282622)
            } else {
                color!(0x1d1f24)
            })),
            border: border(if active { color!(0x594a36) } else { LINE }, 8.0),
            text_color: TEXT,
            ..Default::default()
        });
        qa = qa.push(item);
    }
    if !seen {
        qa = qa.push(notice(app.tr("Đã xử lý tất cả cảnh báo."), false));
    }
    let mut glossary = column![
        row![
            title(app.tr("Từ điển dự án"), app.tr(&job.settings.domain)).width(Fill),
            action(app.tr("Mở"), Message::Go(Page::Glossary), Button::Flat,),
        ]
        .align_y(alignment::Vertical::Center),
        horizontal_rule(1)
    ]
    .spacing(9);
    for line in job.settings.glossary.lines().take(4) {
        glossary = glossary.push(label(line, 11, ACCENT));
    }
    if job.settings.glossary.trim().is_empty() {
        glossary = glossary.push(label(app.tr("Chưa có thuật ngữ."), 11, MUTED));
    }
    let mut panel = column![card(qa).padding(14), card(glossary).padding(14)].spacing(13);
    if app.layer == Layer::Translation {
        if let Some(source) = source_readout(app) {
            panel = panel.push(source);
        }
    }
    panel.into()
}

fn transcript<'a>(app: &'a App, job: &'a Job, compact: bool) -> Ui<'a> {
    let mut records = column![].spacing(5);
    let query = app.review_search.trim().to_lowercase();
    let mut matched = false;
    for segment in &job.segments {
        if !query.is_empty()
            && !format!(
                "{} {} {} {}",
                segment.source,
                translation(segment),
                segment.rewrite,
                clock(segment.start_ms)
            )
            .to_lowercase()
            .contains(&query)
        {
            continue;
        }
        matched = true;
        let active = app.segment.as_deref() == Some(&segment.id);
        let body = match app.layer {
            Layer::Source => &segment.source,
            Layer::Translation => translation(segment),
            Layer::Rewrite => &segment.rewrite,
        };
        let mut copy = column![label(body, 12, TEXT)].spacing(7).width(Fill);
        if active && compact && app.layer == Layer::Translation {
            copy = copy.push(label(
                format!("{} · {}", job.settings.source_lang.code(), segment.source),
                11,
                MUTED,
            ));
        }
        if app.layer == Layer::Rewrite {
            if let Some(addition) = &segment.addition {
                copy = copy.push(
                    container(
                        column![
                            bold(app.tr("Giải thích bổ sung"), 11, color!(0xd3bbf5)),
                            label(addition, 11, MUTED)
                        ]
                        .spacing(5),
                    )
                    .width(Fill)
                    .padding(8)
                    .style(|_| painted(color!(0x252030), color!(0x45385a), 7.0)),
                );
            }
        }
        if active && app.layer == Layer::Translation {
            let finding = job
                .findings
                .iter()
                .find(|finding| finding.segment_id == segment.id);
            let mut actions = row![].spacing(7).align_y(alignment::Vertical::Center);
            if segment.edited_translation.is_some() {
                actions = actions.push(badge(app.tr("Đã chỉnh sửa"), ACCENT, DARK_GREEN));
            }
            if let Some(finding) = finding {
                actions = actions.push(badge(
                    if segment.reviewed {
                        app.tr("Đã rà soát")
                    } else {
                        app.tr(&finding.title)
                    },
                    if segment.reviewed { ACCENT } else { AMBER },
                    if segment.reviewed {
                        DARK_GREEN
                    } else {
                        DARK_AMBER
                    },
                ));
            }
            actions = actions.push(command(
                app.tr("Sửa bản dịch"),
                (!app.busy).then_some(Message::Edit),
                Button::Flat,
            ));
            if finding.is_some() {
                actions = actions.push(command(
                    if segment.reviewed {
                        app.tr("Mở lại cảnh báo")
                    } else {
                        app.tr("✓  Đã rà soát")
                    },
                    (!app.busy).then_some(Message::Mark),
                    Button::Selected,
                ));
            }
            copy = copy.push(actions);
        }
        records = records.push(
            container(
                row![
                    action(
                        clock(segment.start_ms),
                        Message::Select(segment.id.clone()),
                        if active {
                            Button::Selected
                        } else {
                            Button::Secondary
                        }
                    ),
                    copy,
                ]
                .spacing(9),
            )
            .width(Fill)
            .padding(7)
            .style(move |_| {
                if active {
                    painted(color!(0x20261e), color!(0x404e33), 8.0)
                } else {
                    painted(PANEL, LINE, 5.0)
                }
            }),
        );
    }
    if !matched {
        records = records.push(label(app.tr("Không tìm thấy đoạn phù hợp."), 12, MUTED));
    }
    let tabs = [
        (
            Layer::Source,
            format!(
                "{}  {}",
                job.settings.source_lang.code(),
                app.tr("Bản chép lời")
            ),
        ),
        (
            Layer::Translation,
            format!(
                "{}  {}",
                job.settings.target_lang.code(),
                app.tr("Bản dịch sát nghĩa")
            ),
        ),
        (Layer::Rewrite, app.tr("Bài giảng biên tập").to_owned()),
    ]
    .into_iter()
    .fold(row![].spacing(7), |tabs, (layer, label)| {
        tabs.push(action(
            label,
            Message::Layer(layer),
            if layer == app.layer {
                Button::Selected
            } else {
                Button::Flat
            },
        ))
    });
    card(
        column![
            row![
                title(
                    app.tr("Nội dung bài giảng"),
                    app.tr_args("{0} đoạn theo dòng thời gian", &[&job.segments.len()])
                ),
                Space::with_width(Fill),
                input(
                    app.tr("Tìm đoạn…"),
                    &app.review_search,
                    Message::ReviewSearch
                )
                .width(146)
            ]
            .align_y(alignment::Vertical::Center),
            tabs,
            horizontal_rule(1),
            scrolled(records)
                .id(scrollable::Id::new("transcript-segments"))
                .height((app.size.height - 470.0).clamp(290.0, 480.0))
        ]
        .spacing(9),
    )
    .padding(13)
    .into()
}

fn review<'a>(app: &'a App, job: &'a Job) -> Ui<'a> {
    let compact = app.size.width < 1180.0;
    let main = column![player(app, job), transcript(app, job, compact)]
        .width(Fill)
        .spacing(14);
    let right = right_review(app, job);
    let mut items = column![].spacing(13);
    if job.cleanup == Cleanup::Pending {
        items = items.push(
            row![
                notice(app.tr("Đang xác minh Colab đã dừng."), false),
                command(
                    app.tr("Xác minh phiên"),
                    (!app.busy).then_some(Message::Act(Action::Reconcile)),
                    Button::Secondary
                )
            ]
            .spacing(9),
        );
    }
    if compact {
        items.push(main).push(right).into()
    } else {
        items
            .push(row![main, container(right).width(320)].spacing(16))
            .into()
    }
}

fn language_pair(app: &App, settings: &Settings) -> String {
    format!(
        "{} → {}",
        source_label(app, settings.source_lang),
        settings.target_lang.label()
    )
}

fn detail<'a>(app: &'a App, job: &'a Job) -> Ui<'a> {
    let active_settings = app
        .draft
        .as_ref()
        .map_or(&job.settings, |draft| &draft.settings);
    let mut header = row![
        container(icon(Icon::Subtitles, 18.0, ACCENT))
            .width(36)
            .height(36)
            .center_x(36)
            .center_y(36)
            .style(|_| painted(DARK_GREEN, ACCENT.scale_alpha(0.28), 9.0)),
        column![
            bold(&job.settings.title, 19, TEXT),
            row![
                status(app, job),
                mono(
                    format!(
                        "{}  ·  {}",
                        language_pair(app, active_settings),
                        clock(job.media.duration_ms)
                    ),
                    11,
                    MUTED,
                ),
                if state::is_sample(job) {
                    pill_icon(Icon::Science, app.tr("0 CU · Bài mẫu"), INFO, DARK_INFO)
                } else {
                    Space::with_width(0).into()
                },
            ]
            .spacing(10)
            .align_y(alignment::Vertical::Center),
        ]
        .spacing(4)
        .width(Fill),
    ]
    .spacing(12)
    .align_y(alignment::Vertical::Center);
    if app.can_delete(job) {
        header = header.push(icon_button(
            Icon::Trash,
            (!app.busy).then_some(Message::RequestDelete(job.id.clone())),
            Button::Flat,
        ));
    }
    if matches!(job.status, Status::Review | Status::Completed) {
        if job.status == Status::Review && count_warnings(job) == 0 {
            header = header.push(command_icon(
                Icon::CheckCircle,
                app.tr("Hoàn tất rà soát"),
                (!app.busy).then_some(Message::Act(Action::Approve)),
                Button::Secondary,
            ));
        }
        header = header.push(command_icon(
            Icon::Download,
            app.tr("Xuất kết quả"),
            Some(Message::Export),
            Button::Primary,
        ));
    }

    let contents = match job.status {
        Status::Draft => app
            .draft
            .as_ref()
            .map(|draft| draft_form(app, job, draft))
            .unwrap_or_else(|| label("", 12, MUTED).into()),
        Status::Review | Status::Completed => review(app, job),
        _ => processing(app, job),
    };
    let mut layout = column![header].spacing(12);
    if app.size.width < 1120.0 {
        layout = layout.push(detail_stepper(app, job, false));
    }
    layout.push(contents).into()
}

fn dialog<'a>(app: &'a App, modal: &'a Modal) -> Ui<'a> {
    let (name, description, body): (&str, &str, Ui<'a>) = match modal {
        Modal::Import {
            tab,
            youtube_url,
            probing,
            playlist,
            selected_ids,
        } => {
            let yt_ready = app.health.as_ref().is_some_and(|health| health.yt_dlp);
            let tabs = segmented_tabs(vec![
                (
                    Icon::Link,
                    app.tr("Liên kết YouTube"),
                    *tab == ImportTab::Youtube,
                    Message::ImportTab(ImportTab::Youtube),
                ),
                (
                    Icon::FolderOpen,
                    app.tr("Tệp video cục bộ"),
                    *tab == ImportTab::Local,
                    Message::ImportTab(ImportTab::Local),
                ),
            ]);
            let mut body = column![tabs].spacing(12);
            match tab {
                ImportTab::Youtube => {
                    body = body
                        .push(title(
                            app.tr("Nhập từ YouTube (video lẻ hoặc danh sách phát)"),
                            if yt_ready {
                                app.tr("Dán link video hoặc playlist YouTube để chọn và tải nối tiếp trong nền.")
                            } else {
                                app.tr("Cài yt-dlp trên máy để nhập video / danh sách phát từ YouTube.")
                            },
                        ))
                        .push(
                            row![
                                input(
                                    "https://www.youtube.com/playlist?list=...",
                                    youtube_url,
                                    Message::YoutubeUrl
                                )
                                .width(Fill),
                                command_icon(
                                    Icon::Link,
                                    if *probing {
                                        app.tr("Đang đọc…")
                                    } else {
                                        app.tr("Lấy danh sách")
                                    },
                                    (yt_ready
                                        && !*probing
                                        && !app.busy
                                        && !youtube_url.trim().is_empty())
                                    .then_some(Message::ProbeYoutube),
                                    Button::Primary
                                ),
                            ]
                            .spacing(8)
                            .align_y(alignment::Vertical::Center),
                        );

                    if let Some(playlist) = playlist {
                        let total = playlist.entries.len();
                        let selected_count = selected_ids.len();
                        let all_selected = selected_count == total && total > 0;
                        body = body.push(
                            row![
                                title(
                                    &playlist.title,
                                    app.tr_args(
                                        "Đã chọn {0} / {1} video",
                                        &[&selected_count, &total]
                                    )
                                )
                                .width(Fill),
                                action(
                                    if all_selected {
                                        app.tr("Bỏ chọn tất cả")
                                    } else {
                                        app.tr("Chọn tất cả")
                                    },
                                    Message::ToggleAllYoutube,
                                    Button::Flat
                                ),
                            ]
                            .align_y(alignment::Vertical::Center),
                        );
                        let mut list = column![].spacing(6).width(Fill);
                        for entry in &playlist.entries {
                            let checked = selected_ids.contains(&entry.id);
                            let dur = entry.duration_ms.map(clock).unwrap_or_else(|| "—".into());
                            let id = entry.id.clone();
                            list = list.push(
                                card(
                                    row![
                                        checkbox(
                                            format!("{:02}. {}", entry.index, entry.title),
                                            checked
                                        )
                                        .size(16)
                                        .text_size(12)
                                        .text_shaping(text::Shaping::Advanced)
                                        .on_toggle(move |_| Message::ToggleYoutubeItem(id.clone()))
                                        .width(Fill),
                                        mono(dur, 11, MUTED).wrapping(text::Wrapping::None),
                                    ]
                                    .spacing(8)
                                    .align_y(alignment::Vertical::Center),
                                )
                                .padding([7, 10]),
                            );
                        }
                        body = body.push(scrolled(list).width(Fill).height(Length::Fixed(220.0)));
                        body = body.push(
                            row![
                                Space::with_width(Fill),
                                command(
                                    app.tr("Hủy"),
                                    (!app.busy).then_some(Message::Close),
                                    Button::Secondary
                                ),
                                command(
                                    app.tr_args("⬇  Tải & nhập {0} video", &[&selected_count]),
                                    (selected_count > 0 && !app.busy)
                                        .then_some(Message::StartYoutubeImport),
                                    Button::Primary
                                )
                            ]
                            .spacing(8),
                        );
                    }
                }
                ImportTab::Local => {
                    body = body.push(
                        container(
                            column![
                                container(icon(Icon::FolderOpen, 26.0, ACCENT))
                                    .width(48)
                                    .height(48)
                                    .center_x(48)
                                    .center_y(48)
                                    .style(|_| painted(DARK_GREEN, ACCENT.scale_alpha(0.32), 12.0)),
                                bold(
                                    if app.busy {
                                        app.tr("Đang đọc tệp…")
                                    } else {
                                        app.tr("Nhập 1 hoặc nhiều tệp từ máy")
                                    },
                                    14,
                                    TEXT
                                ),
                                label(
                                    app.tr("MP4, MOV, MKV, WebM, MP3, WAV và FLAC · hỗ trợ chọn nhiều tệp cùng lúc"),
                                    11,
                                    MUTED
                                ),
                                Space::with_height(4),
                                command(
                                    app.tr("Chọn tệp trên máy"),
                                    (app.health.is_some() && !app.busy)
                                        .then_some(Message::PickMedia),
                                    Button::Primary
                                ),
                            ]
                            .spacing(8)
                            .align_x(alignment::Horizontal::Center),
                        )
                        .center_x(Fill)
                        .width(Fill)
                        .padding([28, 16])
                        .style(|_| painted(ELEVATED, ACCENT.scale_alpha(0.28), 10.0)),
                    );
                }
            }
            (
                app.tr("Nhập video hoặc danh sách phát YouTube"),
                app.tr("Chọn tệp từ máy hoặc dán đường dẫn YouTube để tải về cục bộ."),
                body.into(),
            )
        }
        Modal::Batch(draft) => {
            let live = app.live_provider();
            let eligible = app.batch_eligible_jobs();
            let total = eligible.len();
            let selected_count = draft.selected_ids.len();
            let all_selected = selected_count == total && total > 0;
            let restricted = matches!(draft.privacy, Privacy::Restricted);
            let valid = draft.validated().is_some();

            let mut list = column![].spacing(6).width(Fill);
            for job in eligible {
                let checked = draft.selected_ids.contains(&job.id);
                let id = job.id.clone();
                list = list.push(
                    card(
                        row![
                            checkbox(job.settings.title.clone(), checked)
                                .size(16)
                                .text_size(12)
                                .text_shaping(text::Shaping::Advanced)                                .on_toggle(move |_| Message::ToggleBatchJob(id.clone()))
                                .width(Fill),
                            label(clock(job.media.duration_ms), 11, MUTED)
                                .wrapping(text::Wrapping::None),
                            status(app, job),
                        ]
                        .spacing(8)
                        .align_y(alignment::Vertical::Center),
                    )
                    .padding([7, 10]),
                );
            }

            let mut body = column![
                row![
                    title(
                        app.tr("Chọn video đưa vào hàng đợi"),
                        app.tr_args("Đã chọn {0} / {1} video · tự động chạy lần lượt trong nền", &[&selected_count, &total])
                    )
                    .width(Fill),
                    action(
                        if all_selected {
                            app.tr("Bỏ chọn tất cả")
                        } else {
                            app.tr("Chọn tất cả")
                        },
                        Message::ToggleAllBatchJobs,
                        Button::Flat
                    ),
                ]
                .align_y(alignment::Vertical::Center),
                scrolled(list).width(Fill).height(Length::Fixed(185.0)),
                horizontal_rule(1),
                language_fields(
                    app,
                    app.tr("Ngôn ngữ đầu vào"),
                    app.tr("Ngôn ngữ đầu ra"),
                    draft.source_lang,
                    draft.target_lang,
                    |value| Message::BatchField(DraftField::SourceLanguage(value)),
                    |value| Message::BatchField(DraftField::TargetLanguage(value)),
                ),
                row![
                    field(
                        app.tr("Chủ đề dùng chung"),
                        context_picker(app, &state::DOMAINS, &draft.domain, |value| Message::BatchField(DraftField::Domain(value)))
                    ),
                    field(
                        app.tr("Đối tượng học"),
                        context_picker(app, &state::AUDIENCES, &draft.audience, |value| Message::BatchField(DraftField::Audience(value)))
                    ),
                ]
                .spacing(10),
                field(
                    app.tr("Chất lượng xử lý"),
                    row![
                        action(
                            app.tr("Tiết kiệm"),
                            Message::BatchField(DraftField::Profile(Profile::Economy)),
                            if matches!(draft.profile, Profile::Economy) {
                                Button::Selected
                            } else {
                                Button::Secondary
                            }
                        ),
                        action(
                            app.tr("Cân bằng"),
                            Message::BatchField(DraftField::Profile(Profile::Balanced)),
                            if matches!(draft.profile, Profile::Balanced) {
                                Button::Selected
                            } else {
                                Button::Secondary
                            }
                        ),
                        action(
                            app.tr("Chuyên sâu"),
                            Message::BatchField(DraftField::Profile(Profile::Expert)),
                            if matches!(draft.profile, Profile::Expert) {
                                Button::Selected
                            } else {
                                Button::Secondary
                            }
                        ),
                    ]
                    .spacing(7),
                ),
                row![
                    field(
                        app.tr("Phút tối đa / video"),
                        input("60", &draft.minutes, |value| {
                            Message::BatchField(DraftField::Minutes(value))
                        })
                    ),
                    field(
                        app.tr("Ngân sách CU / video"),
                        input("5", &draft.budget, |value| {
                            Message::BatchField(DraftField::Budget(value))
                        })
                    ),
                ]
                .spacing(10),
            ]
            .spacing(10);
            if !app.glossaries.is_empty() {
                body = body.push(field(
                    app.tr("Bộ từ điển áp dụng"),
                    glossary_picker_row(
                        app,
                        !draft.glossary.text().trim().is_empty(),
                        Message::ApplyGlossaryToBatch,
                        Message::ClearBatchGlossary,
                        false,
                    ),
                ));
            }
            body = body.push(action(
                app.tr("⌄  Từ điển thuật ngữ dùng chung"),
                Message::BatchAdvanced,
                Button::Flat,
            ));
            body = body.push(
                checkbox(
                    app.tr("Lồng giọng đọc bằng giọng mẫu (thay audio gốc khi xuất MP4)"),
                    draft.dub_voice,
                )
                .size(16)
                .text_shaping(text::Shaping::Advanced)
                .on_toggle(|value| Message::BatchField(DraftField::DubVoice(value))),
            );
            body = body.push(
                checkbox(
                    app.tr("Tạo bản biên tập bài giảng (Rewrite — tốn thêm thời gian GPU)"),
                    draft.rewrite_enabled,
                )
                .size(16)
                .text_shaping(text::Shaping::Advanced)
                .on_toggle(|value| Message::BatchField(DraftField::Rewrite(value))),
            );
            body = body.push(
                card(
                    column![
                        bold(app.tr("Phụ đề & Dải đen dùng chung cho cả batch"), 12, TEXT),
                        subtitle_style_controls(app),
                    ]
                    .spacing(8),
                )
                .padding(10),
            );

            if draft.advanced {
                body = body.push(field(
                    app.tr("Từ điển dùng chung cho cả batch"),
                    text_editor(&draft.glossary)
                        .placeholder(app.tr("machine learning → học máy"))
                        .height(80)
                        .padding(8)
                        .size(12)
                        .on_action(Message::BatchGlossary),
                ));
            }
            if restricted {
                body = body.push(notice(
                    app.tr("Dữ liệu hạn chế không được phép chạy hàng loạt trên Colab."),
                    true,
                ));
            }
            if draft.dub_voice
                && !matches!(draft.target_lang, Language::Vi | Language::En)
            {
                body = body.push(notice(
                    app.tr("Lồng giọng hiện chỉ hỗ trợ đích tiếng Việt hoặc tiếng Anh."),
                    true,
                ));
            }
            body = body
                .push(
                    checkbox(
                        if live {
                            app.tr("Tôi đồng ý gửi âm thanh các video đã chọn lên Google Colab để xử lý nối tiếp.")
                        } else {
                            app.tr("Tôi đồng ý chạy mô phỏng nối tiếp các video đã chọn.")
                        },
                        draft.consent,
                    )
                    .size(16)
                    .text_shaping(text::Shaping::Advanced)                    .on_toggle(|value| Message::BatchField(DraftField::Consent(value))),
                )
                .push(
                    row![
                        Space::with_width(Fill),
                        command(
                            app.tr("Đóng"),
                            (!app.busy).then_some(Message::Close),
                            Button::Secondary
                        ),
                        command(
                            if app.busy {
                                app.tr("Đang xếp hàng đợi…").into()
                            } else if live {
                                app.tr_args("▶  Chạy batch trên Colab ({0}) →", &[&selected_count])
                            } else {
                                app.tr_args("▶  Chạy batch mô phỏng ({0}) →", &[&selected_count])
                            },
                            (valid && !app.busy).then_some(Message::StartBatch),
                            Button::Primary
                        )
                    ]
                    .spacing(8),
                );
            (
                app.tr("Chạy hàng loạt (Batch)"),
                app.tr("Cấu hình một lần và tự động xử lý lần lượt từng video trong nền."),
                body.into(),
            )
        }
        Modal::Cancel => (
            app.tr("Hủy tác vụ?"),
            app.tr("Checkpoint đã lưu vẫn nằm trong tác vụ này."),
            row![
                Space::with_width(Fill),
                action(app.tr("Quay lại"), Message::Close, Button::Secondary),
                action(app.tr("Hủy tác vụ"), Message::Act(Action::Cancel), Button::Danger)
            ]
            .spacing(9)
            .into(),
        ),
        Modal::Delete { id, title: name } => (
            app.tr("Xóa phiên này?"),
            app.tr("Tệp video/âm thanh gốc trên máy vẫn được giữ nguyên."),
            column![
                label(
                    app.tr_args("Xóa “{0}” khỏi Speeto? Bản dịch, checkpoint và dữ liệu âm thanh tạm của phiên này sẽ bị xóa vĩnh viễn.", &[&name]),
                    12,
                    MUTED
                ),
                row![
                    Space::with_width(Fill),
                    command(app.tr("Quay lại"), (!app.busy).then_some(Message::Close), Button::Secondary),
                    command(
                        if app.busy { app.tr("Đang xóa…") } else { app.tr("Xóa vĩnh viễn") },
                        (!app.busy).then_some(Message::ConfirmDelete(id.clone())),
                        Button::Danger
                    )
                ]
                .spacing(9)
            ]
            .spacing(12)
            .into(),
        ),
        Modal::Editor {
            segment,
            translation,
            reviewed,
        } => {
            let source = app
                .job()
                .and_then(|job| job.segments.iter().find(|item| item.id == *segment))
                .map(|seg| seg.source.as_str())
                .unwrap_or("");
            (
                app.tr("Chỉnh sửa bản dịch"),
                app.tr("Nội dung nguồn và bản dịch AI gốc được lưu riêng."),
                column![
                    container(
                        column![
                            row![
                                bold(app.tr("Nguồn"), 12, TEXT),
                                Space::with_width(Fill),
                                app.job()
                                    .and_then(|job| job.segments.iter().find(|item| item.id == *segment))
                                    .map(|seg| mono(format!("{} → {}", clock(seg.start_ms), clock(seg.end_ms)), 11, INFO))
                                    .unwrap_or_else(|| mono("", 11, SUBTLE)),
                            ]
                            .align_y(alignment::Vertical::Center),
                            label(source, 12, MUTED),
                        ]
                        .spacing(6),
                    )
                    .width(Fill)
                    .padding(12)
                    .style(|_| painted(ELEVATED, LINE, 9.0)),
                    field(
                        app.tr("Bản dịch"),
                        text_editor(translation)
                            .height(135)
                            .padding(10)
                            .size(13)
                            .on_action(Message::EditText)
                    ),
                    checkbox(app.tr("Đánh dấu đoạn này đã rà soát"), *reviewed)
                        .text_shaping(text::Shaping::Advanced)                        .on_toggle(Message::EditVerified),
                    row![
                        Space::with_width(Fill),
                        action(app.tr("Đóng"), Message::Close, Button::Secondary),
                        command_icon(
                            Icon::CheckCircle,
                            app.tr("Lưu bản dịch"),
                            (!app.busy && !translation.text().trim().is_empty())
                                .then_some(Message::SaveEdit),
                            Button::Primary
                        )
                    ]
                    .spacing(8)
                ]
                .spacing(11)
                .into(),
            )
        }
        Modal::Export {
            tab,
            format,
            preview,
        } => {
            let tabs = segmented_tabs(vec![
                (
                    Icon::Subtitles,
                    app.tr("Phụ đề & Văn bản"),
                    *tab == ExportTab::Text,
                    Message::ExportTab(ExportTab::Text),
                ),
                (
                    Icon::Download,
                    app.tr("Video MP4 ghép phụ đề"),
                    *tab == ExportTab::Video,
                    Message::ExportTab(ExportTab::Video),
                ),
            ]);
            let mut body = column![tabs].spacing(12);
            if let Some(job) = app.job() {
                let remaining = count_warnings(job);
                if remaining > 0 {
                    body = body.push(notice(
                        app.tr_args(
                            "Còn {0} cảnh báo chưa xử lý. Bạn vẫn có thể xuất tệp.",
                            &[&remaining],
                        ),
                        false,
                    ));
                }
            }
            match tab {
                ExportTab::Text => {
                    let formats = [
                        (ExportFormat::Srt, "SubRip (.srt)"),
                        (ExportFormat::Vtt, "WebVTT (.vtt)"),
                        (ExportFormat::Markdown, "Markdown (.md)"),
                        (ExportFormat::Json, "JSON"),
                        (ExportFormat::Narration, app.tr("Kịch bản")),
                    ];
                    let buttons = formats
                        .into_iter()
                        .fold(row![].spacing(6), |buttons, (id, name)| {
                            buttons.push(command(
                                name,
                                (!app.busy).then_some(Message::Format(id)),
                                if std::mem::discriminant(&id) == std::mem::discriminant(format) {
                                    Button::Selected
                                } else {
                                    Button::Secondary
                                },
                            ))
                        });
                    body = body.push(buttons);
                    if let Some(preview) = preview {
                        body = body.push(
                            container(
                                column![
                                    row![
                                        mono(&preview.filename, 11, ACCENT).width(Fill),
                                        pill("UTF-8", INFO, DARK_INFO),
                                    ]
                                    .align_y(alignment::Vertical::Center),
                                    horizontal_rule(1),
                                    scrolled(mono(&preview.content, 11, MUTED).width(Fill))
                                        .width(Fill)
                                        .height(240)
                                ]
                                .spacing(8),
                            )
                            .width(Fill)
                            .padding(12)
                            .style(|_| painted(ELEVATED, LINE, 9.0)),
                        );
                    } else {
                        body = body.push(label(app.tr("Đang tạo bản xem trước…"), 12, MUTED));
                    }
                    body = body.push(
                        row![
                            label(
                                app.tr_args("Sub dài: {0}", &[&app.max_line]),
                                11,
                                SUBTLE
                            ),
                            Space::with_width(Fill),
                            action(app.tr("Đóng"), Message::Close, Button::Secondary),
                            command(
                                if app.busy {
                                    app.tr("Đang lưu…")
                                } else {
                                    app.tr("↓  Chọn thư mục và lưu")
                                },
                                (preview.is_some() && !app.busy).then_some(Message::SaveExport),
                                Button::Primary
                            )
                        ]
                        .spacing(8)
                        .align_y(alignment::Vertical::Center),
                    );
                }
                ExportTab::Video => {
                    let style_pane = column![
                        bold(app.tr("Phụ đề & Dải đen áp dụng cho toàn bộ batch"), 12, TEXT),
                        label(
                            app.tr("Đẩy phụ đề vào hình, xuất MP4 (H.264 + AAC)."),
                            11,
                            MUTED
                        ),
                        subtitle_style_controls(app),
                        label(
                            app.tr("Áp dụng chung cho toàn bộ batch và xuất MP4."),
                            10,
                            SUBTLE
                        ),
                    ]
                    .spacing(8)
                    .width(Fill);
                    let mut video_card = column![
                        row![
                            subtitle_preview_box(app, 280.0),
                            style_pane,
                        ]
                        .spacing(16)
                        .align_y(alignment::Vertical::Center),
                    ]
                    .spacing(10);
                    if let Some(job) = app.job() {
                        if job.dubbed {
                            video_card = video_card.push(label(
                                app.tr("✓ Đã có giọng lồng — file MP4 sẽ dùng giọng lồng thay audio gốc."),
                                11,
                                ACCENT,
                            ));
                        } else if job.settings.dub_voice {
                            video_card = video_card.push(label(
                                app.tr("Chưa có giọng lồng cho video này — file MP4 sẽ giữ audio gốc."),
                                11,
                                AMBER,
                            ));
                        }
                    }
                    if let Some((active_title, _, _)) = &app.export_active {
                        let pct = app.export_overall_percent();
                        let elapsed = elapsed_label(app.export_elapsed_secs());
                        video_card = video_card.push(
                            container(
                                column![
                                    row![
                                        bold(active_title, 11, TEXT).width(Fill),
                                        mono(format!("{pct}% · {elapsed}"), 11, INFO),
                                    ]
                                    .align_y(alignment::Vertical::Center),
                                    progress_bar(0.0..=100.0, pct as f32)
                                        .height(6)
                                        .style(progress_style),
                                ]
                                .spacing(6),
                            )
                            .width(Fill)
                            .padding([10, 12])
                            .style(|_| painted(DARK_INFO, INFO.scale_alpha(0.32), 8.0)),
                        );
                    }
                    body = body.push(card(video_card).padding(14));
                    let video_btn_label = if app.export_active.is_some() {
                        app.tr_args("Đang xuất MP4 ({0}%)…", &[&app.export_overall_percent()])
                    } else if app.busy {
                        app.tr("Đang chuẩn bị xuất…").to_string()
                    } else {
                        app.tr("Xuất video MP4").to_string()
                    };
                    let batch_count = app.batch_export_eligible_jobs().len();
                    let mut footer = row![].spacing(8).align_y(alignment::Vertical::Center);
                    if batch_count > 1 {
                        footer = footer.push(command_icon(
                            Icon::PlaylistPlay,
                            app.tr_args("Xuất MP4 hàng loạt ({0})", &[&batch_count]),
                            (!app.busy && app.export_active.is_none())
                                .then_some(Message::OpenBatchExport),
                            Button::Secondary,
                        ));
                    }
                    footer = footer
                        .push(Space::with_width(Fill))
                        .push(action(app.tr("Đóng"), Message::Close, Button::Secondary))
                        .push(command_icon(
                            Icon::Download,
                            video_btn_label,
                            (!app.busy && app.export_active.is_none())
                                .then_some(Message::ExportVideo),
                            Button::Primary,
                        ));
                    body = body.push(footer);
                }
            }
            (
                app.tr("Xuất kết quả"),
                app.tr("Chọn định dạng và kiểm tra nội dung trước khi lưu."),
                body.into(),
            )
        }
        Modal::BatchExport { selected_ids } => {
            let eligible = app.batch_export_eligible_jobs();
            let total = eligible.len();
            let selected_count = selected_ids.len();
            let all_selected = selected_count == total && total > 0;
            let mut list = column![].spacing(6).width(Fill);
            for job in eligible {
                let checked = selected_ids.contains(&job.id);
                let id = job.id.clone();
                let dub_label = if job.dubbed {
                    pill(app.tr("✓ Đã có giọng lồng"), ACCENT, DARK_GREEN)
                } else {
                    pill(language_pair(app, &job.settings), INFO, DARK_INFO)
                };
                list = list.push(
                    card(
                        row![
                            checkbox(job.settings.title.clone(), checked)
                                .size(16)
                                .text_size(12)
                                .text_shaping(text::Shaping::Advanced)
                                .on_toggle(move |_| Message::ToggleBatchExportJob(id.clone()))
                                .width(Fill),
                            label(clock(job.media.duration_ms), 11, MUTED)
                                .wrapping(text::Wrapping::None),
                            dub_label,
                        ]
                        .spacing(8)
                        .align_y(alignment::Vertical::Center),
                    )
                    .padding([7, 10]),
                );
            }
            let body = column![
                row![
                    title(
                        app.tr("Chọn video cần xuất MP4"),
                        app.tr_args(
                            "Đã chọn {0} / {1} video · tự động dùng giọng lồng nếu có",
                            &[&selected_count, &total]
                        )
                    )
                    .width(Fill),
                    action(
                        if all_selected {
                            app.tr("Bỏ chọn tất cả")
                        } else {
                            app.tr("Chọn tất cả")
                        },
                        Message::ToggleAllBatchExportJobs,
                        Button::Flat
                    ),
                ]
                .align_y(alignment::Vertical::Center),
                scrolled(list).width(Fill).height(Length::Fixed(185.0)),
                horizontal_rule(1),
                card(
                    row![
                        subtitle_preview_box(app, 240.0),
                        column![
                            bold(app.tr("Phụ đề & Dải đen áp dụng cho toàn bộ batch"), 12, TEXT),
                            subtitle_style_controls(app),
                            label(
                                app.tr("Áp dụng chung cho toàn bộ batch và xuất MP4."),
                                10,
                                SUBTLE
                            ),
                        ]
                        .spacing(8)
                        .width(Fill),
                    ]
                    .spacing(14)
                    .align_y(alignment::Vertical::Center),
                )
                .padding(12),
                row![
                    Space::with_width(Fill),
                    command(
                        app.tr("Đóng"),
                        (!app.busy).then_some(Message::Close),
                        Button::Secondary
                    ),
                    command(
                        app.tr_args("↓  Chọn thư mục & Xuất MP4 ({0})", &[&selected_count]),
                        (selected_count > 0 && !app.busy && app.export_active.is_none())
                            .then_some(Message::StartBatchExport),
                        Button::Primary
                    )
                ]
                .spacing(8),
            ]
            .spacing(12);
            (
                app.tr("Xuất MP4 hàng loạt"),
                app.tr("Chọn các video đã xử lý xong để xuất file MP4 với chung cấu hình phụ đề và dải đen."),
                body.into(),
            )
        }
        Modal::GlossaryForm { id, name, domain } => {
            let heading_text = if id.is_some() {
                app.tr("Đổi tên bộ từ điển")
            } else {
                app.tr("Tạo bộ từ điển mới")
            };
            (
                heading_text,
                app.tr("Đặt tên và chủ đề để dễ chọn nhanh khi cấu hình bài giảng hoặc batch."),
                column![
                    field(
                        app.tr("Tên bộ từ điển"),
                        input(
                            app.tr("Ví dụ: AI & Học máy"),
                            name,
                            Message::GlossaryFormName
                        )
                        .on_submit(Message::SubmitGlossaryForm)
                    ),
                    field(
                        app.tr("Chủ đề"),
                        context_picker(app, &state::DOMAINS, domain, Message::GlossaryFormDomain)
                    ),
                    row![
                        Space::with_width(Fill),
                        command(
                            app.tr("Đóng"),
                            (!app.busy).then_some(Message::Close),
                            Button::Secondary
                        ),
                        command(
                            app.tr("✓  Lưu bộ từ điển"),
                            (!app.busy && !name.trim().is_empty())
                                .then_some(Message::SubmitGlossaryForm),
                            Button::Primary
                        ),
                    ]
                    .spacing(8),
                ]
                .spacing(12)
                .into(),
            )
        }
        Modal::DeleteGlossary { id, name } => (
            app.tr("Xóa bộ từ điển?"),
            app.tr("Các dự án đã dùng thuật ngữ này vẫn giữ nguyên bản sao của mình."),
            column![
                label(
                    app.tr_args("Xóa bộ từ điển “{0}” vĩnh viễn?", &[name]),
                    12,
                    MUTED
                ),
                row![
                    Space::with_width(Fill),
                    command(
                        app.tr("Quay lại"),
                        (!app.busy).then_some(Message::Close),
                        Button::Secondary
                    ),
                    command(
                        if app.busy {
                            app.tr("Đang xóa…")
                        } else {
                            app.tr("Xóa vĩnh viễn")
                        },
                        (!app.busy).then_some(Message::ConfirmDeleteGlossary(id.clone())),
                        Button::Danger
                    ),
                ]
                .spacing(9),
            ]
            .spacing(12)
            .into(),
        ),
        Modal::ColabLogin { url, code } => (
            app.tr("Kết nối Google Colab"),
            app.tr("Liên kết tài khoản Google để Speeto khởi chạy phiên GPU miễn phí khi dịch."),
            column![
                container(
                    column![
                        bold(app.tr("1. Đăng nhập với Google"), 13, TEXT),
                        label(
                            app.tr("Chọn tài khoản Google dùng Colab, sau đó sao chép mã xác thực hiển thị."),
                            11,
                            MUTED,
                        ),
                        mono(url, 10, SUBTLE),
                        command_icon(
                            Icon::OpenInNew,
                            app.tr("Mở lại trình duyệt"),
                            Some(Message::OpenColabLoginUrl(url.clone())),
                            Button::Secondary,
                        ),
                    ]
                    .spacing(8),
                )
                .width(Fill)
                .padding(13)
                .style(|_| painted(ELEVATED, LINE, 9.0)),
                container(
                    column![
                        bold(app.tr("2. Dán mã xác thực"), 13, TEXT),
                        input(
                            app.tr("Dán mã xác thực từ trang Google…"),
                            code,
                            Message::ColabLoginCode,
                        )
                        .on_submit(Message::SubmitColabLogin),
                    ]
                    .spacing(8),
                )
                .width(Fill)
                .padding(13)
                .style(|_| painted(ELEVATED, LINE, 9.0)),
                container(
                    row![
                        icon(Icon::Lock, 15.0, ACCENT),
                        label(
                            app.tr("Lưu an toàn trong OS Keyring. Chỉ dùng để khởi chạy phiên Colab GPU."),
                            11,
                            MUTED,
                        ),
                    ]
                    .spacing(8)
                    .align_y(alignment::Vertical::Center),
                )
                .width(Fill)
                .padding([9, 12])
                .style(|_| painted(DARK_GREEN, ACCENT.scale_alpha(0.24), 8.0)),
                row![
                    Space::with_width(Fill),
                    command(
                        app.tr("Hủy"),
                        (!app.busy && app.tools_busy.is_none())
                            .then_some(Message::CancelColabLogin),
                        Button::Secondary,
                    ),
                    command_icon(
                        Icon::CheckCircle,
                        app.tr("Xác nhận đăng nhập"),
                        (!app.busy && app.tools_busy.is_none() && !code.trim().is_empty())
                            .then_some(Message::SubmitColabLogin),
                        Button::Primary,
                    ),
                ]
                .spacing(8),
            ]
            .spacing(12)
            .into(),
        ),
        Modal::DriveAuth { url, confirming } => (
            app.tr("Cấp quyền Google Drive cho Colab"),
            app.tr("Google Colab cần bạn cho phép gắn Google Drive một lần để đọc bộ nhớ đệm model."),
            column![
                container(
                    column![
                        bold(app.tr("1. Cấp quyền trên trình duyệt"), 13, TEXT),
                        label(
                            app.tr("Trình duyệt đã được mở. Hãy chọn đúng tài khoản Google đang dùng với Colab rồi bấm Cho phép (Allow)."),
                            11,
                            MUTED,
                        ),
                        mono(url, 10, SUBTLE),
                        command_icon(
                            Icon::OpenInNew,
                            app.tr("Mở lại trình duyệt"),
                            Some(Message::OpenColabLoginUrl(url.clone())),
                            Button::Secondary,
                        ),
                    ]
                    .spacing(8),
                )
                .width(Fill)
                .padding(13)
                .style(|_| painted(ELEVATED, LINE, 9.0)),
                container(
                    column![
                        bold(app.tr("2. Quay lại Speeto để tiếp tục"), 13, TEXT),
                        label(
                            app.tr("Sau khi trình duyệt báo đã cấp quyền xong, bấm nút bên dưới để Speeto gắn Google Drive và chạy tiếp."),
                            11,
                            MUTED,
                        ),
                    ]
                    .spacing(8),
                )
                .width(Fill)
                .padding(13)
                .style(|_| painted(ELEVATED, LINE, 9.0)),
                container(
                    row![
                        icon(Icon::Lock, 15.0, ACCENT),
                        label(
                            app.tr("Chỉ cần cấp quyền một lần cho tài khoản Google Colab. Các lần chạy sau sẽ tự động gắn Drive."),
                            11,
                            MUTED,
                        ),
                    ]
                    .spacing(8)
                    .align_y(alignment::Vertical::Center),
                )
                .width(Fill)
                .padding([9, 12])
                .style(|_| painted(DARK_GREEN, ACCENT.scale_alpha(0.24), 8.0)),
                row![
                    Space::with_width(Fill),
                    command(
                        app.tr("Bỏ qua"),
                        (!*confirming).then_some(Message::CancelDriveAuth),
                        Button::Secondary,
                    ),
                    command_icon(
                        Icon::CheckCircle,
                        if *confirming {
                            app.tr("Đang gắn Google Drive…")
                        } else {
                            app.tr("Tôi đã cấp quyền — Tiếp tục")
                        },
                        (!*confirming).then_some(Message::ConfirmDriveAuth),
                        Button::Primary,
                    ),
                ]
                .spacing(8),
            ]
            .spacing(12)
            .into(),
        ),
        Modal::Onboarding => {
            let health = app.health.as_ref();
            let tools = app.tools.as_ref();
            let idle = !app.busy && app.tools_busy.is_none();
            let ffmpeg_ready = health.is_some_and(|h| h.ffmpeg && h.ffprobe)
                || tools.is_some_and(|t| t.ffmpeg_installed && t.ffprobe_installed);
            let colab_installed =
                health.is_some_and(|h| h.colab_cli) || tools.is_some_and(|t| t.colab.installed);
            let colab_logged_in = tools.is_some_and(|t| t.colab.authenticated);
            let colab_email = tools.and_then(|t| t.colab.email.as_deref());
            let colab_ready = !cfg!(target_os = "windows") && colab_installed && colab_logged_in;
            let any_required_missing = !ffmpeg_ready || (!cfg!(target_os = "windows") && !colab_ready);

            let top_strip = row![
                container(icon(Icon::Subtitles, 18.0, ACCENT))
                    .width(30)
                    .height(30)
                    .center_x(30)
                    .center_y(30)
                    .style(|_| painted(DARK_GREEN, ACCENT.scale_alpha(0.28), 7.0)),
                bold("Speeto", 14, TEXT),
                pill(app.tr("Thiết lập ban đầu"), INFO, DARK_INFO),
                Space::with_width(Fill),
                command(
                    app.tr("Bỏ qua tới bài mẫu"),
                    idle.then_some(Message::OnboardingOpenSample),
                    Button::Flat,
                ),
            ]
            .spacing(8)
            .align_y(alignment::Vertical::Center);

            // Step 1: Local media engine (FFmpeg & FFprobe)
            let step1_right: Ui<'_> = if ffmpeg_ready {
                pill_icon(Icon::CheckCircle, app.tr("Sẵn sàng"), ACCENT, DARK_GREEN)
            } else {
                command_icon(
                    Icon::Download,
                    app.tr("Tải FFmpeg / FFprobe"),
                    idle.then_some(Message::InstallFfmpeg),
                    Button::Primary,
                )
                .into()
            };
            let step1 = container(
                row![
                    container(icon(
                        if ffmpeg_ready {
                            Icon::CheckCircle
                        } else {
                            Icon::Warning
                        },
                        18.0,
                        if ffmpeg_ready { ACCENT } else { AMBER },
                    ))
                    .width(36)
                    .height(36)
                    .center_x(36)
                    .center_y(36)
                    .style(move |_| {
                        painted(
                            if ffmpeg_ready { DARK_GREEN } else { DARK_AMBER },
                            LINE,
                            8.0,
                        )
                    }),
                    column![
                        bold(app.tr("1. Công cụ media trên máy"), 13, TEXT),
                        label(
                            if ffmpeg_ready {
                                app.tr("Đã phát hiện FFmpeg & FFprobe tự động.")
                            } else {
                                app.tr("Cần FFmpeg / FFprobe để tách âm thanh và ghép phụ đề.")
                            },
                            11,
                            MUTED,
                        ),
                    ]
                    .spacing(3)
                    .width(Fill),
                    step1_right,
                ]
                .spacing(12)
                .align_y(alignment::Vertical::Center),
            )
            .width(Fill)
            .padding(14)
            .style(|_| painted(ELEVATED, LINE, 10.0));

            // Step 2: Sample lecture (0 CU)
            let step2 = container(
                row![
                    container(icon(Icon::Science, 18.0, INFO))
                        .width(36)
                        .height(36)
                        .center_x(36)
                        .center_y(36)
                        .style(|_| painted(DARK_INFO, LINE, 8.0)),
                    column![
                        bold(app.tr("2. Dùng thử \"The Gravity of Orbits\" (0 CU)"), 13, TEXT),
                        label(
                            app.tr("Xem thử video, 3 lớp phụ đề và cảnh báo QA ngay không cần GPU."),
                            11,
                            MUTED,
                        ),
                    ]
                    .spacing(3)
                    .width(Fill),
                    pill(app.tr("Có sẵn"), INFO, DARK_INFO),
                ]
                .spacing(12)
                .align_y(alignment::Vertical::Center),
            )
            .width(Fill)
            .padding(14)
            .style(|_| painted(ELEVATED, LINE, 10.0));

            // Step 3: Google Colab GPU
            let step3_right: Ui<'_> = if cfg!(target_os = "windows") {
                pill(app.tr("Linux / macOS"), INFO, DARK_INFO)
            } else if colab_ready {
                pill_icon(Icon::CheckCircle, app.tr("Sẵn sàng"), ACCENT, DARK_GREEN)
            } else if !colab_installed {
                command_icon(
                    Icon::Download,
                    app.tr("Cài đặt Colab CLI"),
                    idle.then_some(Message::InstallColab),
                    if ffmpeg_ready {
                        Button::Primary
                    } else {
                        Button::Secondary
                    },
                )
                .into()
            } else {
                command_icon(
                    Icon::Login,
                    app.tr("Đăng nhập Google"),
                    idle.then_some(Message::StartColabLogin),
                    if ffmpeg_ready {
                        Button::Primary
                    } else {
                        Button::Secondary
                    },
                )
                .into()
            };
            let step3_desc = if cfg!(target_os = "windows") {
                app.tr("Google Colab CLI hiện chỉ hỗ trợ Linux và macOS.").to_string()
            } else if colab_ready {
                match colab_email {
                    Some(email) => app.tr_args("Đã đăng nhập · {0}", &[&email]),
                    None => app.tr("Sẵn sàng chạy Whisper + Gemma 4 trên GPU.").to_string(),
                }
            } else if !colab_installed {
                app.tr("Cài đặt để chạy Whisper + Gemma 4 trên GPU thật.").to_string()
            } else {
                app.tr("Đã cài · Đăng nhập Google để bật GPU L4 / T4.").to_string()
            };
            let step3 = container(
                row![
                    container(icon(
                        Icon::Cloud,
                        18.0,
                        if colab_ready { ACCENT } else { MUTED },
                    ))
                    .width(36)
                    .height(36)
                    .center_x(36)
                    .center_y(36)
                    .style(move |_| {
                        painted(
                            if colab_ready { DARK_GREEN } else { BG },
                            LINE,
                            8.0,
                        )
                    }),
                    column![
                        bold(app.tr("3. Kết nối Google Colab khi sẵn sàng"), 13, TEXT),
                        label(step3_desc, 11, MUTED),
                    ]
                    .spacing(3)
                    .width(Fill),
                    step3_right,
                ]
                .spacing(12)
                .align_y(alignment::Vertical::Center),
            )
            .width(Fill)
            .padding(14)
            .style(|_| painted(ELEVATED, LINE, 10.0));

            let tabs = segmented_tabs(vec![
                (
                    Icon::Bolt,
                    app.tr("Thiết lập nhanh"),
                    app.quick_start_tab == QuickStartTab::Setup,
                    Message::QuickStartTab(QuickStartTab::Setup),
                ),
                (
                    Icon::HelpOutline,
                    app.tr("Phím tắt"),
                    app.quick_start_tab == QuickStartTab::Shortcuts,
                    Message::QuickStartTab(QuickStartTab::Shortcuts),
                ),
            ]);

            let body: Ui<'_> = match app.quick_start_tab {
                QuickStartTab::Setup => column![
                    top_strip,
                    tabs,
                    horizontal_rule(1),
                    step1,
                    step2,
                    step3,
                    row![
                        command(
                            app.tr("Không hiện lại"),
                            idle.then_some(Message::DismissOnboarding(true)),
                            Button::Flat,
                        ),
                        Space::with_width(Fill),
                        command_icon(
                            Icon::PlayCircle,
                            app.tr("Khám phá bài mẫu"),
                            idle.then_some(Message::OnboardingOpenSample),
                            Button::Secondary,
                        ),
                        command_icon(
                            Icon::ArrowForward,
                            app.tr("Mở Cài đặt"),
                            idle.then_some(Message::OnboardingGoSettings),
                            if !any_required_missing {
                                Button::Primary
                            } else {
                                Button::Secondary
                            },
                        ),
                    ]
                    .spacing(8)
                    .align_y(alignment::Vertical::Center),
                ]
                .spacing(12)
                .into(),
                QuickStartTab::Shortcuts => {
                    let shortcut_row = |keys: &'static str, desc: &'a str| {
                        container(
                            row![
                                container(mono(keys, 11, ACCENT))
                                    .padding([4, 9])
                                    .style(|_| painted(ELEVATED, LINE_STRONG, 6.0)),
                                label(desc, 12, TEXT).width(Fill),
                            ]
                            .spacing(12)
                            .align_y(alignment::Vertical::Center),
                        )
                        .width(Fill)
                        .padding([9, 12])
                        .style(|_| painted(BG, LINE, 8.0))
                    };
                    column![
                        top_strip,
                        tabs,
                        horizontal_rule(1),
                        shortcut_row("Ctrl + O", app.tr("Mở hộp thoại nhập media")),
                        shortcut_row("Esc", app.tr("Đóng hộp thoại")),
                        shortcut_row("F11", app.tr("Chuyển chế độ toàn màn hình")),
                        shortcut_row("Alt + 1 / 2 / 3", app.tr("Chuyển lớp nội dung")),
                        label(
                            app.tr("Chọn mốc thời gian hoặc cảnh báo để đi tới đoạn liên quan."),
                            12,
                            MUTED
                        ),
                        row![
                            Space::with_width(Fill),
                            command_icon(
                                Icon::Settings,
                                app.tr("Mở Cài đặt"),
                                idle.then_some(Message::OnboardingGoSettings),
                                Button::Secondary,
                            ),
                            command(
                                app.tr("Đóng"),
                                Some(Message::Close),
                                Button::Primary,
                            ),
                        ]
                        .spacing(8)
                    ]
                    .spacing(10)
                    .into()
                }
            };

            (
                app.tr("Bản địa hóa bài giảng kỹ thuật thật nhẹ nhàng"),
                app.tr("Mở video hoặc link YouTube — Speeto nhận dạng, dịch theo từ điển, kiểm tra QA và xuất phụ đề."),
                body,
            )
        }
    };
    let mut content = column![
        row![
            title(name, description),
            Space::with_width(Fill),
            button(icon(Icon::Close, 16.0, MUTED))
                .padding(6)
                .on_press_maybe((!app.busy).then_some(Message::Close))
                .style(|_: &Theme, status| button_style(Button::Flat, status))
        ]
        .align_y(alignment::Vertical::Center),
        body
    ]
    .spacing(15);
    if matches!(
        modal,
        Modal::Onboarding | Modal::ColabLogin { .. } | Modal::DriveAuth { .. }
    ) {
        if let Some(busy_msg) = &app.tools_busy {
            content = content.push(notice(app.tr(busy_msg), false));
        }
    }
    if let Some((message, error)) = &app.notice {
        content = content.push(notice(app.tr(message), *error));
    }
    let sheet = card(content)
        .max_width(
            if matches!(
                modal,
                Modal::Export { .. }
                    | Modal::BatchExport { .. }
                    | Modal::Import { .. }
                    | Modal::Onboarding
            ) {
                740
            } else if matches!(
                modal,
                Modal::Editor { .. }
                    | Modal::Batch(_)
                    | Modal::ColabLogin { .. }
                    | Modal::DriveAuth { .. }
            ) {
                660
            } else {
                465
            },
        )
        .padding(18);
    opaque(
        container(scrolled(sheet).height(Length::Shrink).width(Length::Shrink))
            .center_x(Fill)
            .center_y(Fill)
            .padding(20)
            .style(|_| container::Style {
                background: Some(Color::from_rgba8(5, 6, 10, 0.88).into()),
                ..Default::default()
            }),
    )
}

pub fn render(app: &App) -> Ui<'_> {
    if app.fullscreen {
        if let Some(job) = app
            .job()
            .filter(|job| matches!(job.status, Status::Review | Status::Completed))
        {
            let frame = player(app, job);
            return match &app.modal {
                Some(modal) => stack![frame, dialog(app, modal)].into(),
                None => frame,
            };
        }
    }
    let page = if app.loading {
        label(app.tr("Đang mở không gian làm việc…"), 14, MUTED).into()
    } else {
        match app.page {
            Page::Projects => project_list(app, false),
            Page::Queue => project_list(app, true),
            Page::Glossary => glossary(app),
            Page::Settings => settings(app),
            Page::Detail => app
                .job()
                .map(|job| detail(app, job))
                .unwrap_or_else(|| project_list(app, false)),
        }
    };
    let mut content = column![].spacing(11).width(Fill);
    if app.modal.is_none() {
        if let Some((message, error)) = &app.notice {
            content = content.push(
                row![
                    notice(app.tr(message), *error),
                    action("×", Message::Close, Button::Flat)
                ]
                .spacing(7),
            );
        }
    }
    content = content.push(page);
    let mut main = column![topbar(app)].width(Fill);
    if let Some((title_text, current, total)) = &app.yt_active {
        main = main.push(youtube_bar(app, title_text, *current, *total));
    }
    if let Some((title_text, current, total)) = &app.export_active {
        main = main.push(batch_export_bar(app, title_text, *current, *total));
    }
    if let Some(running) = app.running_job().filter(|running| {
        app.page != Page::Detail || app.selected.as_deref() != Some(running.id.as_str())
    }) {
        main = main.push(background_bar(app, running));
    }
    main = main.push(scrolled(container(content).padding([16, 22]).width(Fill)).height(Fill));
    let shell = if app.size.width >= 900.0 || app.nav_open {
        row![rail(app), main]
    } else {
        row![main]
    };
    let root = container(shell)
        .width(Fill)
        .height(Fill)
        .style(|_| container::Style {
            background: Some(BG.into()),
            text_color: Some(TEXT),
            ..Default::default()
        });
    match &app.modal {
        Some(modal) => stack![root, dialog(app, modal)].into(),
        None => root.into(),
    }
}

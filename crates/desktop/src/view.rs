use crate::state::{self, translation, App, Draft, DraftField, Layer, Message, Modal, Page};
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
const PANEL: Color = color!(0x181a1e);
const RAIL: Color = color!(0x141519);
const LINE: Color = color!(0x2b2d34);
const MUTED: Color = color!(0xaeb0bc);
const TEXT: Color = color!(0xf3f3f3);
const ACCENT: Color = color!(0xd0f77d);
const AMBER: Color = color!(0xefbf80);
const BAD: Color = color!(0xffa9b4);
const DARK_GREEN: Color = color!(0x26301f);
const DARK_AMBER: Color = color!(0x2f2720);
const DARK_BAD: Color = color!(0x35242a);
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
        .style(|_| painted(PANEL, LINE, 13.0))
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

fn command<'a>(
    title: impl iced::widget::text::IntoFragment<'a>,
    action: Option<Message>,
    kind: Button,
) -> button::Button<'a, Message> {
    button(
        bold(
            title,
            12,
            match kind {
                Button::Primary => color!(0x202a11),
                Button::Selected => ACCENT,
                Button::Danger => BAD,
                Button::Flat => MUTED,
                Button::Secondary => TEXT,
            },
        )
        .wrapping(text::Wrapping::None),
    )
    .padding([9, 14])
    .on_press_maybe(action)
    .style(move |_: &Theme, status| {
        let (base, edge) = match kind {
            Button::Primary => (ACCENT, ACCENT),
            Button::Secondary => (color!(0x22242a), LINE),
            Button::Flat => (Color::TRANSPARENT, Color::TRANSPARENT),
            Button::Selected => (DARK_GREEN, color!(0x43543b)),
            Button::Danger => (DARK_BAD, color!(0x68414d)),
        };
        let background = match status {
            button::Status::Hovered | button::Status::Pressed
                if matches!(kind, Button::Primary) =>
            {
                color!(0xe1fba5)
            }
            button::Status::Hovered | button::Status::Pressed => color!(0x363b41),
            button::Status::Disabled => base.scale_alpha(0.42),
            _ => base,
        };
        button::Style {
            background: Some(background.into()),
            border: border(edge, 8.0),
            text_color: TEXT,
            ..Default::default()
        }
    })
}

fn action<'a>(
    title: impl iced::widget::text::IntoFragment<'a>,
    message: Message,
    kind: Button,
) -> button::Button<'a, Message> {
    command(title, Some(message), kind)
}

fn badge<'a>(content: impl iced::widget::text::IntoFragment<'a>, fg: Color, bg: Color) -> Ui<'a> {
    container(bold(content, 10, fg).wrapping(text::Wrapping::None))
        .padding([4, 8])
        .style(move |_| painted(bg, bg, 5.0))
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
    let (name, color, background) = match job.status {
        Status::Draft => (app.tr("Bản nháp"), MUTED, color!(0x2b2d34)),
        Status::Queued => (app.tr("Đang chờ lượt"), AMBER, DARK_AMBER),
        Status::Running => (app.tr("Đang xử lý"), ACCENT, DARK_GREEN),
        Status::Paused => (app.tr("Đã tạm dừng"), AMBER, DARK_AMBER),
        Status::Interrupted => (app.tr("Bị gián đoạn"), AMBER, DARK_AMBER),
        Status::Review => (app.tr("Cần rà soát"), AMBER, DARK_AMBER),
        Status::Completed => (app.tr("Đã hoàn tất"), ACCENT, DARK_GREEN),
        Status::Cancelling => (app.tr("Đang xác minh dừng"), AMBER, DARK_AMBER),
        Status::Cancelled => (app.tr("Đã hủy"), BAD, DARK_BAD),
        Status::Failed => (app.tr("Xử lý lỗi"), BAD, DARK_BAD),
    };
    badge(name, color, background)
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
    image::Handle::from_bytes(include_bytes!("../../../assets/orbit.webp").as_slice())
}

fn rail(app: &App) -> Ui<'_> {
    let active = |page| {
        if app.page == page || (page == Page::Projects && app.page == Page::Detail) {
            Button::Selected
        } else {
            Button::Flat
        }
    };
    let tabs = [
        (Page::Projects, app.tr("▤  Dự án")),
        (Page::Queue, app.tr("☷  Hàng đợi")),
        (Page::Glossary, app.tr("◇  Từ điển")),
        (Page::Settings, app.tr("⚙  Cài đặt")),
    ];
    let mut rail = column![
        row![
            image(image::Handle::from_bytes(
                include_bytes!("../../../assets/icon.png").as_slice()
            ))
            .width(37)
            .height(37),
            column![
                bold("speeto", 22, TEXT),
                label(app.tr("Video Localizer"), 10, MUTED)
            ]
        ]
        .spacing(10)
        .align_y(alignment::Vertical::Center),
        Space::with_height(14),
        action(app.tr("＋  Nhập video"), Message::Import, Button::Primary).width(Fill),
        Space::with_height(7),
    ]
    .spacing(8);
    for (page, name) in tabs {
        rail = rail.push(action(name, Message::Go(page), active(page)).width(Fill));
    }
    if !app.jobs.is_empty() {
        rail = rail
            .push(Space::with_height(5))
            .push(horizontal_rule(1))
            .push(label(app.tr("DỰ ÁN GẦN ĐÂY"), 10, MUTED));
        for job in app.jobs.iter().take(4) {
            let symbol = if state::is_sample(job) { "◈" } else { "▣" };
            let name: String = job.settings.title.chars().take(22).collect();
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
        .push(action(app.tr("⊙  Trợ giúp"), Message::Help, Button::Flat))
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
        .width(224)
        .height(Fill)
        .padding([24, 17])
        .style(|_| painted(RAIL, LINE, 0.0))
        .into()
}

fn topbar(app: &App) -> Ui<'_> {
    let mut items = row![].spacing(9).align_y(alignment::Vertical::Center);
    if app.size.width < 900.0 {
        items = items.push(action("☰", Message::Menu, Button::Flat));
    }
    let live = app.live_provider();
    items = items
        .push(bold(app.tr("Không gian làm việc"), 12, TEXT))
        .push(Space::with_width(Fill))
        .push(action(
            if live {
                "●  Google Colab CLI"
            } else {
                app.tr("◇  Colab mô phỏng")
            },
            Message::Go(Page::Settings),
            if live {
                Button::Selected
            } else {
                Button::Secondary
            },
        ))
        .push(action("?", Message::Help, Button::Flat));
    container(items)
        .width(Fill)
        .padding([12, 24])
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

fn heading<'a>(name: &'a str, description: &'a str) -> Column<'a, Message> {
    column![bold(name, 35, TEXT), label(description, 12, MUTED)].spacing(6)
}

fn project_list(app: &App, queue: bool) -> Ui<'_> {
    let eligible_count = app.batch_eligible_jobs().len();
    let queued_count = app.queued_count();
    let mut top_actions = row![if queue {
        heading(
            app.tr("Hàng đợi"),
            app.tr("Theo dõi tiến độ, chạy hàng loạt (batch) và phiên cần xác minh."),
        )
    } else {
        heading(
            app.tr("Dự án"),
            app.tr("Mở tác vụ đã lưu, nhập nhiều video hoặc dán danh sách phát YouTube."),
        )
    }
    .width(Fill),]
    .spacing(9)
    .align_y(alignment::Vertical::Center);
    if queue && queued_count > 0 {
        top_actions = top_actions.push(command(
            app.tr_args("Dừng hàng đợi ({0})", &[&queued_count]),
            (!app.busy).then_some(Message::ClearQueue),
            Button::Secondary,
        ));
    }
    if eligible_count > 0 {
        top_actions = top_actions.push(command(
            app.tr_args("▶  Chạy hàng loạt ({0})", &[&eligible_count]),
            (!app.busy).then_some(Message::OpenBatch),
            Button::Selected,
        ));
    }
    top_actions = top_actions.push(action(
        app.tr("＋ Nhập video / YouTube"),
        Message::Import,
        Button::Primary,
    ));
    let mut body = column![
        top_actions,
        input(app.tr("Tìm dự án…"), &app.search, Message::Search).width(320),
    ]
    .spacing(15);
    let query = app.search.trim().to_lowercase();
    let mut visible = false;
    for job in app
        .jobs
        .iter()
        .filter(|job| !queue || !matches!(job.status, Status::Review | Status::Completed))
    {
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
        let thumbnail: Ui<'_> = if state::is_sample(job) {
            image(cover())
                .width(70)
                .height(42)
                .content_fit(ContentFit::Cover)
                .into()
        } else {
            badge(app.tr("▣  Media"), ACCENT, DARK_GREEN)
        };
        let mut header = row![
            thumbnail,
            title(
                &job.settings.title,
                format!("{} · {}", job.media.file_name, clock(job.media.duration_ms))
            )
            .width(Fill),
            status(app, job),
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
        if app.can_delete(job) {
            header = header.push(command(
                app.tr("Xóa"),
                (!app.busy).then_some(Message::RequestDelete(job.id.clone())),
                Button::Danger,
            ));
        }
        header = header.push(action(
            app.tr("Mở ↗"),
            Message::Open(job.id.clone()),
            Button::Secondary,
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
                    bold(format!("{pct}%"), 11, ACCENT),
                    label(elapsed, 11, MUTED),
                ]
                .spacing(8)
                .align_y(alignment::Vertical::Center),
                progress_bar(0.0..=state::STEPS.len() as f32, value)
                    .height(6)
                    .style(progress_style),
            ]
            .spacing(8)
            .into()
        } else {
            header.into()
        };
        body = body.push(card(item).padding(13));
    }
    if !visible {
        body = body.push(
            card(title(
                if queue {
                    app.tr("Hàng đợi đang trống")
                } else {
                    app.tr("Không tìm thấy dự án")
                },
                app.tr("Nhập một tệp media hoặc tìm theo tên khác."),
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
            command(
                app.tr("＋  Tạo bộ từ điển"),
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
                column![bold(&g.name, 13, TEXT), label(meta, 11, MUTED)]
                    .spacing(3)
                    .width(Fill),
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

        let mut entry_list = column![].spacing(6).width(Fill);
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
                            label("→", 12, MUTED),
                            bold(&entry.target, 13, ACCENT).width(Fill),
                            command(
                                app.tr("Sửa"),
                                (!app.busy).then_some(Message::EditGlossaryTerm(orig_idx)),
                                if is_editing {
                                    Button::Selected
                                } else {
                                    Button::Flat
                                }
                            ),
                            command(
                                app.tr("Xóa"),
                                (!app.busy).then_some(Message::DeleteGlossaryTerm(orig_idx)),
                                Button::Danger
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
    let health = app.health.as_ref();
    let tools = app.tools.as_ref();
    let colab_status = tools.map(|t| &t.colab);
    let colab_cli =
        health.is_some_and(|health| health.colab_cli) || colab_status.is_some_and(|c| c.installed);
    let live = app.live_provider();
    let idle = !app.busy && app.tools_busy.is_none();

    let mut page = column![row![
        heading(
            app.tr("Cài đặt"),
            app.tr("Quản lý ngôn ngữ, công cụ và chế độ xử lý.")
        ),
        Space::with_width(Fill),
        row![
            command(
                app.tr("Thiết lập nhanh"),
                idle.then_some(Message::OpenOnboarding),
                Button::Secondary
            ),
            command(
                app.tr("Kiểm tra lại"),
                idle.then_some(Message::Health),
                Button::Secondary
            ),
        ]
        .spacing(8)
    ]
    .align_y(alignment::Vertical::Center)]
    .spacing(17);

    if let Some(busy_msg) = &app.tools_busy {
        page = page.push(container(notice(app.tr(busy_msg), false)).max_width(760));
    }

    // Card 1: Languages
    page = page.push(
        card(
            column![
                field(
                    app.tr("Ngôn ngữ giao diện"),
                    dropdown(Language::ALL, Some(app.prefs.ui_lang), Message::UiLanguage,)
                ),
                language_fields(
                    app,
                    app.tr("Ngôn ngữ đầu vào mặc định"),
                    app.tr("Ngôn ngữ đầu ra mặc định"),
                    app.prefs.default_source_lang,
                    app.prefs.default_target_lang,
                    Message::DefaultSourceLanguage,
                    Message::DefaultTargetLanguage,
                ),
            ]
            .spacing(12),
        )
        .padding(20)
        .max_width(760),
    );

    // Card 2: Google Colab CLI & GPU
    let colab_badge_text = if let Some(c) = colab_status {
        if !c.installed {
            app.tr("Chưa cài đặt").to_string()
        } else if let Some(ver) = &c.version {
            format!("v{ver}")
        } else {
            app.tr("Sẵn sàng").to_string()
        }
    } else if colab_cli {
        app.tr("Sẵn sàng").to_string()
    } else {
        app.tr("Chưa cài đặt").to_string()
    };
    let mut colab_header = row![
        title(
            app.tr("Google Colab CLI & GPU"),
            app.tr("Cài đặt, đăng nhập và quản lý phiên GPU trực tiếp trong Speeto.")
        )
        .width(Fill),
        badge(
            colab_badge_text,
            if colab_cli { ACCENT } else { AMBER },
            if colab_cli { DARK_GREEN } else { DARK_AMBER }
        ),
    ]
    .spacing(8)
    .align_y(alignment::Vertical::Center);
    if let Some(new_ver) = colab_status.and_then(|c| c.update_available.as_deref()) {
        colab_header = colab_header.push(badge(
            app.tr_args("Có bản mới {0}", &[&new_ver]),
            AMBER,
            DARK_AMBER,
        ));
    }

    let mut colab_card = column![colab_header, horizontal_rule(1)].spacing(12);
    if let Some(c) = colab_status {
        if c.installed {
            let auth_line = if c.authenticated {
                let email = c.email.as_deref().unwrap_or("");
                app.tr_args("Đã đăng nhập · {0}", &[&email])
            } else {
                app.tr("Chưa đăng nhập Google Colab").to_string()
            };
            let mut info = column![label(
                auth_line,
                12,
                if c.authenticated { ACCENT } else { AMBER }
            )]
            .spacing(4);
            if c.authenticated {
                if let Some(balance) = &c.balance_cu {
                    let rate = c.usage_rate.as_deref().unwrap_or("—");
                    info = info.push(label(
                        app.tr_args("Số dư: {0} · Tốc độ: {1}", &[balance, &rate]),
                        11,
                        MUTED,
                    ));
                }
            }
            colab_card = colab_card.push(info);
        } else {
            colab_card = colab_card.push(label(
                app.tr("Cài đặt Google Colab CLI tự động (dùng uv hoặc Python 3, không cần sudo)."),
                12,
                MUTED,
            ));
        }
    } else {
        colab_card = colab_card.push(label(app.tr("Đang kiểm tra trạng thái…"), 12, MUTED));
    }

    let mut colab_actions = row![].spacing(8).align_y(alignment::Vertical::Center);
    let colab_installed = colab_status.is_some_and(|c| c.installed) || colab_cli;
    let colab_authed = colab_status.is_some_and(|c| c.authenticated);
    colab_actions = colab_actions.push(command(
        if colab_installed {
            app.tr("Cập nhật Colab CLI")
        } else {
            app.tr("Cài đặt Colab CLI")
        },
        idle.then_some(Message::InstallColab),
        if colab_installed {
            Button::Secondary
        } else {
            Button::Primary
        },
    ));
    if colab_installed {
        colab_actions = colab_actions.push(command(
            app.tr("Đăng nhập Google"),
            idle.then_some(Message::StartColabLogin),
            if colab_authed {
                Button::Secondary
            } else {
                Button::Primary
            },
        ));
        if colab_authed {
            colab_actions = colab_actions.push(command(
                app.tr("Đăng xuất"),
                idle.then_some(Message::LogoutColab),
                Button::Danger,
            ));
        }
    }
    colab_card = colab_card.push(colab_actions);

    colab_card = colab_card.push(horizontal_rule(1)).push(
        column![
            title(
                app.tr("Chế độ xử lý AI"),
                if colab_cli {
                    app.tr("Đổi giữa mô phỏng (0 CU) và Google Colab CLI (GPU thật) khi không có tác vụ đang chạy.")
                } else {
                    app.tr("Cài và đăng nhập colab CLI (hoặc đặt SPEETO_COLAB) để bật GPU thật.")
                }
            ),
            row![
                command(
                    app.tr("Mô phỏng · 0 CU"),
                    (!app.busy).then_some(Message::SetLiveProvider(false)),
                    if !live {
                        Button::Selected
                    } else {
                        Button::Secondary
                    }
                ),
                command(
                    app.tr("Colab CLI · GPU thật"),
                    (!app.busy && colab_cli).then_some(Message::SetLiveProvider(true)),
                    if live {
                        Button::Selected
                    } else {
                        Button::Secondary
                    }
                )
            ]
            .spacing(8)
        ]
        .spacing(10),
    );

    colab_card = colab_card.push(
        row![
            field(
                app.tr("Thứ tự ưu tiên GPU"),
                dropdown(
                    ColabGpuOrder::ALL,
                    Some(app.prefs.colab_gpu),
                    Message::DefaultColabGpu,
                )
            ),
            field(
                app.tr("Model AI mặc định"),
                dropdown(
                    LlmModelPreset::ALL,
                    Some(app.prefs.llm_model),
                    Message::DefaultLlmModel,
                )
            ),
        ]
        .spacing(12),
    );

    if let Some(c) = colab_status.filter(|c| !c.sessions.is_empty()) {
        let mut sess_col = column![
            horizontal_rule(1),
            label(app.tr("PHIÊN GPU ĐANG HOẠT ĐỘNG"), 10, MUTED),
        ]
        .spacing(6);
        for sess in &c.sessions {
            let meta = if sess.shape.is_empty() {
                sess.hardware.clone()
            } else {
                format!("{} · {}", sess.hardware, sess.shape)
            };
            sess_col = sess_col.push(
                container(
                    row![
                        bold(format!("[{}]", sess.name), 12, TEXT),
                        label(meta, 11, MUTED).width(Fill),
                        command(
                            app.tr("Tắt phiên"),
                            (idle && !sess.orphaned)
                                .then_some(Message::StopColabSession(sess.name.clone())),
                            Button::Danger
                        ),
                    ]
                    .spacing(8)
                    .align_y(alignment::Vertical::Center),
                )
                .width(Fill)
                .padding([8, 12])
                .style(|_| painted(BG, LINE, 8.0)),
            );
        }
        colab_card = colab_card.push(sess_col);
    }

    page = page.push(card(colab_card).padding(20).max_width(760));

    // Card 3: Hugging Face Token
    let hf_configured = tools.is_some_and(|t| t.hf.configured);
    let hf_detail = match tools.map(|t| &t.hf) {
        Some(hf) if hf.configured => {
            let masked = hf.masked.as_deref().unwrap_or("••••");
            if let Some(username) = &hf.username {
                app.tr_args("Đã cấu hình ({0}) · @{1}", &[&masked, username])
            } else {
                app.tr_args("Đã cấu hình ({0})", &[&masked])
            }
        }
        _ => app
            .tr("Chưa cấu hình (khuyên dùng cho Gemma 4)")
            .to_string(),
    };
    let mut hf_actions = row![command(
        app.tr("Lưu & kiểm tra"),
        (idle && !app.hf_token_input.trim().is_empty()).then_some(Message::SaveHfToken),
        Button::Primary
    )]
    .spacing(8);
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
    page = page.push(
        card(
            column![
                row![
                    title(
                        app.tr("Hugging Face Token"),
                        app.tr("Lưu cục bộ để tải nhanh model Gemma 4 (quyền 0600).")
                    )
                    .width(Fill),
                    label(hf_detail, 12, if hf_configured { ACCENT } else { AMBER }),
                ]
                .spacing(8)
                .align_y(alignment::Vertical::Center),
                input("hf_...", &app.hf_token_input, Message::HfTokenInput)
                    .secure(true)
                    .on_submit(Message::SaveHfToken),
                hf_actions,
            ]
            .spacing(12),
        )
        .padding(20)
        .max_width(760),
    );

    // Card 4: Google Drive (rclone cache)
    let drive = tools.map(|t| &t.drive);
    let rclone_installed = drive.is_some_and(|d| d.rclone_installed);
    let drive_connected = drive.is_some_and(|d| d.connected);
    let colab_authed_for_drive = colab_status.is_some_and(|c| c.authenticated);
    let drive_badge = if drive_connected {
        app.tr("Đã kết nối")
    } else if rclone_installed {
        app.tr("Chưa kết nối")
    } else {
        app.tr("Chưa cài rclone")
    };
    let mut drive_col = column![
        row![
            title(
                app.tr("Google Drive (Cache Colab)"),
                app.tr("Tự động đồng bộ model, wheels và checkpoint qua rclone (không cần drivemount thủ công).")
            )
            .width(Fill),
            badge(
                drive_badge,
                if drive_connected { ACCENT } else { AMBER },
                if drive_connected { DARK_GREEN } else { DARK_AMBER }
            ),
        ]
        .spacing(8)
        .align_y(alignment::Vertical::Center),
        horizontal_rule(1),
    ]
    .spacing(12);

    if let Some(d) = drive {
        if d.rclone_installed {
            if let Some(ver) = &d.rclone_version {
                drive_col = drive_col.push(label(app.tr_args("rclone · v{0}", &[ver]), 11, MUTED));
            }
        }
        if d.connected {
            if let (Some(total), Some(used), Some(free)) =
                (d.total_bytes, d.used_bytes, d.free_bytes)
            {
                let total_s = localizer_core::tools::format_bytes(total);
                let used_s = localizer_core::tools::format_bytes(used);
                let free_s = localizer_core::tools::format_bytes(free);
                drive_col = drive_col.push(label(
                    app.tr_args(
                        "Dung lượng: {0} / {1} (trống {2})",
                        &[&used_s, &total_s, &free_s],
                    ),
                    12,
                    TEXT,
                ));
            }
            let models_text = if d.cached_models.is_empty() {
                app.tr("Chưa có model cache trên Drive").to_string()
            } else {
                app.tr_args("Model đã cache: {0}", &[&d.cached_models.join(", ")])
            };
            let wheels_text = if d.has_wheels {
                app.tr("Wheels: Sẵn sàng")
            } else {
                app.tr("Wheels: Chưa có")
            };
            drive_col = drive_col.push(label(models_text, 11, MUTED));
            drive_col = drive_col.push(label(
                wheels_text,
                11,
                if d.has_wheels { ACCENT } else { MUTED },
            ));
        }
    }

    let mut drive_toggle = checkbox(
        app.tr("Dùng Google Drive làm bộ nhớ đệm khi chạy Colab (model, wheels, checkpoint)"),
        app.prefs.drive_enabled,
    )
    .size(16)
    .text_shaping(text::Shaping::Advanced);
    if drive_connected && idle {
        drive_toggle = drive_toggle.on_toggle(Message::DriveEnabled);
    }
    drive_col = drive_col.push(drive_toggle);

    drive_col = drive_col.push(
        row![
            field(
                app.tr("Thư mục gốc trên Drive"),
                input("Speeto", &app.drive_folder_input, Message::DriveFolderInput)
                    .on_submit(Message::SaveDriveFolder)
            ),
            command(
                app.tr("Lưu thư mục"),
                idle.then_some(Message::SaveDriveFolder),
                Button::Secondary,
            ),
        ]
        .spacing(10)
        .align_y(alignment::Vertical::Bottom),
    );

    let mut drive_actions = row![].spacing(8).align_y(alignment::Vertical::Center);
    if !rclone_installed {
        drive_actions = drive_actions.push(command(
            app.tr("Cài đặt rclone"),
            idle.then_some(Message::InstallRclone),
            Button::Secondary,
        ));
    }
    if !drive_connected {
        drive_actions = drive_actions.push(command(
            app.tr("Kết nối Google Drive"),
            idle.then_some(Message::ConnectGoogleDrive),
            Button::Primary,
        ));
    } else {
        drive_actions = drive_actions
            .push(command(
                app.tr("Nạp sẵn cache model lên Drive"),
                (idle && colab_authed_for_drive).then_some(Message::WarmDriveCache),
                Button::Primary,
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
    drive_col = drive_col.push(drive_actions);
    page = page.push(card(drive_col).padding(20).max_width(760));

    // Card 5: Media Tools
    let yt_ready = health.is_some_and(|h| h.yt_dlp) || tools.is_some_and(|t| t.yt_dlp_installed);
    let yt_detail = match tools.and_then(|t| t.yt_dlp_version.as_deref()) {
        Some(ver) if yt_ready => app.tr_args("Sẵn sàng · v{0}", &[&ver]),
        _ if yt_ready => app.tr("Sẵn sàng · Hỗ trợ tải video & playlist").to_string(),
        _ => app
            .tr("Chưa tìm thấy yt-dlp (đặt SPEETO_YT_DLP hoặc cài yt-dlp)")
            .to_string(),
    };
    let ffmpeg_ready = health.is_some_and(|h| h.ffmpeg && h.ffprobe)
        || tools.is_some_and(|t| t.ffmpeg_installed && t.ffprobe_installed);
    let ffmpeg_detail = match tools.and_then(|t| t.ffmpeg_version.as_deref()) {
        Some(ver) if ffmpeg_ready => app.tr_args("Sẵn sàng · v{0}", &[&ver]),
        _ if ffmpeg_ready => app.tr("Sẵn sàng").to_string(),
        _ => app
            .tr("Chưa tìm thấy FFmpeg / FFprobe trên máy")
            .to_string(),
    };
    let media_card = column![
        title(app.tr("Công cụ Media"), app.tr("Ứng dụng desktop · Iced")),
        horizontal_rule(1),
        row![
            column![
                bold("yt-dlp (YouTube)", 13, TEXT),
                label(yt_detail, 12, if yt_ready { ACCENT } else { AMBER }),
            ]
            .spacing(3)
            .width(Fill),
            command(
                if yt_ready {
                    app.tr("Cập nhật yt-dlp")
                } else {
                    app.tr("Cài đặt yt-dlp")
                },
                idle.then_some(Message::InstallYtDlp),
                if yt_ready {
                    Button::Secondary
                } else {
                    Button::Primary
                },
            ),
        ]
        .spacing(10)
        .align_y(alignment::Vertical::Center),
        horizontal_rule(1),
        row![
            column![
                bold("FFmpeg / FFprobe", 13, TEXT),
                label(ffmpeg_detail, 12, if ffmpeg_ready { ACCENT } else { AMBER }),
            ]
            .spacing(3)
            .width(Fill),
            command(
                if ffmpeg_ready {
                    app.tr("Cập nhật FFmpeg")
                } else {
                    app.tr("Tải FFmpeg / FFprobe")
                },
                idle.then_some(Message::InstallFfmpeg),
                if ffmpeg_ready {
                    Button::Secondary
                } else {
                    Button::Primary
                },
            ),
        ]
        .spacing(10)
        .align_y(alignment::Vertical::Center),
    ]
    .spacing(13);
    page = page.push(card(media_card).padding(20).max_width(760));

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
        let running = index == completed && job.status == Status::Running;
        let step_status = if done {
            app.tr("Đã lưu").to_string()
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
        details = details.push(
            card(
                row![
                    badge(
                        if done {
                            "✓".into()
                        } else {
                            (index + 1).to_string()
                        },
                        if done || running { ACCENT } else { MUTED },
                        if done || running { DARK_GREEN } else { LINE }
                    ),
                    bold(app.tr(step), 13, TEXT),
                    Space::with_width(Fill),
                    label(
                        step_status,
                        12,
                        if done || running { ACCENT } else { MUTED }
                    )
                ]
                .align_y(alignment::Vertical::Center)
                .spacing(9),
            )
            .padding(8),
        );
    }
    if let Some(message) = &job.message {
        details = details.push(notice(app.tr(message), false));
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
    // Burn-in preview trick: shrink the picture to free a black bar below it
    // and draw the active subtitle there, exactly like the exported MP4.
    // At 0% the captions overlay the picture instead.
    let bar_h = if app.captions {
        (height * app.pad_pct as f32 / 100.0).clamp(0.0, height - 60.0)
    } else {
        0.0
    };
    let media_h = (height - bar_h).max(60.0);
    let media: Ui<'a> =
        if let Some(video) = app.player.as_ref().and_then(|player| player.video.as_ref()) {
            container(
                VideoPlayer::new(video)
                    .on_new_frame(Message::Frame)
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
        let caption = localizer_core::export::subtitle_cues_with_max(job, app.max_line as usize)
            .into_iter()
            .find(|cue| (cue.start_ms..cue.end_ms).contains(&(app.position as u64)));
        let px = (app.font_size as f32 * media_h / 720.0)
            .round()
            .clamp(9.0, 30.0) as u16;
        let bar = container(
            label(caption.map(|cue| cue.text).unwrap_or_default(), px, TEXT)
                .align_x(alignment::Horizontal::Center),
        )
        .width(Fill)
        .height(bar_h)
        .center_x(Fill)
        .center_y(bar_h)
        .style(|_| painted(color!(0x000000), color!(0x000000), 0.0));
        column![media, bar].spacing(0).width(Fill).into()
    } else if app.captions {
        let caption = localizer_core::export::subtitle_cues_with_max(job, app.max_line as usize)
            .into_iter()
            .find(|cue| (cue.start_ms..cue.end_ms).contains(&(app.position as u64)));
        if let Some(caption) = caption {
            stack![
                media,
                container(
                    container(label(caption.text, 13, TEXT).align_x(alignment::Horizontal::Center))
                        .padding([7, 13])
                        .max_width(685)
                        .style(|_| painted(color!(0x14171e), LINE, 6.0))
                )
                .height(height)
                .center_x(Fill)
                .align_y(alignment::Vertical::Bottom)
                .padding(10)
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
            column![
                row![
                    label(app.tr("Dải đen"), 11, MUTED).width(52),
                    slider(0..=30u32, app.pad_pct, Message::PadRatio)
                        .step(1u32)
                        .width(Fill),
                    label(format!("{}%", app.pad_pct), 11, TEXT).width(40),
                    label(app.tr("Cỡ chữ"), 11, MUTED).width(48),
                    slider(12..=36u32, app.font_size, Message::FontSize)
                        .step(1u32)
                        .width(Fill),
                    label(format!("{}", app.font_size), 11, TEXT).width(30),
                ]
                .spacing(6)
                .align_y(alignment::Vertical::Center),
                row![
                    label(app.tr("Sub dài"), 11, MUTED).width(52),
                    slider(16..=60u32, app.max_line, Message::MaxLine)
                        .step(1u32)
                        .width(Fill),
                    label(format!("{}", app.max_line), 11, TEXT).width(40),
                ]
                .spacing(6)
                .align_y(alignment::Vertical::Center),
            ]
            .spacing(4),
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
                badge(
                    clock(seg.start_ms),
                    foreground,
                    if active { color!(0x40352a) } else { LINE }
                ),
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
        title(app.tr("Từ điển dự án"), app.tr(&job.settings.domain)),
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
                .height(285)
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
    let subtitle = format!(
        "{}  ·  {}{}",
        clock(job.media.duration_ms),
        language_pair(
            app,
            app.draft
                .as_ref()
                .map_or(&job.settings, |draft| &draft.settings)
        ),
        if state::is_sample(job) {
            app.tr("  ·  Dự án mẫu")
        } else {
            ""
        }
    );
    let mut header = row![
        badge("▣", ACCENT, DARK_GREEN),
        column![
            bold(&job.settings.title, 28, TEXT),
            row![status(app, job), label(subtitle, 12, MUTED)]
                .spacing(10)
                .align_y(alignment::Vertical::Center),
        ]
        .spacing(6)
        .width(Fill),
    ]
    .spacing(12)
    .align_y(alignment::Vertical::Center);
    if app.can_delete(job) {
        header = header.push(command(
            app.tr("✕  Xóa phiên"),
            (!app.busy).then_some(Message::RequestDelete(job.id.clone())),
            Button::Danger,
        ));
    }
    if matches!(job.status, Status::Review | Status::Completed) {
        if job.status == Status::Review && count_warnings(job) == 0 {
            header = header.push(command(
                app.tr("Hoàn tất rà soát"),
                (!app.busy).then_some(Message::Act(Action::Approve)),
                Button::Secondary,
            ));
        }
        header = header.push(action(
            app.tr("↓  Xuất kết quả"),
            Message::Export,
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
    column![
        row![
            action(
                app.tr("←  Dự án"),
                Message::Go(Page::Projects),
                Button::Flat
            ),
            label("›", 13, MUTED),
            label(&job.settings.title, 11, MUTED)
        ]
        .spacing(6)
        .align_y(alignment::Vertical::Center),
        header,
        contents
    ]
    .spacing(15)
    .into()
}

fn dialog<'a>(app: &'a App, modal: &'a Modal) -> Ui<'a> {
    let (name, description, body): (&str, &str, Ui<'a>) = match modal {
        Modal::Import {
            youtube_url,
            probing,
            playlist,
            selected_ids,
        } => {
            let yt_ready = app.health.as_ref().is_some_and(|health| health.yt_dlp);
            let mut body = column![
                container(
                    column![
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
                        command(
                            app.tr("Chọn tệp trên máy"),
                            (app.health.is_some() && !app.busy).then_some(Message::PickMedia),
                            Button::Primary
                        ),
                    ]
                    .spacing(8)
                    .align_x(alignment::Horizontal::Center),
                )
                .center_x(Fill)
                .width(Fill)
                .padding([16, 12])
                .style(|_| painted(DARK_GREEN, color!(0x445638), 9.0)),
                horizontal_rule(1),
                title(
                    app.tr("Nhập từ YouTube (video lẻ hoặc danh sách phát)"),
                    if yt_ready {
                        app.tr("Dán link video hoặc playlist YouTube để chọn và tải nối tiếp trong nền.")
                    } else {
                        app.tr("Cài yt-dlp trên máy để nhập video / danh sách phát từ YouTube.")
                    }
                ),
                row![
                    input(
                        "https://www.youtube.com/playlist?list=...",
                        youtube_url,
                        Message::YoutubeUrl
                    )
                    .width(Fill),
                    command(
                        if *probing {
                            app.tr("Đang đọc…")
                        } else {
                            app.tr("Lấy danh sách")
                        },
                        (yt_ready && !*probing && !app.busy && !youtube_url.trim().is_empty())
                            .then_some(Message::ProbeYoutube),
                        Button::Secondary
                    ),
                ]
                .spacing(8)
                .align_y(alignment::Vertical::Center),
            ]
            .spacing(12);

            if let Some(playlist) = playlist {
                let total = playlist.entries.len();
                let selected_count = selected_ids.len();
                let all_selected = selected_count == total && total > 0;
                body = body.push(
                    row![
                        title(
                            &playlist.title,
                            app.tr_args("Đã chọn {0} / {1} video", &[&selected_count, &total])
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
                                .text_shaping(text::Shaping::Advanced)                                .on_toggle(move |_| Message::ToggleYoutubeItem(id.clone()))
                                .width(Fill),
                                label(dur, 11, MUTED).wrapping(text::Wrapping::None),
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
                            app.tr_args("⬇  Tải & nhập {0} video", &[&selected_count]),
                            (selected_count > 0 && !app.busy)
                                .then_some(Message::StartYoutubeImport),
                            Button::Primary
                        )
                    ]
                    .spacing(8),
                );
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
        Modal::Help => (
            app.tr("Trợ giúp Speeto"),
            app.tr("Phím tắt và thao tác để rà soát một bài giảng."),
            column![
                label(app.tr("Ctrl + O  ·  Mở hộp thoại nhập media"), 13, TEXT),
                label(app.tr("Esc  ·  Đóng hộp thoại"), 13, TEXT),
                label(app.tr("F11  ·  Chuyển chế độ toàn màn hình"), 13, TEXT),
                label(app.tr("Alt + 1 / 2 / 3  ·  Chuyển lớp nội dung"), 13, TEXT),
                label(
                    app.tr("Chọn mốc thời gian hoặc cảnh báo để đi tới đoạn liên quan."),
                    12,
                    MUTED
                ),
                row![
                    Space::with_width(Fill),
                    command(
                        app.tr("Thiết lập nhanh"),
                        (!app.busy).then_some(Message::OpenOnboarding),
                        Button::Secondary
                    ),
                ]
            ]
            .spacing(12)
            .into(),
        ),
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
                    card(
                        column![bold(app.tr("Nguồn"), 12, TEXT), label(source, 12, MUTED)]
                            .spacing(6)
                    )
                    .padding(11),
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
                        command(
                            app.tr("✓  Lưu bản dịch"),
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
        Modal::Export { format, preview } => {
            let formats = [
                (ExportFormat::Srt, "SubRip"),
                (ExportFormat::Vtt, "WebVTT"),
                (ExportFormat::Markdown, "Markdown"),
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
            let mut body = column![].spacing(12);
            if let Some(job) = app.job() {
                let remaining = count_warnings(job);
                if remaining > 0 {
                    body = body.push(notice(
                        app.tr_args("Còn {0} cảnh báo chưa xử lý. Bạn vẫn có thể xuất tệp.", &[&remaining]),
                        false,
                    ));
                }
            }
            body = body.push(buttons);
            if let Some(preview) = preview {
                body = body.push(
                    card(
                        column![
                            bold(&preview.filename, 11, TEXT),
                            scrolled(label(&preview.content, 12, MUTED).width(Fill))
                                .width(Fill)
                                .height(220)
                        ]
                        .spacing(8),
                    )
                    .padding(10),
                );
            } else {
                body = body.push(label(app.tr("Đang tạo bản xem trước…"), 12, MUTED));
            }
            let mut video_card = column![
                bold(app.tr("Video ghép phụ đề (MP4)"), 12, TEXT),
                label(
                    app.tr("Đẩy phụ đề vào hình, xuất MP4 (H.264 + AAC)."),
                    11,
                    MUTED
                ),
                label(
                    app.tr("Bật CC dưới video để xem trước, kéo Dải đen, Cỡ chữ và Sub dài tại đó."),
                    11,
                    MUTED
                ),
            ]
            .spacing(8);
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
            video_card = video_card.push(command(
                app.tr("Xuất video MP4"),
                (!app.busy).then_some(Message::ExportVideo),
                Button::Primary,
            ));
            body = body.push(card(video_card).padding(10));
            body = body.push(
                row![
                    Space::with_width(Fill),
                    action(app.tr("Đóng"), Message::Close, Button::Secondary),
                    command(
                        app.tr("↓  Chọn thư mục và lưu"),
                        (preview.is_some() && !app.busy).then_some(Message::SaveExport),
                        Button::Primary
                    )
                ]
                .spacing(8),
            );
            (
                app.tr("Xuất kết quả"),
                app.tr("Chọn định dạng và kiểm tra nội dung trước khi lưu."),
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
            app.tr("Đăng nhập Google Colab"),
            app.tr("Trình duyệt đã được mở — hãy cấp quyền rồi dán mã xác thực vào đây."),
            column![
                card(
                    column![
                        label(url, 11, MUTED),
                        action(
                            app.tr("Mở lại trình duyệt"),
                            Message::OpenColabLoginUrl(url.clone()),
                            Button::Secondary
                        ),
                    ]
                    .spacing(8),
                )
                .padding(11),
                field(
                    app.tr("Mã xác thực Google"),
                    input(
                        app.tr("Dán mã xác thực từ trang Google…"),
                        code,
                        Message::ColabLoginCode,
                    )
                    .on_submit(Message::SubmitColabLogin)
                ),
                row![
                    Space::with_width(Fill),
                    command(
                        app.tr("Hủy"),
                        (!app.busy && app.tools_busy.is_none())
                            .then_some(Message::CancelColabLogin),
                        Button::Secondary
                    ),
                    command(
                        app.tr("✓  Xác nhận đăng nhập"),
                        (!app.busy && app.tools_busy.is_none() && !code.trim().is_empty())
                            .then_some(Message::SubmitColabLogin),
                        Button::Primary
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
            let yt_ready =
                health.is_some_and(|h| h.yt_dlp) || tools.is_some_and(|t| t.yt_dlp_installed);
            let colab_installed =
                health.is_some_and(|h| h.colab_cli) || tools.is_some_and(|t| t.colab.installed);
            let colab_logged_in = tools.is_some_and(|t| t.colab.authenticated);
            let colab_email = tools.and_then(|t| t.colab.email.as_deref());
            let hf_configured = tools.is_some_and(|t| t.hf.configured);
            let hf_username = tools.and_then(|t| t.hf.username.as_deref());
            let drive_connected = tools.is_some_and(|t| t.drive.connected);

            let ffmpeg_row = row![
                column![
                    bold("FFmpeg / FFprobe", 12, TEXT),
                    label(
                        if ffmpeg_ready {
                            app.tr("Sẵn sàng")
                        } else {
                            app.tr("Chưa cài đặt")
                        },
                        11,
                        if ffmpeg_ready { ACCENT } else { AMBER },
                    ),
                ]
                .spacing(2)
                .width(Fill),
                command(
                    if ffmpeg_ready {
                        app.tr("Cập nhật FFmpeg")
                    } else {
                        app.tr("Tải FFmpeg / FFprobe")
                    },
                    idle.then_some(Message::InstallFfmpeg),
                    if ffmpeg_ready {
                        Button::Secondary
                    } else {
                        Button::Primary
                    },
                ),
            ]
            .spacing(10)
            .align_y(alignment::Vertical::Center);

            let yt_row = row![
                column![
                    bold("yt-dlp (YouTube)", 12, TEXT),
                    label(
                        if yt_ready {
                            app.tr("Sẵn sàng")
                        } else {
                            app.tr("Chưa cài đặt")
                        },
                        11,
                        if yt_ready { ACCENT } else { AMBER },
                    ),
                ]
                .spacing(2)
                .width(Fill),
                command(
                    if yt_ready {
                        app.tr("Cập nhật yt-dlp")
                    } else {
                        app.tr("Cài đặt yt-dlp")
                    },
                    idle.then_some(Message::InstallYtDlp),
                    if yt_ready {
                        Button::Secondary
                    } else {
                        Button::Primary
                    },
                ),
            ]
            .spacing(10)
            .align_y(alignment::Vertical::Center);

            let colab_body: Ui<'_> = if cfg!(target_os = "windows") {
                label(
                    app.tr("Google Colab CLI hiện chỉ hỗ trợ Linux và macOS."),
                    12,
                    MUTED,
                )
                .into()
            } else if !colab_installed {
                row![
                    label(app.tr("Chưa cài đặt"), 12, AMBER),
                    Space::with_width(Fill),
                    command(
                        app.tr("Cài đặt Colab CLI"),
                        idle.then_some(Message::InstallColab),
                        Button::Primary,
                    ),
                ]
                .align_y(alignment::Vertical::Center)
                .into()
            } else if !colab_logged_in {
                row![
                    label(app.tr("Đã cài · Chưa đăng nhập Google"), 12, AMBER),
                    Space::with_width(Fill),
                    command(
                        app.tr("Đăng nhập Google"),
                        idle.then_some(Message::StartColabLogin),
                        Button::Primary,
                    ),
                ]
                .align_y(alignment::Vertical::Center)
                .into()
            } else {
                let text = match colab_email {
                    Some(email) => app.tr_args("Đã đăng nhập · {0}", &[&email]),
                    None => app.tr("Sẵn sàng").to_string(),
                };
                label(text, 12, ACCENT).into()
            };

            let hf_text = match (hf_configured, hf_username) {
                (true, Some(user)) => app.tr_args("Đã cấu hình · @{0}", &[&user]),
                (true, None) => app.tr("Đã cấu hình").to_string(),
                (false, _) => app.tr("Chưa cấu hình (cần cho Gemma 4)").to_string(),
            };

            let body = column![
                card(
                    column![
                        bold(app.tr("1. Công cụ Media (FFmpeg & yt-dlp)"), 13, TEXT),
                        horizontal_rule(1),
                        ffmpeg_row,
                        yt_row,
                    ]
                    .spacing(10),
                )
                .padding(14),
                card(
                    column![
                        bold(app.tr("2. Google Colab CLI & Tài khoản Google"), 13, TEXT),
                        colab_body,
                    ]
                    .spacing(8),
                )
                .padding(14),
                card(
                    row![
                        column![
                            bold(app.tr("3. Hugging Face Token (Gemma 4)"), 13, TEXT),
                            label(hf_text, 12, if hf_configured { ACCENT } else { AMBER }),
                        ]
                        .spacing(3)
                        .width(Fill),
                        command(
                            app.tr("Mở Cài đặt"),
                            idle.then_some(Message::OnboardingGoSettings),
                            Button::Secondary,
                        ),
                    ]
                    .spacing(10)
                    .align_y(alignment::Vertical::Center),
                )
                .padding(14),
                card(
                    row![
                        column![
                            bold(app.tr("4. Bộ nhớ đệm Google Drive (tùy chọn)"), 13, TEXT),
                            label(
                                if drive_connected {
                                    app.tr("Đã kết nối · Google Drive")
                                } else {
                                    app.tr("Lưu mô hình lên Drive để tăng tốc Colab")
                                },
                                12,
                                if drive_connected { ACCENT } else { MUTED },
                            ),
                        ]
                        .spacing(3)
                        .width(Fill),
                        command(
                            if drive_connected {
                                app.tr("Đã kết nối")
                            } else {
                                app.tr("Kết nối Google Drive")
                            },
                            (idle && !drive_connected).then_some(Message::ConnectGoogleDrive),
                            if drive_connected {
                                Button::Secondary
                            } else {
                                Button::Primary
                            },
                        ),
                    ]
                    .spacing(10)
                    .align_y(alignment::Vertical::Center),
                )
                .padding(14),
                row![
                    command(
                        app.tr("Mở Cài đặt"),
                        idle.then_some(Message::OnboardingGoSettings),
                        Button::Flat,
                    ),
                    Space::with_width(Fill),
                    command(
                        app.tr("Không hiện lại"),
                        idle.then_some(Message::DismissOnboarding(true)),
                        Button::Secondary,
                    ),
                    command(
                        app.tr("Bắt đầu dùng"),
                        idle.then_some(Message::DismissOnboarding(false)),
                        Button::Primary,
                    ),
                ]
                .spacing(8)
                .align_y(alignment::Vertical::Center),
            ]
            .spacing(12);

            (
                app.tr("Thiết lập ban đầu"),
                app.tr("Kiểm tra và cài đặt nhanh các công cụ cần thiết ngay trong Speeto."),
                body.into(),
            )
        }
    };
    let mut content = column![
        row![
            title(name, description),
            Space::with_width(Fill),
            command("×", (!app.busy).then_some(Message::Close), Button::Flat)
        ]
        .align_y(alignment::Vertical::Center),
        body
    ]
    .spacing(15);
    if matches!(modal, Modal::Onboarding | Modal::ColabLogin { .. }) {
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
                Modal::Editor { .. }
                    | Modal::Export { .. }
                    | Modal::Import { .. }
                    | Modal::Batch(_)
                    | Modal::ColabLogin { .. }
                    | Modal::Onboarding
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
    if let Some(running) = app.running_job().filter(|running| {
        app.page != Page::Detail || app.selected.as_deref() != Some(running.id.as_str())
    }) {
        main = main.push(background_bar(app, running));
    }
    main = main.push(scrolled(container(content).padding([20, 27]).width(Fill)).height(Fill));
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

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
                "Framewise".into(),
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
    button(bold(
        title,
        12,
        match kind {
            Button::Primary => color!(0x202a11),
            Button::Selected => ACCENT,
            Button::Danger => BAD,
            Button::Flat => MUTED,
            Button::Secondary => TEXT,
        },
    ))
    .padding([9, 12])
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
    container(bold(content, 10, fg))
        .padding([4, 7])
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

fn status(job: &Job) -> Ui<'static> {
    let (name, color, background) = match job.status {
        Status::Draft => ("Bản nháp", MUTED, color!(0x2b2d34)),
        Status::Running => ("Đang xử lý", ACCENT, DARK_GREEN),
        Status::Paused => ("Đã tạm dừng", AMBER, DARK_AMBER),
        Status::Interrupted => ("Bị gián đoạn", AMBER, DARK_AMBER),
        Status::Review => ("Cần rà soát", AMBER, DARK_AMBER),
        Status::Completed => ("Đã hoàn tất", ACCENT, DARK_GREEN),
        Status::Cancelling => ("Đang xác minh dừng", AMBER, DARK_AMBER),
        Status::Cancelled => ("Đã hủy", BAD, DARK_BAD),
        Status::Failed => ("Xử lý lỗi", BAD, DARK_BAD),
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
        (Page::Projects, "▤  Dự án"),
        (Page::Queue, "☷  Hàng đợi"),
        (Page::Glossary, "◇  Từ điển"),
        (Page::Settings, "⚙  Cài đặt"),
    ];
    let mut rail = column![
        row![
            image(image::Handle::from_bytes(
                include_bytes!("../../../assets/icon.png").as_slice()
            ))
            .width(37)
            .height(37),
            column![
                bold("framewise", 22, TEXT),
                label("Video Localizer", 10, MUTED)
            ]
        ]
        .spacing(10)
        .align_y(alignment::Vertical::Center),
        Space::with_height(14),
        action("＋  Nhập video", Message::Import, Button::Primary).width(Fill),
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
            .push(label("DỰ ÁN GẦN ĐÂY", 10, MUTED));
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
        .push(action("⊙  Trợ giúp", Message::Help, Button::Flat))
        .push(
            card(
                column![
                    bold("Lưu trữ cục bộ", 11, TEXT),
                    label("●  Hoạt động", 10, ACCENT)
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
    items = items
        .push(bold("Không gian làm việc", 12, TEXT))
        .push(Space::with_width(Fill))
        .push(action(
            "◇  Colab mô phỏng",
            Message::Go(Page::Settings),
            Button::Secondary,
        ))
        .push(action("?", Message::Help, Button::Flat));
    container(items)
        .width(Fill)
        .padding([12, 24])
        .style(|_| painted(RAIL, LINE, 0.0))
        .into()
}

fn heading<'a>(name: &'a str, description: &'a str) -> Column<'a, Message> {
    column![bold(name, 35, TEXT), label(description, 12, MUTED)].spacing(6)
}

fn project_list(app: &App, queue: bool) -> Ui<'_> {
    let mut body = column![
        row![
            if queue {
                heading(
                    "Hàng đợi",
                    "Theo dõi tiến độ, checkpoint và phiên cần xác minh.",
                )
            } else {
                heading("Dự án", "Mở tác vụ đã lưu hoặc nhập một bài giảng mới.")
            },
            Space::with_width(Fill),
            action("＋ Nhập video", Message::Import, Button::Primary)
        ]
        .align_y(alignment::Vertical::Center),
        input("Tìm dự án…", &app.search, Message::Search).width(320),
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
            job.settings.title, job.settings.domain, job.media.file_name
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
            badge("▣  Media", ACCENT, DARK_GREEN)
        };
        body = body.push(
            card(
                row![
                    thumbnail,
                    title(
                        &job.settings.title,
                        format!("{} · {}", job.media.file_name, clock(job.media.duration_ms))
                    ),
                    Space::with_width(Fill),
                    status(job),
                    action("Mở ↗", Message::Open(job.id.clone()), Button::Secondary)
                ]
                .spacing(12)
                .align_y(alignment::Vertical::Center),
            )
            .padding(13),
        );
    }
    if !visible {
        body = body.push(
            card(title(
                if queue {
                    "Hàng đợi đang trống"
                } else {
                    "Không tìm thấy dự án"
                },
                "Nhập một tệp media hoặc tìm theo tên khác.",
            ))
            .padding(24),
        );
    }
    body.into()
}

fn glossary(app: &App) -> Ui<'_> {
    let query = app.search.trim().to_lowercase();
    let mut list = column![
        heading("Từ điển", "Thuật ngữ và cách dịch được lưu theo dự án."),
        input("Tìm thuật ngữ…", &app.search, Message::Search).width(320),
    ]
    .spacing(14);
    let mut found = false;
    for job in &app.jobs {
        for line in job.settings.glossary.lines() {
            let Some((term, definition)) = line
                .split_once('→')
                .or_else(|| line.split_once(" => "))
                .or_else(|| line.split_once(" = "))
            else {
                continue;
            };
            if !format!("{line} {}", job.settings.domain)
                .to_lowercase()
                .contains(&query)
            {
                continue;
            }
            found = true;
            list = list.push(
                card(
                    row![
                        title(term.trim(), &job.settings.domain),
                        Space::with_width(Fill),
                        bold(definition.trim(), 13, ACCENT),
                        action("Mở dự án", Message::Open(job.id.clone()), Button::Secondary),
                    ]
                    .spacing(12)
                    .align_y(alignment::Vertical::Center),
                )
                .padding(12),
            );
        }
    }
    if !found {
        list = list.push(
            card(title(
                "Chưa tìm thấy thuật ngữ",
                "Thêm thuật ngữ trong phần thiết lập bài giảng.",
            ))
            .padding(24),
        );
    }
    list.into()
}

fn settings(app: &App) -> Ui<'_> {
    let health = app.health.as_ref();
    let mut values = column![title("Trạng thái thiết lập", "Ứng dụng desktop · Iced")].spacing(15);
    for (name, detail, ready) in [
        (
            "FFmpeg / FFprobe",
            if health.is_some_and(|health| health.ffmpeg && health.ffprobe) {
                "Sẵn sàng"
            } else {
                "Kiểm tra đường dẫn executable trong hướng dẫn"
            },
            health.is_some_and(|health| health.ffmpeg && health.ffprobe),
        ),
        ("Google Colab", "Mô phỏng · 0 CU", true),
        ("Google Drive", "Đã tắt", true),
        ("Ngôn ngữ", "Tiếng Anh → Tiếng Việt", true),
    ] {
        values = values.push(horizontal_rule(1)).push(row![
            bold(name, 13, TEXT),
            Space::with_width(Fill),
            label(detail, 12, if ready { ACCENT } else { AMBER })
        ]);
    }
    column![
        row![
            heading(
                "Cài đặt",
                "Kiểm tra công cụ, quyền riêng tư và chế độ xử lý."
            ),
            Space::with_width(Fill),
            action("Kiểm tra lại", Message::Health, Button::Secondary)
        ]
        .align_y(alignment::Vertical::Center),
        card(values).padding(20).max_width(760)
    ]
    .spacing(17)
    .into()
}

fn media_details(job: &Job) -> Ui<'_> {
    let values = column![
        title("Tệp nguồn", &job.media.file_name),
        horizontal_rule(1),
        row![
            label("Thời lượng", 12, MUTED),
            Space::with_width(Fill),
            bold(clock(job.media.duration_ms), 12, TEXT)
        ],
        row![
            label("Track âm thanh", 12, MUTED),
            Space::with_width(Fill),
            bold(job.media.audio_tracks.to_string(), 12, TEXT)
        ],
        row![
            label("Phụ đề đã kiểm tra", 12, MUTED),
            Space::with_width(Fill),
            bold(job.tracks.len().to_string(), 12, TEXT)
        ],
        label(
            if job.prepared {
                "●  Âm thanh đã lưu trên thiết bị"
            } else {
                "Trích âm thanh trước khi bắt đầu xử lý."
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
                    "✓  Thiết lập bài giảng"
                } else {
                    "1  Thiết lập bài giảng"
                },
                ACCENT,
                DARK_GREEN
            ),
            badge(
                "2  Xác nhận và chạy",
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
    if draft.confirm {
        form = form
            .push(title(
                "Xác nhận trước khi chạy",
                "Kiểm tra dữ liệu và giới hạn của tác vụ này.",
            ))
            .push(notice(
                "Chế độ mô phỏng giữ dữ liệu trên máy. Mức sử dụng của tác vụ là 0 CU.",
                false,
            ))
            .push(title(
                "Dữ liệu dự kiến của luồng Colab",
                if track.is_some() {
                    "Phụ đề đã chọn và ngữ cảnh dự án"
                } else {
                    "Âm thanh trích xuất và ngữ cảnh dự án"
                },
            ))
            .push(title(
                "Google Drive đã tắt",
                "Video gốc và checkpoint được giữ cục bộ.",
            ))
            .push(title(
                "Chi phí Colab thật",
                "Chưa có ước tính cho môi trường thực.",
            ))
            .push(
                row![
                    field(
                        "Giới hạn thời gian (phút)",
                        input("1–180", &draft.minutes, |value| Message::Field(
                            DraftField::Minutes(value)
                        ))
                    ),
                    field(
                        "Ngân sách dự kiến (CU)",
                        input("0–100", &draft.budget, |value| Message::Field(
                            DraftField::Budget(value)
                        ))
                    ),
                ]
                .spacing(11),
            );
        if restricted {
            form = form.push(notice(
                "Dữ liệu hạn chế cần model chạy tại máy. Luồng này dùng mô phỏng Colab.",
                true,
            ));
        }
        form = form
            .push(
                checkbox(
                    "Tôi đồng ý chạy tác vụ mô phỏng với cấu hình trên.",
                    settings.simulated_consent,
                )
                .size(17)
                .on_toggle(|value| Message::Field(DraftField::Consent(value))),
            )
            .push(
                row![
                    Space::with_width(Fill),
                    action("Quay lại", Message::Back, Button::Secondary),
                    command(
                        "Chạy mô phỏng →",
                        (valid && !app.busy && !restricted && settings.simulated_consent)
                            .then_some(Message::Start),
                        Button::Primary
                    )
                ]
                .spacing(8),
            );
    } else {
        let domain = state::DOMAINS
            .into_iter()
            .find(|value| *value == settings.domain);
        let audience = state::AUDIENCES
            .into_iter()
            .find(|value| *value == settings.audience);
        let privacy_options = [
            "Công khai",
            "Nội bộ",
            "Bảo mật",
            "Hạn chế · chỉ xử lý cục bộ",
        ];
        let privacy = match settings.privacy {
            Privacy::Public => 0,
            Privacy::Internal => 1,
            Privacy::Confidential => 2,
            Privacy::Restricted => 3,
        };
        let mut tracks = vec![Track {
            id: None,
            title: "Dùng nhận dạng âm thanh".into(),
        }];
        tracks.extend(job.tracks.iter().map(|track| Track {
            id: Some(track.id.clone()),
            title: format!("{} · {} đoạn", track.label, track.cue_count),
        }));
        let selected = tracks
            .iter()
            .find(|track| track.id == settings.subtitle_id)
            .cloned();
        form = form
            .push(title(
                "Thiết lập bài giảng",
                "Chọn ngữ cảnh và người học để định hướng bản dịch.",
            ))
            .push(field(
                "Tên dự án",
                input("", &settings.title, |value| {
                    Message::Field(DraftField::Title(value))
                }),
            ))
            .push(
                row![
                    field(
                        "Chủ đề",
                        pick_list(state::DOMAINS, domain, |value| Message::Field(
                            DraftField::Domain(value.into())
                        ))
                        .width(Fill)
                        .text_size(12)
                        .style(select_style)
                        .menu_style(menu_style)
                    ),
                    field(
                        "Đối tượng học",
                        pick_list(state::AUDIENCES, audience, |value| Message::Field(
                            DraftField::Audience(value.into())
                        ))
                        .width(Fill)
                        .text_size(12)
                        .style(select_style)
                        .menu_style(menu_style)
                    ),
                ]
                .spacing(11),
            )
            .push(field(
                "Chất lượng xử lý",
                row![
                    action(
                        "Tiết kiệm",
                        Message::Field(DraftField::Profile(Profile::Economy)),
                        if matches!(settings.profile, Profile::Economy) {
                            Button::Selected
                        } else {
                            Button::Secondary
                        }
                    ),
                    action(
                        "Cân bằng",
                        Message::Field(DraftField::Profile(Profile::Balanced)),
                        if matches!(settings.profile, Profile::Balanced) {
                            Button::Selected
                        } else {
                            Button::Secondary
                        }
                    ),
                    action(
                        "Chuyên sâu",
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
                "Phân loại dữ liệu",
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
                .menu_style(menu_style)
                .width(Fill),
            ))
            .push(
                row![
                    title("Phụ đề tiếng Anh", "Kiểm tra mẫu trước khi tái sử dụng."),
                    Space::with_width(Fill),
                    command(
                        "+ Thêm SRT/VTT",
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
                .menu_style(menu_style),
            );
        if let Some(track) = track {
            let mut sample = column![bold(
                format!("Độ phủ theo thời gian · {}%", track.coverage),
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
        form = form.push(action(
            "⌄  Từ điển và tùy chọn mô phỏng",
            Message::Advanced,
            Button::Flat,
        ));
        if draft.advanced {
            let scenarios = [
                "Chạy đến bước rà soát",
                "Mất kết nối sau checkpoint",
                "Chờ xác minh phiên đã dừng",
            ];
            let choice = [Scenario::Normal, Scenario::Disconnect, Scenario::Cleanup];
            let index = choice
                .iter()
                .position(|value| *value == settings.scenario)
                .unwrap_or_default();
            form = form
                .push(field(
                    "Từ điển dự án",
                    text_editor(&draft.glossary)
                        .placeholder("centripetal force → lực hướng tâm")
                        .height(90)
                        .padding(9)
                        .size(12)
                        .on_action(Message::GlossaryEdit),
                ))
                .push(field(
                    "Kịch bản mô phỏng",
                    pick_list(scenarios, Some(scenarios[index]), move |value| {
                        let index = scenarios
                            .iter()
                            .position(|option| *option == value)
                            .unwrap_or_default();
                        Message::Field(DraftField::Scenario(choice[index]))
                    })
                    .text_size(12)
                    .style(select_style)
                    .menu_style(menu_style)
                    .width(Fill),
                ));
        }
        form = form.push(row![
            Space::with_width(Fill),
            command(
                if app.busy {
                    "Đang chuẩn bị…"
                } else {
                    "Chuẩn bị và tiếp tục →"
                },
                (valid && !app.busy).then_some(Message::Prepare),
                Button::Primary
            )
        ]);
    }
    let main = card(form).padding(20);
    if app.size.width >= 1180.0 {
        row![main, container(media_details(job)).width(310)]
            .spacing(17)
            .into()
    } else {
        column![main, media_details(job)].spacing(14).into()
    }
}

fn processing<'a>(app: &'a App, job: &'a Job) -> Ui<'a> {
    let completed = job.completed_steps.min(state::STEPS.len());
    let mut details = column![
        title(
            "Tiến độ xử lý",
            format!("Đã lưu {completed} / {} bước", state::STEPS.len())
        ),
        progress_bar(0.0..=state::STEPS.len() as f32, completed as f32).height(8),
    ]
    .spacing(9);
    for (index, step) in state::STEPS.iter().enumerate() {
        let done = index < completed;
        let running = index == completed && job.status == Status::Running;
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
                    bold(*step, 13, TEXT),
                    Space::with_width(Fill),
                    label(
                        if done {
                            "Đã lưu"
                        } else if running {
                            "Đang chạy"
                        } else {
                            "Chờ xử lý"
                        },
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
        details = details.push(notice(message, false));
    }
    let mut controls = row![Space::with_width(Fill)].spacing(8);
    if job.cleanup == Cleanup::Pending {
        controls = controls.push(command(
            "Xác minh phiên đã dừng",
            (!app.busy).then_some(Message::Act(Action::Reconcile)),
            Button::Primary,
        ));
    } else if matches!(job.status, Status::Interrupted | Status::Paused) {
        controls = controls.push(command(
            "Tiếp tục từ checkpoint",
            (!app.busy).then_some(Message::Act(Action::Resume)),
            Button::Primary,
        ));
    } else if job.status == Status::Running {
        controls = controls.push(command(
            "Tạm dừng",
            (!app.busy).then_some(Message::Act(Action::Pause)),
            Button::Secondary,
        ));
    }
    if matches!(
        job.status,
        Status::Running | Status::Paused | Status::Interrupted
    ) {
        controls = controls.push(command(
            "Hủy tác vụ",
            (!app.busy).then_some(Message::Cancel),
            Button::Secondary,
        ));
    }
    let summary = card(
        column![
            title(
                "Đã lưu trên thiết bị",
                completed
                    .checked_sub(1)
                    .map(|index| format!("Đã lưu đến bước {completed} · {}", state::STEPS[index]))
                    .unwrap_or_else(|| "Chưa có checkpoint.".into())
            ),
            horizontal_rule(1),
            label("Phiên xử lý · Colab mô phỏng", 12, TEXT),
            label("CU đã dùng · 0 CU", 12, ACCENT),
            label(
                format!(
                    "Giới hạn · {} phút / {} CU",
                    job.settings.max_minutes, job.settings.max_cu
                ),
                12,
                MUTED
            ),
            label("Google Drive đã tắt", 12, MUTED)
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
    let media: Ui<'a> =
        if let Some(video) = app.player.as_ref().and_then(|player| player.video.as_ref()) {
            container(
                VideoPlayer::new(video)
                    .on_new_frame(Message::Frame)
                    .on_end_of_stream(Message::Ended)
                    .on_error(|error| Message::PlaybackError(error.to_string())),
            )
            .center_x(Fill)
            .center_y(height)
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
                    .height(height)
                    .content_fit(ContentFit::Cover),
                container(intro)
                    .padding([24, 42])
                    .width(Fill)
                    .height(height)
                    .align_y(alignment::Vertical::Center),
                container(command(
                    if app.loading_player {
                        "Đang mở…"
                    } else {
                        "▶  Phát video mẫu"
                    },
                    (!app.loading_player).then_some(Message::Play),
                    Button::Secondary
                ))
                .center_x(Fill)
                .center_y(height)
                .padding([0, 28])
                .align_x(alignment::Horizontal::Right),
                container(badge("●  NGUỒN · EN", ACCENT, color!(0x182130)))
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
                        if job.media.video {
                            "Video nguồn · EN"
                        } else {
                            "Track âm thanh · EN"
                        },
                        12,
                        MUTED
                    ),
                    command(
                        if app.loading_player {
                            "Đang mở…"
                        } else {
                            "▶  Phát"
                        },
                        (!app.loading_player).then_some(Message::Play),
                        Button::Secondary
                    ),
                ]
                .align_x(alignment::Horizontal::Center)
                .spacing(10),
            )
            .center_x(Fill)
            .center_y(height)
            .style(|_| painted(color!(0x11151d), LINE, 0.0))
            .into()
        };
    let video_with_caption: Ui<'a> = if app.captions {
        let caption = job
            .segments
            .iter()
            .find(|seg| (seg.start_ms..seg.end_ms).contains(&(app.position as u64)));
        if let Some(caption) = caption {
            stack![
                media,
                container(
                    container(label(translation(caption), 13, TEXT))
                        .padding([7, 11])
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
                "Bật tiếng"
            } else {
                "Tắt tiếng"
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
                "Thu nhỏ"
            } else {
                "Toàn màn hình"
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
                    format!("NGUỒN TIẾNG ANH · {}", clock(seg.start_ms)),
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
            title("Kiểm tra chất lượng", "Đối chiếu với nội dung gốc"),
            Space::with_width(Fill),
            badge(warnings.to_string(), AMBER, DARK_AMBER)
        ],
        row![
            label("Đã rà soát", 11, MUTED),
            Space::with_width(Fill),
            bold(format!("{reviewed} / {}", job.findings.len()), 11, TEXT)
        ],
        progress_bar(0.0..=job.findings.len().max(1) as f32, reviewed as f32).height(5),
        row![
            action(
                format!("Cần xử lý  {warnings}"),
                Message::Resolved(false),
                if app.resolved {
                    Button::Flat
                } else {
                    Button::Secondary
                }
            ),
            action(
                "Tất cả",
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
                    bold(&finding.title, 12, TEXT)
                ]
                .spacing(7),
                label(&finding.detail, 11, MUTED),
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
        qa = qa.push(notice("Đã xử lý tất cả cảnh báo.", false));
    }
    let mut glossary = column![
        title("Từ điển dự án", &job.settings.domain),
        horizontal_rule(1)
    ]
    .spacing(9);
    for line in job.settings.glossary.lines().take(4) {
        glossary = glossary.push(label(line, 11, ACCENT));
    }
    if job.settings.glossary.trim().is_empty() {
        glossary = glossary.push(label("Chưa có thuật ngữ.", 11, MUTED));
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
            copy = copy.push(label(format!("EN · {}", segment.source), 11, MUTED));
        }
        if app.layer == Layer::Rewrite {
            if let Some(addition) = &segment.addition {
                copy = copy.push(
                    container(
                        column![
                            bold("Giải thích bổ sung", 11, color!(0xd3bbf5)),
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
                actions = actions.push(badge("Đã chỉnh sửa", ACCENT, DARK_GREEN));
            }
            if let Some(finding) = finding {
                actions = actions.push(badge(
                    if segment.reviewed {
                        "Đã rà soát"
                    } else {
                        &finding.title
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
                "Sửa bản dịch",
                (!app.busy).then_some(Message::Edit),
                Button::Flat,
            ));
            if finding.is_some() {
                actions = actions.push(command(
                    if segment.reviewed {
                        "Mở lại cảnh báo"
                    } else {
                        "✓  Đã rà soát"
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
        records = records.push(label("Không tìm thấy đoạn phù hợp.", 12, MUTED));
    }
    let tabs = [
        (Layer::Source, "EN  Transcript"),
        (Layer::Translation, "VI  Bản dịch sát nghĩa"),
        (Layer::Rewrite, "◇  Bài giảng biên tập"),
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
                    "Nội dung bài giảng",
                    format!("{} đoạn theo dòng thời gian", job.segments.len())
                ),
                Space::with_width(Fill),
                input("Tìm đoạn…", &app.review_search, Message::ReviewSearch).width(146)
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
                notice("Đang xác minh Colab đã dừng.", false),
                command(
                    "Xác minh phiên",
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

fn detail<'a>(app: &'a App, job: &'a Job) -> Ui<'a> {
    let subtitle = format!(
        "{}  ·  Tiếng Anh → Tiếng Việt{}",
        clock(job.media.duration_ms),
        if state::is_sample(job) {
            "  ·  Dự án mẫu"
        } else {
            ""
        }
    );
    let mut header = row![
        badge("▣", ACCENT, DARK_GREEN),
        column![
            row![bold(&job.settings.title, 35, TEXT), status(job)]
                .spacing(10)
                .align_y(alignment::Vertical::Center),
            label(subtitle, 12, MUTED)
        ]
        .spacing(5),
        Space::with_width(Fill)
    ]
    .spacing(10)
    .align_y(alignment::Vertical::Center);
    if matches!(job.status, Status::Review | Status::Completed) {
        if job.status == Status::Review && count_warnings(job) == 0 {
            header = header.push(command(
                "Hoàn tất rà soát",
                (!app.busy).then_some(Message::Act(Action::Approve)),
                Button::Secondary,
            ));
        }
        header = header.push(action("↓  Xuất kết quả", Message::Export, Button::Primary));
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
            action("←  Dự án", Message::Go(Page::Projects), Button::Flat),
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
        Modal::Import => (
            "Nhập video hoặc âm thanh",
            "Chọn tệp nguồn để tạo tác vụ bản địa hóa.",
            container(
                column![
                    bold("↑", 28, ACCENT),
                    bold(
                        if app.busy {
                            "Đang đọc tệp…"
                        } else {
                            "Kéo và thả tệp tại đây"
                        },
                        16,
                        TEXT
                    ),
                    label("MP4, MOV, MKV, WebM, MP3, WAV và FLAC", 11, MUTED),
                    command(
                        "Chọn tệp trên máy",
                        (app.health.is_some() && !app.busy).then_some(Message::PickMedia),
                        Button::Primary
                    ),
                    label("Tệp gốc được giữ trên thiết bị.", 11, MUTED)
                ]
                .spacing(9)
                .align_x(alignment::Horizontal::Center),
            )
            .center_x(Fill)
            .padding([22, 10])
            .style(|_| painted(DARK_GREEN, color!(0x445638), 9.0))
            .into(),
        ),
        Modal::Help => (
            "Trợ giúp Framewise",
            "Phím tắt và thao tác để rà soát một bài giảng.",
            column![
                label("Ctrl + O  ·  Mở hộp thoại nhập media", 13, TEXT),
                label("Esc  ·  Đóng hộp thoại", 13, TEXT),
                label("F11  ·  Chuyển chế độ toàn màn hình", 13, TEXT),
                label("Alt + 1 / 2 / 3  ·  Chuyển lớp nội dung", 13, TEXT),
                label(
                    "Chọn mốc thời gian hoặc cảnh báo để đi tới đoạn liên quan.",
                    12,
                    MUTED
                )
            ]
            .spacing(12)
            .into(),
        ),
        Modal::Cancel => (
            "Hủy tác vụ?",
            "Checkpoint đã lưu vẫn nằm trong tác vụ này.",
            row![
                Space::with_width(Fill),
                action("Quay lại", Message::Close, Button::Secondary),
                action("Hủy tác vụ", Message::Act(Action::Cancel), Button::Danger)
            ]
            .spacing(9)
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
                "Chỉnh sửa bản dịch",
                "Nội dung nguồn và bản dịch mô phỏng được lưu riêng.",
                column![
                    card(
                        column![bold("Nguồn tiếng Anh", 12, TEXT), label(source, 12, MUTED)]
                            .spacing(6)
                    )
                    .padding(11),
                    field(
                        "Bản dịch tiếng Việt",
                        text_editor(translation)
                            .height(135)
                            .padding(10)
                            .size(13)
                            .on_action(Message::EditText)
                    ),
                    checkbox("Đánh dấu đoạn này đã rà soát", *reviewed)
                        .on_toggle(Message::EditVerified),
                    row![
                        Space::with_width(Fill),
                        action("Đóng", Message::Close, Button::Secondary),
                        command(
                            "✓  Lưu bản dịch",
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
                (ExportFormat::Narration, "Kịch bản"),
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
                    body = body.push(notice(format!("Còn {remaining} cảnh báo chưa xử lý. Bạn vẫn có thể xuất tệp mô phỏng."), false));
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
                body = body.push(label("Đang tạo bản xem trước…", 12, MUTED));
            }
            body = body.push(
                row![
                    Space::with_width(Fill),
                    action("Đóng", Message::Close, Button::Secondary),
                    command(
                        "↓  Chọn thư mục và lưu",
                        (preview.is_some() && !app.busy).then_some(Message::SaveExport),
                        Button::Primary
                    )
                ]
                .spacing(8),
            );
            (
                "Xuất kết quả",
                "Chọn định dạng và kiểm tra nội dung trước khi lưu.",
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
    if let Some((message, error)) = &app.notice {
        content = content.push(notice(message, *error));
    }
    let sheet = card(content)
        .max_width(
            if matches!(modal, Modal::Editor { .. } | Modal::Export { .. }) {
                645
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
        label("Đang mở không gian làm việc…", 14, MUTED).into()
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
                    notice(message, *error),
                    action("×", Message::Close, Button::Flat)
                ]
                .spacing(7),
            );
        }
    }
    content = content.push(page);
    let main = column![
        topbar(app),
        scrolled(container(content).padding([20, 27]).width(Fill)).height(Fill)
    ]
    .width(Fill);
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

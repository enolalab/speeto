#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod i18n;
mod icons;
mod playback;
mod state;
mod view;

use iced::window;
use iced::{Font, Size};
use state::App;

fn main() -> iced::Result {
    iced::application(
        |app: &App| format!("Speeto — {}", app.tr("Video Localizer")),
        App::update,
        view::render,
    )
    .theme(|_| view::theme())
    .font(include_bytes!("../../../assets/PlusJakartaSans.ttf").as_slice())
    .default_font(Font::with_name("Plus Jakarta Sans"))
    .window(window::Settings {
        size: Size::new(1440.0, 960.0),
        min_size: Some(Size::new(760.0, 540.0)),
        icon: window::icon::from_file_data(include_bytes!("../../../assets/icon.png"), None).ok(),
        ..window::Settings::default()
    })
    .subscription(App::subscription)
    .run_with(App::boot)
}

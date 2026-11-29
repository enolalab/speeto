# Framewise

Ứng dụng desktop Iced + Rust để nhập video bài giảng, chuẩn bị âm thanh bằng FFmpeg và thử luồng bản địa hóa Anh → Việt. Google Colab chạy ở chế độ mô phỏng, với kết quả AI mẫu và chi phí 0 CU. Dự án mẫu **The Gravity of Orbits** xuất hiện khi mở cơ sở dữ liệu mới.

## Chạy ứng dụng

**Linux (Debian/Ubuntu)**

```sh
sudo apt-get install libgtk-3-dev libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
  gstreamer1.0-plugins-good gstreamer1.0-libav ffmpeg
cargo run --locked -p framewise
```

Cần Rust stable, màn hình X11 hoặc Wayland và trình điều khiển đồ họa hỗ trợ WGPU. GStreamer chạy video ngay trong cửa sổ Iced. GTK cung cấp hộp thoại chọn tệp và thư mục.

**Windows**

1. Cài Rust stable với toolchain MSVC và Microsoft C++ Build Tools.
2. Cài [GStreamer](https://gstreamer.freedesktop.org/download/) bản MSVC x86-64, gồm runtime, plugin codec và SDK phát triển. Cài `pkg-config`, thêm thư mục `bin` của GStreamer vào `PATH` và đặt `PKG_CONFIG_PATH` thành thư mục `lib\pkgconfig`.
3. Đặt FFmpeg và FFprobe trong `%ProgramFiles%\FFmpeg\bin`, hoặc đặt hai biến đường dẫn bên dưới.
4. Chạy `cargo run --locked -p framewise`.

Hai biến `FRAMEWISE_FFMPEG` và `FRAMEWISE_FFPROBE` nhận đường dẫn tuyệt đối tới executable. Khởi động lại sau khi đổi đường dẫn. Lệnh `cargo build --locked --release -p framewise` tạo executable để chạy trên máy có các thư viện hệ thống tương ứng.

## Luồng sử dụng

- Nhập media bằng bộ chọn tệp, kéo thả hoặc **Ctrl + O**. Xem metadata và chọn tái sử dụng phụ đề tiếng Anh nhúng hoặc SRT/VTT sau khi kiểm tra mẫu.
- Chọn chủ đề, người học, cấu hình chất lượng và ngân sách. Mở **Từ điển và tùy chọn mô phỏng** để thử mất kết nối hoặc phiên cần xác minh đã dừng.
- Theo dõi bước đã lưu. Tạm dừng, tiếp tục từ checkpoint hoặc xác minh phiên trước khi chạy tiếp.
- Chọn mốc thời gian hoặc cảnh báo để đối chiếu bản nguồn với bản dịch. Dùng **Alt + 1 / 2 / 3** để đổi lớp nội dung. Dùng **F11** để xem video toàn màn hình.
- Sửa bản dịch và đánh dấu đã rà soát. Có thể xem trước và lưu SRT, VTT, Markdown, JSON hoặc kịch bản thuyết minh. Tệp xuất trùng tên được giữ nguyên.

## Dữ liệu và các interface

- `crates/desktop` chứa UI Iced, trình phát GStreamer và bộ chọn tệp native. Cargo biên dịch mã ứng dụng Rust.
- `crates/core` chứa SQLite, lưu checkpoint, xuất tệp và các interface `MediaProcessor`, `InferenceProvider`. Hai adapter đang dùng là `Ffmpeg` và `MockColab`.
- SQLite và artifact âm thanh tiếp tục dùng thư mục `app.framewise.localizer` trong vùng dữ liệu cục bộ của hệ điều hành. Tác vụ và chỉnh sửa đã lưu của bản desktop trước được đọc qua cùng schema. Tác vụ của bản xem thử web thuộc bộ nhớ của trình duyệt.
- Trình phát đọc đường dẫn tệp đã đăng ký từ dự án. Codec hỗ trợ phụ thuộc các plugin GStreamer trên máy. Chọn **Cài đặt** để kiểm tra FFmpeg và FFprobe.
- Phạm vi hiện tại dùng Colab mô phỏng và lưu trữ cục bộ. Để thay bằng provider thật cần xác minh CLI, đăng ký worker/model, kiểm tra artifact và xin quyền truyền dữ liệu.

## Kiểm thử

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo test --locked --workspace -- --ignored
```

Lệnh cuối chạy tích hợp với FFmpeg và GStreamer thật trên video mẫu có sẵn. CI cấu hình kiểm tra cho Linux và Windows.

### Kết quả xác minh

- Linux đã build và mở được cửa sổ Iced. Luồng native đã nhập video qua hộp thoại, trích FLAC, chạy mô phỏng, sửa bản dịch và lưu SRT. Đã kiểm tra phát hình và tua trên video mẫu.
- Bảy bài kiểm thử Rust đã qua, gồm FFmpeg, GStreamer, checkpoint và bảo toàn nguồn khi chỉnh sửa.
- Windows có cấu hình build và kiểm thử trong CI. Phiên này chưa chạy cửa sổ native trên Windows.

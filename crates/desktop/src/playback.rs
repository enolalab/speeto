use gst::prelude::*;
use gstreamer as gst;
use iced_video_player::Video;
use std::path::Path;
use std::time::Duration;

pub struct Player {
    pub video: Option<Video>,
    pipeline: gst::Pipeline,
    paused: bool,
    rate: f64,
    muted: bool,
}

impl std::fmt::Debug for Player {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Player").finish_non_exhaustive()
    }
}

impl Player {
    pub fn open(path: &Path, has_video: bool, position: u32) -> Result<Self, String> {
        Self::open_with_sink(path, has_video, position, "autoaudiosink")
    }

    fn open_with_sink(
        path: &Path,
        has_video: bool,
        position: u32,
        sink: &'static str,
    ) -> Result<Self, String> {
        gst::init().map_err(|error| error.to_string())?;
        // Percent-encoded file URI: raw paths with spaces or non-ASCII names
        // would otherwise break gst::parse::launch and fail every format.
        let uri = gst::glib::filename_to_uri(path, None)
            .map(|uri| uri.to_string())
            .map_err(|_| "Không đọc được đường dẫn media.".to_string())?;
        let audio =
            format!("audioconvert ! audioresample ! scaletempo ! volume name=level ! {sink}");
        // The Iced video widget uploads tightly packed NV12 planes. Use even, aligned output dimensions.
        let description = if has_video {
            format!(concat!(
                "uridecodebin3 uri=\"{uri}\" name=decoder ",
                "decoder. ! audio/x-raw ! queue ! {audio} ",
                "decoder. ! video/x-raw ! queue ! videoconvert ! videoscale add-borders=true ! ",
                "appsink name=iced_video caps=video/x-raw,format=NV12,pixel-aspect-ratio=1/1,width=1280,height=720"
            ), uri = uri, audio = audio)
        } else {
            format!(
                "uridecodebin3 uri=\"{uri}\" ! {audio}",
                uri = uri,
                audio = audio
            )
        };
        let pipeline = gst::parse::launch(&description)
            .map_err(|error| error.to_string())?
            .downcast::<gst::Pipeline>()
            .map_err(|_| "Không thể khởi tạo trình phát.")?;

        let video = if has_video {
            match Video::from_gst_pipeline(pipeline.clone(), Some(false)) {
                Ok(video) => Some(video),
                Err(error) => {
                    let _ = pipeline.set_state(gst::State::Null);
                    return Err(error.to_string());
                }
            }
        } else {
            pipeline
                .set_state(gst::State::Paused)
                .map_err(|error| error.to_string())?;
            let (status, state, _) = pipeline.state(gst::ClockTime::from_seconds(5));
            if status.is_err() || state != gst::State::Paused {
                let _ = pipeline.set_state(gst::State::Null);
                return Err(
                    "Không thể nạp track âm thanh. Kiểm tra codec và thiết bị âm thanh.".into(),
                );
            }
            None
        };
        let mut player = Self {
            video,
            pipeline,
            paused: false,
            rate: 1.0,
            muted: false,
        };
        if position != 0 {
            player.seek(position)?;
        }
        player.set_paused(false)?;
        if has_video {
            wait_for_first_video_frame(&player.pipeline);
        }
        Ok(player)
    }

    pub fn ended(&self) -> bool {
        self.video.as_ref().is_some_and(Video::eos)
    }

    pub fn position(&self) -> Option<u32> {
        self.pipeline
            .query_position::<gst::ClockTime>()
            .map(|time| time.mseconds().min(u64::from(u32::MAX)) as u32)
    }

    pub fn set_paused(&mut self, paused: bool) -> Result<(), String> {
        if let Some(video) = &mut self.video {
            video.set_paused(paused);
        } else {
            self.pipeline
                .set_state(if paused {
                    gst::State::Paused
                } else {
                    gst::State::Playing
                })
                .map_err(|error| error.to_string())?;
        }
        self.paused = paused;
        Ok(())
    }

    pub fn paused(&self) -> bool {
        self.paused || self.video.as_ref().is_some_and(Video::eos)
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    pub fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        if let Some(level) = self.pipeline.by_name("level") {
            level.set_property("mute", self.muted);
        }
    }

    pub fn rate(&self) -> f64 {
        self.rate
    }

    pub fn next_rate(&mut self, position: u32) -> Result<(), String> {
        const RATES: [f64; 5] = [1.0, 1.25, 1.5, 2.0, 0.75];
        let previous = self.rate;
        let index = RATES
            .iter()
            .position(|rate| *rate == previous)
            .unwrap_or_default();
        self.rate = RATES[(index + 1) % RATES.len()];
        if let Err(error) = self.seek(position) {
            self.rate = previous;
            return Err(error);
        }
        Ok(())
    }

    pub fn seek(&mut self, position: u32) -> Result<(), String> {
        if self.rate == 1.0 {
            if let Some(video) = &mut self.video {
                return video
                    .seek(Duration::from_millis(position.into()))
                    .map_err(|error| error.to_string());
            }
        }
        self.pipeline
            .seek(
                self.rate,
                gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                gst::SeekType::Set,
                gst::ClockTime::from_mseconds(position.into()),
                gst::SeekType::None,
                gst::ClockTime::NONE,
            )
            .map_err(|error| error.to_string())
    }

    pub fn audio_event(&self) -> Option<Result<(), String>> {
        if self.video.is_some() {
            return None;
        }
        let bus = self.pipeline.bus()?;
        let message = bus.pop_filtered(&[gst::MessageType::Eos, gst::MessageType::Error])?;
        match message.view() {
            gst::MessageView::Eos(..) => Some(Ok(())),
            gst::MessageView::Error(event) => Some(Err(event.error().to_string())),
            _ => None,
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if self.video.is_none() {
            let _ = self.pipeline.set_state(gst::State::Null);
        }
    }
}

/// Wait until GStreamer's appsink has processed at least one decoded video buffer
/// (signaled by the arrival of a second buffer on the single-threaded sink pad)
/// so `iced_video_player`'s zero-initialized NV12 frame buffer (which renders solid
/// green) is overwritten before the first frame is drawn.
fn wait_for_first_video_frame(pipeline: &gst::Pipeline) {
    let Some(pad) = pipeline
        .by_name("iced_video")
        .and_then(|element| element.static_pad("sink"))
    else {
        return;
    };
    let (tx, rx) = std::sync::mpsc::sync_channel::<()>(1);
    let seen = std::sync::atomic::AtomicUsize::new(0);
    let probe = pad.add_probe(gst::PadProbeType::BUFFER, move |_, _| {
        if seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 1 {
            let _ = tx.try_send(());
        }
        gst::PadProbeReturn::Ok
    });
    if let Some(probe_id) = probe {
        let _ = rx.recv_timeout(Duration::from_millis(600));
        pad.remove_probe(probe_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_clip(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-v",
                "error",
                "-nostdin",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=640x480:rate=30:duration=3",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=44100:cl=stereo:d=3",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(&path)
            .status()
            .expect("ffmpeg must be installed for media tests");
        assert!(status.success(), "could not generate {name}");
        path
    }

    #[test]
    #[ignore = "requires GStreamer runtime and media plugins"]
    fn packaged_clip_decodes_and_seeks() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/orbit-demo.webm");
        let mut player = Player::open_with_sink(&path, true, 24_000, "fakesink sync=true").unwrap();
        let video = player.video.as_ref().expect("sample has a video track");
        assert_eq!(video.size(), (1280, 720));
        assert!(video.duration().as_secs() >= 81);
        let limit = std::time::Instant::now() + Duration::from_secs(2);
        while player.position().is_none_or(|position| position < 23_000) {
            assert!(std::time::Instant::now() < limit, "sample did not seek");
            std::thread::sleep(Duration::from_millis(25));
        }
        player.set_paused(true).unwrap();
        assert!(player.paused());
        player.toggle_mute();
        assert!(player.muted());
        player.next_rate(24_000).unwrap();
        assert_eq!(player.rate(), 1.25);
    }

    #[test]
    #[ignore = "requires GStreamer runtime, media plugins and FFmpeg"]
    fn other_containers_and_spaced_paths_decode() {
        let dir = std::env::temp_dir().join(format!(
            "speeto-playback-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis()
        ));
        std::fs::create_dir_all(dir.join("bài giảng test")).unwrap();
        // Space + non-ASCII names must survive pipeline construction.
        let names = ["clip demo.mp4", "clip demo.mkv", "clip demo.mov"];
        for name in names {
            let path = make_clip(&dir.join("bài giảng test"), name);
            let player = Player::open_with_sink(&path, true, 1_000, "fakesink sync=true").unwrap();
            let video = player.video.as_ref().expect("clip has a video track");
            assert_eq!(video.size(), (1280, 720), "{name}");
            assert!(video.duration().as_secs() >= 2, "{name}");
            drop(player);
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}

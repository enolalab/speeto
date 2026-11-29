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
        let location = path
            .to_str()
            .ok_or("Đường dẫn media cần là Unicode hợp lệ.")?;
        let audio =
            format!("audioconvert ! audioresample ! scaletempo ! volume name=level ! {sink}");
        // The Iced video widget uploads tightly packed NV12 planes. Use even, aligned output dimensions.
        let description = if has_video {
            format!(concat!(
                "filesrc name=local_source ! decodebin name=decoder ",
                "decoder. ! audio/x-raw ! queue ! {} ",
                "decoder. ! video/x-raw ! queue ! videoconvert ! videoscale add-borders=true ! ",
                "appsink name=iced_video caps=video/x-raw,format=NV12,pixel-aspect-ratio=1/1,width=1280,height=720"
            ), audio)
        } else {
            format!("filesrc name=local_source ! decodebin ! {audio}")
        };
        let pipeline = gst::parse::launch(&description)
            .map_err(|error| error.to_string())?
            .downcast::<gst::Pipeline>()
            .map_err(|_| "Không thể khởi tạo trình phát.")?;
        pipeline
            .by_name("local_source")
            .ok_or("Không tìm thấy nguồn cục bộ.")?
            .set_property("location", location);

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
        Ok(player)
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

#[cfg(test)]
mod tests {
    use super::*;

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
}

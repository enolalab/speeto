use crate::model::*;
use crate::provider::STEPS;

pub const ID: &str = "demo-orbit";
pub const VIDEO: &[u8] = include_bytes!("../../../assets/orbit-demo.webm");
const CUES: &[(u64, u64, &str, &str, &str)] = &[
    (0, 10500, "What keeps a planet in orbit instead of flying straight into space?", "Điều gì giữ một hành tinh trên quỹ đạo thay vì bay thẳng vào không gian?", "Hãy hình dung một hành tinh đang chuyển động. Vì sao nó đi vòng quanh thay vì tiến theo một đường thẳng?"),
    (11500, 22700, "Without a force acting on it, an object in motion continues along a straight line.", "Nếu không có lực tác dụng, một vật đang chuyển động sẽ tiếp tục đi theo đường thẳng.", "Khi không có lực làm đổi hướng, vật giữ nguyên hướng chuyển động."),
    (24000, 37100, "Gravity provides the centripetal force that keeps a planet in orbit. The planet is continuously falling toward the star, but its sideways velocity keeps it from hitting it.", "Lực hấp dẫn tạo ra lực hướng tâm giữ hành tinh trên quỹ đạo. Hành tinh liên tục rơi về phía ngôi sao, nhưng vận tốc theo phương ngang khiến nó không va vào ngôi sao.", "Lực hấp dẫn liên tục kéo hành tinh về phía ngôi sao. Đồng thời, hành tinh chuyển động theo phương ngang. Hai yếu tố đó khiến đường đi cong thành quỹ đạo."),
    (39500, 51900, "The speed needed for a circular orbit depends on the mass of the star and the distance from its center.", "Tốc độ cần thiết cho một quỹ đạo tròn phụ thuộc vào khối lượng của ngôi sao và khoảng cách đến tâm của nó.", "Với quỹ đạo tròn, cần biết khối lượng ngôi sao và khoảng cách đến tâm để tính tốc độ của hành tinh."),
    (54000, 65600, "At a distance of one astronomical unit, Earth moves at about thirty kilometers per second.", "Ở khoảng cách một đơn vị thiên văn, Trái Đất chuyển động với tốc độ khoảng 30 kilômét mỗi giây.", "Trái Đất cách Mặt Trời khoảng một đơn vị thiên văn và chuyển động khoảng 30 kilômét mỗi giây."),
    (68000, 79000, "The same principle explains the motion of satellites, moons, and planets throughout our solar system.", "Cùng một nguyên lý giải thích chuyển động của vệ tinh, mặt trăng và các hành tinh trong hệ Mặt Trời.", "Nguyên lý này áp dụng cho nhiều vật thể có quỹ đạo, từ vệ tinh đến các hành tinh trong hệ Mặt Trời."),
];

pub fn project() -> Job {
    let media = Media {
        file_name: "gravity-of-orbits.webm".into(),
        duration_ms: 82_008,
        bytes: VIDEO.len() as u64,
        video: true,
        audio_tracks: 1,
    };
    let settings = Settings {
        title: "The Gravity of Orbits".into(),
        domain: "Vật lý thiên văn".into(),
        source_lang: SourceLanguage::En,
        target_lang: Language::Vi,
        glossary: "centripetal force → lực hướng tâm\nastronomical unit → đơn vị thiên văn\norbital velocity → vận tốc quỹ đạo".into(),
        ..Settings::for_media(&media)
    };
    let segments = CUES.iter().enumerate().map(|(index, &(start_ms, end_ms, source, translation, rewrite))| Segment {
        id: format!("seg-{}", index + 1),
        start_ms,
        end_ms,
        source: source.into(),
        translation: translation.into(),
        rewrite: rewrite.into(),
        addition: (index == 2).then(|| "Hãy tưởng tượng ném một quả bóng theo phương ngang. Khi tốc độ đủ lớn và bỏ qua lực cản, đường rơi của nó có thể cong theo bề mặt của hành tinh.".into()),
        edited_translation: None,
        reviewed: !matches!(index, 2..=4),
    }).collect();
    let findings = [
        (
            "qa-term",
            "seg-3",
            "Thuật ngữ chuyên ngành",
            "Kiểm tra cách dịch “centripetal force” theo từ điển dự án.",
            "warning",
        ),
        (
            "qa-meaning",
            "seg-4",
            "Độ chính xác theo nguồn",
            "Đối chiếu cụm “khoảng cách đến tâm” với lời giảng gốc.",
            "warning",
        ),
        (
            "qa-unit",
            "seg-5",
            "Số liệu và đơn vị",
            "Xác nhận bản dịch giữ nguyên 30 km/s và đơn vị thiên văn.",
            "info",
        ),
    ]
    .into_iter()
    .map(|(id, segment_id, title, detail, level)| Finding {
        id: id.into(),
        segment_id: segment_id.into(),
        title: title.into(),
        detail: detail.into(),
        level: level.into(),
    })
    .collect();
    Job {
        id: ID.into(),
        media,
        settings,
        status: Status::Review,
        cleanup: Cleanup::Stopped,
        prepared: false,
        completed_steps: STEPS,
        updated_at: crate::now(),
        tracks: Vec::new(),
        segments,
        findings,
        message: None,
        dubbed: false,
    }
}

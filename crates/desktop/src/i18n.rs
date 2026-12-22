use localizer_core::model::Language;
use std::collections::HashMap;
use std::sync::OnceLock;

type Catalog = HashMap<&'static str, [&'static str; 8]>;

fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        include_str!("../locales/messages.txt")
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(|line| {
                let mut columns = line.split('|');
                let key = columns.next().expect("missing Vietnamese message");
                let translations =
                    std::array::from_fn(|_| columns.next().expect("missing message translation"));
                assert!(columns.next().is_none(), "extra translation for {key}");
                (key, translations)
            })
            .collect()
    })
}

pub fn text(language: Language, message: &str) -> &str {
    let index = match language {
        Language::Vi => return message,
        Language::En => 0,
        Language::Cn => 1,
        Language::Fr => 2,
        Language::Es => 3,
        Language::Jp => 4,
        Language::Kr => 5,
        Language::Br => 6,
        Language::Ru => 7,
    };
    catalog().get(message).map_or(message, |row| row[index])
}

pub fn interpolate(template: &str, values: &[&dyn std::fmt::Display]) -> String {
    use std::fmt::Write;

    let mut result = String::new();
    let mut remaining = template;
    while let Some((prefix, tail)) = remaining.split_once('{') {
        result.push_str(prefix);
        let Some((key, rest)) = tail.split_once('}') else {
            result.push('{');
            result.push_str(tail);
            return result;
        };
        let value = key
            .parse::<usize>()
            .ok()
            .and_then(|index| values.get(index));
        if let Some(value) = value {
            let _ = write!(result, "{value}");
        } else {
            result.push('{');
            result.push_str(key);
            result.push('}');
        }
        remaining = rest;
    }
    result.push_str(remaining);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn messages_catalog_has_nine_non_empty_columns_and_no_duplicates() {
        let raw = include_str!("../locales/messages.txt");
        let mut seen = HashSet::new();
        for (line_no, line) in raw.lines().enumerate() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = line.split('|').collect();
            assert_eq!(
                cols.len(),
                9,
                "line {} ({:?}) expected 9 columns, got {}",
                line_no + 1,
                cols[0],
                cols.len()
            );
            for (col_idx, col) in cols.iter().enumerate() {
                assert!(
                    !col.trim().is_empty(),
                    "line {} col {} ({:?}) is empty",
                    line_no + 1,
                    col_idx,
                    cols[0]
                );
            }
            assert!(
                seen.insert(cols[0]),
                "duplicate key at line {}: {:?}",
                line_no + 1,
                cols[0]
            );
        }

        // Spot-check newly added dubbing, MP4 export, and glossary keys.
        assert_eq!(text(Language::En, "Dải đen"), "Black bar");
        assert_eq!(text(Language::En, "Xuất video MP4"), "Export MP4 video");
        assert_eq!(text(Language::Jp, "＋  Tạo bộ từ điển"), "＋  用語集を作成");
        assert_eq!(
            text(Language::Cn, "Đã áp dụng bộ từ điển “{0}” ({1} thuật ngữ)."),
            "已应用术语表“{0}”（{1} 条术语）。"
        );
        assert_eq!(text(Language::En, "Cài đặt Colab CLI"), "Install Colab CLI");
        assert_eq!(
            text(Language::En, "Đăng nhập Google"),
            "Sign in with Google"
        );
        assert_eq!(
            text(Language::En, "Thứ tự ưu tiên GPU"),
            "GPU priority order"
        );
        assert_eq!(text(Language::En, "Lưu & kiểm tra"), "Save & verify");
        assert_eq!(text(Language::En, "Cài đặt yt-dlp"), "Install yt-dlp");
        assert_eq!(
            text(Language::En, "Kết nối Google Drive"),
            "Connect Google Drive"
        );
        assert_eq!(
            text(Language::En, "Nạp sẵn cache model lên Drive"),
            "Warm model cache on Drive"
        );
        assert_eq!(
            text(Language::En, "Đã kết nối Google Drive."),
            "Google Drive connected."
        );
    }
}

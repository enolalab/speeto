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

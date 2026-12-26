//! In a process of its own, because the language is one for all of it.
use smooth_core::date::{exact, span, Date};
use smooth_core::i18n::{capital, long_date, plural, set_russian, tr, weekday};
use smooth_core::{codes, quickadd, search};

#[test]
fn speaks_russian() {
    set_russian(true);
    assert_eq!(tr("Settings"), "Настройки");
    let f = |n| plural(n, "day", "days", ["", "", ""]);
    assert_eq!([f(1), f(3), f(5), f(11), f(12), f(21), f(22)], ["1 день", "3 дня", "5 дней", "11 дней", "12 дней", "21 день", "22 дня"].map(String::from));
    assert_eq!(long_date(Date::new(2026, 12, 24)), "четверг, 24 декабря");
    assert_eq!((0..7).map(|d| capital(weekday(d))).collect::<Vec<_>>()[2], "Среда");
    assert_eq!((span(4 * 3600 + 13 * 60), exact(90)), ("4ч 13м".into(), "1м 30с".into()));
}
/// Every line has its forms, and as many places to fill in as the English one.
#[test]
fn the_table_is_whole() {
    let (ru, pl) = (include_str!("../src/ru.txt"), include_str!("../src/pl.txt"));
    let keys = |t: &'static str| t.lines().map(|l| l.split_once(" = ").expect(l)).collect::<std::collections::BTreeMap<_, _>>();
    let (ru, pl) = (keys(ru), keys(pl));
    let missing: Vec<_> = pl.keys().filter(|k| !ru.contains_key(*k)).collect();
    assert!(missing.is_empty(), "{missing:?}");
    for (en, t) in ru {
        assert!(!t.trim().is_empty() && en.matches("{}").count() == t.matches("{}").count(), "{en}");
        if en.contains('|') {
            assert_eq!(t.split('|').count(), 3, "{en}");
        }
    }
}
/// Whoever adds a count to the interface has to give its Russian forms.
#[test]
fn every_count_has_forms() {
    fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
        for f in std::fs::read_dir(dir).unwrap().flatten() {
            if f.path().is_dir() {
                walk(&f.path(), out);
            } else if f.path().extension().is_some_and(|e| e == "rs") {
                let s = std::fs::read_to_string(f.path()).unwrap();
                for call in s.split("plural(").skip(1) {
                    let words: Vec<_> = call.split('"').collect();
                    if words.len() > 3 && words[2].trim() == "," {
                        out.push(format!("{}|{}", words[1], words[3]));
                    }
                }
            }
        }
    }
    let mut all = vec![];
    walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../shell/src"), &mut all);
    assert!(all.len() >= 8, "{all:?}");
    for k in all {
        assert!(include_str!("../src/ru.txt").lines().any(|l| l.starts_with(&format!("{k} = "))), "{k}");
    }
}
#[test]
fn understands_russian() {
    let t = Date::new(2026, 12, 24); // Thursday
    let p = |s: &str| quickadd::parse(s, t).map(|e| (e.title, e.day, e.minutes));
    assert_eq!(p("Стоматолог завтра в 15:30"), Some(("Стоматолог".into(), t.add(1), Some(930))));
    assert_eq!(p("Созвон в пятницу"), Some(("Созвон".into(), t.add(1), None)));
    assert_eq!((quickadd::duration("1ч 30м"), quickadd::duration("10 минут")), (Some(5400), Some(600)));
    assert_eq!(codes::find("Код подтверждения: 482913. Никому не сообщайте").as_deref(), Some("482913"));
    assert_eq!(codes::find("Ваш заказ 482913 доставлен"), None);
}
#[test]
fn the_wrong_layout() {
    assert!(search::score("ыеуфь", "Steam").is_some());
    assert!(search::score("ntktuhfv", "Телеграм").is_some());
    assert!(search::score("ntktuhfv", "Телеграм Desktop").is_some());
    assert!(search::score(",kjryjn", "Блокнот").is_some());
    assert!(search::score("steam", "Steam") > search::score("ыеуфь", "Steam"));
}
/// What `update.py` has put into the folder is something the program would accept. Only when that folder is given.
#[test]
fn the_feed_is_accepted() {
    let Ok(file) = std::env::var("SMOOTH_FEED_CHECK") else { return };
    let r = smooth_core::release::read(&std::fs::read_to_string(file).unwrap()).expect("not a release");
    assert_eq!(r.version, smooth_core::release::Version::own());
    assert!(!r.notes.is_empty());
}
#[test]
fn searches_with_yandex() {
    let e: smooth_core::config::Engine = serde_json::from_str("\"yandex\"").unwrap();
    assert_eq!(e.url("кот и"), "https://yandex.ru/search/?text=%D0%BA%D0%BE%D1%82%20%D0%B8");
    assert_eq!(search::shortcut("я кот").unwrap().1, "https://yandex.ru/search/?text=%D0%BA%D0%BE%D1%82");
}

//! In a process of its own, because the language is one for all of it.
use smooth_core::date::Date;
use smooth_core::i18n::{capital, exact, long_date, plural, set_language, span, tr, weekday};
use smooth_core::{codes, quickadd, search};

#[test]
fn speaks_russian() {
    set_language("ru");
    assert_eq!(tr("Settings"), "Настройки");
    let f = |n| plural(n, "day", "days");
    assert_eq!([f(1), f(3), f(5), f(11), f(12), f(21), f(22)], ["1 день", "3 дня", "5 дней", "11 дней", "12 дней", "21 день", "22 дня"].map(String::from));
    assert_eq!(long_date(Date::new(2026, 12, 24)), "четверг, 24 декабря");
    assert_eq!((0..7).map(|d| capital(weekday(d))).collect::<Vec<_>>()[2], "Среда");
    assert_eq!((span(4 * 3600 + 13 * 60), exact(90)), ("4ч 13м".into(), "1м 30с".into()));
}
#[test]
fn understands_russian() {
    set_language("ru");
    let t = Date::new(2026, 12, 24); // Thursday
    let p = |s: &str| quickadd::parse(s, t, t).map(|e| (e.title, e.day, e.minutes));
    assert_eq!(p("Стоматолог завтра в 15:30"), Some(("Стоматолог".into(), t.add(1), Some(930))));
    assert_eq!(p("Кино завтра вечером в 8"), Some(("Кино".into(), t.add(1), Some(1200))));
    assert_eq!(p("Кино завтра в 8 вечера"), Some(("Кино".into(), t.add(1), Some(1200))));
    assert_eq!(p("Созвон в пятницу"), Some(("Созвон".into(), t.add(1), None)));
    assert_eq!((quickadd::duration("1ч 30м"), quickadd::duration("10 минут")), (Some(5400), Some(600)));
    assert_eq!(codes::find("Код подтверждения: 482913. Никому не сообщайте").as_deref(), Some("482913"));
    assert_eq!(codes::find("Ваш заказ 482913 доставлен"), None);
}
#[test]
fn the_wrong_layout() {
    let meant = |q: &str, name: &str| search::other_layout(q).and_then(|o| search::score_exact(&o, name));
    for (q, name) in [("ыеуфь", "Steam"), ("ntktuhfv", "Телеграм"), ("ntktuhfv", "Телеграм Desktop"), (",kjryjn", "Блокнот")] {
        assert!(meant(q, name).is_some(), "{q}");
    }
    assert!(search::score("steam", "Steam").is_some() && search::score("ыеуфь", "Steam").is_none());
}
#[test]
fn searches_with_yandex() {
    set_language("ru");
    let e: smooth_core::config::Engine = serde_json::from_str("\"yandex\"").unwrap();
    let web = smooth_core::config::SearchCfg { engine: e, ..Default::default() };
    assert_eq!(web.web("кот и"), ("Яндекс", "https://yandex.ru/search/?text=%D0%BA%D0%BE%D1%82%20%D0%B8".into()));
    assert_eq!(search::shortcut("я кот").unwrap().1, "https://yandex.ru/search/?text=%D0%BA%D0%BE%D1%82");
}

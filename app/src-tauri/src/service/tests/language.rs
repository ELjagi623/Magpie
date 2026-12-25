//! P12 验收 3（R17.1）：默认英文；设置里切换语言会记住，重启后仍是这个语言；切换后后端
//! 新产生的文字（清卡拒绝原因、错误、日志行）用新语言。
//!
//! 这是这个测试进程里**唯一**切换进程语言的测试（构造服务不改语言，见 `AppService::new`）。
//! 其它测试并行跑时可能看到中文，所以它们只断言稳定代码，或用 `from_key` / `is_text`
//! 按「中英任一种」核对文字。

use super::*;
use cardcopy_core::i18n::{Lang, tr_in};

/// 等日志中心把这一行转发给界面（最多 10 秒）；超时时列出收到的全部日志。
fn wait_log(e: &Env, expected: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let logs = e.sink.events(events::LOG);
        if logs.iter().any(|v| v["message"] == expected) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "没等到日志 {expected:?}，收到：{:#?}",
            logs.iter()
                .map(|v| v["message"].clone())
                .collect::<Vec<_>>()
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn zh(key: &str) -> String {
    tr_in(Lang::Zh, key, &[])
}

fn en(key: &str) -> String {
    tr_in(Lang::En, key, &[])
}

/// 现在这个进程用某种语言时，后端新产生的清卡拒绝原因和错误。（日志行见下面的测试：
/// 切换语言本身记的那一行，它的调用点只有这个测试会走到。）
///
/// 为什么不拿别的日志行来核对：本测试用线程内的日志订阅者收日志，而 tracing 按调用点
/// 缓存「要不要记」；别的测试（没有订阅者）同时走到同一个调用点时，这个缓存偶尔会让这里
/// 收不到——实测并行跑时约一半次数漏收。只有本测试会走到的调用点不受影响。
fn check_texts(e: &Env, lang: Lang) {
    // 清卡拒绝原因（还没有拷贝过）。
    let p = e.svc.prepare_clear("delete").unwrap();
    assert!(!p.allowed);
    assert_eq!(p.reason_code, Some(clear::code::NOTHING_COPIED));
    assert_eq!(
        p.reason.as_deref(),
        Some(tr_in(lang, "app.text.nothing_to_clear", &[]).as_str())
    );

    // 错误：虚拟卡文件夹不存在（core 生成的错误文字）。
    let missing = e.tmp.path().join("no-such-card");
    let err = e
        .svc
        .add_virtual_card(missing.to_str().unwrap())
        .unwrap_err();
    assert_eq!(
        err,
        tr_in(
            lang,
            "card.text.virtual_missing",
            &[("path", &missing.display())]
        )
    );
}

#[test]
fn language_default_and_switch() {
    let e = env();
    let (layer, hub) = build_layer(&LogOptions {
        dir: None,
        console: false,
        min_level: LogLevel::Info,
    })
    .unwrap();
    let _guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(layer));
    e.svc.start_log_forwarder(&hub);

    // 全新配置：英文（新建的配置文件里也是）。
    let (fresh, _) = ConfigStore::new(e.tmp.path().join("fresh").join("config.toml"))
        .load()
        .unwrap();
    assert_eq!(fresh.language, "en");
    assert_eq!(i18n::DEFAULT_LANGUAGE, "en");
    assert_eq!(e.svc.get_settings().language, "en");
    assert_eq!(e.svc.init_state().language, "en");
    i18n::set_language(&fresh.language); // 等同 main.rs 启动时按配置设置
    check_texts(&e, Lang::En);

    // 不支持的值：报错（文字也走 i18n），什么都不改。
    let err = e.svc.set_language("fr").unwrap_err();
    assert_eq!(
        err,
        tr_in(Lang::En, "app.language.unsupported", &[("value", &"fr")])
    );
    assert_eq!(e.svc.get_settings().language, "en");
    assert_eq!(i18n::language(), Lang::En);

    // 切到中文：返回新代码，立即生效，记一行（新语言的）日志，界面收到新的卡列表。
    let cards_before = e.sink.events(events::CARDS_CHANGED).len();
    tracing::callsite::rebuild_interest_cache();
    assert_eq!(e.svc.set_language("zh").unwrap(), "zh");
    assert_eq!(i18n::language(), Lang::Zh);
    assert_eq!(e.svc.get_settings().language, "zh");
    assert_eq!(e.svc.init_state().language, "zh");
    let switched = tr_in(
        Lang::Zh,
        "app.language.changed",
        &[("language", &zh("app.language.name_zh"))],
    );
    wait_log(&e, &switched);
    assert!(e.sink.events(events::CARDS_CHANGED).len() > cards_before);
    check_texts(&e, Lang::Zh);
    // 默认识别规则名称按当前语言显示（配置里存的是英文默认名）。
    assert_eq!(
        e.svc.get_settings().detection_rules[0].name,
        zh("config.rule.dcim")
    );
    // 不支持的值的错误也用中文。
    assert_eq!(
        e.svc.set_language("").unwrap_err(),
        tr_in(Lang::Zh, "app.language.unsupported", &[("value", &"")])
    );

    // 模拟重启：从配置文件重新读，重新创建服务。仍是中文。
    let paths = AppPaths::in_dir(e.tmp.path().join("home"));
    let (saved, _) = ConfigStore::new(&paths.config_file).load().unwrap();
    assert_eq!(saved.language, "zh");
    i18n::set_language(&saved.language); // 启动代码按配置设置（main.rs）
    let svc2 = AppService::new(paths, saved, e.platform.clone(), e.sink.clone());
    assert_eq!(svc2.get_settings().language, "zh");
    assert_eq!(svc2.init_state().language, "zh");
    assert_eq!(i18n::language(), Lang::Zh);
    assert_eq!(
        svc2.prepare_clear("delete").unwrap().reason.as_deref(),
        Some(zh("app.text.nothing_to_clear").as_str())
    );

    // 切回英文，之后的文字又是英文。
    tracing::callsite::rebuild_interest_cache();
    assert_eq!(svc2.set_language("en").unwrap(), "en");
    assert_eq!(e.svc.set_language("en").unwrap(), "en");
    let switched = tr_in(
        Lang::En,
        "app.language.changed",
        &[("language", &en("app.language.name_en"))],
    );
    wait_log(&e, &switched);
    check_texts(&e, Lang::En);
    assert_eq!(
        e.svc.get_settings().detection_rules[0].name,
        en("config.rule.dcim")
    );
}

#[test]
fn default_rule_names_follow_the_language_but_user_names_do_not() {
    // 只用 tr_in 显式比较，不依赖进程语言。
    let names: Vec<String> = cardcopy_core::config::default_detection_rules()
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert_eq!(names[0], en("config.rule.dcim"), "新配置里存英文默认名");
    for key in ["config.rule.dcim", "config.rule.canon_cinema"] {
        // 存的是中文或英文默认名，显示都换成当前语言；用户起的名字原样显示。
        for stored in [zh(key), en(key)] {
            let shown = cardcopy_core::config::display_rule_name(&stored);
            assert!(shown == zh(key) || shown == en(key), "{shown}");
        }
    }
    assert_eq!(
        cardcopy_core::config::display_rule_name("XYZ 相机"),
        "XYZ 相机"
    );
    assert_eq!(
        cardcopy_core::config::display_rule_name("Generic camera"),
        "Generic camera"
    );
}

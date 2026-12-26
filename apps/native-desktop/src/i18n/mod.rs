use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Locale {
    #[default]
    #[serde(rename = "en-US")]
    EnUs,
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "ja-JP")]
    JaJp,
}

impl Locale {
    pub const ALL: &'static [Self] = &[Self::EnUs, Self::ZhCn, Self::JaJp];

    pub const fn code(self) -> &'static str {
        match self {
            Self::EnUs => "en-US",
            Self::ZhCn => "zh-CN",
            Self::JaJp => "ja-JP",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::EnUs => "English (US)",
            Self::ZhCn => "简体中文",
            Self::JaJp => "日本語",
        }
    }
}

pub fn tr(locale: Locale, key: &str) -> &'static str {
    match (locale, key) {
        (Locale::EnUs, "connections") => "Connections",
        (Locale::ZhCn, "connections") => "连接管理",
        (Locale::JaJp, "connections") => "接続",

        (Locale::EnUs, "settings") => "Settings",
        (Locale::ZhCn, "settings") => "设置",
        (Locale::JaJp, "settings") => "設定",

        (Locale::EnUs, "assistant") => "AI Assistant",
        (Locale::ZhCn, "assistant") => "AI 助手",
        (Locale::JaJp, "assistant") => "AI アシスタント",

        (Locale::EnUs, "plugins") => "Plugins",
        (Locale::ZhCn, "plugins") => "插件管理",
        (Locale::JaJp, "plugins") => "プラグイン",

        (Locale::EnUs, "query") => "Query",
        (Locale::ZhCn, "query") => "查询",
        (Locale::JaJp, "query") => "クエリ",

        (Locale::EnUs, "admin") => "Admin",
        (Locale::ZhCn, "admin") => "运维管理",
        (Locale::JaJp, "admin") => "管理",

        (Locale::EnUs, "monitor") => "Monitor",
        (Locale::ZhCn, "monitor") => "监控",
        (Locale::JaJp, "monitor") => "モニター",

        (Locale::EnUs, "transfer") => "Transfer",
        (Locale::ZhCn, "transfer") => "数据传输",
        (Locale::JaJp, "transfer") => "データ転送",

        (Locale::EnUs, "backups") => "Backups",
        (Locale::ZhCn, "backups") => "备份恢复",
        (Locale::JaJp, "backups") => "バックアップ",

        (Locale::EnUs, "commands") => "Commands",
        (Locale::ZhCn, "commands") => "命令面板",
        (Locale::JaJp, "commands") => "コマンド",

        _ => "",
    }
}

//! Network pages use a local snapshot. Meter sampling is opt-in and bound to an adapter GUID.
use crate::{
    pages::{btn, group, row},
    state::App,
};
use deck_windows::network;
use serde_json::{Value, json};
#[derive(Default)]
pub struct Internet {
    pub tab: usize,
    adapters: Vec<Value>,
    profile: Value,
    fail: Option<String>,
    selected: String,
}
impl Internet {
    pub fn reload(&mut self) {
        self.profile = network::profile().unwrap_or_default();
        let adapters = network::adapters();
        self.fail = adapters.as_ref().err().cloned();
        self.adapters = adapters.unwrap_or_default();
        if self.selected.is_empty() {
            self.selected = self
                .adapters
                .iter()
                .find(|a| a["id"] == self.profile["id"])
                .or_else(|| self.adapters.iter().find(|a| a["up"] == true))
                .or(self.adapters.first())
                .and_then(|a| a["id"].as_str())
                .unwrap_or_default()
                .into();
        }
    }
}
const TABS: [(&str, &str, &str); 5] = [
    (
        "Overview",
        "نمای کلی",
        "internet wifi شبکه اینترنت وای فای اتصال سیگنال امنیت رومینگ متصل metered authentication network connection status signal",
    ),
    (
        "Adapters",
        "آداپتورها",
        "ip ipv4 ipv6 آدرس دی ان اس dns mac dhcp mtu gateway adapter details network کارت شبکه تنظیمات آی پی دروازه",
    ),
    (
        "Traffic",
        "ترافیک",
        "live monitor traffic data usage bandwidth سرعت لحظه ای مصرف پهنای باند دانلود آپلود ترافیک packet loss errors",
    ),
    (
        "Tests",
        "آزمون‌ها",
        "speed test download internet test dns latency https اتصال تست سرعت اینترنت تأخیر پینگ تاخیر سرعت سنج",
    ),
    (
        "Settings",
        "تنظیمات",
        "internet options data limit advanced network sharing تنظیمات اینترنت شبکه اشتراک گذاری تنظیمات پیشرفته",
    ),
];
fn format_number(v: &Value, mode: &str) -> String {
    let Some(n) = v.as_u64() else {
        return "—".into();
    };
    if mode == "rate" {
        if n >= 1_000_000_000 {
            return format!("{:.2} Gbps", n as f64 / 1e9);
        }
        return format!("{:.1} Mbps", n as f64 / 1e6);
    }
    if mode == "bytes" {
        let mut x = n as f64;
        for unit in ["B", "KiB", "MiB", "GiB", "TiB", "PiB"] {
            if x < 1024. || unit == "PiB" {
                return format!("{x:.2} {unit}");
            }
            x /= 1024.;
        }
    }
    n.to_string()
}
impl App {
    pub fn network_action(&mut self, arg: &str, val: &str) -> Result<(), String> {
        if self.page != "network" {
            self.go("network");
            self.refresh_network_status()
        }
        match arg {
            "adapter" => {
                let index = val.parse::<usize>().map_err(|_| "2: Adapter")?;
                if let Some(id) = self.net.adapters.get(index).and_then(|a| a["id"].as_str()) {
                    self.net.selected = id.into();
                }
            }
            "reload" => self.refresh_network_status(),
            _ => {
                self.net.tab = arg
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n < TABS.len())
                    .ok_or("2: Network tab")?;
            }
        }
        Ok(())
    }
    fn refresh_network_status(&mut self) {
        self.net.reload();
        self.info
            .insert("network".into(), self.provider.info_one("network", self.fa));
    }
    pub fn net_search(&self, q: &str, items: &mut Vec<Value>) {
        let query = catalog::normalize(q);
        if query.is_empty() || q.starts_with('>') {
            return;
        }
        for (i, (en, fa, keywords)) in TABS.iter().enumerate() {
            let haystack = catalog::normalize(&format!("{en} {fa} {keywords}"));
            if query
                .split_whitespace()
                .all(|word| haystack.split_whitespace().any(|w| w.starts_with(word)))
            {
                items.push(json!({"label":self.t(en,fa),"a":format!("net:{i}"),"icon":"\u{e701}","group":self.name("network"),"sub":self.t("Network & internet","شبکه و اینترنت")}))
            }
        }
    }
    pub fn internet_page(&self) -> Vec<Value> {
        let t = |a: &str, b: &str| self.t(a, b);
        let tab = self.net.tab;
        let mut cards =
            vec![json!({"special":"tabs","active":tab,"options":TABS.map(|(en,fa,_)|t(en,fa))})];
        let p = &self.net.profile;
        let unavailable = t("Unavailable", "در دسترس نیست");
        let onoff = |v: &Value| match v.as_bool() {
            Some(true) => t("Yes", "بله"),
            Some(false) => t("No", "خیر"),
            None => unavailable.clone(),
        };
        let value = |id: &str, title: String, text: String| {
            let mut r = row(
                id,
                title,
                &text,
                if text == "—" || text == unavailable {
                    vec![]
                } else {
                    vec![json!({"label":t("Copy","کپی"),"icon":"\u{e8c8}","copy":text})]
                },
            );
            r["technical"] = json!(true);
            r
        };
        let link = |id: &str| self.item(id, false);
        let mut names: Vec<_> = self
            .net
            .adapters
            .iter()
            .map(|a| {
                format!(
                    "{}  ·  {}",
                    a["name"].as_str().unwrap_or("—"),
                    if a["up"] == true {
                        t("Up", "وصل")
                    } else {
                        t("Down", "قطع")
                    }
                )
            })
            .collect();
        let i = self
            .net
            .adapters
            .iter()
            .position(|a| a["id"] == self.net.selected);
        let selected = i.and_then(|i| self.net.adapters.get(i));
        let picker = |names: Vec<String>, idx: usize, subtitle: &str| {
            row(
                "adapters",
                t("Network adapter", "آداپتور شبکه"),
                subtitle,
                vec![
                    json!({"type":"choice","a":"net:adapter","label":t("Select adapter","انتخاب آداپتور"),"options":names,"value":idx}),
                ],
            )
        };
        match tab {
            0 => {
                let (level, desc) = match p["level"].as_str().unwrap_or("") {
                    "internet" => (
                        t("Internet access", "دسترسی به اینترنت"),
                        t(
                            "Windows reports internet access on this connection.",
                            "ویندوز دسترسی به اینترنت را برای این اتصال گزارش می‌کند.",
                        ),
                    ),
                    "local" => (
                        t("Local network only", "فقط شبکه محلی"),
                        t(
                            "Check the router and gateway, then run a connection test.",
                            "روتر و دروازه را بررسی کنید و آزمون اتصال را اجرا کنید.",
                        ),
                    ),
                    "constrained" => (
                        t("Limited access", "اتصال محدود"),
                        t(
                            "This network may require sign-in.",
                            "ممکن است شبکه نیاز به ورود داشته باشد.",
                        ),
                    ),
                    "none" => (
                        t("Offline", "قطع اتصال"),
                        t(
                            "Check Wi-Fi or reconnect the cable.",
                            "وای‌فای یا کابل شبکه را بررسی کنید.",
                        ),
                    ),
                    _ => (
                        t("No preferred connection", "اتصال پیش‌فرض موجود نیست"),
                        t(
                            "Check adapter status for local connections.",
                            "وضعیت آداپتورهای محلی را بررسی کنید.",
                        ),
                    ),
                };
                let head = self.net.adapters.iter().find(|a| a["id"] == p["id"]);
                let kind = self
                    .info
                    .get("network")
                    .and_then(|v| v.as_ref().ok())
                    .map(String::as_str)
                    .unwrap_or("—");
                cards.push(json!({"special":"connection","title":level,"sub":desc,"kind":kind,"name":head.and_then(|a|a["name"].as_str()).unwrap_or("—"),"signal":p["signal"],"online":p["level"]=="internet"}));
                let mut lines = vec![];
                let cost = match p["cost"].as_str().unwrap_or("") {
                    "unrestricted" => t("Unrestricted", "نامحدود"),
                    "fixed" => t("Fixed allowance", "حجم مشخص"),
                    "variable" => t("Usage based", "بر اساس مصرف"),
                    _ => unavailable.clone(),
                };
                lines.push(row(
                    "cost",
                    t("Connection cost", "نوع مصرف"),
                    cost,
                    vec![btn("net:2", t("View traffic", "نمایش ترافیک"))],
                ));
                if let Some(auth) = p["authentication"].as_str() {
                    lines.push(row(
                        "auth",
                        t("Authentication & encryption", "احراز هویت و رمزگذاری"),
                        format!("{auth}   ·   {}", p["encryption"].as_str().unwrap_or("—")),
                        vec![],
                    ))
                }
                if p["roaming"].is_boolean() {
                    lines.push(row(
                        "roaming",
                        t("Roaming", "رومینگ"),
                        onoff(&p["roaming"]),
                        vec![],
                    ));
                }
                if p["background_restricted"].is_boolean() {
                    lines.push(row(
                        "restricted",
                        t("Background data restricted", "محدودیت داده پس‌زمینه"),
                        onoff(&p["background_restricted"]),
                        vec![],
                    ));
                }
                if p["near_limit"] == true || p["over_limit"] == true {
                    lines.push(row(
                        "limit",
                        t("Data allowance", "سهمیه اینترنت"),
                        if p["over_limit"] == true {
                            t("Over limit", "از سقف مصرف گذشته‌اید")
                        } else {
                            t("Near limit", "نزدیک سقف مصرف هستید")
                        },
                        vec![],
                    ))
                }
                cards.push(group(t("Current connection", "اتصال فعلی"), lines));
                cards.push(group(
                    t("Quick access", "دسترسی سریع"),
                    [
                        "network-wifi",
                        "network-ethernet",
                        "network-vpn",
                        "network-proxy",
                        "network-mobilehotspot",
                    ]
                    .map(link)
                    .to_vec(),
                ))
            }
            1 | 2 => {
                let idx = i.unwrap_or_else(|| {
                    names.push(t("No adapter selected", "آداپتوری انتخاب نشده"));
                    names.len() - 1
                });
                cards.push(group(
                    "",
                    vec![picker(
                        names,
                        idx,
                        selected
                            .and_then(|a| a["description"].as_str())
                            .unwrap_or(&unavailable),
                    )],
                ));
                let Some(a) = selected else {
                    cards.push(group(
                        "",
                        vec![row(
                            "failure",
                            unavailable,
                            self.net.fail.as_deref().unwrap_or(""),
                            vec![btn("net:reload", t("Retry", "تلاش مجدد"))],
                        )],
                    ));
                    return cards;
                };
                if tab == 2 {
                    cards.push(
                        json!({"special":"chart","id":a["id"],"name":a["name"],"online":a["up"]}),
                    );
                    let mut usage = vec![];
                    for (field, en, fa, unit) in [
                        ("bytes", "Transferred", "داده جابه‌جا شده", "bytes"),
                        ("packets", "Packets", "بسته‌ها", ""),
                        ("errors", "Errors", "خطاها", ""),
                        ("drops", "Discards", "بسته‌های کنار گذاشته‌شده", ""),
                    ] {
                        let r = format_number(&a[format!("rx_{field}")], unit);
                        let s = format_number(&a[format!("tx_{field}")], unit);
                        usage.push(value(
                            field,
                            t(en, fa),
                            format!(
                                "{}  {r}     ·     {}  {s}",
                                t("Received", "دریافت"),
                                t("Sent", "ارسال")
                            ),
                        ))
                    }
                    cards.push(group(
                        t(
                            "Adapter totals since counters last reset",
                            "مجموع از آخرین بازنشانی شمارنده‌ها",
                        ),
                        usage,
                    ));
                } else {
                    let list = |k: &str| {
                        let v = a[k]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|x| x.as_str())
                            .collect::<Vec<_>>()
                            .join("\n");
                        if v.is_empty() { "—".to_string() } else { v }
                    };
                    let mut addr = vec![];
                    for (key, en, fa) in [
                        ("ipv4", "IPv4 addresses", "نشانی‌های IPv4"),
                        ("ipv6", "IPv6 addresses", "نشانی‌های IPv6"),
                        ("gateway", "Default gateways", "دروازه‌های پیش‌فرض"),
                        ("dns", "DNS servers", "سرورهای DNS"),
                    ] {
                        addr.push(value(key, t(en, fa), list(key)))
                    }
                    addr.push(row(
                        "dhcp",
                        t(
                            "Automatic IPv4 assignment (DHCP)",
                            "تخصیص خودکار IPv4 با DHCP",
                        ),
                        onoff(&a["dhcp"]),
                        vec![],
                    ));
                    if let Some(server) = a["dhcp_server"].as_str().filter(|s| !s.is_empty()) {
                        addr.push(value(
                            "server",
                            t("DHCP server", "سرور DHCP"),
                            server.to_string(),
                        ))
                    }
                    cards.push(group(t("Addressing & DNS", "آدرس‌دهی و DNS"), addr));
                    let mut device = vec![
                        value(
                            "kind",
                            t("Adapter type", "نوع آداپتور"),
                            a["kind"].as_str().unwrap_or("—").into(),
                        ),
                        value(
                            "link",
                            t(
                                "Link speed • receive / transmit",
                                "سرعت لینک • دریافت و ارسال",
                            ),
                            format!(
                                "{} / {}",
                                format_number(&a["rx_speed"], "rate"),
                                format_number(&a["tx_speed"], "rate")
                            ),
                        ),
                    ];
                    for (k, name) in [
                        ("mac", t("Physical address", "نشانی فیزیکی")),
                        ("mtu", "MTU".into()),
                        ("metric", t("IPv4 interface metric", "اولویت رابط IPv4")),
                        ("metric6", t("IPv6 interface metric", "اولویت رابط IPv6")),
                        ("index", t("Interface index", "شماره رابط")),
                    ] {
                        if !a[k].is_null() && a[k] != "" {
                            device.push(value(
                                k,
                                name,
                                a[k].as_str()
                                    .map(String::from)
                                    .unwrap_or_else(|| a[k].to_string()),
                            ))
                        }
                    }
                    device.push(link("network-advancedsettings"));
                    cards.push(group(t("Hardware details", "جزئیات سخت‌افزار"), device));
                }
            }
            3 => {
                cards.push(json!({"special":"tests"}));
            }
            _ => {
                for (en, fa, ids) in [
                    (
                        "Connections",
                        "اتصال‌ها",
                        &[
                            "network-wifi",
                            "network-wifisettings",
                            "network-ethernet",
                            "network-cellular",
                            "network-dialup",
                            "network-airplanemode",
                        ][..],
                    ),
                    (
                        "Sharing & remote access",
                        "اشتراک‌گذاری و دسترسی از راه دور",
                        &[
                            "network-mobilehotspot",
                            "network-vpn",
                            "network-proxy",
                            "network-directaccess",
                        ][..],
                    ),
                    (
                        "Management",
                        "مدیریت",
                        &[
                            "network-status",
                            "network-advancedsettings",
                            "wifi-provisioning",
                        ][..],
                    ),
                ] {
                    cards.push(group(t(en, fa), ids.iter().map(|id| link(id)).collect()))
                }
                let mut paths = Vec::new();
                for (en, fa, path, path_fa) in [
                    (
                        "DNS & encrypted DNS",
                        "تنظیم DNS و DNS رمزگذاری شده",
                        "Network & internet › Wi-Fi or Ethernet › Properties › DNS server assignment › Edit",
                        "شبکه و اینترنت › وای‌فای یا اترنت › ویژگی‌ها › تخصیص DNS › ویرایش",
                    ),
                    (
                        "IP assignment",
                        "تخصیص IP",
                        "Network & internet › Wi-Fi or Ethernet › Properties › IP assignment › Edit",
                        "شبکه و اینترنت › وای‌فای یا اترنت › ویژگی‌ها › تخصیص IP › ویرایش",
                    ),
                    (
                        "Metered connection",
                        "اتصال محدود",
                        "Network & internet › Wi-Fi or Ethernet › Properties › Metered connection",
                        "شبکه و اینترنت › وای‌فای یا اترنت › ویژگی‌ها › اتصال محدود",
                    ),
                    (
                        "Data limits & usage by app",
                        "سقف مصرف و مصرف هر برنامه",
                        "Network & internet › Advanced network settings › Data usage",
                        "شبکه و اینترنت › تنظیمات پیشرفته شبکه › مصرف داده",
                    ),
                    (
                        "Network profile",
                        "نوع شبکه",
                        "Network & internet › Wi-Fi or Ethernet › Properties › Network profile type",
                        "شبکه و اینترنت › وای‌فای یا اترنت › ویژگی‌ها › نوع شبکه",
                    ),
                    (
                        "Sharing options",
                        "گزینه‌های اشتراک‌گذاری",
                        "Network & internet › Advanced network settings › Advanced sharing settings",
                        "شبکه و اینترنت › تنظیمات پیشرفته شبکه › اشتراک‌گذاری پیشرفته",
                    ),
                    (
                        "Internet options",
                        "گزینه‌های اینترنت",
                        "Control Panel › Network and Internet › Internet Options",
                        "کنترل پنل › شبکه و اینترنت › گزینه‌های اینترنت",
                    ),
                ] {
                    let path = t(path, path_fa);
                    paths.push(row(
                        en,
                        t(en, fa),
                        &path,
                        vec![json!({"label":t("Copy path","کپی مسیر"),"copy":path})],
                    ))
                }
                cards.push(group(
                    t("Manual paths in Windows", "مسیرهای دستی در ویندوز"),
                    paths,
                ));
            }
        }
        cards
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguishes_link_rate_from_bytes() {
        assert_eq!(format_number(&json!(100_000_000), "rate"), "100.0 Mbps");
        assert_eq!(format_number(&json!(1048576), "bytes"), "1.00 MiB");
        assert_eq!(format_number(&Value::Null, "rate"), "—");
    }
}

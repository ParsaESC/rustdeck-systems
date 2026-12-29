use crate::{edit::Editor, history::History};
use application::Engine;
use deck_windows::{Output, WindowsProvider};
use domain::{DraftChange, ObservedValue, Profile, Run, Setting, SettingsProvider};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
type Fallible<T> = Result<T, String>;
/// Identity sequences of the index-addressed lists, for change detection
/// (see [`App::list_snapshot`]).
type ListSnapshot = (
    Vec<String>,
    Vec<(String, String)>,
    Vec<(String, String)>,
    Vec<String>,
    Option<Vec<(String, String, bool)>>,
);
pub struct App {
    pub net: crate::internet::Internet,
    pub engine: Engine,
    pub provider: WindowsProvider,
    pub profiles: Vec<Profile>,
    pub runs: Vec<Run>,
    pub obs: BTreeMap<String, Fallible<ObservedValue>>,
    pub info: BTreeMap<String, Fallible<String>>,
    pub outputs: Vec<Output>,
    pub target: String,
    pub fa: bool,
    pub prefs: Value,
    pub pins: Vec<String>,
    pub editing_pins: bool,
    pub control_filter: usize,
    pub look: Value,
    pub page: String,
    pub back: Vec<String>,
    pub forward: Vec<String>,
    pub focus: String,
    pub draft: Vec<DraftChange>,
    pub excluded: BTreeSet<usize>,
    pub review: bool,
    pub source: Option<String>,
    pub undo: Option<String>,
    pub skipped: Vec<String>,
    pub notice: String,
    pub suggestion: Option<usize>,
    pub edit: Editor,
    pub hist: History,
    pub sort: bool,
    pub battery: Option<bool>,
    pub mapping: Option<Profile>,
    pub pending: Vec<DraftChange>,
    pub conflicts: Vec<String>,
    pub maps: BTreeMap<String, String>,
    pub system_fa: bool,
    pub disabled: bool,
    /// Generation of every index-addressed list the view can act on
    /// (profiles, draft, editor settings, rules, pins). Index actions carry
    /// the generation they were rendered with (`delete:{generation}:{i}`); dispatch
    /// bumps it whenever one of those lists changes, so a click queued
    /// against an older rendering is rejected instead of landing on whatever
    /// item now sits at that index.
    pub list_gen: u64,
    subscription: Option<deck_windows::Subscription>,
}
fn pins() -> Vec<String> {
    ["audio.volume", "mouse.speed", "display", "bluetooth"]
        .map(String::from)
        .to_vec()
}

/// Format an index action with the list generation it was rendered against:
/// `delete:{generation}:{i}`. Parsed back by [`parse_gen_index`].
pub(crate) fn gen_action(cmd: &str, generation: u64, i: usize) -> String {
    format!("{cmd}:{generation}:{i}")
}

/// Recover the index from a `{generation}:{i}` action argument, but only when the
/// generation still matches the current lists. A missing, malformed or stale
/// generation yields `None` so the caller can reject the action instead of
/// guessing which item the user meant.
pub(crate) fn parse_gen_index(arg: &str, generation: u64) -> Option<usize> {
    let (seen, index) = arg.split_once(':')?;
    if seen.parse::<u64>().ok()? != generation {
        return None;
    }
    index.parse().ok()
}

/// Strict choice-index parsing for action values. The view sends the
/// selected index as a decimal string; anything else (non-numeric,
/// negative, or past the last option) is invalid and must be rejected
/// rather than coerced to a default option. In particular an invalid
/// scroll-mode value must never become a "lines, 3" draft.
pub(crate) fn parse_choice_index(val: &str, options: usize) -> Option<usize> {
    val.parse::<usize>().ok().filter(|&i| i < options)
}

/// Strict boolean parsing for switch/check action values. Only the
/// `true`/`false` the view sends (any casing) are valid; anything else
/// is invalid instead of silently meaning "off".
pub(crate) fn parse_bool_value(val: &str) -> Option<bool> {
    if val.eq_ignore_ascii_case("true") {
        Some(true)
    } else if val.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

/// Bilingual rejection for an invalid action value, in the UI language.
pub(crate) fn invalid_value_message(fa: bool) -> String {
    if fa {
        "مقدار نامعتبر است. چیزی تغییر نکرد؛ گزینه‌های فعلی را بررسی کنید و دوباره تلاش کنید."
    } else {
        "Invalid value. Nothing was changed; review the current options and try again."
    }
    .into()
}

/// Keep the current output while it still exists. A removed output (or no
/// selection yet) falls back to the default output, then the first; an empty
/// list clears the selection.
fn repair_output_target(target: &str, outputs: &[Output]) -> String {
    if !target.is_empty() && outputs.iter().any(|o| o.id == target) {
        return target.into();
    }
    outputs
        .iter()
        .find(|o| o.default && !o.id.is_empty())
        .or_else(|| outputs.iter().find(|o| !o.id.is_empty()))
        .map(|o| o.id.clone())
        .unwrap_or_default()
}

/// Join a success notice with a refresh warning without hiding either.
fn with_warning(notice: &str, warning: &str) -> String {
    if notice.is_empty() {
        warning.into()
    } else {
        format!("{notice}  {warning}")
    }
}

impl App {
    pub fn new(req: &Value) -> Fallible<Self> {
        let mut engine = Engine::open()?;
        let mut provider = WindowsProvider::new()?;
        let recovered = engine.recover(&mut provider)?;
        let prefs = engine.get("preferences")?.unwrap_or(json!({}));
        let saved = engine
            .get("pins")?
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_else(pins);
        let mut s = Self {
            net: crate::internet::Internet::default(),
            engine,
            provider,
            prefs,
            pins: saved,
            editing_pins: false,
            control_filter: 0,
            profiles: vec![],
            runs: vec![],
            obs: BTreeMap::new(),
            info: BTreeMap::new(),
            outputs: vec![],
            target: String::new(),
            fa: false,
            look: Value::Null,
            page: if std::env::args().any(|a| a == "--settings") {
                "preferences"
            } else {
                "home"
            }
            .into(),
            back: vec![],
            forward: vec![],
            focus: String::new(),
            draft: vec![],
            excluded: BTreeSet::new(),
            review: false,
            source: None,
            undo: None,
            skipped: vec![],
            notice: String::new(),
            suggestion: None,
            edit: Editor::default(),
            hist: History::default(),
            sort: false,
            battery: None,
            mapping: None,
            pending: vec![],
            conflicts: vec![],
            maps: BTreeMap::new(),
            system_fa: req["fa"] == true,
            disabled: false,
            list_gen: 1,
            subscription: deck_windows::subscribe(
                req["hwnd"].as_i64().unwrap_or_default() as isize,
                0x8001,
            )
            .ok(),
        };
        s.appearance();
        s.refresh();
        s.power_change(s.battery)?;
        if !recovered.is_empty() {
            s.notice = s.t(
                "An interrupted run was checked. Inspect History before applying again.",
                "اجرای ناتمام بررسی شد. پیش از اعمال دوباره، تاریخچه را بررسی کنید.",
            )
        }
        Ok(s)
    }
    fn appearance(&mut self) {
        if let Some(path) = ui::look::path()
            && let Ok(v) = ui::look::load(&path)
        {
            self.look = v
        }
        let launch = ui::look::language();
        let language = self.prefs["lang"]
            .as_str()
            .filter(|v| *v != "auto")
            .or_else(|| self.look["language"].as_str())
            .unwrap_or(&launch);
        self.fa = match language {
            "fa" => true,
            "en" => false,
            _ => self.system_fa,
        };
    }
    pub fn t(&self, en: &str, fa: &str) -> String {
        if self.fa { fa } else { en }.into()
    }
    /// Index action string stamped with the current list generation.
    pub(crate) fn action(&self, cmd: &str, i: usize) -> String {
        gen_action(cmd, self.list_gen, i)
    }
    /// Index from a generation-stamped action argument, or a bilingual
    /// rejection when the list moved on since the action was rendered.
    pub(crate) fn stale_index(&self, arg: &str) -> Fallible<usize> {
        parse_gen_index(arg, self.list_gen).ok_or_else(|| {
            self.t(
                "The list changed. Review the current items and try again.",
                "فهرست تغییر کرده است. موارد فعلی را بررسی کنید و دوباره تلاش کنید.",
            )
        })
    }
    /// Reject an invalid enum/mode/numeric action value bilingually
    /// instead of coercing it to a default. Callers validate before
    /// mutating, so "nothing was changed" holds.
    pub(crate) fn invalid_value<T>(&self) -> Fallible<T> {
        Err(invalid_value_message(self.fa))
    }
    /// Choice index from an action value, or a bilingual rejection when
    /// it is not one of the `options` rendered choices.
    pub(crate) fn choice_index(&self, val: &str, options: usize) -> Fallible<usize> {
        match parse_choice_index(val, options) {
            Some(i) => Ok(i),
            None => self.invalid_value(),
        }
    }
    /// Boolean from a switch/check action value, or a bilingual
    /// rejection when it is neither `true` nor `false`.
    pub(crate) fn bool_value(&self, val: &str) -> Fallible<bool> {
        match parse_bool_value(val) {
            Some(b) => Ok(b),
            None => self.invalid_value(),
        }
    }
    /// Identity sequence of every list an index action can address, for
    /// change detection. An index keeps meaning the same item exactly when
    /// its list's identity sequence is unchanged, so values are excluded:
    /// editing a draft or editor value must not invalidate queued actions
    /// for the same items, while adding, removing, renaming or reordering
    /// items must.
    fn list_snapshot(&self) -> ListSnapshot {
        (
            self.profiles.iter().map(|p| p.name.clone()).collect(),
            self.draft
                .iter()
                .map(|d| (d.before.id.clone(), d.before.target.clone()))
                .collect(),
            self.edit.settings_snapshot(),
            self.pins.clone(),
            self.rules_snapshot(),
        )
    }
    pub fn name(&self, id: &str) -> String {
        catalog::find(id)
            .map(|e| e.title(self.fa))
            .unwrap_or(id)
            .to_owned()
    }
    pub fn output_name(&self, id: &str) -> String {
        if id.is_empty() {
            return self.t("No active output", "خروجی فعال نیست");
        }
        if id == "user" {
            return self.t("Current user", "کاربر فعلی");
        }
        if let Some((i, o)) = self.outputs.iter().enumerate().find(|(_, o)| o.id == id) {
            if self.outputs.iter().filter(|x| x.name == o.name).count() > 1 {
                format!("{} · {}", o.name, i + 1)
            } else {
                o.name.clone()
            }
        } else {
            self.t("Disconnected output", "خروجی قطع شده")
        }
    }
    pub fn go(&mut self, page: &str) {
        if page != self.page {
            self.back
                .push(std::mem::replace(&mut self.page, page.into()));
            self.forward.clear();
        }
        self.focus.clear();
        self.editing_pins = false;
    }
    pub(crate) fn refresh_audio(&mut self) {
        let result = self.provider.outputs_with_skipped();
        let why = result.as_ref().err().cloned();
        let (outputs, skipped) = result.unwrap_or_default();
        self.outputs = outputs;
        if !skipped.is_empty() {
            // Isolated device failures are reported, not hidden: the
            // readable outputs above still load normally.
            let warning = self.t(
                "Some audio outputs could not be read and were skipped; the rest loaded normally.",
                "برخی خروجی‌های صدا خوانده نشدند و کنار گذاشته شدند؛ بقیه به‌صورت عادی بارگذاری شدند.",
            );
            if !self.notice.contains(&warning) {
                self.notice = with_warning(&self.notice, &warning);
            }
        }
        self.target = repair_output_target(&self.target, &self.outputs);
        for id in ["audio.volume", "audio.mute"] {
            let v = if self.target.is_empty() {
                Err(why
                    .clone()
                    .unwrap_or_else(|| self.t("No active output", "خروجی فعال نیست")))
            } else {
                self.provider.read(id, &self.target)
            };
            self.obs.insert(id.into(), v);
        }
    }
    fn refresh(&mut self) {
        if self.page == "network" {
            self.net.reload();
        }
        self.refresh_audio();
        for entry in catalog::entries()
            .iter()
            .filter(|e| e.kind == "direct" && e.category != "audio")
        {
            self.obs
                .insert(entry.id.into(), self.provider.read(entry.id, "user"));
        }
        self.info = self.provider.info_localized(self.fa).into_iter().collect();
        self.hist.checked = crate::history::now();
        self.battery = deck_windows::power().ok().flatten();
    }
    pub fn observed(&self, id: &str) -> Option<&ObservedValue> {
        self.obs.get(id)?.as_ref().ok()
    }
    fn edit_value(&mut self, id: &str, val: &str) -> Fallible<()> {
        if self.undo.is_some() {
            return Err(self.t(
                "Finish or discard the undo preview first.",
                "ابتدا مرور بازگشت را تمام کنید.",
            ));
        }
        if catalog::find(id).is_none() {
            return self.invalid_value();
        }
        let before = self.observed(id).ok_or("3: No reading")?.clone();
        let value = match val {
            "true" => json!(true),
            "false" => json!(false),
            "page" if id == "mouse.lines" => json!({"mode":"page"}),
            _ => {
                let n = val
                    .parse::<u32>()
                    .map_err(|_| self.t("Enter a whole number.", "یک عدد صحیح وارد کنید."))?;
                if id == "mouse.lines" {
                    json!({"mode":"lines","count":n})
                } else {
                    json!(n)
                }
            }
        };
        domain::validate(id, &value)?;
        self.draft = domain::merge_drafts(&self.draft, &[DraftChange { before, value }], true);
        self.excluded.clear();
        self.source = None;
        if self.draft.is_empty() {
            self.review = false
        }
        Ok(())
    }
    pub fn template(&self, i: usize) -> Profile {
        let setting = |id: &str, value: Value| Setting {
            id: id.into(),
            target: if id.starts_with("audio.") {
                if self.target.is_empty() {
                    "output:1".into()
                } else {
                    self.target.clone()
                }
            } else {
                "user".into()
            },
            value,
        };
        match i {
            0 => Profile {
                name: self.t("Presentation", "ارائه"),
                settings: vec![
                    setting("audio.volume", json!(32)),
                    setting("mouse.speed", json!(7)),
                    setting("mouse.lines", json!({"mode":"lines","count":2})),
                ],
            },
            1 => Profile {
                name: self.t("Silent study", "مطالعه بی‌صدا"),
                settings: vec![
                    setting("audio.mute", json!(true)),
                    setting("mouse.lines", json!({"mode":"lines","count":6})),
                ],
            },
            _ => Profile {
                name: self.t("Daily work", "کار روزانه"),
                settings: self
                    .obs
                    .values()
                    .filter_map(|v| v.as_ref().ok())
                    .map(|v| setting(&v.id, v.value.clone()))
                    .collect(),
            },
        }
    }
    pub fn unmapped(&self) -> Vec<String> {
        self.mapping
            .iter()
            .flat_map(|p| &p.settings)
            .filter(|s| s.target != "user" && !self.outputs.iter().any(|o| o.id == s.target))
            .map(|s| s.target.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
    fn profile(&mut self, p: Profile) -> Fallible<()> {
        if self.undo.is_some() {
            return Err(self.t(
                "Finish the undo preview first.",
                "ابتدا مرور بازگشت را تمام کنید.",
            ));
        }
        self.maps.clear();
        self.mapping = Some(p);
        self.suggestion = None;
        if self.unmapped().is_empty() {
            self.preview()?
        }
        Ok(())
    }
    fn preview(&mut self) -> Fallible<()> {
        let Some(profile) = self.mapping.clone() else {
            return Ok(());
        };
        self.pending.clear();
        self.conflicts.clear();
        self.skipped.clear();
        for s in &profile.settings {
            let target = self.maps.get(&s.target).unwrap_or(&s.target);
            if target.is_empty() {
                self.skipped.push(format!(
                    "{} · {}",
                    self.name(&s.id),
                    self.t("Skipped", "کنار گذاشته شد")
                ));
                continue;
            }
            if self
                .pending
                .iter()
                .any(|c| c.before.id == s.id && c.before.target == *target)
            {
                return Err(self.t(
                    "Choose distinct outputs for this profile.",
                    "خروجی‌های متفاوت انتخاب کنید.",
                ));
            }
            let before = self.provider.read(&s.id, target)?;
            if let Some(d) = self.draft.iter().find(|d| d.before.same_key(&before))
                && d.value != s.value
            {
                self.conflicts.push(format!(
                    "{}   {}  /  {}",
                    self.name(&s.id),
                    self.display(&s.id, &d.value),
                    self.display(&s.id, &s.value)
                ));
            }
            self.pending.push(DraftChange {
                before,
                value: s.value.clone(),
            });
        }
        if self.conflicts.is_empty() {
            self.merge(true)
        }
        Ok(())
    }
    fn merge(&mut self, replace: bool) {
        self.source = self.mapping.take().map(|p| p.name);
        self.draft = domain::merge_drafts(&self.draft, &self.pending, replace);
        self.pending.clear();
        self.conflicts.clear();
        self.excluded.clear();
        self.review = !self.draft.is_empty();
        if !self.review {
            self.notice = if self.skipped.is_empty() {
                self.t(
                    "Already matches the current settings.",
                    "با وضعیت فعلی مطابق است.",
                )
            } else {
                self.skipped.join("\n")
            }
        }
    }
    fn discard(&mut self) {
        self.draft.clear();
        self.review = false;
        self.excluded.clear();
        self.skipped.clear();
        self.source = None;
        self.undo = None;
    }
    fn undo_plan(&mut self, id: &str) -> Fallible<()> {
        if !self.draft.is_empty() {
            return Err(self.t(
                "Save or discard the current draft first.",
                "ابتدا پیش‌نویس فعلی را ذخیره کنید یا کنار بگذارید.",
            ));
        }
        let (draft, skipped) = self.engine.undo_plan(&mut self.provider, id)?;
        self.draft = draft;
        self.skipped = skipped;
        self.review = true;
        self.undo = Some(id.into());
        self.source = None;
        Ok(())
    }
    pub fn selected(&self) -> Vec<DraftChange> {
        self.draft
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.excluded.contains(i))
            .map(|(_, x)| x.clone())
            .collect()
    }
    fn apply(&mut self, confirmed: bool) -> Fallible<()> {
        if !self.review || self.mapping.is_some() {
            return Err("4: Review required".into());
        }
        let selected = self.selected();
        let src = if self.undo.is_some() {
            "undo"
        } else if self.source.is_some() {
            "profile"
        } else {
            "manual"
        };
        let run = self.engine.apply(
            &mut self.provider,
            &selected,
            src,
            self.source.as_deref(),
            self.undo.as_deref(),
            confirmed,
        )?;
        self.draft.retain(|d| {
            !run.items
                .iter()
                .any(|it| it.status == "verified" && it.before.same_key(&d.before))
        });
        let count = run
            .items
            .iter()
            .filter(|it| it.status == "verified")
            .count();
        self.notice = if self.fa {
            format!(
                "{count} تغییر {}.",
                if self.undo.is_some() {
                    "بازگشت"
                } else {
                    "تأیید شد"
                }
            )
        } else {
            format!(
                "{count} {}.",
                if self.undo.is_some() {
                    "restored"
                } else {
                    "verified"
                }
            )
        };
        if !self.skipped.is_empty() {
            self.notice
                .push_str(&format!("  {}", self.skipped.join(" · ")))
        }
        self.excluded.clear();
        self.refresh();
        if run.status == "verified" {
            self.review = false;
            if self.draft.is_empty() {
                self.discard()
            }
        } else {
            self.notice.push_str(&self.t(
                " Check History for incomplete items.",
                " تاریخچه را برای موارد ناتمام بررسی کنید.",
            ));
            self.review = false;
            self.go("history");
            self.history_action(&format!("hist:run:{}", run.id), "")?;
        }
        Ok(())
    }
    fn move_pin(&mut self, i: usize, j: usize) -> Fallible<()> {
        if i >= self.pins.len() || j >= self.pins.len() {
            return self.invalid_value();
        }
        let pin = self.pins.remove(i);
        self.pins.insert(j, pin);
        self.engine.put("pins", &json!(self.pins))?;
        Ok(())
    }
    fn act(&mut self, a: &str, val: &str) -> Fallible<()> {
        let (cmd, arg) = a.split_once(':').unwrap_or((a, ""));
        match cmd {
            "net" => self.network_action(arg, val)?,
            "start" => {}
            "look" => {
                self.appearance();
                self.refresh()
            }
            "refresh" => self.refresh(),
            "audio" => self.refresh_audio(),
            "devices" => {
                if let Some(s) = &mut self.subscription {
                    // A failed re-registration means volume notifications may
                    // be stale; say so instead of silently trusting them.
                    let stale = match s.refresh() {
                        Ok(skipped) => !skipped.is_empty(),
                        Err(_) => true,
                    };
                    if stale {
                        let warning = self.t(
                            "Audio change notifications could not be renewed for every output, so the volume shown may be out of date. Refresh to check.",
                            "اعلان تغییرات صدا برای همهٔ خروجی‌ها تمدید نشد، پس حجم نمایش‌داده‌شده ممکن است قدیمی باشد. برای بررسی، تازه‌سازی کنید.",
                        );
                        if !self.notice.contains(&warning) {
                            self.notice = with_warning(&self.notice, &warning);
                        }
                    }
                }
                self.refresh()
            }
            "power" => {
                self.refresh();
                self.power_change(self.battery)?
            }
            "nav" if arg == "controls" => {
                self.go("controls");
                self.control_filter = 0;
                self.refresh();
            }
            "controlFilter" => {
                // "All categories" plus one entry per direct category,
                // matching the choices rendered in pages.rs.
                let options = crate::pages::direct_categories().len() + 1;
                self.control_filter = self.choice_index(val, options)?;
            }
            "nav" => {
                let Some(e) = catalog::find(arg) else {
                    return self.invalid_value();
                };
                if e.category == "network" {
                    self.net.tab = if e.kind == "link" { 4 } else { 0 };
                }
                self.go(e.category);
                self.focus = arg.into();
                self.refresh();
            }
            "back" => {
                if let Some(p) = self.back.pop() {
                    self.forward.push(std::mem::replace(&mut self.page, p))
                }
            }
            "forward" => {
                if let Some(p) = self.forward.pop() {
                    self.back.push(std::mem::replace(&mut self.page, p))
                }
            }
            "pins" => self.editing_pins = !self.editing_pins,
            "pin" => {
                if let Some(i) = self.pins.iter().position(|p| p == arg) {
                    // Unpinning stays valid even for an id the catalog no
                    // longer knows; pinning an unknown id is rejected.
                    self.pins.remove(i);
                } else if catalog::find(arg).is_some() {
                    self.pins.push(arg.into())
                } else {
                    return self.invalid_value();
                }
                self.engine.put("pins", &json!(self.pins))?;
            }
            "up" => {
                let i = self.stale_index(arg)?;
                self.move_pin(i, i.saturating_sub(1))?
            }
            "down" => {
                let i = self.stale_index(arg)?;
                self.move_pin(i, i.saturating_add(1))?
            }
            "move" => {
                let i = self.choice_index(arg, self.pins.len())?;
                let j = self.choice_index(val, self.pins.len())?;
                self.move_pin(i, j)?
            }
            "output" => {
                // The selector appends one extra entry for a disconnected
                // current target (pages.rs); re-selecting it keeps the
                // target. Any other out-of-range index is invalid.
                let disconnected = self.outputs.len();
                let idx = self.choice_index(val, disconnected + 1)?;
                if idx == disconnected {
                    if self.target.is_empty() || self.outputs.iter().any(|o| o.id == self.target) {
                        return self.invalid_value();
                    }
                } else {
                    self.target = self.outputs[idx].id.clone();
                    self.refresh_audio()
                }
            }
            "set" => self.edit_value(arg, val)?,
            "propose" => {
                self.edit_value(arg, val)?;
                self.review = !self.draft.is_empty()
            }
            "mode" => {
                // Only the two rendered choices are valid: 0 = lines
                // (drafted at the default count, as before), 1 = one
                // page. Anything else is rejected, never drafted as
                // "lines, 3".
                let value = match self.choice_index(val, 2)? {
                    1 => "page",
                    _ => "3",
                };
                self.edit_value("mouse.lines", value)?
            }
            "open" => {
                let Some(suffix) = catalog::find(arg).and_then(|e| e.suffix) else {
                    return self.invalid_value();
                };
                deck_windows::launch(suffix)?;
                self.notice = self.t(
                    "Windows accepted the request. You can also copy the path.",
                    "ویندوز درخواست را پذیرفت. می‌توانید مسیر را کپی کنید.",
                )
            }
            "review" => self.review = !self.draft.is_empty(),
            "closeReview" => {
                self.review = false;
                if self.draft.is_empty() {
                    self.discard()
                }
            }
            "discard" => self.discard(),
            "include" => {
                let i = self.stale_index(arg)?;
                if i >= self.draft.len() {
                    return self.invalid_value();
                }
                if self.bool_value(val)? {
                    self.excluded.remove(&i);
                } else {
                    self.excluded.insert(i);
                }
            }
            "apply" => {
                // Plain Apply sends no value; the confirmation dialog
                // sends "confirmed". Anything else is invalid rather
                // than silently unconfirmed.
                let confirmed = match val {
                    "" => false,
                    "confirmed" => true,
                    _ => return self.invalid_value(),
                };
                self.apply(confirmed)?
            }
            "undo" => self.undo_plan(arg)?,
            "undoLast" => {
                if let Some(id) = self
                    .runs
                    .iter()
                    .find(|r| r.undo_of.is_none() && r.items.iter().any(|i| i.status == "verified"))
                    .map(|r| r.id.clone())
                {
                    self.undo_plan(&id)?
                }
            }
            "reviewProfile" => {
                let i = self.stale_index(arg)?;
                let Some(p) = self.profiles.get(i).cloned() else {
                    return self.invalid_value();
                };
                self.profile(p)?
            }
            "template" => {
                // Three templates exist (0, 1, 2); any other index is
                // invalid instead of falling through to "Daily work".
                let i = self.choice_index(arg, 3)?;
                self.profile(self.template(i))?
            }
            "saveTemplate" => {
                let i = self.choice_index(arg, 3)?;
                self.engine.save_profile(None, &self.template(i))?
            }
            "map" => {
                let unmapped = self.unmapped();
                let i = self.choice_index(arg, unmapped.len())?;
                // The last rendered option skips the output (empty
                // target); past it is invalid, not another skip.
                let idx = self.choice_index(val, self.outputs.len() + 1)?;
                let target = self
                    .outputs
                    .get(idx)
                    .map(|o| o.id.clone())
                    .unwrap_or_default();
                self.maps.insert(unmapped[i].clone(), target);
            }
            "preview" => {
                if self.unmapped().iter().any(|k| !self.maps.contains_key(k)) {
                    return Err(self.t(
                        "Select an output or skip it.",
                        "یک خروجی انتخاب کنید یا کنار بگذارید.",
                    ));
                }
                self.preview()?
            }
            "merge" => match arg {
                "keep" => self.merge(false),
                "replace" => self.merge(true),
                _ => return self.invalid_value(),
            },
            "cancel" => {
                self.mapping = None;
                self.conflicts.clear();
                self.pending.clear();
                self.suggestion = None;
            }
            "sort" => self.sort = self.choice_index(val, 2)? == 1,
            "delete" => self.remove_profile(self.stale_index(arg)?)?,
            "import" => {
                self.engine.import_profile(Path::new(val))?;
                self.notice = self.t(
                    "Profile imported. No settings changed.",
                    "پروفایل وارد شد. تنظیمات تغییری نکرد.",
                )
            }
            "export" => {
                let i = self.stale_index(arg)?;
                let Some(p) = self.profiles.get(i) else {
                    return self.invalid_value();
                };
                self.engine.export_profile(&p.name, Path::new(val), true)?;
                self.notice = self.t("Profile exported.", "پروفایل صادر شد.")
            }
            "ed" => self.editor(a, val)?,
            "hist" => self.history_action(a, val)?,
            "pref" => {
                // Validate the key and value before storing anything: an
                // out-of-range choice must not be saved as null, an
                // unknown key must not be invented as a boolean, and a
                // switch value other than true/false is not "off".
                let value = match arg {
                    "lang" => json!(["auto", "en", "fa"][self.choice_index(val, 3)?]),
                    "theme" => {
                        json!(["auto", "light", "dark", "system"][self.choice_index(val, 4)?])
                    }
                    "material" => {
                        json!(
                            ["auto", "solid", "mica", "acrylic", "glass"]
                                [self.choice_index(val, 5)?]
                        )
                    }
                    "retention" => {
                        let idx = self.choice_index(val, 4)?;
                        self.engine.set_retention([10, 30, 100, 0][idx])?;
                        json!(idx)
                    }
                    "accent" | "compact" | "motion" => json!(self.bool_value(val)?),
                    _ => return self.invalid_value(),
                };
                self.prefs[arg] = value;
                self.engine.put("preferences", &self.prefs)?;
                self.appearance();
                if arg == "lang" {
                    self.refresh()
                }
            }
            "reset" => {
                self.prefs = json!({});
                self.engine.put("preferences", &self.prefs)?;
                self.appearance();
                self.refresh()
            }
            "clearHistory" => {
                self.engine.clear_history()?;
                if self.undo.is_some() {
                    self.discard()
                }
            }
            "clearData" => {
                self.engine.clear_data()?;
                self.discard();
                self.prefs = json!({});
                self.pins = pins();
                self.edit = Editor::default();
                self.hist = History::default();
                self.suggestion = None;
                self.go("home");
                self.appearance();
                self.refresh()
            }
            _ => {
                return Err(if self.fa {
                    format!("عملیات نامعتبر است: {cmd}")
                } else {
                    format!("Unknown action {cmd}")
                });
            }
        }
        Ok(())
    }
    pub fn dispatch(&mut self, a: &str, val: &str, req: &Value) -> Fallible<Value> {
        if a == "search" {
            return Ok(self.search(val));
        }
        // Back/forward only move through pages the notice already
        // belonged to, so they preserve it (the suggestion row renders
        // it); any other action starts a fresh notice scope.
        if !matches!(
            a,
            "look" | "refresh" | "audio" | "devices" | "power" | "back" | "forward"
        ) {
            self.notice.clear();
        }
        self.focus.clear();
        let before = self.list_snapshot();
        let result = self.act(a, val);
        if self.page == "network" && matches!(a, "back" | "forward") {
            self.net.reload();
        }
        if result.is_err() && a == "apply" {
            self.refresh()
        }
        // Reload profiles/history separately from the action result. A
        // reload failure must not mask a successful action (above all an
        // Apply the user might otherwise repeat): keep whatever reloaded,
        // keep the previous copy of whatever did not, and warn in the
        // notice. Only a failed action itself is reported as an error.
        let mut reload_error: Option<String> = None;
        match self.engine.profiles() {
            Ok(profiles) => self.profiles = profiles,
            Err(e) => {
                if reload_error.is_none() {
                    reload_error = Some(e);
                }
            }
        }
        match self.engine.history() {
            Ok(runs) => self.runs = runs,
            Err(e) => {
                if reload_error.is_none() {
                    reload_error = Some(e);
                }
            }
        }
        match self.engine.retention() {
            Ok(retention) => self.disabled = retention == 0,
            Err(e) => {
                if reload_error.is_none() {
                    reload_error = Some(e);
                }
            }
        }
        // Invalidate index actions rendered against the previous lists when
        // any of them changed, and also when a reload failed: then the true
        // list state is unknown, so a queued index cannot be trusted.
        if reload_error.is_some() || self.list_snapshot() != before {
            self.list_gen = self.list_gen.wrapping_add(1);
        }
        // The warning rides on this response only; it is not stored in the
        // notice, so a later successful refresh does not repeat it.
        let corrupt = self.engine.corrupt_rows().unwrap_or((0, 0));
        let corrupt_warning = (corrupt.0 + corrupt.1 > 0).then(|| {
            format!(
                "{} ({} / {})",
                self.t(
                    "Some saved profiles or history entries are damaged and were skipped; the rest loaded normally. They were not deleted.",
                    "برخی پروفایل‌ها یا تاریخچه‌های ذخیره‌شده آسیب دیده‌اند و رد شدند؛ بقیه عادی بارگذاری شدند. حذف نشده‌اند.",
                ),
                corrupt.0,
                corrupt.1
            )
        });
        let warning = if result.is_ok() {
            reload_error.as_ref().map(|e| {
                format!(
                    "{} ({})",
                    self.t(
                        "Refreshing profiles and history failed, so the list shown may be out of date. The action itself completed; do not repeat it without checking.",
                        "تازه‌سازی پروفایل‌ها و تاریخچه ناموفق بود؛ فهرست نمایش‌داده‌شده ممکن است به‌روز نباشد. خود عملیات انجام شده است؛ بدون بررسی آن را تکرار نکنید.",
                    ),
                    self.local_error(e)
                )
            })
        } else {
            None
        };
        let warning = match (warning, corrupt_warning) {
            (Some(a), Some(b)) => Some(with_warning(&a, &b)),
            (a, b) => a.or(b),
        };
        let mut view = self.view();
        if let Some(warning) = warning {
            view["notice"] = json!(with_warning(&self.notice, &warning));
        }
        if let Err(e) = result {
            view["error"] = json!(self.local_error(&e))
        }
        view["seq"] = req["seq"].clone();
        Ok(view)
    }
    pub fn local_error(&self, e: &str) -> String {
        if !self.fa || e.chars().any(|c| ('\u{0600}'..='\u{06ff}').contains(&c)) {
            return e.into();
        }
        let reason = match e.chars().next() {
            Some('2') => "ورودی نامعتبر است. نام، مقدار و قالب را بررسی کنید.",
            Some('3') => "دسترسی یا دستگاه لازم موجود نیست.",
            Some('4') => "وضعیت تغییر کرده یا تأیید لازم است. دوباره بررسی کنید.",
            Some('5') => "نتیجه تأیید نشد. تاریخچه را بررسی کنید.",
            _ => "عملیات کامل نشد. عیب‌یابی را بررسی کنید.",
        };
        format!("{reason}\n\u{2066}{e}\u{2069}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generation_stamped_actions_round_trip() {
        let action = gen_action("delete", 7, 2);
        assert_eq!(action, "delete:7:2");
        let (_, arg) = action.split_once(':').unwrap();
        assert_eq!(parse_gen_index(arg, 7), Some(2));
        assert_eq!(gen_action("ed:remove", 1, 0), "ed:remove:1:0");
    }
    #[test]
    fn stale_or_malformed_index_actions_are_rejected() {
        // Queued against generation 7, executed after the list changed.
        assert_eq!(parse_gen_index("7:0", 8), None);
        // Pre-generation format and other malformed arguments never guess.
        for arg in ["0", "", "x:0", "7:x", "7:", ":0", "7:0:1", "-1:0"] {
            assert_eq!(parse_gen_index(arg, 7), None, "{arg}");
        }
    }
    #[test]
    fn removed_output_selection_is_repaired_on_reload() {
        let output = |id: &str, default: bool| Output {
            id: id.into(),
            name: id.into(),
            default,
        };
        let outputs = vec![output("speakers", false), output("headphones", true)];
        // A still-present selection is kept, even when it is not the default.
        assert_eq!(repair_output_target("speakers", &outputs), "speakers");
        // A removed output re-selects the default, not a stale id.
        assert_eq!(repair_output_target("usb-gone", &outputs), "headphones");
        // Without a default, the first output is selected.
        let no_default = vec![output("a", false), output("b", false)];
        assert_eq!(repair_output_target("gone", &no_default), "a");
        // An empty list clears the selection instead of keeping a stale id.
        assert_eq!(repair_output_target("speakers", &[]), "");
        // Initial selection picks the default.
        assert_eq!(repair_output_target("", &outputs), "headphones");
    }
    #[test]
    fn invalid_choice_and_bool_values_are_rejected_not_coerced() {
        // The two rendered scroll-mode choices.
        assert_eq!(parse_choice_index("0", 2), Some(0));
        assert_eq!(parse_choice_index("1", 2), Some(1));
        // An invalid mode must not fall back to "lines, 3" (index 0),
        // and likewise for sort/template/pref-style choices.
        for val in ["2", "3", "-1", "", "page", "lines", " 1", "1.0", "x"] {
            assert_eq!(parse_choice_index(val, 2), None, "{val}");
        }
        assert_eq!(parse_choice_index("2", 3), Some(2));
        assert_eq!(parse_choice_index("3", 3), None);
        assert_eq!(parse_choice_index("0", 0), None);
        // Switch values: only true/false, never "anything else is off".
        assert_eq!(parse_bool_value("true"), Some(true));
        assert_eq!(parse_bool_value("false"), Some(false));
        assert_eq!(parse_bool_value("True"), Some(true));
        for val in ["", "1", "0", "yes", "on", "banana", " true"] {
            assert_eq!(parse_bool_value(val), None, "{val}");
        }
    }
    #[test]
    fn invalid_value_rejection_is_bilingual() {
        let en = invalid_value_message(false);
        let fa = invalid_value_message(true);
        assert!(en.contains("Invalid value"));
        assert!(fa.chars().any(|c| ('\u{0600}'..='\u{06ff}').contains(&c)));
        assert_ne!(en, fa);
    }
    #[test]
    fn refresh_warning_keeps_the_success_notice() {
        assert_eq!(with_warning("", "warn"), "warn");
        assert_eq!(with_warning("3 verified.", "warn"), "3 verified.  warn");
    }
}

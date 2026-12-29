//! Profile definitions and power suggestions. This module has no provider write path.
use crate::pages::{btn, group, icon, row};
use crate::state::App;
use domain::{Profile, Setting, display_value, normalize};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const RULES: &str = "automations";
#[derive(Default, Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Rule {
    name: String,
    profile: String,
    ac: bool,
    enabled: bool,
}

#[derive(Default)]
pub struct Editor {
    old: Option<String>,
    name: String,
    settings: Vec<Setting>,
    invalid: BTreeMap<usize, String>,
    filter: String,
    editing: Option<(Option<usize>, Rule)>,
    ac: Option<bool>,
    suggestions: Vec<String>,
}

impl Editor {
    /// Identity (setting id + target) of each setting in the form, in order,
    /// for list-generation change detection. Values are excluded: editing a
    /// value does not move any index, so it must not invalidate queued
    /// actions for the same items.
    pub(crate) fn settings_snapshot(&self) -> Vec<(String, String)> {
        self.settings
            .iter()
            .map(|s| (s.id.clone(), s.target.clone()))
            .collect()
    }
}

fn input(a: &str, label: &str, value: impl ToString) -> Value {
    json!({"a":a,"label":label,"type":"input","value":value.to_string()})
}
fn choice(a: &str, label: &str, value: usize, options: Vec<String>) -> Value {
    json!({"a":a,"label":label,"type":"choice","value":value,"options":options})
}
fn toggle(a: &str, label: &str, value: bool) -> Value {
    json!({"a":a,"label":label,"type":"switch","value":value})
}
fn parse_setting(id: &str, s: &str) -> Option<Value> {
    let s = normalize(s);
    let value = match id {
        _ if matches!(s.as_str(), "true" | "false") => {
            json!(s.parse::<bool>().ok()?)
        }
        "mouse.lines" => json!({"mode":"lines","count":s.parse::<u32>().ok()?}),
        _ => json!(s.parse::<u32>().ok()?),
    };
    domain::validate(id, &value).ok().map(|_| value)
}
fn suggestions(
    previous: Option<bool>,
    next: Option<bool>,
    rules: &[Rule],
    profiles: &[Profile],
) -> Vec<String> {
    if previous.is_none() || next.is_none() || previous == next {
        return Vec::new();
    }
    let mut names = Vec::new();
    for rule in rules.iter().filter(|r| r.enabled && Some(r.ac) == next) {
        if profiles
            .iter()
            .any(|p| p.name == rule.profile && !p.settings.is_empty())
            && !names.contains(&rule.profile)
        {
            names.push(rule.profile.clone())
        }
    }
    names
}

impl App {
    fn rules(&self) -> Result<Vec<Rule>, String> {
        match self.engine.get(RULES)? {
            None => Ok(Vec::new()),
            Some(v) => serde_json::from_value(v).map_err(|_| {
                self.t(
                    "Unable to read the saved rules.",
                    "خواندن قوانین ذخیره‌شده ممکن نیست.",
                )
            }),
        }
    }
    /// Atomic read-modify-write of the saved rules: the transform runs on
    /// the stored value under the writer lock, so a concurrent change is
    /// never overwritten from a stale snapshot.
    fn update_rules(
        &mut self,
        transform: impl FnOnce(&mut Vec<Rule>) -> Result<(), String>,
    ) -> Result<(), String> {
        let unreadable = self.t(
            "Unable to read the saved rules.",
            "خواندن قوانین ذخیره‌شده ممکن نیست.",
        );
        self.engine.update(RULES, |stored| {
            let mut rules: Vec<Rule> = match stored {
                None => Vec::new(),
                Some(v) => serde_json::from_value(v).map_err(|_| unreadable.clone())?,
            };
            transform(&mut rules)?;
            Ok(json!(rules))
        })
    }
    /// Identity of each saved rule, in order, for list-generation change
    /// detection. `enabled` is excluded so toggling a rule does not
    /// invalidate queued actions for the same rules. `None` when the rules
    /// cannot be read, which also counts as a change.
    pub(crate) fn rules_snapshot(&self) -> Option<Vec<(String, String, bool)>> {
        self.rules().ok().map(|rules| {
            rules
                .iter()
                .map(|r| (r.name.clone(), r.profile.clone(), r.ac))
                .collect()
        })
    }
    fn power_event_name(&self, ac: bool) -> String {
        if ac {
            self.t("Plugged in", "اتصال برق")
        } else {
            self.t("On battery", "رفتن روی باتری")
        }
    }
    /// The host restarts a five-second one-shot timer for each power notification.
    /// First discovery, unknown power and return to the same source are silent.
    pub fn power_change(&mut self, ac: Option<bool>) -> Result<(), String> {
        let previous = std::mem::replace(&mut self.edit.ac, ac);
        if previous == ac {
            return Ok(());
        }
        self.suggestion = None;
        self.edit.suggestions = suggestions(previous, ac, &self.rules()?, &self.profiles);
        if let Some(name) = self.edit.suggestions.first() {
            self.suggestion = self.profiles.iter().position(|p| &p.name == name);
            self.notice = format!(
                "{} · {}",
                self.power_event_name(ac == Some(true)),
                self.edit.suggestions.join(" · ")
            );
        }
        Ok(())
    }

    pub fn edit_page(&self) -> Vec<Value> {
        if self.page == "automations" {
            self.automations_page()
        } else {
            self.profile_form()
        }
    }

    fn automations_page(&self) -> Vec<Value> {
        let t = |en, fa| self.t(en, fa);
        let mut pages = Vec::new();
        let explanation = if self.edit.ac.is_none() {
            t(
                "No battery or power source detected. You can still test a rule.",
                "باتری یا منبع تغذیه شناسایی نشد. همچنان می‌توانید یک قانون را آزمایش کنید.",
            )
        } else {
            t(
                "Power changes suggest a review while RustDeck is open. Nothing is applied automatically.",
                "هنگام باز بودن برنامه تغییر منبع تغذیه فقط پیشنهاد مرور می‌دهد. هیچ تغییری خودکار اعمال نمی‌شود.",
            )
        };
        let create = if self.profiles.iter().any(|p| !p.settings.is_empty()) {
            btn("ed:rule", t("New rule", "قانون جدید"))
        } else {
            btn(
                "ed:capture",
                t("Create a profile first", "ابتدا پروفایل بسازید"),
            )
        };
        pages.push(group(
            t("Power source", "منبع تغذیه"),
            vec![row(
                "rule-head",
                self.edit
                    .ac
                    .map(|x| self.power_event_name(x))
                    .unwrap_or_else(|| t("Unavailable", "در دسترس نیست")),
                explanation,
                vec![create],
            )],
        ));
        let rules = match self.rules() {
            Ok(r) => r,
            Err(e) => {
                pages.push(group(
                    t("Saved rules", "قوانین ذخیره‌شده"),
                    vec![row("err", e, "", vec![])],
                ));
                return pages;
            }
        };
        if let Some((index, rule)) = &self.edit.editing {
            let names: Vec<_> = self
                .profiles
                .iter()
                .filter(|p| !p.settings.is_empty())
                .map(|p| p.name.clone())
                .collect();
            let position = names.iter().position(|name| name == &rule.profile);
            let mut rows = vec![
                row(
                    "rule-name",
                    t("Rule name", "نام قانون"),
                    "",
                    vec![input(
                        "ed:ruleName",
                        &t("Rule name", "نام قانون"),
                        &rule.name,
                    )],
                ),
                row(
                    "rule-event",
                    t("When", "رویداد"),
                    "",
                    vec![choice(
                        "ed:event",
                        &t("Power event", "رویداد برق"),
                        usize::from(!rule.ac),
                        vec![self.power_event_name(true), self.power_event_name(false)],
                    )],
                ),
            ];
            if names.is_empty() {
                rows.push(row(
                    "rule-target",
                    t("Profile required", "پروفایل لازم است"),
                    t(
                        "Save a profile with settings first.",
                        "ابتدا یک پروفایل با تنظیمات ذخیره کنید.",
                    ),
                    vec![],
                ));
            } else {
                let mut options = names;
                if position.is_none() {
                    options.insert(0, t("Choose a profile", "پروفایل را انتخاب کنید"))
                }
                rows.push(row(
                    "rule-target",
                    t("Suggest profile", "پیشنهاد پروفایل"),
                    "",
                    vec![choice(
                        "ed:target",
                        &t("Suggest profile", "پیشنهاد پروفایل"),
                        position.unwrap_or(0),
                        options,
                    )],
                ));
            }
            rows.push(row(
                "rule-enabled",
                t("Enabled", "فعال"),
                "",
                vec![toggle("ed:enabled", &t("Enabled", "فعال"), rule.enabled)],
            ));
            rows.push(row(
                "rule-save",
                t("Review only", "فقط مرور"),
                t(
                    "The rule runs only while this app is open.",
                    "قانون فقط هنگام باز بودن برنامه کار می‌کند.",
                ),
                vec![
                    btn("ed:cancelRule", t("Cancel", "لغو")),
                    btn("ed:saveRule", t("Save rule", "ذخیره قانون")),
                ],
            ));
            pages.push(group(
                if index.is_some() {
                    t("Edit rule", "ویرایش قانون")
                } else {
                    t("New rule", "قانون جدید")
                },
                rows,
            ));
        }
        let mut rows = Vec::new();
        for (i, rule) in rules.iter().enumerate() {
            let mut delete = icon(
                self.action("ed:deleteRule", i),
                t("Delete rule", "حذف قانون"),
                "\u{e74d}",
            );
            delete["confirm"] = json!(format!(
                "{} · {}",
                t("Delete rule?", "قانون حذف شود؟"),
                rule.name
            ));
            let mut actions = vec![
                btn(self.action("ed:test", i), t("Test", "آزمایش")),
                icon(
                    self.action("ed:rule", i),
                    t("Edit rule", "ویرایش قانون"),
                    "\u{e70f}",
                ),
                delete,
                toggle(&self.action("ed:toggle", i), &rule.name, rule.enabled),
            ];
            let connected = self
                .profiles
                .iter()
                .position(|p| p.name == rule.profile && !p.settings.is_empty());
            if let Some(index) = connected
                && self.edit.suggestions.contains(&rule.profile)
            {
                actions.insert(
                    0,
                    btn(self.action("reviewProfile", index), t("Review", "مرور")),
                );
            }
            let target = if connected.is_none() {
                t("Select a profile again", "پروفایل را دوباره انتخاب کنید")
            } else {
                rule.profile.clone()
            };
            rows.push(row(
                &format!("rule-{i}"),
                &rule.name,
                format!("{} · {target}", self.power_event_name(rule.ac)),
                actions,
            ));
        }
        if rows.is_empty() {
            rows.push(row(
                "rules-empty",
                t("No rules yet", "هنوز قانونی وجود ندارد"),
                t(
                    "Choose a power event and a saved profile.",
                    "یک رویداد برق و پروفایل ذخیره‌شده را انتخاب کنید.",
                ),
                vec![],
            ))
        }
        pages.push(group(t("Saved rules", "قوانین ذخیره‌شده"), rows));
        pages
    }

    fn profile_form(&self) -> Vec<Value> {
        let t = |en, fa| self.t(en, fa);
        let mut pages = vec![group(
            t("Profile details", "جزئیات پروفایل"),
            vec![
                row(
                    "edit-name",
                    t("Name", "نام"),
                    t(
                        "Save this definition without changing Windows.",
                        "تعریف پروفایل بدون تغییر ویندوز ذخیره می‌شود.",
                    ),
                    vec![input(
                        "ed:name",
                        &t("Profile name", "نام پروفایل"),
                        &self.edit.name,
                    )],
                ),
                row(
                    "edit-save",
                    t("Profile settings", "تنظیمات پروفایل"),
                    t(
                        "Review and apply separately from Profiles.",
                        "برای مرور و اعمال جداگانه به پروفایل‌ها بروید.",
                    ),
                    vec![
                        btn("ed:cancel", t("Cancel", "لغو")),
                        btn("ed:save", t("Save", "ذخیره")),
                    ],
                ),
            ],
        )];
        let mut rows = Vec::new();
        for (i, s) in self.edit.settings.iter().enumerate() {
            let label = catalog::find(&s.id)
                .map(|e| e.title(self.fa))
                .unwrap_or(&s.id);
            let action = self.action("ed:value", i);
            let mut controls = Vec::new();
            let mut hint = if s.id.starts_with("audio.") {
                if domain::is_portable(&s.target) {
                    format!(
                        "{} · {}",
                        s.target,
                        t("Choose output at review", "انتخاب خروجی هنگام مرور")
                    )
                } else {
                    self.output_name(&s.target)
                }
            } else {
                catalog::find(&s.id)
                    .map(|e| e.path(self.fa))
                    .unwrap_or_default()
            };
            let invalid = self.edit.invalid.get(&i);
            if let Some(b) = s.value.as_bool() {
                controls.push(toggle(&action, label, b))
            } else if s.id == "keyboard.delay" {
                controls.push(choice(
                    &action,
                    label,
                    s.value.as_u64().unwrap_or_default() as usize,
                    vec![
                        t("0 · Shortest", "۰ · کوتاه‌ترین"),
                        t("1 · Short", "۱ · کوتاه"),
                        t("2 · Long", "۲ · بلند"),
                        t("3 · Longest", "۳ · بلندترین"),
                    ],
                ))
            } else if s.id == "mouse.lines" {
                let page = s.value["mode"] == "page";
                controls.push(choice(
                    &self.action("ed:mode", i),
                    label,
                    usize::from(page),
                    vec![t("Lines", "خط"), t("One page", "یک صفحه")],
                ));
                if !page {
                    controls.push(input(
                        &action,
                        label,
                        invalid
                            .cloned()
                            .unwrap_or_else(|| s.value["count"].to_string()),
                    ))
                }
            } else {
                if let Some((min, max)) = domain::numeric_bounds(&s.id) {
                    hint = format!(
                        "{hint} · {min}–{max}{}",
                        if s.id == "audio.volume" { "%" } else { "" }
                    );
                }
                controls.push(input(
                    &action,
                    label,
                    invalid.cloned().unwrap_or_else(|| s.value.to_string()),
                ));
            }
            controls.push(icon(
                self.action("ed:remove", i),
                t("Remove from profile", "حذف از پروفایل"),
                "\u{e74d}",
            ));
            if invalid.is_some() {
                hint = format!("{} · {hint}", t("Invalid value", "مقدار نامعتبر"))
            }
            rows.push(row(&format!("edit-item-{i}"), label, hint, controls));
        }
        if !rows.is_empty() {
            pages.push(group(t("Included settings", "تنظیمات انتخاب‌شده"), rows))
        }
        let mut choices = vec![row(
            "edit-filter",
            t("Search settings", "جست‌وجوی تنظیمات"),
            t(
                "Add a current value, then edit it here.",
                "مقدار فعلی را اضافه کنید و همین‌جا تغییر دهید.",
            ),
            vec![input(
                "ed:filter",
                &t("Search settings", "جست‌وجوی تنظیمات"),
                &self.edit.filter,
            )],
        )];
        let entries: Vec<_> = if self.edit.filter.trim().is_empty() {
            catalog::entries().iter().collect()
        } else {
            catalog::search(&self.edit.filter)
                .iter()
                .map(|h| h.entry)
                .collect()
        };
        for entry in entries.into_iter().filter(|e| e.kind == "direct") {
            let (hint, controls) = match self.obs.get(entry.id).and_then(|r| r.as_ref().ok()) {
                Some(obs)
                    if self
                        .edit
                        .settings
                        .iter()
                        .any(|s| s.id == entry.id && s.target == obs.target) =>
                {
                    continue;
                }
                Some(_) => (
                    entry.path(self.fa),
                    vec![btn(format!("ed:add:{}", entry.id), t("Add", "افزودن"))],
                ),
                None => (
                    t(
                        "Current value unavailable · refresh with F5",
                        "مقدار فعلی در دسترس نیست · با F5 تازه کنید",
                    ),
                    vec![],
                ),
            };
            choices.push(row(
                &format!("add-{}", entry.id),
                entry.title(self.fa),
                hint,
                controls,
            ))
        }
        if choices.len() == 1 {
            choices.push(row(
                "edit-empty",
                t("No other matching settings", "تنظیم دیگری پیدا نشد"),
                "",
                vec![],
            ))
        }
        pages.push(group(t("Add settings", "افزودن تنظیمات"), choices));
        pages
    }

    pub fn remove_profile(&mut self, idx: usize) -> Result<(), String> {
        let Some(name) = self.profiles.get(idx).map(|p| p.name.clone()) else {
            return self.invalid_value();
        };
        // Storage detaches referencing rules in the same transaction, so a
        // failed delete leaves profile and rules untouched and a recreated
        // profile never inherits previously enabled rules.
        self.engine.delete_profile(&name)?;
        self.edit.editing = None;
        self.edit.suggestions.retain(|n| n != &name);
        self.suggestion = None;
        self.notice = self.t(
            "Profile deleted. Windows settings are unchanged.",
            "پروفایل حذف شد. تنظیمات ویندوز تغییر نکرد.",
        );
        Ok(())
    }

    fn start_form(&mut self, kind: &str, i: usize) -> Result<(), String> {
        let mut profile = Profile {
            name: String::new(),
            settings: Vec::new(),
        };
        let mut old = None;
        match kind {
            "capture" => {
                profile.settings = self
                    .obs
                    .values()
                    .filter_map(|r| r.as_ref().ok())
                    .map(|v| Setting {
                        id: v.id.clone(),
                        target: v.target.clone(),
                        value: v.value.clone(),
                    })
                    .collect();
                if profile.settings.is_empty() {
                    return Err(self.t(
                        "No current readings. Refresh and try again.",
                        "مقدار فعلی در دسترس نیست. پس از تازه‌سازی دوباره امتحان کنید.",
                    ));
                }
                if profile.settings.len() < self.obs.len() {
                    self.notice = self.t(
                        "Only settings with a current reading were captured.",
                        "فقط گزینه‌هایی با مقدار فعلی در پروفایل ثبت شدند.",
                    )
                }
            }
            "saveDraft" => {
                profile.settings = self
                    .draft
                    .iter()
                    .map(|d| Setting {
                        id: d.before.id.clone(),
                        target: d.before.target.clone(),
                        value: display_value(&d.before.id, &d.value),
                    })
                    .collect();
                self.review = false;
            }
            "edit" | "duplicate" => {
                let Some(existing) = self.profiles.get(i).cloned() else {
                    return self.invalid_value();
                };
                profile = existing;
                if kind == "edit" {
                    old = Some(profile.name.clone())
                } else {
                    let base = format!("{} · {}", profile.name, self.t("Copy", "کپی"));
                    profile.name = base.clone();
                    let mut n = 2;
                    while self
                        .profiles
                        .iter()
                        .any(|p| normalize(&p.name) == normalize(&profile.name))
                    {
                        profile.name = format!("{base} {n}");
                        n += 1;
                    }
                }
            }
            "new" => {}
            _ => return self.invalid_value(),
        }
        self.edit.old = old;
        self.edit.name = profile.name;
        self.edit.settings = profile.settings;
        self.edit.invalid.clear();
        self.edit.filter.clear();
        self.go("editor");
        self.focus = "edit-name".into();
        Ok(())
    }

    fn save_form(&mut self) -> Result<(), String> {
        if !self.edit.invalid.is_empty() {
            return Err(self.t(
                "Correct invalid values before saving.",
                "پیش از ذخیره مقادیر نامعتبر را اصلاح کنید.",
            ));
        }
        let profile = Profile {
            name: self.edit.name.trim().to_owned(),
            settings: self.edit.settings.clone(),
        };
        if normalize(&profile.name).is_empty() {
            return Err(self.t("Enter a profile name.", "نام پروفایل را وارد کنید."));
        }
        if self.profiles.iter().any(|p| {
            Some(&p.name) != self.edit.old.as_ref()
                && normalize(&p.name) == normalize(&profile.name)
        }) {
            return Err(self.t(
                "A profile with this name already exists.",
                "پروفایلی با این نام وجود دارد.",
            ));
        }
        // Storage moves referencing rules to the new name (disabling them
        // when the profile has no settings) in the same transaction.
        self.engine
            .save_profile(self.edit.old.as_deref(), &profile)?;
        self.edit.old = Some(profile.name.clone());
        self.edit.name = profile.name.clone();
        self.edit.editing = None;
        self.suggestion = None;
        self.notice = self.t(
            "Profile saved. Windows settings are unchanged.",
            "پروفایل ذخیره شد. تنظیمات ویندوز تغییر نکرد.",
        );
        self.go("profiles");
        Ok(())
    }

    fn rule_action(&mut self, cmd: &str, i: Option<usize>, val: &str) -> Result<(), String> {
        let rules = self.rules()?;
        let index = i.unwrap_or(usize::MAX);
        let valid: Vec<_> = self
            .profiles
            .iter()
            .filter(|p| !p.settings.is_empty())
            .map(|p| p.name.clone())
            .collect();
        let missing = self.t(
            "Choose a profile with at least one setting.",
            "پروفایلی با حداقل یک گزینه انتخاب کنید.",
        );
        let stale = self.t(
            "The rule changed. Reopen it.",
            "قانون تغییر کرد. دوباره آن را باز کنید.",
        );
        match cmd {
            "rule" => {
                let rule = if let Some(i) = i {
                    rules.get(i).ok_or(stale)?.clone()
                } else {
                    Rule {
                        profile: valid.first().ok_or(missing)?.clone(),
                        ac: true,
                        ..Default::default()
                    }
                };
                self.edit.editing = Some((i, rule));
                self.focus = "rule-name".into();
            }
            "cancelRule" => self.edit.editing = None,
            "deleteRule" => {
                let stale = stale.clone();
                self.update_rules(|rules| {
                    if index >= rules.len() {
                        return Err(stale);
                    }
                    rules.remove(index);
                    Ok(())
                })?;
                self.edit.editing = None;
                self.suggestion = None;
                self.edit.suggestions.clear();
            }
            "toggle" => {
                // An invalid switch value must not disable the rule.
                let enabled = self.bool_value(val)?;
                let stale = stale.clone();
                let missing = missing.clone();
                let valid = valid.clone();
                self.update_rules(|rules| {
                    let rule = rules.get_mut(index).ok_or(stale)?;
                    if enabled && !valid.contains(&rule.profile) {
                        return Err(missing);
                    }
                    rule.enabled = enabled;
                    Ok(())
                })?;
                if let Some((Some(edited), form)) = &mut self.edit.editing
                    && *edited == index
                {
                    form.enabled = enabled
                }
            }
            "test" => {
                let rule = rules.get(index).ok_or(stale)?;
                let idx = self
                    .profiles
                    .iter()
                    .position(|p| p.name == rule.profile && !p.settings.is_empty())
                    .ok_or(missing)?;
                let profile = &self.profiles[idx];
                let unavailable = profile
                    .settings
                    .iter()
                    .any(|s| s.target != "user" && !self.outputs.iter().any(|o| o.id == s.target));
                self.suggestion = Some(idx);
                self.edit.suggestions = vec![profile.name.clone()];
                self.notice = format!(
                    "{} · {} · {} · {}",
                    self.t("Test only", "فقط آزمایش"),
                    self.power_event_name(rule.ac),
                    profile.name,
                    if unavailable {
                        self.t(
                            "Choose an output during review.",
                            "در مرحله مرور یک خروجی انتخاب کنید.",
                        )
                    } else {
                        self.t("No settings changed.", "تنظیمات تغییر نکرد.")
                    }
                );
            }
            "saveRule" => {
                let (i, mut rule) = self.edit.editing.clone().ok_or(stale.clone())?;
                rule.name = rule.name.trim().to_owned();
                if normalize(&rule.name).is_empty() {
                    return Err(self.t("Enter a rule name.", "نام قانون را وارد کنید."));
                }
                if !valid.contains(&rule.profile) {
                    return Err(missing);
                }
                let stale = stale.clone();
                self.update_rules(|rules| {
                    if let Some(i) = i {
                        *rules.get_mut(i).ok_or(stale)? = rule;
                    } else {
                        rules.push(rule);
                    }
                    Ok(())
                })?;
                self.edit.editing = None;
                self.notice = self.t(
                    "Rule saved. Changes always require review.",
                    "قانون ذخیره شد. تغییرات همیشه به مرور نیاز دارند.",
                );
            }
            _ => {
                // Validate enum/bool values before borrowing the form:
                // an invalid event is not "on battery" and an invalid
                // switch value is not "disabled".
                let event_ac = match cmd {
                    "event" => Some(self.choice_index(val, 2)? == 0),
                    _ => None,
                };
                let enabled = match cmd {
                    "enabled" => Some(self.bool_value(val)?),
                    _ => None,
                };
                let (_, rule) = self.edit.editing.as_mut().ok_or(stale)?;
                match cmd {
                    "ruleName" => rule.name = val.to_owned(),
                    "event" => {
                        if let Some(ac) = event_ac {
                            rule.ac = ac
                        }
                    }
                    "target" => {
                        let offset = usize::from(!valid.contains(&rule.profile));
                        let idx = val
                            .parse::<usize>()
                            .ok()
                            .and_then(|n| n.checked_sub(offset))
                            .ok_or_else(|| missing.clone())?;
                        rule.profile = valid.get(idx).ok_or(missing)?.clone();
                    }
                    "enabled" => {
                        if let Some(enabled) = enabled {
                            rule.enabled = enabled
                        }
                    }
                    _ => return self.invalid_value(),
                }
            }
        }
        Ok(())
    }

    pub fn editor(&mut self, action: &str, val: &str) -> Result<(), String> {
        let Some(a) = action.strip_prefix("ed:") else {
            return self.invalid_value();
        };
        let (cmd, arg) = a.split_once(':').unwrap_or((a, ""));
        // Index actions carry the list generation they were rendered with
        // (`ed:remove:{gen}:{i}`); a stale one is rejected rather than
        // applied to whatever item now sits at that index. `ed:rule`
        // without an argument creates a rule and has no index to check.
        let indexed = matches!(
            cmd,
            "edit"
                | "duplicate"
                | "delete"
                | "value"
                | "mode"
                | "remove"
                | "test"
                | "deleteRule"
                | "toggle"
        ) || (cmd == "rule" && !arg.is_empty());
        let i = if indexed {
            self.stale_index(arg)?
        } else {
            usize::MAX
        };
        match cmd {
            "new" | "capture" | "saveDraft" | "edit" | "duplicate" => self.start_form(cmd, i)?,
            "delete" => self.remove_profile(i)?,
            "name" => self.edit.name = val.to_owned(),
            "filter" => self.edit.filter = val.to_owned(),
            "cancel" => self.go("profiles"),
            "save" => self.save_form()?,
            "add" => {
                if catalog::find(arg).is_none() {
                    return self.invalid_value();
                }
                let ob = self.observed(arg).ok_or("3: No reading.")?;
                if !self
                    .edit
                    .settings
                    .iter()
                    .any(|s| s.id == ob.id && s.target == ob.target)
                {
                    self.edit.settings.push(Setting {
                        id: ob.id.clone(),
                        target: ob.target.clone(),
                        value: ob.value.clone(),
                    });
                    self.focus = format!("edit-item-{}", self.edit.settings.len() - 1);
                }
            }
            "value" => {
                if i >= self.edit.settings.len() {
                    return self.invalid_value();
                }
                let item = &mut self.edit.settings[i];
                if let Some(v) = parse_setting(&item.id, val) {
                    item.value = v;
                    self.edit.invalid.remove(&i);
                } else {
                    self.edit.invalid.insert(i, val.to_owned());
                    return Err(self.t(
                        "Enter a whole number in the allowed range.",
                        "عدد صحیح در بازه مجاز وارد کنید.",
                    ));
                }
            }
            "mode" => {
                // Only the two rendered choices are valid; anything
                // else is rejected instead of becoming "lines, 1".
                let page = self.choice_index(val, 2)? == 1;
                let Some(item) = self
                    .edit
                    .settings
                    .get_mut(i)
                    .filter(|s| s.id == "mouse.lines")
                else {
                    return self.invalid_value();
                };
                item.value = if page {
                    json!({"mode":"page"})
                } else {
                    json!({"mode":"lines","count":1})
                };
                self.edit.invalid.remove(&i);
            }
            "remove" => {
                if i >= self.edit.settings.len() {
                    return self.invalid_value();
                }
                self.edit.settings.remove(i);
                self.edit.invalid = std::mem::take(&mut self.edit.invalid)
                    .into_iter()
                    .filter(|(k, _)| *k != i)
                    .map(|(k, v)| (if k > i { k - 1 } else { k }, v))
                    .collect();
            }
            _ => self.rule_action(cmd, indexed.then_some(i), val)?,
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_numbers_cover_both_digit_sets_and_do_not_clamp() {
        assert_eq!(parse_setting("mouse.speed", "۱۲"), Some(json!(12)));
        assert_eq!(parse_setting("effects.menuDelay", "۳۰۰"), Some(json!(300)));
        assert_eq!(parse_setting("effects.menuDelay", "true"), None);
        assert_eq!(parse_setting("mouse.snap", "false"), Some(json!(false)));
        assert_eq!(parse_setting("mouse.snap", "1"), None);
        assert_eq!(parse_setting("audio.volume", "٣٢"), Some(json!(32)));
        assert_eq!(
            parse_setting("mouse.lines", "0"),
            Some(json!({"mode":"lines","count":0}))
        );
        assert_eq!(parse_setting("mouse.chars", "900"), Some(json!(900)));
        for s in ["-3", "1.2", "", "21"] {
            assert_eq!(parse_setting("mouse.speed", s), None)
        }
    }
    #[test]
    fn power_rules_ignore_initial_no_battery_and_unchanged_sources() {
        let mut rules = [Rule {
            name: "plug".into(),
            profile: "work".into(),
            enabled: true,
            ac: true,
        }];
        let profiles = [Profile {
            name: "work".into(),
            settings: vec![Setting {
                id: "mouse.speed".into(),
                target: "user".into(),
                value: json!(9),
            }],
        }];
        for (old, new) in [
            (None, None),
            (None, Some(true)),
            (Some(false), None),
            (Some(true), Some(true)),
            (Some(true), Some(false)),
        ] {
            assert!(suggestions(old, new, &rules, &profiles).is_empty());
        }
        assert_eq!(
            suggestions(Some(false), Some(true), &rules, &profiles),
            ["work"]
        );
        assert!(suggestions(Some(false), Some(true), &rules, &[]).is_empty());
        rules[0].enabled = false;
        assert!(suggestions(Some(false), Some(true), &rules, &profiles).is_empty());
    }
}

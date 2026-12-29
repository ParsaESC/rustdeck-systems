//! Command line entry point. Mutations share the GUI's writer lock and read-back.
#![forbid(unsafe_code)]

use application::Engine;
use clap::{Args, Parser, Subcommand};
use deck_windows::{Output, WindowsProvider};
use domain::{DraftChange, Profile, Run, Setting, SettingsProvider};
use serde_json::{Value, json};
use std::io::{self, IsTerminal, Write};

#[derive(Parser, Debug)]
#[command(
    name = "rustdeck",
    version,
    about = "Review Windows settings locally. Changes require --apply."
)]
struct Options {
    #[command(subcommand)]
    cmd: Command,
    /// Write one structured JSON value to stdout.
    #[arg(long, global = true)]
    json: bool,
    /// Show Persian catalog names and paths.
    #[arg(long, global = true)]
    fa: bool,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// List directly editable settings and input types without reading this computer.
    Controls,
    /// Search local English and Persian settings. Never reads hardware.
    Search { query: String },
    /// Read a live value by ID.
    Get {
        id: String,
        /// Exact endpoint ID from outputs. Defaults to the current multimedia output.
        #[arg(long)]
        output: Option<String>,
    },
    /// List connected audio outputs and their exact endpoint IDs.
    Outputs,
    /// Review one change. Enter true/false for a switch or page for full-page scrolling.
    Set {
        id: String,
        value: String,
        /// Exact endpoint ID from outputs. Defaults to the current multimedia output.
        #[arg(long)]
        output: Option<String>,
        #[command(flatten)]
        mode: Mode,
    },
    /// List profiles and review a saved profile or a built-in template.
    Profile {
        #[command(subcommand)]
        command: ProfileCommand,
    },
    /// List local runs, newest first.
    History,
    /// Review restoring verified changes that are still safe to undo.
    Undo {
        run_id: String,
        #[command(flatten)]
        mode: Mode,
    },
    /// Ask Windows to open a catalog route, for example devices/mouse.
    Open { route: String },
}

#[derive(Args, Debug)]
struct Mode {
    /// Only read and review (the default).
    #[arg(long, conflicts_with = "apply")]
    dry_run: bool,
    /// Write after a fresh conflict check. Audio risks require interactive confirmation.
    #[arg(long)]
    apply: bool,
}
#[derive(Subcommand, Debug)]
enum ProfileCommand {
    List,
    Apply {
        name: String,
        /// Map a portable output for this run, e.g. --map "output:1=DEVICE_ID".
        #[arg(long = "map", value_name = "REFERENCE=ID")]
        mappings: Vec<String>,
        #[command(flatten)]
        mode: Mode,
    },
}

/// Typed CLI failure: the exit code travels with the error instead of being
/// re-derived from message text at print time. `data` carries the result
/// payload when one exists despite the failure (for example a completed
/// apply whose stdout write failed), so the JSON envelope can include it.
#[derive(Debug)]
struct CliError {
    code: i32,
    message: String,
    data: Value,
}

impl CliError {
    fn new(code: i32, message: String) -> Self {
        Self {
            code,
            message,
            data: Value::Null,
        }
    }

    fn with_data(code: i32, message: String, data: Value) -> Self {
        Self {
            code,
            message,
            data,
        }
    }
}

/// Internal layers (domain, application, storage) prefix their messages
/// with a trusted code: 2 usage, 3 unavailable, 4 conflict, 5 partial
/// write. Parse that prefix once, here at the boundary.
impl From<String> for CliError {
    fn from(message: String) -> Self {
        let code = message
            .split_once(':')
            .and_then(|(c, _)| c.parse::<i32>().ok())
            .filter(|c| matches!(c, 1..=5))
            .unwrap_or(1);
        Self::new(code, message)
    }
}

impl From<&str> for CliError {
    fn from(message: &str) -> Self {
        Self::from(message.to_owned())
    }
}

/// A provider error is not trusted to claim a partial or uncertain outcome
/// (code 5); that is decided from verified run states. Normalize a
/// provider-supplied "5:" prefix to unavailable, mirroring the application
/// layer, before it becomes a CliError.
fn provider_error(error: String) -> CliError {
    match error.strip_prefix("5:") {
        Some(rest) => CliError::new(3, format!("3:{rest}")),
        None => CliError::from(error),
    }
}

type Result<T> = std::result::Result<T, CliError>;

/// The one --json contract: every success and every error is a single
/// envelope {"ok":bool,"code":int,"data":...,"error":null|string} on
/// stdout, where `code` is the process exit code.
fn envelope(code: i32, data: Value, error: Option<String>) -> Value {
    json!({"ok": code == 0, "code": code, "data": data, "error": error})
}

fn warn_corrupt(engine: &Engine) {
    if let Ok((profiles, runs)) = engine.corrupt_rows()
        && profiles + runs > 0
    {
        eprintln!(
            "Warning: {profiles} damaged profile(s) and {runs} damaged history entr(ies) were skipped, not deleted."
        );
    }
}

/// Input kind for a directly editable setting, or None when the domain
/// does not support the id. Only supported kinds are advertised; an
/// unknown direct entry is skipped instead of being offered as a boolean
/// switch it would never validate as.
fn input_for(id: &str) -> Option<Value> {
    if id == "mouse.lines" {
        Some(json!({"type":"integer_or_page","min":0,"max":u32::MAX-1}))
    } else if let Some((min, max)) = domain::numeric_bounds(id) {
        Some(json!({"type":"integer","min":min,"max":max}))
    } else if domain::is_boolean(id) {
        Some(json!({"type":"boolean"}))
    } else {
        None
    }
}

fn control_catalog(fa: bool) -> Vec<Value> {
    catalog::entries()
        .iter()
        .filter(|e| e.kind == "direct")
        .filter_map(|e| {
            let input = input_for(e.id)?;
            Some(
                json!({"id":e.id,"title":e.title(fa),"category":e.category,"input":input,
                "target":if e.id.starts_with("audio."){"output"}else{"user"}}),
            )
        })
        .collect()
}

fn setting_value(id: &str, text: &str) -> Result<Value> {
    let value = match (id, text) {
        ("mouse.lines", "page") => json!({"mode":"page"}),
        ("mouse.lines", num) => {
            json!({"mode":"lines","count":num.parse::<u32>().map_err(|_|CliError::from("2: Enter a nonnegative line count or page."))?})
        }
        (_, "true" | "on") => json!(true),
        (_, "false" | "off") => json!(false),
        (_, num) => json!(
            num.parse::<u32>()
                .map_err(|_| CliError::from("2: Enter a whole number or true/false."))?
        ),
    };
    domain::validate(id, &value)?;
    Ok(value)
}

fn list_outputs(outputs: &[Output]) -> Value {
    Value::Array(
        outputs
            .iter()
            .map(|o| json!({"id":o.id,"name":o.name,"default":o.default}))
            .collect(),
    )
}
fn target(id: &str, requested: Option<&str>, outputs: &[Output]) -> Result<String> {
    if !id.starts_with("audio.") {
        if requested.is_some() {
            return Err("2: --output only applies to audio.".into());
        }
        return Ok("user".into());
    }
    outputs
        .iter()
        .find(|o| requested.map_or(o.default, |s| s == o.id))
        .map(|o| o.id.clone())
        .ok_or_else(|| "3: Output unavailable. Use outputs to list connected endpoints.".into())
}

fn resolve(settings: &mut [Setting], outputs: &[Output], mappings: &[String]) -> Result<bool> {
    let mut ids = std::collections::BTreeMap::new();
    for spec in mappings {
        let Some((reference, id)) = spec.split_once('=') else {
            return Err("2: Supply a mapping such as output:1=DEVICE_ID.".into());
        };
        if !domain::is_portable(reference)
            || !settings.iter().any(|s| s.target == reference)
            || ids.insert(reference, id).is_some()
        {
            return Err("2: Duplicate or unknown output reference.".into());
        }
    }
    let mut mapped = false;
    let mut used = std::collections::BTreeMap::new();
    for s in settings.iter_mut().filter(|s| s.id.starts_with("audio.")) {
        let reference = s.target.as_str();
        let wanted = if domain::is_portable(reference) {
            // Only an explicit --map counts as mapped (and needs output
            // confirmation). A bare output:1 resolves to the current
            // default output, which the review already shows.
            if ids.contains_key(reference) {
                mapped = true;
            }
            if reference != "output:1" && !ids.contains_key(reference) {
                return Err(format!("4: Map {reference} with --map before applying.").into());
            }
            ids.get(reference).copied()
        } else {
            Some(reference)
        };
        let output = target(&s.id, wanted, outputs)?;
        if let Some(other) = used.insert(output.clone(), reference.to_owned())
            && other != reference
        {
            return Err("4: Each profile output must map to a distinct device.".into());
        }
        s.target = output;
    }
    Ok(mapped)
}

fn drafts(provider: &mut dyn SettingsProvider, settings: Vec<Setting>) -> Result<Vec<DraftChange>> {
    if settings.is_empty() {
        return Err("2: Empty profiles cannot be applied.".into());
    }
    let mut changes = Vec::new();
    for Setting { id, target, value } in settings {
        domain::validate(&id, &value)?;
        let before = provider.read(&id, &target).map_err(provider_error)?;
        before.check(&id, &target)?;
        let change = DraftChange { before, value };
        if !change.is_noop() {
            changes.push(change)
        }
    }
    changes.sort_by(|a, b| domain::order(a).cmp(&domain::order(b)));
    Ok(changes)
}

struct Review<'a> {
    changes: Vec<DraftChange>,
    skipped: Vec<String>,
    profile: Option<&'a str>,
    undo: Option<&'a str>,
    mapping: bool,
}
impl Review<'_> {
    fn new(changes: Vec<DraftChange>) -> Self {
        Self {
            changes,
            skipped: Vec::new(),
            profile: None,
            undo: None,
            mapping: false,
        }
    }
    fn preview(&self, retention: usize, outputs: &[Output]) -> Value {
        let rows:Vec<_>=self.changes.iter().map(|c|{
            let device=outputs.iter().find(|o|o.id==c.before.target).map(|o|&o.name);
            json!({"id":c.before.id,"target":c.before.target,"device":device,"current":c.before.value,
                "requested":domain::display_value(&c.before.id,&c.value),
                "audioWarning":domain::needs_confirmation(c)})
        }).collect();
        json!({"profile":self.profile,"undoOf":self.undo,"changes":rows,
            "skipped":self.skipped,"historyLimit":retention,"confirmOutput":self.mapping,
            "requiresConfirmation":self.mapping||retention==0||self.changes.iter().any(domain::needs_confirmation)})
    }
}
fn confirm(prompt: &str, preview: &Value) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Err(format!("4: Confirmation required in an interactive console. {prompt}").into());
    }
    let mut stderr = io::stderr().lock();
    writeln!(
        stderr,
        "{preview:#}\n{prompt}\nType YES to continue or press Enter to cancel."
    )
    .map_err(|e| CliError::from(e.to_string()))?;
    stderr.flush().map_err(|e| CliError::from(e.to_string()))?;
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|e| CliError::from(e.to_string()))?;
    if answer.trim() == "YES" {
        Ok(())
    } else {
        Err("4: Cancelled. No changes written.".into())
    }
}

/// Write one result: the JSON envelope under --json, otherwise the same
/// data pretty-printed for a human, as before.
fn write_output<W: Write>(
    stream: &mut W,
    as_json: bool,
    code: i32,
    data: &Value,
    error: Option<&str>,
) -> io::Result<()> {
    if as_json {
        writeln!(
            stream,
            "{}",
            envelope(code, data.clone(), error.map(str::to_owned))
        )
    } else {
        writeln!(stream, "{data:#}")
    }
}

fn show(as_json: bool, data: Value) -> Result<()> {
    show_with_code(as_json, 0, data, None)
}

fn show_with_code(as_json: bool, code: i32, data: Value, error: Option<String>) -> Result<()> {
    let mut stream = io::stdout().lock();
    write_output(&mut stream, as_json, code, &data, error.as_deref())
        .map_err(|e| CliError::from(e.to_string()))
}

/// Show a result whose side effect already happened (a recorded apply, an
/// accepted Windows Settings launch). If stdout fails now, the caller must
/// not mistake it for "nothing happened" and retry: exit code 6, a message
/// stating the side effect succeeded but output failed, and the result
/// data attached for the JSON envelope.
fn show_after_side_effect(
    as_json: bool,
    code: i32,
    data: Value,
    error: Option<String>,
    done: &str,
) -> Result<()> {
    let mut stream = io::stdout().lock();
    show_after_side_effect_to(&mut stream, as_json, code, data, error, done)
}

fn show_after_side_effect_to<W: Write>(
    stream: &mut W,
    as_json: bool,
    code: i32,
    data: Value,
    error: Option<String>,
    done: &str,
) -> Result<()> {
    let written = write_output(stream, as_json, code, &data, error.as_deref());
    written.map_err(|e| {
        CliError::with_data(
            6,
            format!(
                "6: {done}, but writing the result to stdout failed: {e}. \
                 The side effect already happened; do not retry blindly."
            ),
            data,
        )
    })
}

fn execute(
    engine: &mut Engine,
    p: &mut WindowsProvider,
    review: Review<'_>,
    mode: Mode,
    as_json: bool,
) -> Result<i32> {
    let outputs = if review
        .changes
        .iter()
        .any(|c| c.before.id.starts_with("audio."))
    {
        p.outputs().map_err(provider_error)?
    } else {
        Vec::new()
    };
    let retention = engine.retention()?;
    let preview = review.preview(retention, &outputs);
    if !mode.apply || review.changes.is_empty() {
        let code = skipped_exit_code(&review.skipped);
        let error = (code != 0).then(|| {
            format!(
                "4: {} requested item(s) were skipped; see the skipped list.",
                review.skipped.len()
            )
        });
        let data = review_data(
            !mode.apply,
            false,
            preview,
            None,
            &review.skipped,
            review.changes.len(),
        );
        show_with_code(as_json, code, data, error)?;
        return Ok(code);
    }
    let mut warnings = Vec::new();
    if review.mapping {
        warnings.push("Confirm the mapped output devices shown above.")
    }
    if retention == 0 {
        warnings.push("History is off. This command cannot be undone after exit.")
    }
    if review.changes.iter().any(domain::needs_confirmation) {
        warnings.push("Volume will increase or an output will be unmuted.")
    }
    if !warnings.is_empty() {
        confirm(&warnings.join("\n"), &preview)?
    }
    let run = engine.apply(
        p,
        &review.changes,
        "cli",
        review.profile,
        review.undo,
        !warnings.is_empty(),
    )?;
    let outcome = AppliedOutcome::of(&run);
    let code = outcome.exit_code(&review.skipped);
    let error = outcome.error_message(&review.skipped);
    let data = review_data(
        false,
        true,
        preview,
        Some(json!(run)),
        &review.skipped,
        review.changes.len(),
    );
    show_after_side_effect(
        as_json,
        code,
        data,
        error,
        "The apply completed and its run was recorded",
    )?;
    Ok(code)
}

/// One data shape for a review, whether it was a dry run or applied:
/// {dryRun, applied, review, run, skipped, counts:{changes, skipped}}.
/// `run` is null until an apply records one; `review` is present in both.
fn review_data(
    dry_run: bool,
    applied: bool,
    review: Value,
    run: Option<Value>,
    skipped: &[String],
    changes: usize,
) -> Value {
    json!({"dryRun": dry_run, "applied": applied, "review": review,
        "run": run, "skipped": skipped,
        "counts": {"changes": changes, "skipped": skipped.len()}})
}

/// Typed outcome of an applied run, read from the run's verified item
/// states only. The exit code is derived from this enum plus the skipped
/// list, never by parsing provider error text: a failed run whose item
/// error happens to say "5: partial" still exits 3 (unavailable), not 5.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppliedOutcome {
    Verified,
    Partial,
    Uncertain,
    Failed,
}

impl AppliedOutcome {
    fn of(run: &Run) -> Self {
        match run.status.as_str() {
            "verified" => Self::Verified,
            "partial" => Self::Partial,
            "uncertain" => Self::Uncertain,
            _ => Self::Failed,
        }
    }

    /// Exit codes: verified with nothing skipped is 0. Skipped items mean
    /// the requested work only partly happened, so a verified run with
    /// skips exits 5, like a partial or uncertain run. A failed run (no
    /// change verified) exits 3.
    fn exit_code(self, skipped: &[String]) -> i32 {
        match self {
            Self::Verified if skipped.is_empty() => 0,
            Self::Verified | Self::Partial | Self::Uncertain => 5,
            Self::Failed => 3,
        }
    }

    fn error_message(self, skipped: &[String]) -> Option<String> {
        match self {
            Self::Verified if skipped.is_empty() => None,
            Self::Verified => Some(format!(
                "5: Applied, but {} requested item(s) were skipped.",
                skipped.len()
            )),
            Self::Partial => Some("5: Only part of the requested changes were verified.".into()),
            Self::Uncertain => Some("5: The result of a change could not be verified.".into()),
            Self::Failed => Some("3: No change was verified; the apply failed.".into()),
        }
    }
}

/// A review that skipped items (for example a partial undo) is a conflict
/// to resolve, code 4, whether or not other changes were reviewable.
fn skipped_exit_code(skipped: &[String]) -> i32 {
    if skipped.is_empty() { 0 } else { 4 }
}

const TEMPLATES: [(&str, &str); 3] = [
    ("Presentation", "ارائه"),
    ("Silent study", "مطالعه بی‌صدا"),
    ("Daily work", "کار روزانه"),
];

/// Settings in each built-in template, in TEMPLATES order. "Daily work"
/// snapshots every directly editable catalog entry, so its count is the
/// number of direct entries. Keep in sync with template() below.
fn template_count(index: usize) -> usize {
    match index {
        0 => 3,
        1 => 2,
        _ => catalog::entries()
            .iter()
            .filter(|e| e.kind == "direct")
            .count(),
    }
}

/// Saved profiles plus the built-in templates not shadowed by a saved
/// name, each with its setting count.
fn profile_list(profiles: &[Profile], fa: bool) -> Value {
    let mut names: Vec<_> = profiles
        .iter()
        .map(|p| json!({"name":p.name,"count":p.settings.len(),"template":false}))
        .collect();
    for (index, (en, fa_name)) in TEMPLATES.iter().enumerate() {
        let name = if fa { fa_name } else { en };
        if !profiles
            .iter()
            .any(|p| domain::normalize(&p.name) == domain::normalize(name))
        {
            names.push(json!({"name":name,"count":template_count(index),"template":true}));
        }
    }
    Value::Array(names)
}

/// Snapshot every directly editable setting for the "Daily work" template.
/// Settings that cannot be read are reported in the skipped list, in the
/// same "id: reason" shape as undo, instead of being silently dropped, so
/// the resulting profile is never silently incomplete.
fn daily_work(
    provider: &mut dyn SettingsProvider,
    devices: std::result::Result<Vec<Output>, String>,
) -> (Vec<Setting>, Vec<String>) {
    let mut rows = Vec::new();
    let mut skipped = Vec::new();
    for e in catalog::entries().iter().filter(|e| e.kind == "direct") {
        let resolved = match &devices {
            Err(err) if e.id.starts_with("audio.") => Err(err.clone()),
            Ok(devices) => target(e.id, None, devices).map_err(|e| e.message),
            Err(_) => target(e.id, None, &[]).map_err(|e| e.message),
        };
        match resolved.and_then(|t| provider.read(e.id, &t).map(|v| (t, v))) {
            Ok((target, value)) => rows.push(Setting {
                id: e.id.into(),
                target,
                value: value.value,
            }),
            Err(err) => skipped.push(format!("{}: {err}", e.id)),
        }
    }
    (rows, skipped)
}

/// Returns the profile plus any settings skipped while building it.
fn template(name: &str, p: &mut WindowsProvider) -> Result<(Profile, Vec<String>)> {
    let key = domain::normalize(name);
    let Some(index) = TEMPLATES
        .iter()
        .position(|(en, fa)| domain::normalize(en) == key || domain::normalize(fa) == key)
    else {
        return Err("2: Unknown profile.".into());
    };
    let entry = |id: &str, value: Value| Setting {
        id: id.into(),
        target: if id.starts_with("audio.") {
            "output:1"
        } else {
            "user"
        }
        .into(),
        value,
    };
    let (settings, skipped) = match index {
        0 => (
            vec![
                entry("audio.volume", json!(32)),
                entry("mouse.speed", json!(7)),
                entry("mouse.lines", json!({"mode":"lines","count":2})),
            ],
            Vec::new(),
        ),
        1 => (
            vec![
                entry("audio.mute", json!(true)),
                entry("mouse.lines", json!({"mode":"lines","count":6})),
            ],
            Vec::new(),
        ),
        _ => {
            let devices = p.outputs();
            daily_work(p, devices)
        }
    };
    Ok((
        Profile {
            name: name.to_owned(),
            settings,
        },
        skipped,
    ))
}

fn dispatch(
    Options {
        cmd,
        json: as_json,
        fa,
    }: Options,
) -> Result<i32> {
    match cmd {
        Command::Controls => show(as_json, Value::Array(control_catalog(fa)))?,
        Command::Search { query } => {
            let hits = catalog::search(&query);
            if as_json {
                let found:Vec<_>=hits.into_iter().map(|h|{
                    let e=h.entry;
                    json!({"title":e.title(fa),"id":e.id,"route":e.route,"path":e.path(fa),"category":e.category,
                           "method":e.kind,"reason":h.reason(fa),"suggestion":h.value,"requirement":e.requirement(fa)})
                }).collect();
                show(true, Value::Array(found))?;
            } else {
                let mut stream = io::stdout().lock();
                if hits.is_empty() {
                    writeln!(
                        stream,
                        "{}",
                        if fa {
                            "موردی پیدا نشد"
                        } else {
                            "No matches."
                        }
                    )
                    .map_err(|e| CliError::from(e.to_string()))?;
                }
                for h in hits {
                    let e = h.entry;
                    writeln!(
                        stream,
                        "{}\t{}\t{}\t{}\t{}\t{}{}",
                        e.id,
                        e.title(fa),
                        e.method(fa),
                        e.path(fa),
                        e.route,
                        e.requirement(fa),
                        h.value.map(|v| format!(" {v}%")).unwrap_or_default()
                    )
                    .map_err(|e| CliError::from(e.to_string()))?;
                }
            }
        }
        Command::Open { route } => {
            let entry = catalog::link_for_route(&route).ok_or_else(|| {
                CliError::from("2: Unknown Windows page. Use a route returned by search.")
            })?;
            let suffix = entry
                .suffix
                .ok_or_else(|| CliError::from("2: Page has no Windows link."))?;
            deck_windows::launch(suffix).map_err(provider_error)?;
            // The launch already happened; a stdout failure from here is
            // code 6 with the result attached, not a plain output error.
            show_after_side_effect(
                as_json,
                0,
                json!({"requestAccepted":true,"route":route,"manualPath":entry.path(fa)}),
                None,
                "Windows Settings was asked to open the page",
            )?;
        }
        Command::Outputs => show(
            as_json,
            list_outputs(
                &WindowsProvider::new()
                    .map_err(provider_error)?
                    .outputs()
                    .map_err(provider_error)?,
            ),
        )?,
        Command::Get { id, output } => {
            let entry = catalog::find(&id).ok_or_else(|| CliError::from("2: Unknown setting."))?;
            let mut p = WindowsProvider::new().map_err(provider_error)?;
            if entry.kind == "info" && output.is_none() {
                let key = id.trim_start_matches("info.");
                let value = p.info_one(key, fa).map_err(provider_error)?;
                show(as_json, json!({"id":id,"value":value}))?;
            } else if entry.kind == "direct" {
                let devices = if id.starts_with("audio.") {
                    p.outputs().map_err(provider_error)?
                } else {
                    Vec::new()
                };
                let target = target(&id, output.as_deref(), &devices)?;
                let v = p.read(&id, &target).map_err(provider_error)?;
                show(as_json, json!(v))?;
            } else {
                return Err("2: Select a readable setting.".into());
            }
        }
        Command::History => {
            let engine = Engine::open()?;
            warn_corrupt(&engine);
            show(as_json, json!(engine.history()?))?
        }
        Command::Profile {
            command: ProfileCommand::List,
        } => {
            let engine = Engine::open()?;
            warn_corrupt(&engine);
            let profiles = engine.profiles()?;
            show(as_json, profile_list(&profiles, fa))?;
        }
        Command::Set {
            id,
            value,
            output,
            mode,
        } => {
            let value = setting_value(&id, &value)?;
            let mut p = WindowsProvider::new().map_err(provider_error)?;
            let devices = if id.starts_with("audio.") {
                p.outputs().map_err(provider_error)?
            } else {
                Vec::new()
            };
            let target = target(&id, output.as_deref(), &devices)?;
            let plan = drafts(&mut p, vec![Setting { id, target, value }])?;
            return execute(
                &mut Engine::open()?,
                &mut p,
                Review::new(plan),
                mode,
                as_json,
            );
        }
        Command::Profile {
            command:
                ProfileCommand::Apply {
                    name,
                    mappings,
                    mode,
                },
        } => {
            let mut p = WindowsProvider::new().map_err(provider_error)?;
            let mut engine = Engine::open()?;
            let (mut profile, skipped) = match engine
                .profiles()?
                .into_iter()
                .find(|p| domain::normalize(&p.name) == domain::normalize(&name))
            {
                Some(saved) => (saved, Vec::new()),
                None => template(&name, &mut p)?,
            };
            let devices = if profile.settings.iter().any(|s| s.id.starts_with("audio.")) {
                p.outputs().map_err(provider_error)?
            } else {
                Vec::new()
            };
            let mapped = resolve(&mut profile.settings, &devices, &mappings)?;
            // A template that could read nothing still reports its skipped
            // settings through the review instead of a bare empty-profile error.
            let changes = if profile.settings.is_empty() && !skipped.is_empty() {
                Vec::new()
            } else {
                drafts(&mut p, profile.settings)?
            };
            let mut review = Review::new(changes);
            review.skipped = skipped;
            review.profile = Some(&profile.name);
            review.mapping = mapped
                && review
                    .changes
                    .iter()
                    .any(|change| change.before.id.starts_with("audio."));
            return execute(&mut engine, &mut p, review, mode, as_json);
        }
        Command::Undo { run_id, mode } => {
            let mut p = WindowsProvider::new().map_err(provider_error)?;
            let mut engine = Engine::open()?;
            let (changes, skipped) = engine.undo_plan(&mut p, &run_id)?;
            let mut review = Review::new(changes);
            review.undo = Some(&run_id);
            review.skipped = skipped;
            return execute(&mut engine, &mut p, review, mode, as_json);
        }
    }
    Ok(0)
}

/// Whether argv asks for JSON output, detected before parsing so a parse
/// error can still honor the envelope contract. Scanning stops at the
/// "--" separator: a "--json" after it is a positional value, not a flag.
fn argv_requests_json(args: &[String]) -> bool {
    for arg in args.iter().skip(1) {
        if arg == "--" {
            break;
        }
        if arg == "--json" || arg.starts_with("--json=") {
            return true;
        }
    }
    false
}

/// Envelope for a clap parse error when --json was requested, or None when
/// clap's own text should be printed instead: no --json in argv, or an
/// explicit --help/--version, which keep the human clap output.
fn parse_error_envelope(args: &[String], error: &clap::Error) -> Option<Value> {
    use clap::error::ErrorKind;
    if !argv_requests_json(args)
        || matches!(
            error.kind(),
            ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
        )
    {
        return None;
    }
    Some(envelope(
        2,
        Value::Null,
        Some(error.to_string().trim_end().to_owned()),
    ))
}

pub fn run() -> i32 {
    let args: Vec<String> = std::env::args().collect();
    let opts = match Options::try_parse_from(&args) {
        Ok(opts) => opts,
        Err(e) => {
            if let Some(envelope) = parse_error_envelope(&args, &e) {
                let mut stream = io::stdout().lock();
                if writeln!(stream, "{envelope}").is_err() {
                    let _ = writeln!(io::stderr(), "{e}");
                }
                return 2;
            }
            let code = e.exit_code();
            let _ = e.print();
            return code;
        }
    };
    let as_json = opts.json;
    match dispatch(opts) {
        Ok(code) => code,
        Err(err) => {
            let code = err.code;
            if as_json {
                // One envelope on stdout, carrying any result data the
                // error holds (code 6 after a side effect). If even that
                // write fails, the message still reaches stderr.
                let envelope = envelope(code, err.data, Some(err.message.clone()));
                let mut stream = io::stdout().lock();
                if writeln!(stream, "{envelope}").is_err() {
                    let _ = writeln!(io::stderr(), "{}", err.message);
                }
            } else {
                let _ = writeln!(io::stderr(), "{}", err.message);
            }
            code
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mutating_verbs_are_safe_by_default() {
        for args in [
            vec!["rustdeck", "set", "mouse.speed", "12"],
            vec!["rustdeck", "profile", "apply", "Presentation"],
            vec!["rustdeck", "undo", "id"],
        ] {
            let opts = Options::try_parse_from(&args).unwrap();
            let mode = match opts.cmd {
                Command::Set { mode, .. }
                | Command::Profile {
                    command: ProfileCommand::Apply { mode, .. },
                }
                | Command::Undo { mode, .. } => mode,
                _ => panic!(),
            };
            assert!(!mode.apply);
            assert!(
                Options::try_parse_from(args.iter().copied().chain(["--dry-run", "--apply"]))
                    .is_err()
            );
        }
    }
    #[test]
    fn uninstall_is_not_a_cli_argument() {
        // `--uninstall` is the desktop entry point's standalone host
        // contract only. Routed here (anywhere but as the sole
        // argument) it must be an honest parse error, never a silent
        // success or a swallowed flag on a real command.
        for args in [
            vec!["rustdeck", "--uninstall"],
            vec!["rustdeck", "controls", "--uninstall"],
            vec!["rustdeck", "--uninstall", "controls"],
        ] {
            assert!(Options::try_parse_from(&args).is_err(), "{args:?}");
        }
    }
    #[test]
    fn advertised_controls_use_valid_inputs_in_both_languages() {
        let english = control_catalog(false);
        assert_eq!(
            english.len(),
            catalog::entries()
                .iter()
                .filter(|e| e.kind == "direct")
                .count()
        );
        for (row, translated) in english.iter().zip(control_catalog(true)) {
            let id = row["id"].as_str().unwrap();
            assert_eq!(row["id"], translated["id"]);
            assert_eq!(row["input"], translated["input"]);
            assert!(!translated["title"].as_str().unwrap().trim().is_empty());
            let input = &row["input"];
            if input["type"] == "boolean" {
                for value in ["true", "false"] {
                    assert!(setting_value(id, value).is_ok(), "{id}");
                }
            } else {
                for bound in ["min", "max"] {
                    assert!(setting_value(id, &input[bound].to_string()).is_ok(), "{id}");
                }
            }
        }
    }
    #[test]
    fn strict_input() {
        assert_eq!(
            setting_value("mouse.lines", "page").unwrap(),
            json!({"mode":"page"})
        );
        assert_eq!(
            setting_value("mouse.lines", "0").unwrap(),
            json!({"mode":"lines","count":0})
        );
        for (id, value) in [
            ("audio.volume", "0.1"),
            ("audio.volume", "101"),
            ("keyboard.delay", "4"),
            ("mouse.speed", "0"),
            ("unknown", "1"),
            ("mouse.lines", "4294967295"),
        ] {
            assert!(setting_value(id, value).is_err())
        }
        assert_eq!(CliError::from("4: Confirm").code, 4);
        assert_eq!(CliError::from("Failed").code, 1);
        // A provider cannot fake a partial outcome with a "5:" prefix.
        assert_eq!(provider_error("5: partial".into()).code, 3);
        assert_eq!(provider_error("4: Changed.".into()).code, 4);
    }
    #[test]
    fn profile_outputs_never_switch_on_disconnect() {
        let outputs = [
            Output {
                id: "A".into(),
                name: "Same".into(),
                default: false,
            },
            Output {
                id: "B".into(),
                name: "Same".into(),
                default: true,
            },
        ];
        let mut settings = [Setting {
            id: "audio.volume".into(),
            target: "output:1".into(),
            value: json!(32),
        }];
        assert!(resolve(&mut settings, &outputs, &["output:1=A".into()]).unwrap());
        assert_eq!(settings[0].target, "A");
        // A bare output:1 with no explicit --map resolves to the current
        // default output and does not count as mapped.
        let mut unmapped = [Setting {
            id: "audio.volume".into(),
            target: "output:1".into(),
            value: json!(32),
        }];
        assert!(!resolve(&mut unmapped, &outputs, &[]).unwrap());
        assert_eq!(unmapped[0].target, "B");
        assert!(resolve(&mut settings, &outputs[1..], &[]).is_err());
        assert_eq!(target("audio.volume", None, &outputs).unwrap(), "B");
        assert!(target("audio.volume", None, &[]).is_err());
    }
    fn run_with(status: &str, error: Option<&str>) -> Run {
        Run {
            id: "run-1".into(),
            time: 0,
            source: "cli".into(),
            profile: None,
            undo_of: None,
            items: vec![domain::RunItem {
                before: domain::ObservedValue {
                    id: "mouse.speed".into(),
                    target: "user".into(),
                    value: json!(10),
                    raw: json!(10),
                    time: 0,
                },
                requested: json!(7),
                verified: None,
                status: "failed".into(),
                error: error.map(str::to_owned),
            }],
            status: status.into(),
        }
    }
    #[test]
    fn partial_undo_exits_nonzero() {
        let skipped = vec!["mouse.speed: Changed later. Kept 12.".to_owned()];
        // Dry run / review: skipped items are a conflict even when other
        // changes are still reviewable.
        assert_eq!(skipped_exit_code(&[]), 0);
        assert_eq!(skipped_exit_code(&skipped), 4);
        // Apply: a verified run that skipped requested items is partial.
        let outcome = |status: &str| AppliedOutcome::of(&run_with(status, None));
        assert_eq!(outcome("verified").exit_code(&[]), 0);
        assert_eq!(outcome("verified").exit_code(&skipped), 5);
        assert_eq!(outcome("partial").exit_code(&[]), 5);
        assert_eq!(outcome("uncertain").exit_code(&skipped), 5);
        assert_eq!(outcome("failed").exit_code(&skipped), 3);
        // Provider error text is never parsed for the exit code: a failed
        // run whose item error claims "5: partial" exits 3, not 5.
        let fake = run_with("failed", Some("5: partial"));
        assert_eq!(AppliedOutcome::of(&fake).exit_code(&[]), 3);
        assert_eq!(AppliedOutcome::of(&fake).exit_code(&skipped), 3);
    }
    struct FakeProvider {
        unreadable: &'static str,
    }
    impl SettingsProvider for FakeProvider {
        fn read(
            &mut self,
            id: &str,
            target: &str,
        ) -> std::result::Result<domain::ObservedValue, String> {
            if id == self.unreadable {
                return Err("3: Cannot read this setting.".into());
            }
            Ok(domain::ObservedValue {
                id: id.into(),
                target: target.into(),
                value: json!(true),
                raw: json!(true),
                time: 0,
            })
        }
        fn write(
            &mut self,
            _id: &str,
            _target: &str,
            _value: &Value,
        ) -> std::result::Result<(), String> {
            Err("3: Read-only test provider.".into())
        }
    }
    #[test]
    fn daily_work_reports_unread_settings_instead_of_dropping_them() {
        let direct = catalog::entries()
            .iter()
            .filter(|e| e.kind == "direct")
            .count();
        let outputs = vec![Output {
            id: "A".into(),
            name: "Speakers".into(),
            default: true,
        }];
        let (rows, skipped) = daily_work(
            &mut FakeProvider {
                unreadable: "mouse.speed",
            },
            Ok(outputs),
        );
        assert_eq!(skipped, ["mouse.speed: 3: Cannot read this setting."]);
        assert_eq!(rows.len() + skipped.len(), direct);
        assert!(rows.iter().all(|s| s.id != "mouse.speed"));
        assert!(
            rows.iter()
                .filter(|s| s.id.starts_with("audio."))
                .all(|s| s.target == "A")
        );
        // An outputs failure is reported per audio setting, not swallowed,
        // while non-audio settings are still collected.
        let (rows, skipped) = daily_work(
            &mut FakeProvider { unreadable: "" },
            Err("3: Audio unavailable.".into()),
        );
        let audio = catalog::entries()
            .iter()
            .filter(|e| e.kind == "direct" && e.id.starts_with("audio."))
            .count();
        assert_eq!(skipped.len(), audio);
        assert!(
            skipped
                .iter()
                .all(|s| s.ends_with(": 3: Audio unavailable."))
        );
        assert_eq!(rows.len() + skipped.len(), direct);
        assert!(rows.iter().all(|s| !s.id.starts_with("audio.")));
    }
    #[test]
    fn reject_unregistered_routes() {
        for route in [
            "ms-settings:display",
            "devices/mouse?x",
            "windowsupdate-action",
            "../devices/mouse",
            "cmd.exe",
            "profile",
        ] {
            let cli = Options::try_parse_from(["rustdeck", "open", route]).unwrap();
            assert_eq!(dispatch(cli).unwrap_err().code, 2)
        }
    }
    #[test]
    fn json_envelope_shape_is_consistent() {
        let success = envelope(0, json!({"a": 1}), None);
        assert_eq!(
            success,
            json!({"ok": true, "code": 0, "data": {"a": 1}, "error": null})
        );
        let failure = envelope(4, Value::Null, Some("4: Conflict.".into()));
        assert_eq!(
            failure,
            json!({"ok": false, "code": 4, "data": null, "error": "4: Conflict."})
        );
        // Exactly these four keys, in success and error alike.
        for value in [&success, &failure] {
            let keys: Vec<_> = value.as_object().unwrap().keys().collect();
            assert_eq!(keys.len(), 4);
            for key in ["ok", "code", "data", "error"] {
                assert!(value.get(key).is_some(), "{key}");
            }
        }
        // write_output emits one envelope line under --json and the bare
        // pretty data otherwise.
        let mut buffer = Vec::new();
        write_output(&mut buffer, true, 0, &json!([1, 2]), None).unwrap();
        let parsed: Value = serde_json::from_slice(&buffer).unwrap();
        assert_eq!(parsed, envelope(0, json!([1, 2]), None));
        let mut buffer = Vec::new();
        write_output(&mut buffer, false, 0, &json!({"a": 1}), None).unwrap();
        assert_eq!(String::from_utf8(buffer).unwrap(), "{\n  \"a\": 1\n}\n");
    }
    #[test]
    fn dry_and_applied_share_one_data_shape() {
        let review = json!({"changes": [], "skipped": []});
        let skipped = vec!["mouse.speed: Changed later.".to_owned()];
        let dry = review_data(true, false, review.clone(), None, &skipped, 2);
        let applied = review_data(
            false,
            true,
            review,
            Some(json!({"id": "run-1", "status": "verified"})),
            &skipped,
            2,
        );
        let keys = |v: &Value| {
            let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
            keys.sort();
            keys
        };
        assert_eq!(keys(&dry), keys(&applied));
        assert_eq!(dry["dryRun"], true);
        assert_eq!(dry["applied"], false);
        assert!(dry["run"].is_null());
        assert!(dry["review"].is_object());
        assert_eq!(applied["dryRun"], false);
        assert_eq!(applied["applied"], true);
        assert_eq!(applied["run"]["id"], "run-1");
        assert!(applied["review"].is_object());
        for data in [&dry, &applied] {
            assert_eq!(data["skipped"], json!(skipped));
            assert_eq!(data["counts"], json!({"changes": 2, "skipped": 1}));
        }
    }
    #[test]
    fn profile_list_templates_include_counts() {
        let direct = catalog::entries()
            .iter()
            .filter(|e| e.kind == "direct")
            .count();
        for fa in [false, true] {
            let list = profile_list(&[], fa);
            let rows = list.as_array().unwrap();
            assert_eq!(rows.len(), 3);
            assert!(rows.iter().all(|r| r["template"] == true));
            let counts: Vec<_> = rows.iter().map(|r| r["count"].as_u64().unwrap()).collect();
            assert_eq!(counts, [3, 2, direct as u64]);
        }
        let english = profile_list(&[], false);
        let names: Vec<_> = english
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["Presentation", "Silent study", "Daily work"]);
        // A saved profile shadows its template and keeps its own count.
        let saved = [Profile {
            name: "Presentation".into(),
            settings: vec![Setting {
                id: "mouse.speed".into(),
                target: "user".into(),
                value: json!(7),
            }],
        }];
        let list = profile_list(&saved, false);
        let rows = list.as_array().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["name"], "Presentation");
        assert_eq!(rows[0]["count"], 1);
        assert_eq!(rows[0]["template"], false);
        assert_eq!(
            rows.iter().filter(|r| r["name"] == "Presentation").count(),
            1
        );
    }
    #[test]
    fn parse_errors_honor_json_but_help_and_version_stay_text() {
        let argv = |args: &[&str]| args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(argv_requests_json(&argv(&["rustdeck", "--json", "bogus"])));
        assert!(argv_requests_json(&argv(&[
            "rustdeck",
            "set",
            "mouse.speed",
            "7",
            "--json"
        ])));
        assert!(!argv_requests_json(&argv(&["rustdeck", "controls"])));
        // After "--" the token is a positional value, not the flag.
        assert!(!argv_requests_json(&argv(&[
            "rustdeck", "search", "--", "--json"
        ])));

        let args = argv(&["rustdeck", "--json", "bogus"]);
        let error = Options::try_parse_from(&args).unwrap_err();
        let envelope = parse_error_envelope(&args, &error).unwrap();
        assert_eq!(envelope["ok"], false);
        assert_eq!(envelope["code"], 2);
        assert!(envelope["data"].is_null());
        assert!(envelope["error"].as_str().unwrap().contains("bogus"));

        // Without --json the clap text is printed instead.
        let args = argv(&["rustdeck", "bogus"]);
        let error = Options::try_parse_from(&args).unwrap_err();
        assert!(parse_error_envelope(&args, &error).is_none());

        // --help/--version keep clap text even when --json is present.
        for flag in ["--help", "--version"] {
            let args = argv(&["rustdeck", "--json", flag]);
            let error = Options::try_parse_from(&args).unwrap_err();
            assert!(parse_error_envelope(&args, &error).is_none(), "{flag}");
        }
    }
    #[test]
    fn only_supported_control_kinds_are_advertised() {
        assert!(input_for("unknown.id").is_none());
        assert!(input_for("info.display").is_none());
        assert_eq!(input_for("audio.mute").unwrap()["type"], "boolean");
        assert_eq!(input_for("mouse.speed").unwrap()["type"], "integer");
        assert_eq!(input_for("mouse.lines").unwrap()["type"], "integer_or_page");
    }
    struct BrokenWriter;
    impl Write for BrokenWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "broken pipe"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn stdout_failure_after_side_effect_is_code_6_with_data() {
        let data = review_data(
            false,
            true,
            json!({"changes": []}),
            Some(json!({"id": "run-1", "status": "verified"})),
            &[],
            1,
        );
        let error = show_after_side_effect_to(
            &mut BrokenWriter,
            true,
            0,
            data.clone(),
            None,
            "The apply completed and its run was recorded",
        )
        .unwrap_err();
        assert_eq!(error.code, 6);
        assert!(error.message.contains("stdout failed"), "{}", error.message);
        assert!(
            error.message.contains("side effect already happened"),
            "{}",
            error.message
        );
        // The envelope data still contains the recorded run.
        assert_eq!(error.data, data);
        assert_eq!(error.data["run"]["id"], "run-1");
        // Same construction for an accepted Open launch result.
        let open = json!({"requestAccepted": true, "route": "devices/mouse"});
        let error = show_after_side_effect_to(
            &mut BrokenWriter,
            false,
            0,
            open.clone(),
            None,
            "Windows Settings was asked to open the page",
        )
        .unwrap_err();
        assert_eq!(error.code, 6);
        assert_eq!(error.data, open);
        // A working writer is unaffected.
        let mut buffer = Vec::new();
        show_after_side_effect_to(&mut buffer, true, 0, data, None, "Done.").unwrap();
        let parsed: Value = serde_json::from_slice(&buffer).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["data"]["run"]["id"], "run-1");
    }
}

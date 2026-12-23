//! Sessions as pilo-desk's daemon holds them, asked over its socket (desk.sock): one JSON line out, one back.

use serde_json::{json, Value};
use std::{io::{BufRead, BufReader, Write}, os::unix::net::UnixStream, path::PathBuf, sync::Mutex, time::{Duration, Instant}};

pub struct Health { pub ok: bool, pub error: String }

/// Panes whose hooks said a tool ran and no Stop since (#6111): claude's busy line stopped saying 'esc to
/// interrupt', so the desk daemon reads a working claude as idle and a wake would land mid-turn.
static TURNS: Mutex<Option<std::collections::HashMap<String, Instant>>> = Mutex::new(None);
// ponytail: an Esc-interrupted turn has no Stop; it reads working until 5 min after its last tool call
const TURN_HOLD: Duration = Duration::from_secs(300);

/// a hook's word on a pane: a tool call (or its end) is a turn going on, a Stop or a new session ends it
pub fn hook_said(pane: &str, kind: &str) {
    if pane.is_empty() { return; }
    let mut t = TURNS.lock().unwrap();
    let m = t.get_or_insert_with(Default::default);
    match kind {
        "tool" | "done" => { m.insert(pane.to_string(), Instant::now()); }
        "stop" | "session" => { m.remove(pane); }
        _ => {}
    }
}

/// an idle row turned working while its pane's hooks say a turn is going on
fn with_turns(mut rows: Vec<Value>) -> Vec<Value> {
    let t = TURNS.lock().unwrap();
    let Some(m) = t.as_ref() else { return rows };
    for r in rows.iter_mut() {
        let on = r["target"].as_str().and_then(|p| m.get(p)).is_some_and(|at| at.elapsed() < TURN_HOLD);
        if on && r["status"] == "idle" { r["status"] = json!("working"); }
    }
    rows
}

/// the daemon's socket: PILO_DESK_SOCK, else under PILO_DESK_HOME, else ~/Library/Application Support/pilo-desk
fn socket() -> PathBuf {
    if let Ok(s) = std::env::var("PILO_DESK_SOCK") { if !s.is_empty() { return s.into(); } }
    let home = std::env::var("PILO_DESK_HOME").map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Library/Application Support/pilo-desk"));
    home.join("desk.sock")
}

pub struct Desk { cache: Mutex<(Option<Instant>, Vec<Value>)>, pub health: Mutex<Health> }

impl Desk {
    pub fn new() -> Self {
        Desk { cache: Mutex::new((None, vec![])), health: Mutex::new(Health { ok: true, error: String::new() }) }
    }

    /// one request, its one answer; an error answer comes back as Err
    fn ask(&self, req: Value) -> Result<Value, String> {
        // the shadow run (`pilo shadow`) reads sessions and screens but types nothing: what it would send is written down
        let op = req["op"].as_str().unwrap_or("");
        if crate::shadow::on() && matches!(op, "prompt" | "keys" | "start" | "focus") {
            let verb = match op { "keys" => "send-keys", o => o };
            let mut rec = vec!["agent".to_string(), verb.into(), req["pane"].as_str().unwrap_or("").into()];
            if op == "prompt" { rec.push(req["text"].as_str().unwrap_or("").into()); }
            if let Some(k) = req["keys"].as_array() { rec.extend(k.iter().filter_map(|x| x.as_str()).map(String::from)); }
            crate::shadow::record(&rec.iter().map(String::as_str).collect::<Vec<_>>());
            return Ok(json!({ "ev": "done" }));
        }
        let mut c = UnixStream::connect(socket()).map_err(|e| format!("pilo-desk: {e}"))?;
        c.set_read_timeout(Some(Duration::from_secs(70))).ok();
        c.write_all(format!("{req}\n").as_bytes()).map_err(|e| e.to_string())?;
        let mut line = String::new();
        BufReader::new(c).read_line(&mut line).map_err(|e| e.to_string())?;
        let v: Value = serde_json::from_str(&line).map_err(|_| "no answer".to_string())?;
        if v["ev"] == "error" { return Err(v["msg"].as_str().unwrap_or("failed").to_string()); }
        Ok(v)
    }

    /// nothing goes into a session whose claude or codex is gone: in the shell left behind it would run as a command
    fn gone(&self, pane: &str) -> bool {
        self.ask(json!({ "op": "list" })).ok().and_then(|v| v["list"].as_array().cloned()).unwrap_or_default()
            .iter().any(|s| s["pane"] == pane && (s["gone"] == true || s["alive"] == false))
    }

    /// the daemon's sessions as rows, one ask per PILO_DESK_CACHE_MS (1.5 s)
    pub fn sessions(&self) -> Vec<Value> {
        if let Some(list) = crate::replay::sessions() { *self.health.lock().unwrap() = Health { ok: true, error: String::new() }; return list; }
        let ttl = Duration::from_millis(std::env::var("PILO_DESK_CACHE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(1500));
        let mut c = self.cache.lock().unwrap();
        if let Some(at) = c.0 { if at.elapsed() < ttl { return with_turns(c.1.clone()); } }
        let rows = match self.ask(json!({ "op": "list" })) {
            Ok(v) => {
                *self.health.lock().unwrap() = Health { ok: true, error: String::new() };
                v["list"].as_array().cloned().unwrap_or_default().iter().filter(|a| a["alive"] == true && a["gone"] != true).map(|a| {
                    let s = |k: &str| a[k].as_str().unwrap_or("").to_string();
                    let program = s("program");
                    json!({
                        "runtime": if matches!(program.as_str(), "claude" | "codex") { program.as_str() } else { "" },
                        "status": match s("state").as_str() { "working" => "working", "waiting" => "blocked", _ => "idle" },
                        "cwd": s("cwd"), "target": s("pane"), "terminalId": format!("desk_{}", a["id"]),
                        "seq": a["seq"].as_i64().unwrap_or(0), "title": s("name"), "name": s("name"), "session": s("conversation"),
                    })
                }).collect()
            }
            Err(e) => {
                *self.health.lock().unwrap() = Health { ok: false, error: e.chars().take(200).collect() };
                vec![]
            }
        };
        *c = (Some(Instant::now()), rows.clone());
        with_turns(rows)
    }

    /// past the cache: the check made right before typing
    pub fn fresh_sessions(&self) -> Vec<Value> { *self.cache.lock().unwrap() = (None, vec![]); self.sessions() }

    pub fn read_pane(&self, target: &str) -> String {
        if target.is_empty() { return String::new(); }
        if crate::replay::sessions().is_some() { return crate::replay::screen(target); }
        self.ask(json!({ "op": "read", "pane": target })).ok().and_then(|v| v["text"].as_str().map(String::from)).unwrap_or_default()
    }

    /// candidates: sessions in the same folder (and of the same runtime, when known)
    pub fn candidates(&self, cwd: &str, runtime: &str) -> Vec<Value> {
        let want = expand(cwd);
        if want.is_empty() { return vec![]; }
        self.sessions().into_iter().filter(|s| expand(s["cwd"].as_str().unwrap_or("")) == want && (runtime.is_empty() || s["runtime"] == runtime)).collect()
    }

    /// prompt: refused into a dialog (PANE_IN_DIALOG), else typed by the daemon
    pub fn prompt(&self, target: &str, message: &str, busy: bool) -> Result<(), String> {
        if target.is_empty() { return Err("SESSION_NOT_BOUND".into()); }
        if busy || in_dialog(&self.read_pane(target)) || stale_pane(target) { return Err("PANE_IN_DIALOG".into()); }
        if !crate::shadow::on() && self.gone(target) { return Err("SESSION_NOT_FOUND".into()); }
        self.ask(json!({ "op": "prompt", "pane": target, "text": message })).map(|_| ()).map_err(|e| {
            if regex::Regex::new(r"(?i)not found|unknown pane|no such").unwrap().is_match(&e) { "SESSION_NOT_FOUND".into() }
            else if e.trim().is_empty() { "WAKE_FAILED".into() } else { e.trim().lines().next().unwrap_or("WAKE_FAILED").to_string() }
        })?;
        // #6277: a session idle for a day can still be taking the paste when the daemon's Enter comes (the scheduled
        // wakes of 11/14 and 11/15 sat typed in the box until the stall nudge's Enter): look once more, and if the words
        // are still in the input at the bottom, Enter again (an Enter on an empty box does nothing)
        // on a thread of its own: the engine does not wait for the second look
        if !crate::shadow::on() && crate::replay::sessions().is_none() {
            let (t, m) = (target.to_string(), message.to_string());
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(1200));
                let d = Desk::new();
                if still_typed(&d.read_pane(&t), &m) { let _ = d.send_keys(&t, &["Enter"]); }
            });
        }
        Ok(())
    }

    /// startAgent: a Claude or Codex session in a pane back at its shell, the runtime's arguments after --
    pub fn start_agent(&self, name: &str, kind: &str, pane: &str, args: &[String]) -> Result<(), String> {
        self.ask(json!({ "op": "start", "pane": pane, "name": name, "program": kind, "args": args })).map(|_| ())
    }

    /// focus: the daemon puts the pane in front in the pilo app
    pub fn focus(&self, target: &str) -> Result<(), String> {
        if target.is_empty() { return Err("SESSION_NOT_BOUND".into()); }
        self.ask(json!({ "op": "focus", "pane": target })).map(|_| ())
    }

    /// sendKeys: keys, not text (Escape, a menu's number, Enter)
    pub fn send_keys(&self, target: &str, keys: &[&str]) -> Result<(), String> {
        if target.is_empty() { return Err("SESSION_NOT_BOUND".into()); }
        if !crate::shadow::on() && self.gone(target) { return Err("SESSION_NOT_FOUND".into()); }
        self.ask(json!({ "op": "keys", "pane": target, "keys": keys })).map(|_| ())
    }
}

/// the message still in the input box: its first words on one of the screen's last three lines with text
pub fn still_typed(screen: &str, message: &str) -> bool {
    let head: String = message.chars().take(24).collect();
    if head.trim().is_empty() { return false; }
    screen.lines().rev().filter(|l| !l.trim().is_empty()).take(3).any(|l| l.contains(head.as_str()))
}

#[cfg(test)]
mod typed_tests {
    #[test]
    fn a_message_left_in_the_box_is_seen_and_one_sent_is_not() {
        let m = "[pilo:task] task #6277 - for pilo-dev. read it";
        let left = "● done\n\n╭────╮\n│ > [pilo:task] task #6277 - for pilo-dev. read it │\n╰────╯\n  ? for shortcuts";
        assert!(super::still_typed(left, m));
        let sent = "> [pilo:task] task #6277 - for pilo-dev. read it\n\n● Reading the task\n✻ Thinking…\n╭────╮\n│ >  │\n╰────╯\n  ? for shortcuts";
        assert!(!super::still_typed(sent, m));
    }
}

fn expand(path: &str) -> String {
    if path.is_empty() { return String::new(); }
    let home = std::env::var("HOME").unwrap_or_default();
    let full = if let Some(rest) = path.strip_prefix('~') { format!("{home}{rest}") } else { path.to_string() };
    full.trim_end_matches('/').to_string()
}

/// inDialog: only the bottom of the screen counts, and Claude's own input
/// box (a ❯ line right under a rule) means no screen is open
pub fn in_dialog(screen: &str) -> bool {
    let lines: Vec<&str> = screen.lines().filter(|l| !l.trim().is_empty()).collect();
    let bottom = &lines[lines.len().saturating_sub(6)..];
    let rule = regex::Regex::new(r"^\s*─{8,}").unwrap();
    let input_box = bottom.iter().enumerate().any(|(i, l)| i > 0 && l.trim_start().starts_with('❯') && rule.is_match(bottom[i - 1]));
    let dialogs = regex::Regex::new(r"trust all · enter review · esc close|Hooks need review|Trust all and continue|Space to select · Esc to reject all|Type to search|\bEsc to (cancel|close|go back|exit)\b").unwrap();
    // #6280: a first run (Claude's theme and sign-in, Codex's sign-in) is a dialog too: a line typed there picks the
    // highlighted choice (a pane made PILO on its theme screen was sent on to a browser sign-in)
    !input_box && (dialogs.is_match(&bottom.join("\n")) || first_run(screen)) || disconnected(screen)
}

/// #8459: Codex panes started before the app-server that runs now (it was replaced, as by an automatic update): they
/// still talk to the old one, gone, so a line typed there and a hook trust both fail. Set by the engine every 15 s
pub static STALE: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
pub fn stale_pane(target: &str) -> bool { STALE.lock().unwrap().iter().any(|t| t == target) }

/// when Codex's shared app-server started (its pid file), in seconds; none when there is none
pub fn codex_server_start() -> Option<i64> {
    let dir = std::env::var("PILO_CODEX_HOME").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| format!("{}/.codex", std::env::var("HOME").unwrap_or_default()));
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(format!("{dir}/app-server-daemon/app-server.pid")).ok()?).ok()?;
    v["processIdentity"]["startSeconds"].as_i64()
}

/// `codex resume <id>` processes and their start (seconds), from `ps` in the C locale
pub fn codex_resumes() -> Vec<(String, i64)> {
    let out = std::process::Command::new("ps").args(["-axo", "lstart=,command="]).env("LC_ALL", "C").output().ok();
    resumes_in(&out.map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default())
}
/// #8692: the conversations whose newest `codex resume` started before the server: a pane started again is on the new
/// server, however many old processes of the same conversation are still about (left over, they kept qa stale through ten restarts)
/// ponytail: by conversation, not by the pane's own pid (the daemon does not give it); a pane on an old process while a newer
/// one of the same conversation runs elsewhere reads fresh
pub fn stale_conversations(resumes: &[(String, i64)], server: i64) -> Vec<String> {
    let mut newest: std::collections::HashMap<&str, i64> = std::collections::HashMap::new();
    for (id, at) in resumes { let n = newest.entry(id.as_str()).or_insert(*at); if *at > *n { *n = *at; } }
    newest.into_iter().filter(|(_, at)| *at < server).map(|(id, _)| id.to_string()).collect()
}
pub fn resumes_in(ps: &str) -> Vec<(String, i64)> {
    use chrono::TimeZone;
    ps.lines().filter_map(|l| {
        let (at, cmd) = (l.get(..24)?, l.get(24..)?.trim());
        let mut w = cmd.split_whitespace();
        if !w.next()?.ends_with("codex") || w.next()? != "resume" { return None; }
        let id = w.next()?.to_string();
        let t = chrono::NaiveDateTime::parse_from_str(&at.split_whitespace().collect::<Vec<_>>().join(" "), "%a %b %d %H:%M:%S %Y").ok()?;
        Some((id, chrono::Local.from_local_datetime(&t).single()?.timestamp()))
    }).collect()
}

/// #7868: a Codex pane that lost its server (after a sleep) and gave up reconnecting: a line typed there sits in the box
/// for good (qa, promo and hoban-qa on 12/7, seven wakes piled up in one). Only the bottom counts, so a pane started
/// again over the old words is not taken for it
pub fn disconnected(screen: &str) -> bool {
    let lines: Vec<&str> = screen.lines().filter(|l| !l.trim().is_empty()).collect();
    let bottom = lines[lines.len().saturating_sub(16)..].join("\n");
    regex::Regex::new(r"Reconnect failed|Automatic reconnect (could not restore|timed out)").unwrap().is_match(&bottom)
}

/// #6566: Claude Code's or Codex's first run (theme, sign-in) on the screen: the pane waits on its sign-in, not on a dialog
/// the user opened, so the app says "sign in" rather than "failed"
pub fn first_run(screen: &str) -> bool {
    regex::Regex::new(r"Choose the text style|Select login method|Paste code here if prompted|Sign in with ChatGPT|Provide your own API key").unwrap().is_match(screen)
}

#[cfg(test)]
mod tests {
    #[test]
    fn codex_resumes_read_off_ps() {
        let ps = "Wed Dec 16 13:55:42 2026     /bin/zsh -lc codex resume 01a1-aa -C /x -a never; exec $SHELL\n\
                  Wed Dec 16 13:55:42 2026     codex resume 01a1-aa -C /x -a never -s danger-full-access\n\
                  Fri Dec 18  9:27:48 2026     /Users/u/.codex/packages/standalone/releases/0.179.0/bin/codex resume 01b2-bb\n\
                  Fri Dec 18  9:27:48 2026     codex exec-server\n";
        let r = super::resumes_in(ps);
        assert_eq!(r.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), vec!["01a1-aa", "01b2-bb"]);
        assert!(r[0].1 < r[1].1);
    }

    #[test]
    fn a_restarted_pane_is_not_stale_for_old_copies() {
        let r = vec![("qa".to_string(), 100), ("qa".to_string(), 90), ("qa".to_string(), 300), ("promo".to_string(), 150)];
        let mut s = super::stale_conversations(&r, 200);
        s.sort();
        assert_eq!(s, vec!["promo"]);   // qa's newest (300) is past the server (200); its leftovers at 90 · 100 do not count
        assert!(super::stale_conversations(&[("qa".into(), 100), ("qa".into(), 90)], 200) == vec!["qa"]);
    }

    #[test]
    fn first_run_is_a_dialog() {
        assert!(super::in_dialog("Let's get started.\n\nChoose the text style that looks best with your terminal\n ❯ ✓ Dark mode\n   Light mode\n\n 1 function greet() {\n Syntax theme: Monokai Extended (ctrl+t to disable)"));
        assert!(super::in_dialog(" Browser didn't open? Use the url below to sign in\n https://claude.com/x\n\n Paste code here if prompted >"));
        assert!(!super::in_dialog("Welcome back\n────────────────────\n❯ \n────────────────────\n  ? for shortcuts"));
    }
    #[test]
    fn a_codex_pane_without_its_server_takes_no_wake() {
        let dead = "• Worked for 2m 45s\n■ Automatic reconnect could not restore this session. Your draft is still editable.\n■ Automatic reconnect timed out while connecting to the server.\n• Reconnect failed — check the endpoint, then relaunch (2h 14m 33s)\n\n› [pilo:task] task #7829 - for qa.\n\n  ~/qa · never · 5h 90% left\n  ^c quit";
        assert!(super::disconnected(dead) && super::in_dialog(dead));
        let again = format!("{dead}\n{}\n>_ OpenAI Codex\n model: gpt-6\n\n› \n\n  ~/qa · never", "\n• line".repeat(16));
        assert!(!super::disconnected(&again));
    }
}

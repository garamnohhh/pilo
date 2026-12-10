//! #8084: suggestions, pilo asking first ("put this in the calendar?"). An agent that finds something in mail or a
//! message posts one; pibot shows it as a card (SUGGESTED, under Decide); the user's tap accepts, dismisses or undoes
//! it. Kept in the settings row 'suggestions' (no new table), the newest few hundred. Limits in one place, the settings
//! row 'suggestionsConfig': max a day (15 to start, the user wanted many), dismissals before a kind from a sender is muted
//! (2), hours a card waits (24), minutes an accepted one can be undone (60).
//!
//! POST /api/suggestions {kind, title, detail?, when?, source?, sender?, agent?, do, undo?, key?, say?, link?, calendar?}
//!   say = what pibot says in Talk (Korean, the bubble), title = the SUGGESTED line (English); link = the mail · message it
//!   comes from (opened from the evidence line); calendar = where an event would go; items = what a scan found
//!   (pibot says them, #8106); kind info = said only, nothing to do; kind general (#8147) = anything the desk thinks
//!   the user would want, do optional
//!   → {id} or {skipped: duplicate | muted | capped}
//! GET  /api/suggestions → {items: open and recently accepted, config, today}
//! POST /api/suggestions/{id} {act: accept | dismiss | undo, text?} → accept and undo become a request for the agent
//! POST /api/suggestions/config {max?, muteAfter?, waitHours?, undoMinutes?}

use crate::serve::{db_err, exec, one, Res, Shared, K};
use crate::writes::{bad, body, created, insert_inbox, s, W};
use axum::{extract::{Path, State}, routing::{get, post}, Json, Router};
use rusqlite::Connection;
use serde_json::{json, Value};

pub fn routes(r: Router<Shared>) -> Router<Shared> {
    r.route("/api/suggestions", get(list).post(add))
        .route("/api/suggestions/config", post(config))
        .route("/api/suggestions/{id}", post(act))
}

fn now_ms() -> i64 { crate::sql::now_us() / 1000 }
fn day_of(ms: i64) -> i64 { (ms / 1000 + 9 * 3600) / 86400 }   // the KST day

fn read(db: &Connection, key: &str) -> Value {
    one(db, "SELECT value FROM settings WHERE key = $1", &[&key], &[("value", K::Json)]).ok().flatten()
        .map(|r| r["value"].clone()).unwrap_or(Value::Null)
}
fn write(db: &Connection, key: &str, v: &Value) -> Result<(), axum::response::Response> {
    exec(db, "INSERT INTO settings (key, value, updated_at) VALUES ($1, $2, now())
       ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at = now()", &[&key, &v.to_string()]).map_err(db_err)?;
    Ok(())
}

pub fn conf(db: &Connection) -> Value {
    let c = read(db, "suggestionsConfig");
    let n = |k: &str, d: i64| c.get(k).and_then(Value::as_i64).unwrap_or(d);
    json!({ "max": n("max", 15), "muteAfter": n("muteAfter", 2), "waitHours": n("waitHours", 24), "undoMinutes": n("undoMinutes", 60) })
}
fn all(db: &Connection) -> Vec<Value> { read(db, "suggestions").as_array().cloned().unwrap_or_default() }
fn mutes(db: &Connection) -> serde_json::Map<String, Value> { read(db, "suggestionsMuted").as_object().cloned().unwrap_or_default() }
fn mute_key(kind: &str, sender: &str) -> String { format!("{kind}|{}", sender.trim().to_lowercase()) }

/// what a card shows now: waiting ones not past their hours, accepted ones still undoable
pub fn open(db: &Connection) -> Vec<Value> {
    let c = conf(db);
    let now = now_ms();
    let wait = c["waitHours"].as_i64().unwrap_or(24) * 3_600_000;
    let undo = c["undoMinutes"].as_i64().unwrap_or(60) * 60_000;
    all(db).into_iter().filter(|x| match x["state"].as_str() {
        Some("new") => now - x["at"].as_i64().unwrap_or(0) < wait,
        Some("accepted") => now - x["doneAt"].as_i64().unwrap_or(0) < undo,
        _ => false,
    }).collect()
}

async fn list(State(app): State<Shared>) -> Res {
    let db = app.db.lock().unwrap();
    let today = day_of(now_ms());
    let n = all(&db).iter().filter(|x| day_of(x["at"].as_i64().unwrap_or(0)) == today).count();
    Ok(Json(json!({ "items": open(&db), "config": conf(&db), "today": n })))
}

async fn add(State(app): State<Shared>, raw: String) -> W {
    let b = body(&raw)?;
    let kind = s(&b["kind"]);
    let what = s(&b["do"]);
    // #8106 · #8132: 'info' says something with nothing to do (a parcel moved): no 'do', and its title may be its
    // say, else its first item ('CJ대한통운 · whiff · 배송 완료')
    // #8147: any kind may say something with nothing to do ('general': what the desk thinks the user would want, a
    // light word); the title may be the say
    let sayonly = kind == "info" || kind == "general";
    let title = { let t = s(&b["title"]); if !t.trim().is_empty() { t } else if !s(&b["say"]).trim().is_empty() { s(&b["say"]) } else if kind != "info" { t } else {
        b["items"].as_array().and_then(|a| a.first()).map(|i| ["carrier", "memo", "state"].iter().map(|k| s(&i[*k])).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")).unwrap_or_default() } };
    if kind.is_empty() || title.trim().is_empty() || (what.trim().is_empty() && !sayonly) {
        return Err(bad(400, if kind == "info" { "an info needs a say, a title or an item" } else if kind == "general" { "a general one needs a say or a title" } else { "kind, title and do are needed" }));
    }
    let db = app.db.lock().unwrap();
    let mut list = all(&db);
    let key = { let k = s(&b["key"]); if k.is_empty() { format!("{kind}|{}", title.trim()) } else { k } };
    if list.iter().any(|x| x["key"] == json!(key)) { return created(json!({ "skipped": "duplicate" })); }
    let c = conf(&db);
    let sender = s(&b["sender"]);
    if !sender.is_empty() && mutes(&db).get(&mute_key(&kind, &sender)).and_then(Value::as_i64).unwrap_or(0) >= c["muteAfter"].as_i64().unwrap_or(2) {
        return created(json!({ "skipped": "muted" }));
    }
    let now = now_ms();
    let today = list.iter().filter(|x| day_of(x["at"].as_i64().unwrap_or(0)) == day_of(now)).count() as i64;
    if today >= c["max"].as_i64().unwrap_or(15) { return created(json!({ "skipped": "capped" })); }
    let id = list.iter().filter_map(|x| x["id"].as_i64()).max().unwrap_or(0) + 1;
    let agent = { let a = s(&b["agent"]); if a.is_empty() { "handy".to_string() } else { a } };
    list.push(json!({ "id": id, "kind": kind, "title": title.trim(), "detail": s(&b["detail"]), "when": s(&b["when"]),
        "source": s(&b["source"]), "sender": sender, "agent": agent, "do": what.trim(), "undo": s(&b["undo"]), "key": key,
        "say": s(&b["say"]), "link": s(&b["link"]), "calendar": s(&b["calendar"]),
        // #8106: what a scan found, one by one (a parcel: carrier · no · memo · source · state new | known | done | no-number), for pibot to say
        "items": if b["items"].is_array() { b["items"].clone() } else { json!([]) },
        "state": "new", "at": now }));
    if list.len() > 300 { let cut = list.len() - 300; list.drain(..cut); }
    write(&db, "suggestions", &json!(list))?;
    crate::reads::log_event(&db, "suggestion_added", &crate::writes::js_slice(&title, 60), None, None, None, &json!({ "id": id, "kind": kind })).map_err(db_err)?;
    created(json!({ "id": id }))
}

async fn act(State(app): State<Shared>, Path(id): Path<i64>, raw: String) -> W {
    let b = body(&raw)?;
    let what = s(&b["act"]);
    let db = app.db.lock().unwrap();
    let mut list = all(&db);
    let Some(i) = list.iter().position(|x| x["id"].as_i64() == Some(id)) else { return Err(bad(404, &format!("suggestion {id} not found"))) };
    let x = list[i].clone();
    let state = x["state"].as_str().unwrap_or("");
    let now = now_ms();
    let note = s(&b["text"]);
    let ask = |verb: &str, line: &str| format!("pibot 제안 #{id} {verb} ({} 로)\n\n{line}{}\n\n제안: {} · {}{}",
        s(&x["agent"]), if note.is_empty() { String::new() } else { format!("\n고쳐서: {note}") },
        s(&x["kind"]), s(&x["title"]), if s(&x["source"]).is_empty() { String::new() } else { format!(" · 출처 {}", s(&x["source"])) });
    let mut out = json!({ "id": id });
    match (what.as_str(), state) {
        ("accept", "new") if s(&x["do"]).trim().is_empty() => return Err(bad(409, "nothing to do on this one")),
        ("accept", "new") => {
            let r = insert_inbox(&db, &ask("실행", &s(&x["do"])), "", "user", None)?;
            list[i]["state"] = json!("accepted"); list[i]["doneAt"] = json!(now); list[i]["inboxId"] = r["id"].clone();
            out["inboxId"] = r["id"].clone();
        }
        ("dismiss", "new") => {
            list[i]["state"] = json!("dismissed"); list[i]["doneAt"] = json!(now);
            let sender = s(&x["sender"]);
            if !sender.is_empty() {
                let mut m = mutes(&db);
                let k = mute_key(&s(&x["kind"]), &sender);
                let n = m.get(&k).and_then(Value::as_i64).unwrap_or(0) + 1;
                m.insert(k, json!(n));
                write(&db, "suggestionsMuted", &Value::Object(m))?;
            }
        }
        ("undo", "accepted") => {
            let mins = conf(&db)["undoMinutes"].as_i64().unwrap_or(60);
            if now - x["doneAt"].as_i64().unwrap_or(0) > mins * 60_000 { return Err(bad(409, "too late to undo")); }
            let how = { let u = s(&x["undo"]); if u.is_empty() { format!("방금 한 일을 되돌려: {}", s(&x["do"])) } else { u } };
            let r = insert_inbox(&db, &ask("되돌리기", &how), "", "user", None)?;
            // #8093: back as a suggestion to pick again (the design's Undone: 「Removed from Calendar」 and its buttons)
            list[i]["state"] = json!("new"); list[i]["undone"] = json!(true); list[i]["undoneAt"] = json!(now);
            out["inboxId"] = r["id"].clone();
        }
        _ => return Err(bad(409, &format!("cannot {what} a suggestion that is {state}"))),
    }
    write(&db, "suggestions", &json!(list))?;
    crate::reads::log_event(&db, &format!("suggestion_{what}"), &crate::writes::js_slice(&s(&x["title"]), 60), None, None, out["inboxId"].as_i64(), &json!({ "id": id })).map_err(db_err)?;
    created(out)
}

async fn config(State(app): State<Shared>, raw: String) -> W {
    let b = body(&raw)?;
    let db = app.db.lock().unwrap();
    let mut c = conf(&db);
    for k in ["max", "muteAfter", "waitHours", "undoMinutes"] {
        if let Some(n) = b[k].as_i64() { if n >= 0 { c[k] = json!(n); } }
    }
    write(&db, "suggestionsConfig", &c)?;
    created(c)
}

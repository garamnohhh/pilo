//! #7921: a standing request, one that goes on (a job left running, not a question with an answer). Marked by hand
//! only, never worked out from holds or schedules; off by default. The marks are a list of request ids in the
//! settings row 'standing' (no new column). pibot shows each as a card at the top of its Inbox: the last progress
//! line, the next look when its task is held to a time, Stop (the mark off) and the log.

use crate::serve::{db_err, exec, one, rows, Res, Shared, K};
use crate::writes::{body, created, W};
use axum::{extract::{Path, State}, routing::{get, post}, Json, Router};
use rusqlite::Connection;
use serde_json::{json, Value};

pub fn routes(r: Router<Shared>) -> Router<Shared> {
    r.route("/api/standing", get(list)).route("/api/inbox/{id}/standing", post(mark))
}

/// #7953: the short titles given to standing requests, by request id (settings row 'standingTitles')
fn titles(db: &Connection) -> serde_json::Map<String, Value> {
    one(db, "SELECT value FROM settings WHERE key = 'standingTitles'", &[], &[("value", K::Json)]).ok().flatten()
        .and_then(|r| r["value"].as_object().cloned()).unwrap_or_default()
}

pub fn ids(db: &Connection) -> Vec<i64> {
    one(db, "SELECT value FROM settings WHERE key = 'standing'", &[], &[("value", K::Json)]).ok().flatten()
        .and_then(|r| r["value"].as_array().map(|a| a.iter().filter_map(Value::as_i64).collect())).unwrap_or_default()
}

/// POST {on: true|false}: marks the request standing, or not. {on: false, stop: true} (#7925, pibot's Stop) also
/// stops it: its open tasks end (a held one's next look with it), so the job no longer runs
async fn mark(State(app): State<Shared>, Path(id): Path<i64>, raw: String) -> W {
    let b = body(&raw)?;
    // #7953: {title} alone names it and leaves the mark as it is; with on, both
    let rename_only = b.get("on").is_none() && b.get("title").is_some();
    let on = b["on"].as_bool().unwrap_or(true);
    let stop = !on && b["stop"].as_bool().unwrap_or(false);
    let db = app.db.lock().unwrap();
    if one(&db, "SELECT id FROM inbox WHERE id = $1", &[&id], &[]).map_err(db_err)?.is_none() {
        return Err(crate::writes::bad(404, &format!("request {id} not found")));
    }
    if let Some(t) = b.get("title").and_then(Value::as_str) {
        let mut all = titles(&db);
        let t = t.trim();
        if t.is_empty() { all.remove(&id.to_string()); } else { all.insert(id.to_string(), json!(t)); }
        exec(&db, "INSERT INTO settings (key, value, updated_at) VALUES ('standingTitles', $1, now())
           ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at = now()", &[&Value::Object(all).to_string()]).map_err(db_err)?;
    }
    if rename_only {
        let t = titles(&db).get(&id.to_string()).cloned().unwrap_or(Value::Null);
        return created(json!({ "id": id, "standing": ids(&db).contains(&id), "title": t }));
    }
    let mut list: Vec<i64> = ids(&db).into_iter().filter(|x| *x != id).collect();
    if on { list.push(id); }
    exec(&db, "INSERT INTO settings (key, value, updated_at) VALUES ('standing', $1, now())
       ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at = now()", &[&json!(list).to_string()]).map_err(db_err)?;
    let mut stopped = 0;
    if stop {
        let open = rows(&db, "SELECT id, to_agent_id FROM tasks WHERE inbox_id = $1 AND status IN ('queued', 'running', 'holding', 'blocked')", &[&id], &[]).map_err(db_err)?;
        for t in &open {
            let tid = t["id"].as_i64().unwrap_or(0);
            exec(&db, "UPDATE tasks SET status = 'done', pm_result = CASE WHEN pm_result = '' THEN 'Stopped by the user (standing off)' ELSE pm_result END,
               hold_note = '', done_at = now(), updated_at = now() WHERE id = $1", &[&tid]).map_err(db_err)?;
            crate::reads::log_event(&db, "task_stopped", &format!("task #{tid} stopped: its standing request in-{id} was stopped"), t["to_agent_id"].as_i64(), Some(tid), Some(id), &json!({})).map_err(db_err)?;
        }
        stopped = open.len();
    }
    created(json!({ "id": id, "standing": on, "stopped": stopped }))
}

/// the standing requests, newest first: the request, who works it, its last progress line and when, the next look
/// (a held task's time) and the last answer
async fn list(State(app): State<Shared>) -> Res {
    let db = app.db.lock().unwrap();
    let mut out = Vec::new();
    let names = titles(&db);
    for id in ids(&db).into_iter().rev() {
        let Some(mut r) = one(&db, r#"SELECT i.id, i.user_request AS "userRequest", i.status,
               (SELECT t.progress FROM tasks t WHERE t.inbox_id = i.id AND t.progress <> '' ORDER BY t.progress_at DESC LIMIT 1) AS progress,
               (SELECT t.progress_at FROM tasks t WHERE t.inbox_id = i.id AND t.progress <> '' ORDER BY t.progress_at DESC LIMIT 1) AS "progressAt",
               (SELECT a.name FROM tasks t JOIN agents a ON a.id = t.to_agent_id WHERE t.inbox_id = i.id ORDER BY t.id DESC LIMIT 1) AS who,
               (SELECT body FROM final_replies f WHERE f.inbox_id = i.id ORDER BY f.created_at DESC LIMIT 1) AS "finalReply",
               (SELECT f.created_at FROM final_replies f WHERE f.inbox_id = i.id ORDER BY f.created_at DESC LIMIT 1) AS "repliedAt",
               (SELECT count(*)::int FROM tasks t WHERE t.inbox_id = i.id AND t.status IN ('queued', 'running', 'holding', 'blocked')) AS "openCount"
             FROM inbox i WHERE i.id = $1"#, &[&id], &[("progressAt", K::Time), ("repliedAt", K::Time)]).map_err(db_err)? else { continue };
        // the next look: the newest hold of a task still held (its time is in the event, #6604)
        let next = rows(&db, "SELECT e.payload FROM events e JOIN tasks t ON t.id = e.task_id
             WHERE e.inbox_id = $1 AND e.type = 'task_holding' AND t.status = 'holding' ORDER BY e.id DESC LIMIT 1", &[&id], &[("payload", K::Json)])
            .map_err(db_err)?.first().and_then(|e| e["payload"]["until"].as_i64()).map(crate::store::iso);
        r["next"] = json!(next);
        r["standing"] = json!(true);
        r["title"] = names.get(&id.to_string()).cloned().unwrap_or(Value::Null);   // #7953: null: show the request's words
        out.push(r);
    }
    Ok(Json(json!(out)))
}

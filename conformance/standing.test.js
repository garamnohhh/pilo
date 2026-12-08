// #7921: a standing request is marked by hand and listed with its last progress line and its next look
import test from "node:test";
import assert from "node:assert/strict";
import { startServer, team } from "./harness.js";

test("a request marked standing is listed with its progress and its next look, and off again", async () => {
  const srv = await startServer();
  try {
    const t = await team(srv);
    const inbox = (await srv.api("POST", "/api/inbox", { userRequest: "post the reels on their own" })).json.id;
    const task = (await srv.api("POST", `/api/inbox/${inbox}/tasks`, { toAgentId: t.ids.pm, request: "run the reels" })).json.id;
    assert.deepEqual((await srv.api("GET", "/api/standing")).json, [], "off by default");
    await srv.api("POST", `/api/tasks/${task}/progress`, { text: "Reel 2 at 18:00" });
    await srv.api("POST", `/api/tasks/${task}/hold`, { note: "next post", minutes: 90 });
    assert.equal((await srv.api("POST", `/api/inbox/${inbox}/standing`, { on: true })).status, 201);
    const [r] = (await srv.api("GET", "/api/standing")).json;
    assert.equal(r.id, inbox);
    assert.equal(r.progress, "Reel 2 at 18:00");
    const ahead = (Date.parse(r.next) - Date.now()) / 60000;
    assert.ok(ahead > 80 && ahead < 100, `next look about 90 minutes on: ${r.next}`);
    assert.equal((await srv.api("POST", `/api/inbox/${inbox}/standing`, { on: false })).json.standing, false);
    assert.deepEqual((await srv.api("GET", "/api/standing")).json, [], "off again");
    assert.equal((await srv.api("POST", "/api/inbox/999999/standing", { on: true })).status, 404);
  } finally { await srv.stop(); }
});

test("Stop on a standing request ends its open tasks and takes the mark off (#7925)", async () => {
  const srv = await startServer();
  try {
    const t = await team(srv);
    const inbox = (await srv.api("POST", "/api/inbox", { userRequest: "post the reels on their own" })).json.id;
    const task = (await srv.api("POST", `/api/inbox/${inbox}/tasks`, { toAgentId: t.ids.pm, request: "run the reels" })).json.id;
    await srv.api("POST", `/api/tasks/${task}/hold`, { note: "next post", minutes: 90 });
    await srv.api("POST", `/api/inbox/${inbox}/standing`, { on: true });
    const r = (await srv.api("POST", `/api/inbox/${inbox}/standing`, { on: false, stop: true })).json;
    assert.deepEqual([r.standing, r.stopped], [false, 1]);
    assert.equal((await srv.api("GET", `/api/tasks/${task}`)).json.status, "done", "the held task no longer waits for its next look");
    assert.deepEqual((await srv.api("GET", "/api/standing")).json, []);
  } finally { await srv.stop(); }
});

test("a standing request can carry a short title; without one the request's words show (#7953)", async () => {
  const srv = await startServer();
  try {
    await team(srv);
    const inbox = (await srv.api("POST", "/api/inbox", { userRequest: "follow-up to in-1 - 이제 나한테 묻지 말고 알아서 해" })).json.id;
    await srv.api("POST", `/api/inbox/${inbox}/standing`, { on: true, title: "IG 릴스 자율 운용" });
    assert.equal((await srv.api("GET", "/api/standing")).json[0].title, "IG 릴스 자율 운용");
    const r = (await srv.api("POST", `/api/inbox/${inbox}/standing`, { title: "릴스 운용" })).json;
    assert.deepEqual([r.standing, r.title], [true, "릴스 운용"], "a title alone renames and keeps the mark");
    await srv.api("POST", `/api/inbox/${inbox}/standing`, { title: "" });
    assert.equal((await srv.api("GET", "/api/standing")).json[0].title, null, "an empty title gives the request's words back");
  } finally { await srv.stop(); }
});


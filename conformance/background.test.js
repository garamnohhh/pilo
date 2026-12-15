// #8224: pibot's own work (arrivals, the look ahead) as background tasks: the agent is woken and reports as for any
// task, but nothing goes in the inbox and the desk is not woken by the result. A background schedule makes the same.
import test from "node:test";
import assert from "node:assert/strict";
import { startServer, team, sleep } from "./harness.js";

test("background tasks: the agent works, the inbox and the desk stay out", async () => {
  const srv = await startServer();
  try {
    const t = await team(srv);
    const before = (await srv.api("GET", "/api/inbox?limit=100")).json.length;
    const r = await srv.api("POST", "/api/tasks/background", { toAgentId: t.ids.pm, title: "도착 처리 1건", request: "메일 m-1 봐줘" });
    assert.equal(r.status, 201, r.text);
    const id = r.json.id;
    await srv.waitFor(() => srv.prompts(t.pane.pm).some((p) => p.includes(`#${id}`)), { what: "agent woken" });
    const task = (await srv.api("GET", `/api/tasks/${id}`)).json;
    assert.equal(task.request, "메일 m-1 봐줘");
    assert.equal((await srv.api("POST", `/api/tasks/${id}/result`, { pmResult: "넘김", status: "done" })).status, 201);
    await sleep(4000);
    assert.equal((await srv.api("GET", "/api/inbox?limit=100")).json.length, before, "no inbox request");
    assert.ok(!srv.prompts(t.pane.desk).some((p) => p.includes(`#${id}`)), "the desk is not woken");
    assert.equal((await srv.api("POST", "/api/tasks/background", { toAgentId: t.ids.desk, request: "x" })).status, 400);
    assert.equal((await srv.api("POST", "/api/tasks/background", { toAgentId: t.ids.pm, request: " " })).status, 400);
    // a background schedule: due now, it makes a task and no inbox request
    const sc = await srv.api("POST", "/api/schedules", { name: "pibot 앞서 챙기기", toAgentId: t.ids.pm, request: "앞서 챙기기", kind: "background", cadence: "every:1", weekdaysOnly: false });
    assert.equal(sc.status, 201, sc.text);
    const job = await srv.waitFor(async () => (await srv.api("GET", "/api/schedules")).json.find((x) => x.id === sc.json.id && x.lastTaskId), { ms: 90000, what: "fired" });
    assert.equal(job.kind, "background");
    assert.equal((await srv.api("GET", `/api/tasks/${job.lastTaskId}`)).json.request, "앞서 챙기기");
    assert.equal((await srv.api("GET", "/api/inbox?limit=100")).json.length, before, "a background schedule makes no inbox request");
  } finally {
    await srv.stop();
  }
});

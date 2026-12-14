// #8220: pibot's arrival requests (#8190) that end with nothing put up go quiet: answered with no reply, not in the
// inbox list, the desk not woken. One that put a suggestion up shows as any request.
import test from "node:test";
import assert from "node:assert/strict";
import { startServer, team } from "./harness.js";

test("arrival: nothing put up → quiet; a suggestion put up → shown", async () => {
  const srv = await startServer();
  try {
    const t = await team(srv);
    const ask = "도착 처리 (실시간, #8190) - 방금 온 1건.\n- 메일 m-1 · news · letter";
    const run = async (post) => {
      const inbox = (await srv.api("POST", "/api/inbox", { userRequest: ask })).json.id;
      const task = (await srv.api("POST", `/api/inbox/${inbox}/tasks`, { toAgentId: t.ids.pm, request: ask })).json.id;
      if (post) assert.equal((await srv.api("POST", "/api/suggestions", { kind: "general", say: "답장 써 뒀어", detail: "초안", key: `a-${inbox}` })).status, 201);
      assert.equal((await srv.api("POST", `/api/tasks/${task}/result`, { pmResult: post ? "올림 1" : "넘김, 올린 것 없음", status: "done" })).status, 201);
      return inbox;
    };
    const quiet = await run(false);
    const shown = await run(true);
    const list = (await srv.api("GET", "/api/inbox?limit=100")).json;
    const items = Array.isArray(list) ? list : list.items;
    assert.ok(!items.some((x) => x.id === quiet), "a quiet arrival is not listed");
    assert.ok(items.some((x) => x.id === shown && x.needsReply), "one that put something up waits for the desk");
    // #8222: the 3-hourly look ahead too - quiet with nothing, shown when it closed one
    const look = "pibot 앞서 챙기기 - 도착 계기가 없는 것만 (3시간마다)";
    const la = async (close) => {
      const inbox = (await srv.api("POST", "/api/inbox", { userRequest: look })).json.id;
      const task = (await srv.api("POST", `/api/inbox/${inbox}/tasks`, { toAgentId: t.ids.pm, request: look })).json.id;
      if (close) assert.deepEqual((await srv.api("POST", "/api/suggestions/resolve", { key: `a-${shown}`, why: "끝남" })).json.resolved.length, 1);
      await srv.api("POST", `/api/tasks/${task}/result`, { pmResult: close ? "닫음 1" : "없음", status: "done" });
      return inbox;
    };
    const lq = await la(false), ls = await la(true);
    const items3 = (await srv.api("GET", "/api/inbox?limit=100")).json;
    const arr3 = Array.isArray(items3) ? items3 : items3.items;
    assert.ok(!arr3.some((x) => x.id === lq), "a look ahead with nothing is quiet");
    assert.ok(arr3.some((x) => x.id === ls), "one that closed a suggestion shows");
    // a plain request is never quiet
    const plain = (await srv.api("POST", "/api/inbox", { userRequest: "보통 요청" })).json.id;
    const pt = (await srv.api("POST", `/api/inbox/${plain}/tasks`, { toAgentId: t.ids.pm, request: "x" })).json.id;
    await srv.api("POST", `/api/tasks/${pt}/result`, { pmResult: "끝", status: "done" });
    const items2 = (await srv.api("GET", "/api/inbox?limit=100")).json;
    assert.ok((Array.isArray(items2) ? items2 : items2.items).some((x) => x.id === plain && x.needsReply));
  } finally {
    await srv.stop();
  }
});

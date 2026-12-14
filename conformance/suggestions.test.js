// #8084: suggestions, pilo asking first. An agent posts one, pibot shows it, a tap accepts (a request for the agent),
// dismisses (twice from one sender mutes that kind) or undoes within the hour. Limits in one config.
import test from "node:test";
import assert from "node:assert/strict";
import { startServer } from "./harness.js";

test("suggestions: post, list, accept, undo, dismiss, mute, cap, config", async () => {
  const srv = await startServer();
  try {
    const add = (b) => srv.api("POST", "/api/suggestions", b);
    const ev = { say: "테슬라 정비가 12/24 14:30 으로 바뀌었어. 넣을까?", link: "message://%3Cm-1%3E", calendar: "나", kind: "event", title: "12/12 10:00 테슬라 서비스 센터", when: "2026-12-12T10:00", source: "mail m-1", sender: "service@tesla.com", do: "회사 캘린더에 12/12 10:00 테슬라 서비스 센터 등록", undo: "그 일정 지우기" };
    const a = await add(ev);
    assert.equal(a.status, 201, a.text);
    assert.equal(a.json.id, 1);
    assert.equal((await add(ev)).json.skipped, "duplicate");
    assert.equal((await add({ kind: "event", title: "x" })).status, 400);

    let l = (await srv.api("GET", "/api/suggestions")).json;
    assert.equal(l.items.length, 1);
    assert.equal(l.items[0].state, "new");
    assert.equal(l.items[0].say, ev.say);
    assert.equal(l.items[0].link, ev.link);
    assert.equal(l.items[0].calendar, "나");
    assert.deepEqual(l.config, { max: 15, muteAfter: 2, waitHours: 24, undoMinutes: 60 });

    // accept: a request in the inbox for the agent, the card stays while it can be undone
    const ok = await srv.api("POST", "/api/suggestions/1", { act: "accept" });
    assert.equal(ok.status, 201, ok.text);
    assert.ok(ok.json.inboxId > 0);
    const req = (await srv.api("GET", `/api/inbox/${ok.json.inboxId}`)).json;
    assert.match(req.userRequest, /^pibot 제안 #1 실행 \(handy 로\)/);
    assert.ok(req.userRequest.includes("테슬라 서비스 센터 등록"));
    l = (await srv.api("GET", "/api/suggestions")).json;
    assert.equal(l.items[0].state, "accepted");
    assert.equal((await srv.api("POST", "/api/suggestions/1", { act: "accept" })).status, 409);

    // undo within the hour: a request to undo it, the card gone
    const un = await srv.api("POST", "/api/suggestions/1", { act: "undo" });
    assert.equal(un.status, 201, un.text);
    assert.match((await srv.api("GET", `/api/inbox/${un.json.inboxId}`)).json.userRequest, /되돌리기[\s\S]*그 일정 지우기/);
    l = (await srv.api("GET", "/api/suggestions")).json;
    assert.equal(l.items.length, 1, "undone: back as a suggestion");
    assert.equal(l.items[0].state, "new");
    assert.equal(l.items[0].undone, true);
    assert.equal((await srv.api("POST", "/api/suggestions/1", { act: "dismiss" })).status, 201);

    // two dismissals of a kind from one sender mute it
    for (const t of ["a", "b"]) {
      const id = (await add({ kind: "parcel", title: t, sender: "Shop@x.com", do: "택배 등록" })).json.id;
      assert.equal((await srv.api("POST", `/api/suggestions/${id}`, { act: "dismiss" })).status, 201);
    }
    assert.equal((await add({ kind: "parcel", title: "c", sender: "shop@x.com", do: "택배 등록" })).json.skipped, "muted");
    assert.ok((await add({ kind: "event", title: "c", sender: "shop@x.com", do: "등록" })).json.id, "another kind from that sender still comes");

    // the day's cap, set in one place
    const c = await srv.api("POST", "/api/suggestions/config", { max: 4 });
    assert.equal(c.json.max, 4);
    assert.equal((await add({ kind: "event", title: "over", do: "등록" })).json.skipped, "capped");   // 4 posted today already
    assert.equal((await srv.api("POST", "/api/suggestions/99", { act: "accept" })).status, 404);

    // #8106: a scan's parcels as items, said by pibot; an info has nothing to do and cannot be accepted
    await srv.api("POST", "/api/suggestions/config", { max: 15 });
    const pc = await add({ kind: "parcel", title: "Parcels · 1 new of 3", items: [{ carrier: "한진택배", no: "5239", state: "new" }, { carrier: "한진택배", no: "5238", state: "known" }], do: "parcel-track add 5239 whiff --carrier hanjin" });
    const got = (await srv.api("GET", "/api/suggestions")).json.items.find((x) => x.id === pc.json.id);
    assert.equal(got.items.length, 2);
    assert.equal(got.items[0].state, "new");
    const inf = await add({ kind: "info", title: "whiff out for delivery" });
    assert.equal(inf.status, 201, inf.text);
    assert.equal((await srv.api("POST", `/api/suggestions/${inf.json.id}`, { act: "accept" })).status, 409);
    assert.equal((await srv.api("POST", `/api/suggestions/${inf.json.id}`, { act: "dismiss" })).status, 201);
    // #8132: an info with a say only, or an item only; nothing at all is refused
    const s1 = await add({ kind: "info", say: "whiff 배송 출발 → 도착" });
    assert.equal(s1.status, 201, s1.text);
    const i1 = await add({ kind: "info", items: [{ carrier: "CJ대한통운", memo: "탁구채", state: "배송 완료" }] });
    assert.equal(i1.status, 201, i1.text);
    const li = (await srv.api("GET", "/api/suggestions")).json.items;
    assert.equal(li.find((x) => x.id === i1.json.id).title, "CJ대한통운 · 탁구채 · 배송 완료");
    assert.equal((await add({ kind: "info" })).status, 400);
    // #8147: general - a say alone (said only), or with a do (accepted into a request); nothing at all is refused
    const g1 = await add({ kind: "general", say: "오늘 비 와. 우산 챙겨." });
    assert.equal(g1.status, 201, g1.text);
    assert.equal((await srv.api("POST", `/api/suggestions/${g1.json.id}`, { act: "accept" })).status, 409);
    const g2 = await add({ kind: "general", say: "테슬라 보험 다음 주 만기야. 갱신 메일 찾아 요약해 뒀어, 갱신 신청할까?", detail: "갱신료 82만원, 마감 12/21", do: "테슬라 보험 갱신 신청", key: "tesla-insurance" });
    assert.equal(g2.status, 201, g2.text);
    assert.ok((await srv.api("POST", `/api/suggestions/${g2.json.id}`, { act: "accept" })).json.inboxId > 0);
    assert.equal((await add({ kind: "general" })).status, 400);
    // #8185: a card comes ready - a bare question is refused; with its draft (detail) or file (link) it goes
    const bare = await add({ kind: "general", say: "보험 갱신 메일 찾아 둘까?", do: "찾기", key: "bare" });
    assert.equal(bare.status, 400, bare.text);
    assert.equal((await add({ kind: "general", say: "답장 써 놨어, 보낼까?", link: "/tmp/draft.md", do: "보내기", key: "ready-link" })).status, 201);
    // 'always': accepted and kept; the next from the same kind and sender is accepted as it comes
    const a1 = await add({ kind: "general", say: "회의록 정리해 뒀어, 팀 채널에 올릴까?", detail: "회의록 초안", do: "올리기", sender: "Team", key: "al-1" });
    assert.ok((await srv.api("POST", `/api/suggestions/${a1.json.id}`, { act: "always" })).json.inboxId > 0);
    assert.ok("general|team" in (await srv.api("GET", "/api/suggestions/allowed")).json);
    const a2 = await add({ kind: "general", say: "다음 회의록도 정리해 뒀어, 올릴까?", detail: "초안 2", do: "올리기", sender: "team", key: "al-2" });
    assert.equal(a2.json.accepted, true, a2.text);
    assert.equal((await srv.api("GET", "/api/suggestions")).json.items.find((x) => x.id === a2.json.id).state, "accepted");
    await srv.api("POST", "/api/suggestions/allowed", { forget: "general|team" });
    const a3 = await add({ kind: "general", say: "또 정리해 뒀어, 올릴까?", detail: "초안 3", do: "올리기", sender: "team", key: "al-3" });
    assert.notEqual(a3.json.accepted, true, a3.text);
    // #8210: settled without the user - by id (resolve act or DELETE), by key or key prefix, or an 'until' gone by
    await srv.api("POST", "/api/suggestions/config", { max: 100 });   // the day's cap is past by now
    const open = async () => (await srv.api("GET", "/api/suggestions")).json.items.map((x) => x.id);
    const r1 = await add({ kind: "event", title: "포럼 장소 확인", do: "장소 찾기", key: "prep-forum-1216", sender: "cal" });
    assert.equal((await srv.api("POST", `/api/suggestions/${r1.json.id}`, { act: "resolve", text: "장소 채워짐" })).status, 201);
    assert.ok(!(await open()).includes(r1.json.id));
    assert.equal((await add({ kind: "event", title: "다른 일정", do: "x", key: "prep-b", sender: "cal" })).status, 201);   // not muted by a resolve
    const r2 = await add({ kind: "info", say: "택배 이동", key: "parcel-77|이동" });
    const r3 = await add({ kind: "info", say: "택배 출발", key: "parcel-77|출발" });
    const byPre = await srv.api("POST", "/api/suggestions/resolve", { keyPrefix: "parcel-77|", why: "배송 완료" });
    assert.deepEqual(byPre.json.resolved.sort(), [r2.json.id, r3.json.id].sort(), byPre.text);
    const r4 = await add({ kind: "general", say: "회의 자료 챙겨 둠", key: "del-1" });
    assert.equal((await srv.api("DELETE", `/api/suggestions/${r4.json.id}`)).status, 201);
    assert.ok(!(await open()).includes(r4.json.id));
    const r5 = await add({ kind: "general", say: "지난 일", key: "past-1", until: "2020-01-01T00:00:00Z" });
    assert.ok(!(await open()).includes(r5.json.id));
    const r6 = await add({ kind: "general", say: "다가올 일", key: "future-1", until: "2099-01-01" });
    assert.ok((await open()).includes(r6.json.id));
    assert.equal((await srv.api("POST", "/api/suggestions/resolve", {})).status, 400);
  } finally {
    await srv.stop();
  }
});

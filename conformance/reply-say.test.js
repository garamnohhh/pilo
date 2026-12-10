// #8124: a reply's 'say', the finished one or two lines pibot's talk shows; the body stays the whole answer.
// Kept at the reply's head as an HTML comment, so a markdown view does not show it and no column is added.
import test from "node:test";
import assert from "node:assert/strict";
import { startServer } from "./harness.js";

test("reply say: kept at the head as a comment, none without it", async () => {
  const srv = await startServer();
  try {
    const made = await srv.api("POST", "/api/inbox", { userRequest: "say test" });
    assert.equal(made.status, 201, made.text);
    const id = made.json.id;
    const r = await srv.api("POST", `/api/inbox/${id}/reply`, { body: "## Result\nlong answer", say: "다 고쳤어. -->  자세한 건 전문에." });
    assert.equal(r.status, 201, r.text);
    let got = (await srv.api("GET", `/api/inbox/${id}`)).json;
    const text = got.finalReply ?? got.replies?.[0]?.body ?? JSON.stringify(got);
    assert.ok(text.startsWith("<!-- say: 다 고쳤어. → 자세한 건 전문에. -->\n## Result"), text);

    const b = await srv.api("POST", "/api/inbox", { userRequest: "no say" });
    await srv.api("POST", `/api/inbox/${b.json.id}/reply`, { body: "plain" });
    got = (await srv.api("GET", `/api/inbox/${b.json.id}`)).json;
    const plain = got.finalReply ?? got.replies?.[0]?.body ?? JSON.stringify(got);
    assert.ok(!plain.includes("<!-- say:"), plain);
  } finally {
    await srv.stop();
  }
});

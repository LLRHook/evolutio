import assert from "node:assert/strict";
import test from "node:test";
import { closeSuiteTab } from "./_harness.mjs";

test("a relaunched frame waits for its exact predecessor, even on a slow close", async () => {
  const events = [];
  const tab = { targetId: "previous", close: () => events.push("disconnect") };
  const pending = [
    [{ id: "previous" }, { id: "other" }],
    { unexpected: true },
    [{ id: "other" }, { id: "previous" }],
    [{ id: "previous" }],
    [{ id: "other" }],
  ];
  await closeSuiteTab(tab, 1234, async (url) => {
    const path = new URL(url).pathname;
    events.push(path);
    if (path === "/json/close/previous") return new Response("closing");
    return Response.json(pending.shift());
  });
  assert.deepEqual(events, ["disconnect", "/json/close/previous", ...Array(5).fill("/json/list")]);
  assert.equal(pending.length, 0);
});

test("close errors are reported before opening another tab", async () => {
  let calls = 0;
  const tab = { targetId: "previous", close() {} };
  await assert.rejects(closeSuiteTab(tab, 1234, async () => {
    calls++;
    return new Response("failed", { status: 500 });
  }), /HTTP 500/);
  assert.equal(calls, 1);
});

test("a missing target id cannot signal a completed close", async () => {
  await assert.rejects(closeSuiteTab({ close() {} }, 1234, assert.fail), /no target id/);
});

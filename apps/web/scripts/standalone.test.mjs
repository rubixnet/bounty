import assert from "node:assert/strict";
import { once } from "node:events";
import { connect } from "node:net";
import { test } from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { withStandalone } from "./standalone.mjs";

test("standalone teardown reaps Next.js with an unfinished HTTP request", { timeout: 20_000 }, async () => {
  let socket;
  let closed;
  let port;
  let releaseSocket;
  let neededRelease = false;
  try {
    const result = await withStandalone(async (boundPort) => {
      port = boundPort;
      const response = await fetch(`http://127.0.0.1:${port}/robots.txt`, {
        signal: AbortSignal.timeout(5_000),
      });
      assert.equal(response.status, 200);
      await response.text();
      socket = connect(port, "127.0.0.1");
      closed = once(socket, "close", { signal: AbortSignal.timeout(15_000) });
      await once(socket, "connect", { signal: AbortSignal.timeout(5_000) });
      socket.write("GET / HTTP/1.1\r\nHost: localhost\r\n");
      // Give Next's HTTP parser time to receive the partial header block.
      await delay(100);
      // Release the connection if teardown regresses, so that the failing
      // test can finish and remove its temporary packaged server.
      releaseSocket = setTimeout(() => {
        neededRelease = true;
        socket.destroy();
      }, 8_000);
      return "fixture completed";
    });
    assert.equal(result, "fixture completed");
    await closed;
    assert.equal(neededRelease, false, "Next.js teardown waited for the client to release its socket");

    const probe = connect(port, "127.0.0.1");
    try {
      await assert.rejects(once(probe, "connect", { signal: AbortSignal.timeout(5_000) }), {
        code: "ECONNREFUSED",
      });
    } finally {
      probe.destroy();
    }
  } finally {
    clearTimeout(releaseSocket);
    socket?.destroy();
  }
});

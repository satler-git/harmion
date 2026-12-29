// Production Worker for a Harmion peer-only replica.
//
// Cloudflare Access is the outer layer for the UI/admin paths; the app-layer
// bearer below is still mandatory. Peer v2, /provision and /internal/* are not
// covered by Access and are protected by signed frames, the bootstrap token and
// the admin bearer respectively.
import * as rust from "./pkg/harmion_worker_do.js";
import wasmModule from "./pkg/harmion_worker_do_bg.wasm";

rust.initSync({ module: wasmModule });

const PEER = "application/vnd.harmion.https-peer-v2";
const JSON_TYPE = "application/json";
// Reject oversized requests before buffering a body into the isolate. The Rust
// frame decoder has the same limits, but reaching it requires the bytes to be
// allocated first; an unauthenticated peer path must stay bounded at the edge.
// crates/protocol/src/peer.rs: MAX_PEER_BYTES = 4 MiB page + 8 KiB envelope.
const MAX_PEER_BYTES = 4 * 1024 * 1024 + 8 * 1024;
const MAX_FRAME_BYTES = MAX_PEER_BYTES + 8 * 1024;
const BODY_LIMITS = new Map([
  ["/peer/v2/challenge", 8 * 1024],
  ["/peer/v2/exchange", MAX_FRAME_BYTES],
  ["/provision", 1024 * 1024],
  ["/internal/sync", 4 * 1024],
  ["/internal/alarm", 0],
]);
const ADMIN_BODY_LIMIT = 64 * 1024;
// Bodies are buffered before the serialization queue. Bound the queue itself so
// unauthenticated 4 MiB peer frames cannot fill the isolate while they wait.
const MAX_QUEUED_REQUESTS = 8;
// A client that declares a body but never finishes it must not hold a slot
// indefinitely. Matches the contract's request-processing deadline.
const BODY_READ_DEADLINE_MS = 45_000;
const ADMIN_PATHS = [
  "/capabilities",
  "/overview",
  "/members",
  "/peers",
  "/provision-status",
  "/registration-code",
];

function bodyLimit(path) {
  if (BODY_LIMITS.has(path)) return BODY_LIMITS.get(path);
  if (path.startsWith("/admin/") || ADMIN_PATHS.includes(path)) {
    return ADMIN_BODY_LIMIT;
  }
  return -1;
}

async function readBoundedBody(request, limit) {
  const declared = request.headers.get("content-length");
  if (declared !== null) {
    const length = Number(declared);
    if (!Number.isSafeInteger(length) || length < 0 || length > limit) {
      return null;
    }
  }
  if (limit === 0 || request.body === null) return new Uint8Array(0);
  const reader = request.body.getReader();
  const chunks = [];
  let total = 0;
  // Bound the time a client may hold a serialization slot by dribbling a body.
  // Without this, eight slow requests occupy every slot and the whole DO answers
  // 503 (WD-5). The contract requires a 45-second request-processing deadline.
  let timer = null;
  const timeout = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error("body_read_timeout")), BODY_READ_DEADLINE_MS);
  });
  try {
    for (;;) {
      const { done, value } = await Promise.race([reader.read(), timeout]);
      if (done) break;
      total += value.byteLength;
      if (total > limit) {
        await reader.cancel().catch(() => {});
        return null;
      }
      chunks.push(value);
    }
  } catch (error) {
    await reader.cancel().catch(() => {});
    throw error;
  } finally {
    if (timer !== null) clearTimeout(timer);
  }
  const body = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    body.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return body;
}

function constantTimeEqual(left, right) {
  if (left.length !== right.length) return false;
  let difference = 0;
  for (let index = 0; index < left.length; index += 1) {
    difference |= left.charCodeAt(index) ^ right.charCodeAt(index);
  }
  return difference === 0;
}

const REQUIRED_ENV = ["CLUSTER", "NODE_ID", "EPOCH", "SEED", "ORIGIN", "ADMIN_TOKEN"];
const HEX_ENV = ["CLUSTER", "NODE_ID", "EPOCH", "SEED"];

function configurationProblem(env) {
  const missing = REQUIRED_ENV.filter((name) => {
    const value = env[name];
    return typeof value !== "string" || value.length === 0 || value.startsWith("REPLACE_");
  });
  const invalid = HEX_ENV.filter((name) => !/^[0-9a-f]{64}$/.test(env[name] ?? ""));
  if (typeof env.ADMIN_TOKEN !== "string" || env.ADMIN_TOKEN.length < 32) {
    invalid.push("ADMIN_TOKEN");
  }
  try {
    const origin = new URL(env.ORIGIN);
    if (origin.protocol !== "https:" || origin.pathname !== "/" || origin.search || origin.hash) {
      invalid.push("ORIGIN");
    }
  } catch {
    invalid.push("ORIGIN");
  }
  return missing.length || invalid.length ? { missing, invalid } : null;
}

/// The contract's generic 503 for an unconfigured replica. It names only the
/// missing or invalid environment variable names and is never cached.
function unconfigured(problem) {
  return Response.json(
    { ok: false, ...problem },
    { status: 503, headers: { "cache-control": "no-store" } },
  );
}

async function identityFingerprint(env) {
  const material = [env.CLUSTER, env.NODE_ID, env.EPOCH, env.SEED, env.ORIGIN].join("|");
  const digest = await crypto.subtle.digest(
    "SHA-256",
    new TextEncoder().encode(material),
  );
  return Array.from(new Uint8Array(digest), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
}

function schemaIdentity(env) {
  return [env.CLUSTER, env.NODE_ID, env.EPOCH, env.SEED, env.ORIGIN]
    .map((value) => (typeof value === "string" ? value : ""))
    .join("|");
}

// Admin JSON times are decimal microseconds, like the native admin API.
function micros(value) {
  const millis = Number(value);
  return Number.isFinite(millis) && millis > 0 ? String(millis * 1000) : null;
}

export default {
  async fetch(request, env) {
    // A changed NODE_ID intentionally gets a fresh Durable Object instead of
    // failing forever with IdentityMismatch on the previous node's storage.
    return env.NODE.get(env.NODE.idFromName(`node:${env.NODE_ID ?? "unconfigured"}`)).fetch(
      request,
    );
  },
};

export class Node {
  constructor(state, env) {
    this.state = state;
    this.storage = state.storage;
    this.env = env;
    // A fresh token per Node activation forces the next wasm open to probe the
    // durable schema at least once; it is rotated on identity change or failure.
    this.schemaToken = crypto.randomUUID();
    this.schemaIdentity = schemaIdentity(this.env);
    // Every wasm call receives this Durable Object handle explicitly, so
    // handlers may interleave at awaits without swapping each other's storage.
    // Serialization still bounds concurrent work on one DO.
    this.tail = Promise.resolve();
    this.queueDepth = 0;
    this.state.blockConcurrencyWhile(async () => {
      if (configurationProblem(this.env) === null) {
        // Reclaim attachment staging abandoned by a peer that never sent the
        // final chunk. A failure must not block activation.
        try {
          await this.callRust(
            rust.reclaim_staging,
            this.env.CLUSTER,
            this.env.NODE_ID,
            this.env.EPOCH,
          );
          try {
            await this.syncStorage();
          } catch (error) {
            console.error("staging reclaim flush failed", error);
          }
        } catch (error) {
          console.error("staging reclaim failed", error);
        }
      }
      const interval = Number(this.env.SYNC_INTERVAL_MS ?? "0");
      if (interval > 0 && (await this.state.storage.getAlarm()) === null) {
        await this.state.storage.setAlarm(Date.now() + interval);
      }
    });
  }

  async fetch(request) {
    const url = new URL(request.url);
    // An unconfigured replica fails closed with the contract's generic 503 on
    // every route, including liveness, before any handler runs (WD-4).
    const problem = configurationProblem(this.env);
    if (problem) return unconfigured(problem);
    // Liveness must not sit behind a long sync round.
    if (request.method === "GET" && url.pathname === "/state") {
      return Response.json({ ok: true }, { headers: { "cache-control": "no-store" } });
    }
    if (request.method === "GET" && url.pathname === "/ready") {
      const state = await this.storage.get("provisioned_state");
      if (!state || typeof state !== "object") {
        return Response.json({ ok: false, provisioned: false }, { status: 503 });
      }
      const current = await identityFingerprint(this.env);
      if (state.identity !== current) {
        return Response.json(
          { ok: false, provisioned: true, identity_mismatch: true },
          { status: 503 },
        );
      }
      return Response.json({ ok: true, provisioned: true });
    }
    if (request.method !== "POST") {
      return new Response("method not allowed", { status: 405 });
    }
    const limit = bodyLimit(url.pathname);
    if (limit < 0) return new Response("not found", { status: 404 });
    // Do not buffer provision bodies from clients that cannot present the
    // bootstrap token; /provision is reachable without Cloudflare Access.
    if (url.pathname === "/provision") {
      const bootstrap = request.headers.get("x-harmion-bootstrap") ?? "";
      if (typeof this.env.BOOTSTRAP_TOKEN !== "string"
        || this.env.BOOTSTRAP_TOKEN.length < 32
        || !constantTimeEqual(bootstrap, this.env.BOOTSTRAP_TOKEN)) {
        return Response.json({ error: "unauthorized" }, { status: 401 });
      }
    }
    // Bound the wait for the serialization slot before buffering the body: a
    // slow client must not hold up every other operation on this Durable
    // Object, and unauthenticated bodies must not accumulate without limit.
    if (this.queueDepth >= MAX_QUEUED_REQUESTS) {
      return new Response(JSON.stringify({ error: "busy" }), {
        status: 503,
        headers: { "content-type": JSON_TYPE, "retry-after": "1" },
      });
    }
    this.queueDepth += 1;
    try {
      let body;
      try {
        body = await readBoundedBody(request, limit);
      } catch (_) {
        return new Response(JSON.stringify({ error: "timeout" }), {
          status: 408,
          headers: { "content-type": JSON_TYPE, "retry-after": "1" },
        });
      }
      if (body === null) {
        return new Response(JSON.stringify({ error: "payload_too_large" }), {
          status: 413,
          headers: { "content-type": JSON_TYPE },
        });
      }
      return await this.runExclusive(() => this.handle(request, url, body));
    } finally {
      this.queueDepth -= 1;
    }
  }

  runExclusive(task) {
    const run = this.tail.then(task, task);
    this.tail = run.then(
      () => {},
      () => {},
    );
    return run;
  }

  rotateSchemaToken() {
    this.schemaToken = crypto.randomUUID();
    this.schemaIdentity = schemaIdentity(this.env);
  }

  // Every durable flush and write goes through these helpers. A failure means
  // the cached schema token may no longer match durable storage, so rotate it
  // before propagating the error and let the next wasm call re-probe.
  async syncStorage() {
    try {
      await this.storage.sync();
    } catch (error) {
      this.rotateSchemaToken();
      throw error;
    }
  }

  async putStorage(key, value) {
    try {
      await this.storage.put(key, value);
    } catch (error) {
      this.rotateSchemaToken();
      throw error;
    }
  }

  ensureSchemaToken() {
    if (
      typeof this.schemaToken !== "string" ||
      this.schemaIdentity !== schemaIdentity(this.env)
    ) {
      this.rotateSchemaToken();
    }
    return this.schemaToken;
  }

  // Every wasm export takes the DO handle first and the schema token last.
  // A throw or a 5xx response rotates the token so the next call re-probes and
  // can repair an inconsistent schema instead of trusting the cached store.
  async callRust(fn, ...args) {
    const token = this.ensureSchemaToken();
    let result;
    try {
      result = await fn(this, ...args, token);
    } catch (error) {
      this.rotateSchemaToken();
      throw error;
    }
    if (
      result !== null &&
      typeof result === "object" &&
      typeof result.status === "number" &&
      result.status >= 500
    ) {
      this.rotateSchemaToken();
    }
    return result;
  }

  async handle(request, url, body) {
    if (url.pathname === "/provision") return await this.provision(request, body);
    if (url.pathname === "/internal/sync") return await this.sync(request, body);
    if (url.pathname === "/internal/alarm") return await this.alarmNow(request);
    if (url.pathname === "/peer/v2/challenge" || url.pathname === "/peer/v2/exchange") {
      return await this.peer(request, url, body);
    }
    if (url.pathname.startsWith("/admin/")) {
      return await this.admin(request, url.pathname.slice("/admin/".length));
    }
    return await this.admin(request, url.pathname.slice(1));
  }

  authorized(request) {
    const authorization = request.headers.get("authorization") ?? "";
    return Boolean(this.env.ADMIN_TOKEN)
      && constantTimeEqual(authorization, `Bearer ${this.env.ADMIN_TOKEN}`);
  }

  async peer(request, url, body) {
    // The signed frame covers the canonical route, not an arbitrary query.
    // Reject it so URL-based filtering cannot diverge from what is signed.
    if (url.search !== "") {
      return new Response("invalid peer request", {
        status: 400,
        headers: { "content-type": PEER, "cache-control": "no-store" },
      });
    }
    const result = await this.callRust(
      rust.peer_begin,
      this.env.CLUSTER,
      this.env.NODE_ID,
      this.env.EPOCH,
      this.env.SEED,
      this.env.ORIGIN,
      url.pathname,
      request.headers.get("host") ?? url.host,
      request.headers.has("origin"),
      Date.now() * 1000,
      body,
    );
    if (result.pending) {
      // Contract §6.4: the challenge consumption must be physically durable
      // before the node handler runs. On a flush failure the handler is never
      // invoked; the exception becomes the response.
      await this.syncStorage();
      const dispatched = await this.callRust(
        rust.peer_dispatch,
        this.env.CLUSTER,
        this.env.NODE_ID,
        this.env.EPOCH,
        this.env.SEED,
        this.env.ORIGIN,
        url.pathname,
        request.headers.get("host") ?? url.host,
        request.headers.has("origin"),
        Date.now() * 1000,
        body,
        result.signing_key,
      );
      let inboundWrote = false;
      if (url.pathname === "/peer/v2/exchange" && dispatched.status === 200 && dispatched.data) {
        inboundWrote = await this.recordInbound();
      }
      // The node transaction must be physically durable before the signed
      // ACK leaves the isolate. A read-only dispatch and throttled metadata
      // write committed nothing after the challenge gate above.
      if (dispatched.wrote !== false || inboundWrote) {
        await this.syncStorage();
      }
      return new Response(dispatched.body, {
        status: dispatched.status,
        headers: { "content-type": PEER, "cache-control": "no-store" },
      });
    }
    if (url.pathname === "/peer/v2/exchange" && result.status === 200 && result.data) {
      await this.recordInbound();
    }
    // A challenge row was committed (or nothing changed); flush before release.
    await this.syncStorage();
    return new Response(result.body, {
      status: result.status,
      headers: { "content-type": PEER, "cache-control": "no-store" },
    });
  }

  // Host metadata, not node state: a failed write must not change the peer
  // response. Throttle so a page-by-page sync round performs one write.
  async recordInbound() {
    try {
      const now = Date.now();
      const previous = await this.storage.get("sync/last_inbound");
      if (
        previous &&
        typeof previous === "object" &&
        Number(previous.at) > now - 60000
      ) {
        return false;
      }
      await this.putStorage("sync/last_inbound", { at: now });
      return true;
    } catch (error) {
      console.error("last inbound metadata failed", error);
      return false;
    }
  }

  async hostStatus() {
    try {
      const problem = configurationProblem(this.env);
      const provisioned = await this.storage.get("provisioned_state");
      const hasProvisioning = Boolean(provisioned && typeof provisioned === "object");
      const currentIdentity = hasProvisioning
        ? await identityFingerprint(this.env)
        : null;
      const alarm = await this.storage.getAlarm();
      const lastInbound = await this.storage.get("sync/last_inbound");
      const storedSchedule = await this.storage.get("sync/schedule");
      const schedule =
        storedSchedule &&
        typeof storedSchedule === "object" &&
        !Array.isArray(storedSchedule)
          ? storedSchedule
          : {};
      const interval = Number(this.env.SYNC_INTERVAL_MS ?? "0");
      return Response.json(
        {
          config: {
            ok: !problem,
            missing: problem?.missing ?? [],
            invalid: problem?.invalid ?? [],
          },
          provisioning: {
            provisioned: hasProvisioning,
            provisioned_at: hasProvisioning
              ? micros(provisioned.provisioned_at)
              : null,
            identity_matches:
              hasProvisioning && provisioned.identity === currentIdentity,
            bootstrap_enabled:
              typeof this.env.BOOTSTRAP_TOKEN === "string" &&
              this.env.BOOTSTRAP_TOKEN.length >= 32 &&
              this.env.ALLOW_PROVISION === "1",
            allow_reprovision: this.env.ALLOW_REPROVISION === "1",
          },
          sync: {
            interval_ms: String(Number.isFinite(interval) && interval > 0 ? interval : 0),
            alarm_next_at: micros(alarm),
            last_inbound_at:
              lastInbound && typeof lastInbound === "object"
                ? micros(lastInbound.at)
                : null,
            schedule: Object.entries(schedule)
              .sort(([left], [right]) => left.localeCompare(right))
              .map(([node, entry]) => ({
                node,
                failures: String(entry?.failures ?? 0),
                next: micros(entry?.next),
                last_at: micros(entry?.last_at),
                last_ok: typeof entry?.last_ok === "boolean" ? entry.last_ok : null,
              })),
          },
        },
        { headers: { "cache-control": "no-store" } },
      );
    } catch (error) {
      console.error("host status failed", error);
      return Response.json(
        { error: "unavailable" },
        { status: 503, headers: { "cache-control": "no-store" } },
      );
    }
  }

  async admin(request, operation) {
    const authorization = request.headers.get("authorization") ?? "";
    const provided = authorization.startsWith("Bearer ") ? authorization.slice(7) : "";
    if (operation === "host-status") {
      if (!this.authorized(request)) {
        return Response.json({ error: "unauthorized" }, { status: 401 });
      }
      return this.hostStatus();
    }
    let result;
    try {
      result = await this.callRust(
        rust.admin_handle,
        this.env.CLUSTER,
        this.env.NODE_ID,
        this.env.EPOCH,
        this.env.SEED,
        this.env.ORIGIN,
        Date.now() * 1000,
        operation,
        this.env.ADMIN_TOKEN,
        provided,
      );
    } finally {
      // Admin writes (transport reset, stats backfill) must be durable before
      // the response leaves the isolate, even when the handler throws after a
      // partial commit.
      await this.syncStorage();
    }
    return new Response(result.body, {
      status: result.status,
      headers: { "content-type": JSON_TYPE, "cache-control": "no-store" },
    });
  }

  async sync(request, body) {
    if (!this.authorized(request)) {
      return Response.json({ error: "unauthorized" }, { status: 401 });
    }
    try {
      const peer = new TextDecoder().decode(body).trim();
      const result = await this.callRust(
        rust.outbound_sync,
        this.env.CLUSTER,
        this.env.NODE_ID,
        this.env.EPOCH,
        this.env.SEED,
        peer,
        false,
      );
      if (result.pending) {
        const schedule = (await this.storage.get("sync/schedule")) ?? {};
        schedule[peer] = { ...schedule[peer], pending: true, next: Date.now() + 4000 };
        await this.putStorage("sync/schedule", schedule);
        await this.wakeAt(schedule[peer].next);
      }
      return Response.json(result);
    } finally {
      // The outbound sync commits cursor/transport writes before it returns.
      // Always flush them, including when a throw follows a partial commit.
      await this.syncStorage();
    }
  }

  async wakeAt(time) {
    const alarm = await this.storage.getAlarm();
    if (alarm === null || alarm > time) await this.storage.setAlarm(time);
  }

  async alarmNow(request) {
    if (!this.authorized(request)) {
      return Response.json({ error: "unauthorized" }, { status: 401 });
    }
    return Response.json(await this.scheduledSync());
  }

  async alarm() {
    return this.runExclusive(async () => {
      try {
        await this.scheduledSync(Number(this.env.SYNC_INTERVAL_MS ?? "0") === 0);
      } catch (error) {
        console.error("scheduled sync failed", error);
      }
      const interval = Number(this.env.SYNC_INTERVAL_MS ?? "0");
      if (interval > 0) {
        await this.wakeAt(Date.now() + interval);
      }
    });
  }

  async scheduledSync(pendingOnly = false) {
    try {
      const now = Date.now();
      const storedSchedule = await this.storage.get("sync/schedule");
      const schedule =
        storedSchedule && typeof storedSchedule === "object" && !Array.isArray(storedSchedule)
          ? storedSchedule
          : {};
      const peers = await this.callRust(
        rust.outbound_peers,
        this.env.CLUSTER,
        this.env.NODE_ID,
        this.env.EPOCH,
      );
      const due = [];
      for (const peer of peers) {
        const entry = schedule[peer] ?? { failures: 0, next: 0 };
        if (pendingOnly && !entry.pending) continue;
        if (entry.next <= now) due.push(peer);
        else if (entry.pending) await this.wakeAt(entry.next);
      }
      if (due.length === 0) return { results: [] };
      due.sort((a, b) => (schedule[a]?.last_at ?? 0) - (schedule[b]?.last_at ?? 0));
      const results = await this.callRust(
        rust.outbound_sync_list,
        this.env.CLUSTER,
        this.env.NODE_ID,
        this.env.EPOCH,
        this.env.SEED,
        false,
        due.join(","),
      );
      for (const result of results) {
        const entry = schedule[result.peer] ?? { failures: 0, next: 0 };
        entry.last_at = now;
        if (result.pending) {
          entry.pending = true;
          entry.next = Date.now() + 4000;
        } else if (result.ok) {
          entry.pending = false;
          entry.last_ok = true;
          entry.failures = 0;
          entry.next = now + Number(this.env.SYNC_INTERVAL_MS ?? "300000");
        } else {
          entry.last_ok = false;
          entry.failures = (entry.failures ?? 0) + 1;
          entry.next = now + Math.min(1800000, 1000 * 2 ** Math.min(entry.failures, 10));
        }
        schedule[result.peer] = entry;
        if (entry.pending) await this.wakeAt(entry.next);
      }
      if (results.length < due.length) await this.wakeAt(Date.now() + 4000);
      await this.putStorage("sync/schedule", schedule);
      return { results };
    } finally {
      // Partial commits from the outbound round must still be flushed.
      await this.syncStorage();
    }
  }

  async provision(request, body) {
    // Authenticate before revealing provisioning state, and require an explicit
    // per-deployment opt-in so a stale token cannot provision a new replica.
    const bootstrap = request.headers.get("x-harmion-bootstrap") ?? "";
    if (typeof this.env.BOOTSTRAP_TOKEN !== "string"
      || this.env.BOOTSTRAP_TOKEN.length < 32
      || !constantTimeEqual(bootstrap, this.env.BOOTSTRAP_TOKEN)) {
      return Response.json({ error: "unauthorized" }, { status: 401 });
    }
    if (this.env.ALLOW_PROVISION !== "1") {
      return Response.json({ error: "provisioning_disabled" }, { status: 403 });
    }
    if ((await this.storage.get("provisioned_state")) && this.env.ALLOW_REPROVISION !== "1") {
      return Response.json({ error: "already_provisioned" }, { status: 409 });
    }
    const manifest = new TextDecoder().decode(body);
    await this.callRust(
      rust.provision,
      this.env.CLUSTER,
      this.env.NODE_ID,
      this.env.EPOCH,
      this.env.SEED,
      manifest,
    );
    // One write makes the provisioned marker and its identity atomic.
    await this.putStorage("provisioned_state", {
      identity: await identityFingerprint(this.env),
      provisioned_at: Date.now(),
    });
    await this.syncStorage();
    return Response.json({ configured: true });
  }
}

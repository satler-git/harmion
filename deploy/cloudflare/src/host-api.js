// Host boundary exposed to the Rust/Wasm bridge. The Worker sets
// globalThis.__harmionDo for the duration of one request.
function host() {
  const value = globalThis.__harmionDo;
  if (!value) throw new Error("no active Durable Object host");
  return value;
}

export function sqlExec(sql, params) {
  const storage = host().storage;
  const rows = [];
  for (const row of storage.sql.exec(sql, ...(params ?? []))) {
    const values = Array.isArray(row)
      ? row
      : typeof row?.[Symbol.iterator] === "function"
        ? Array.from(row)
        : Object.values(row);
    rows.push(
      values.map((value) => (value instanceof ArrayBuffer ? new Uint8Array(value) : value)),
    );
  }
  return rows;
}

export function transaction(callback) {
  return host().storage.transactionSync(() => callback());
}

export function randomBytes() {
  const bytes = new Uint8Array(32);
  crypto.getRandomValues(bytes);
  return bytes;
}

// Outbound signed-HTTPS POST. Only canonical https origins are reachable; the
// redirect policy is manual so a 3xx is rejected instead of followed.
const MAX_PEER_RESPONSE_BYTES = 4 * 1024 * 1024 + 16 * 1024;

async function readBoundedBody(stream, limit) {
  if (stream === null) return new Uint8Array(0);
  const reader = stream.getReader();
  const chunks = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.byteLength;
    if (total > limit) {
      await reader.cancel().catch(() => {});
      throw new Error("peer response exceeds the frame limit");
    }
    chunks.push(value);
  }
  const body = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    body.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return body;
}

export async function fetchPeer(url, body) {
  const parsed = new URL(url);
  if (parsed.protocol !== "https:") {
    throw new Error("peer origin must be https");
  }
  const response = await fetch(url, {
    method: "POST",
    body,
    headers: { "content-type": "application/vnd.harmion.https-peer-v2" },
    redirect: "manual",
    signal: AbortSignal.timeout(15000),
  });
  if (response.status >= 300 && response.status < 400) {
    throw new Error("redirect rejected");
  }
  const declared = response.headers.get("content-length");
  if (declared !== null) {
    const length = Number(declared);
    if (!Number.isSafeInteger(length) || length < 0 || length > MAX_PEER_RESPONSE_BYTES) {
      await response.body?.cancel().catch(() => {});
      throw new Error("peer response exceeds the frame limit");
    }
  }
  return {
    status: response.status,
    body: await readBoundedBody(response.body, MAX_PEER_RESPONSE_BYTES),
  };
}

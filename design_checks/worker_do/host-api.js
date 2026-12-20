// Local-only host boundary exposed to the Rust/Wasm bridge. Every call carries
// the Durable Object handle explicitly; nothing lives on globalThis.
export function sqlExec(handle, sql, params) {
  const storage = handle.storage;
  const rows = [];
  for (const row of storage.sql.exec(sql, ...(params ?? []))) {
    const values = Array.isArray(row)
      ? row
      : typeof row?.[Symbol.iterator] === "function"
        ? Array.from(row)
        : Object.values(row);
    rows.push(values.map((value) => (value instanceof ArrayBuffer ? new Uint8Array(value) : value)));
  }
  return rows;
}

export function transaction(handle, callback) {
  return handle.storage.transactionSync(() => callback());
}

export function randomBytes() {
  const bytes = new Uint8Array(32);
  crypto.getRandomValues(bytes);
  return bytes;
}

// Outbound signed-HTTPS POST. Local probe peers are service bindings registered
// as globalThis.__harmionPeers by the Worker; production uses https fetch only.
export async function fetchPeer(url, body) {
  const parsed = new URL(url);
  const binding = (globalThis.__harmionPeers ?? {})[parsed.host];
  const request = new Request(url, {
    method: "POST",
    body,
    headers: { "content-type": "application/vnd.harmion.https-peer-v2" },
    redirect: "manual",
    signal: AbortSignal.timeout(15000),
  });
  const response = binding ? await binding.fetch(request) : await fetch(request);
  if (response.status >= 300 && response.status < 400) {
    throw new Error("redirect rejected");
  }
  return { status: response.status, body: new Uint8Array(await response.arrayBuffer()) };
}

// Tencent Cloud EdgeOne Pages / Makers Edge Function
// Bind a KV Namespace to variable name `MAILBOX_KV` in Project -> KV Storage before deploying.

const SLOT_RE = /^[0-9a-f]{64}$/;
const MAX_BODY_BYTES = 4096;
const MIN_TTL_SECS = 60;
const MAX_TTL_SECS = 600;
const DEFAULT_TTL_SECS = 300;
const GET_RPM = 5;
const PUT_RPM = 10;

const ipBuckets = new Map();

function checkRateLimit(ip, action, limit) {
  const now = Date.now();
  const key = `${action}:${ip}`;
  const cur = ipBuckets.get(key);
  if (!cur || now >= cur.resetAt) {
    if (ipBuckets.size > 5000) {
      for (const [k, v] of ipBuckets) {
        if (now >= v.resetAt) ipBuckets.delete(k);
      }
    }
    ipBuckets.set(key, { count: 1, resetAt: now + 60_000 });
    return true;
  }
  if (cur.count >= limit) return false;
  cur.count += 1;
  return true;
}

function jsonResp(body, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "Content-Type": "application/json; charset=utf-8",
      "Cache-Control": "no-store, no-cache, must-revalidate",
      "Access-Control-Allow-Origin": "*",
      "Access-Control-Allow-Methods": "GET, PUT, DELETE, OPTIONS",
      "Access-Control-Allow-Headers": "Content-Type",
      "X-Content-Type-Options": "nosniff",
    },
  });
}

function getClientIp(request) {
  return (
    request.headers.get("EO-Client-IP") ||
    request.headers.get("X-Real-IP") ||
    request.headers.get("X-Forwarded-For")?.split(",")[0]?.trim() ||
    "unknown"
  );
}

function getKv(context) {
  // EdgeOne Makers injects the bound KV namespace either on globalThis or context.env
  return globalThis.MAILBOX_KV || context?.env?.MAILBOX_KV || null;
}

export async function onRequest(context) {
  const { request, params } = context;

  if (request.method === "OPTIONS") {
    return new Response(null, {
      status: 204,
      headers: {
        "Access-Control-Allow-Origin": "*",
        "Access-Control-Allow-Methods": "GET, PUT, DELETE, OPTIONS",
        "Access-Control-Allow-Headers": "Content-Type",
      },
    });
  }

  const kv = getKv(context);
  if (!kv) {
    return jsonResp({ error: "kv_not_bound", hint: "Bind KV namespace as MAILBOX_KV" }, 500);
  }

  const slot = String(params?.slot || "");
  if (!SLOT_RE.test(slot)) {
    return jsonResp({ error: "invalid_slot_id" }, 400);
  }

  // EdgeOne KV key allows alphanumeric + underscore only (<= 512 bytes)
  const kvKey = `slot_${slot}`;
  const ip = getClientIp(request);

  if (request.method === "PUT") {
    if (!checkRateLimit(ip, "put", PUT_RPM)) {
      return jsonResp({ error: "rate_limited" }, 429);
    }
    const raw = await request.text();
    if (new TextEncoder().encode(raw).byteLength > MAX_BODY_BYTES) {
      return jsonResp({ error: "payload_too_large" }, 413);
    }

    let obj;
    try {
      obj = JSON.parse(raw);
    } catch {
      return jsonResp({ error: "invalid_json" }, 400);
    }
    if (
      !obj ||
      obj.v !== 1 ||
      typeof obj.salt !== "string" ||
      typeof obj.nonce !== "string" ||
      typeof obj.ct !== "string"
    ) {
      return jsonResp({ error: "invalid_envelope" }, 400);
    }

    const existing = await kv.get(kvKey, { type: "json" }).catch(() => null);
    if (existing && typeof existing.expires_at_ms === "number" && Date.now() < existing.expires_at_ms) {
      return jsonResp({ error: "slot_exists" }, 409);
    }

    const rawTtl = typeof obj.ttl_secs === "number" ? Math.floor(obj.ttl_secs) : DEFAULT_TTL_SECS;
    const ttlSecs = Math.min(MAX_TTL_SECS, Math.max(MIN_TTL_SECS, rawTtl));

    const record = JSON.stringify({
      v: 1,
      salt: obj.salt,
      nonce: obj.nonce,
      ct: obj.ct,
      expires_at_ms: Date.now() + ttlSecs * 1000,
    });
    await kv.put(kvKey, record);
    return jsonResp({ ok: true, expires_in: ttlSecs }, 201);
  }

  if (request.method === "GET") {
    if (!checkRateLimit(ip, "get", GET_RPM)) {
      return jsonResp({ error: "rate_limited" }, 429);
    }
    const record = await kv.get(kvKey, { type: "json" }).catch(() => null);
    if (!record) {
      return jsonResp({ error: "not_found_or_expired" }, 404);
    }
    // Burn after read immediately
    await kv.delete(kvKey).catch(() => {});

    if (typeof record.expires_at_ms === "number" && Date.now() > record.expires_at_ms) {
      return jsonResp({ error: "not_found_or_expired" }, 404);
    }
    return jsonResp({
      v: record.v,
      salt: record.salt,
      nonce: record.nonce,
      ct: record.ct,
    });
  }

  if (request.method === "DELETE") {
    await kv.delete(kvKey).catch(() => {});
    return new Response(null, { status: 204, headers: { "Access-Control-Allow-Origin": "*" } });
  }

  return jsonResp({ error: "method_not_allowed" }, 405);
}

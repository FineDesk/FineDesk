export interface Env {
  MAILBOX_KV: KVNamespace;
  /** Optional override for GET attempts per IP per minute (default: 5) */
  GET_RATE_LIMIT_PER_MIN?: string;
  /** Optional override for PUT attempts per IP per minute (default: 10) */
  PUT_RATE_LIMIT_PER_MIN?: string;
}

const SLOT_RE = /^[0-9a-f]{64}$/;
const MAX_BODY_BYTES = 4096;
const MIN_TTL_SECS = 60;
const MAX_TTL_SECS = 600;
const DEFAULT_TTL_SECS = 300;

interface RateBucket {
  count: number;
  resetAt: number;
}

// Per-isolate fast in-memory rate limiter (zero extra KV write cost on Cloudflare Free tier)
const ipBuckets = new Map<string, RateBucket>();

function checkRateLimit(ip: string, action: "get" | "put", limitPerMin: number): boolean {
  const now = Date.now();
  const key = `${action}:${ip}`;
  const cur = ipBuckets.get(key);
  if (!cur || now >= cur.resetAt) {
    // Periodic soft cap on map growth
    if (ipBuckets.size > 10000) {
      for (const [k, v] of ipBuckets) {
        if (now >= v.resetAt) ipBuckets.delete(k);
      }
    }
    ipBuckets.set(key, { count: 1, resetAt: now + 60_000 });
    return true;
  }
  if (cur.count >= limitPerMin) {
    return false;
  }
  cur.count += 1;
  return true;
}

function jsonResponse(body: unknown, status = 200): Response {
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

function parseEnvelope(raw: string): {
  v: number;
  salt: string;
  nonce: string;
  ct: string;
  ttlSecs: number;
} | null {
  try {
    const obj = JSON.parse(raw) as Record<string, unknown>;
    if (obj.v !== 1) return null;
    if (
      typeof obj.salt !== "string" ||
      typeof obj.nonce !== "string" ||
      typeof obj.ct !== "string" ||
      obj.salt.length < 16 ||
      obj.salt.length > 64 ||
      obj.nonce.length < 12 ||
      obj.nonce.length > 64 ||
      obj.ct.length < 20 ||
      obj.ct.length > 3600
    ) {
      return null;
    }
    const rawTtl = typeof obj.ttl_secs === "number" ? Math.floor(obj.ttl_secs) : DEFAULT_TTL_SECS;
    const ttlSecs = Math.min(MAX_TTL_SECS, Math.max(MIN_TTL_SECS, rawTtl));
    return {
      v: 1,
      salt: obj.salt,
      nonce: obj.nonce,
      ct: obj.ct,
      ttlSecs,
    };
  } catch {
    return null;
  }
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    if (request.method === "OPTIONS") {
      return new Response(null, {
        status: 204,
        headers: {
          "Access-Control-Allow-Origin": "*",
          "Access-Control-Allow-Methods": "GET, PUT, DELETE, OPTIONS",
          "Access-Control-Allow-Headers": "Content-Type",
          "Access-Control-Max-Age": "86400",
        },
      });
    }

    const url = new URL(request.url);
    const pathname = url.pathname;

    if (request.method === "GET" && pathname === "/v1/health") {
      return jsonResponse({ status: "ok", service: "finedesk-relay", version: 1 });
    }

    if (!pathname.startsWith("/v1/mailbox/")) {
      return jsonResponse({ error: "not_found" }, 404);
    }

    const slotId = pathname.slice("/v1/mailbox/".length);
    if (!SLOT_RE.test(slotId)) {
      return jsonResponse({ error: "invalid_slot_id" }, 400);
    }

    const clientIp =
      request.headers.get("CF-Connecting-IP") ||
      request.headers.get("X-Forwarded-For")?.split(",")[0]?.trim() ||
      "unknown";
    const kvKey = `slot:${slotId}`;

    if (request.method === "PUT") {
      const putLimit = Math.max(1, Number(env.PUT_RATE_LIMIT_PER_MIN || 10));
      if (!checkRateLimit(clientIp, "put", putLimit)) {
        return jsonResponse({ error: "rate_limited" }, 429);
      }

      const contentLen = Number(request.headers.get("Content-Length") || "0");
      if (contentLen > MAX_BODY_BYTES) {
        return jsonResponse({ error: "payload_too_large" }, 413);
      }

      const raw = await request.text();
      if (new TextEncoder().encode(raw).byteLength > MAX_BODY_BYTES) {
        return jsonResponse({ error: "payload_too_large" }, 413);
      }

      const parsed = parseEnvelope(raw);
      if (!parsed) {
        return jsonResponse({ error: "invalid_envelope" }, 400);
      }

      const existing = await env.MAILBOX_KV.get(kvKey);
      if (existing !== null) {
        return jsonResponse({ error: "slot_exists" }, 409);
      }

      const stored = JSON.stringify({
        v: parsed.v,
        salt: parsed.salt,
        nonce: parsed.nonce,
        ct: parsed.ct,
        expires_at_ms: Date.now() + parsed.ttlSecs * 1000,
      });

      await env.MAILBOX_KV.put(kvKey, stored, { expirationTtl: parsed.ttlSecs });
      return jsonResponse({ ok: true, expires_in: parsed.ttlSecs }, 201);
    }

    if (request.method === "GET") {
      const getLimit = Math.max(1, Number(env.GET_RATE_LIMIT_PER_MIN || 5));
      if (!checkRateLimit(clientIp, "get", getLimit)) {
        return jsonResponse({ error: "rate_limited" }, 429);
      }

      const raw = await env.MAILBOX_KV.get(kvKey);
      if (raw === null) {
        return jsonResponse({ error: "not_found_or_expired" }, 404);
      }

      // Burn after read immediately
      await env.MAILBOX_KV.delete(kvKey);

      try {
        const obj = JSON.parse(raw) as {
          v: number;
          salt: string;
          nonce: string;
          ct: string;
          expires_at_ms?: number;
        };
        if (typeof obj.expires_at_ms === "number" && Date.now() > obj.expires_at_ms) {
          return jsonResponse({ error: "not_found_or_expired" }, 404);
        }
        return jsonResponse({
          v: obj.v,
          salt: obj.salt,
          nonce: obj.nonce,
          ct: obj.ct,
        });
      } catch {
        return jsonResponse({ error: "corrupted_slot" }, 500);
      }
    }

    if (request.method === "DELETE") {
      await env.MAILBOX_KV.delete(kvKey);
      return new Response(null, {
        status: 204,
        headers: { "Access-Control-Allow-Origin": "*" },
      });
    }

    return jsonResponse({ error: "method_not_allowed" }, 405);
  },
};

const GITHUB_REPO = "FineDesk/FineDesk";

// Strictly allow only official FineDesk Windows installers and SHA256SUMS.txt
// so this Worker can never be abused as a generic proxy for arbitrary repos/files.
const ALLOWED_PATH_RE =
  /^\/(v\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)\/(FineDesk_\d+\.\d+\.\d+_x64-setup\.exe|SHA256SUMS\.txt)$/;

export default {
  async fetch(request) {
    const method = request.method.toUpperCase();
    if (method !== "GET" && method !== "HEAD") {
      return new Response("Method Not Allowed", {
        status: 405,
        headers: { Allow: "GET, HEAD" },
      });
    }

    const url = new URL(request.url);

    if (url.pathname === "/health") {
      return new Response(
        JSON.stringify({ ok: true, service: "finedesk-dl", repo: GITHUB_REPO }),
        {
          status: 200,
          headers: {
            "content-type": "application/json; charset=utf-8",
            "cache-control": "no-store",
          },
        }
      );
    }

    const match = ALLOWED_PATH_RE.exec(url.pathname);
    if (!match) {
      return new Response("Not Found", {
        status: 404,
        headers: { "content-type": "text/plain; charset=utf-8", "cache-control": "no-store" },
      });
    }

    const [, tag, filename] = match;
    const upstreamUrl = `https://github.com/${GITHUB_REPO}/releases/download/${encodeURIComponent(tag)}/${encodeURIComponent(filename)}`;

    const upstreamHeaders = new Headers();
    upstreamHeaders.set("User-Agent", "FineDesk-DL-Proxy/1.0");
    for (const key of ["range", "if-none-match", "if-modified-since"]) {
      const val = request.headers.get(key);
      if (val) {
        upstreamHeaders.set(key, val);
      }
    }

    let upstream;
    try {
      upstream = await fetch(upstreamUrl, {
        method,
        headers: upstreamHeaders,
        redirect: "follow",
        cf: {
          cacheEverything: true,
          cacheTtlByStatus: {
            "200-299": 86400,
            "404": 60,
            "500-599": 0,
          },
        },
      });
    } catch (err) {
      return new Response(`Upstream fetch failed: ${String(err)}`, {
        status: 502,
        headers: { "content-type": "text/plain; charset=utf-8", "cache-control": "no-store" },
      });
    }

    const respHeaders = new Headers();
    for (const key of [
      "content-type",
      "content-length",
      "content-range",
      "accept-ranges",
      "etag",
      "last-modified",
    ]) {
      const val = upstream.headers.get(key);
      if (val) {
        respHeaders.set(key, val);
      }
    }

    if (filename.endsWith(".exe")) {
      respHeaders.set("content-type", "application/octet-stream");
      respHeaders.set("content-disposition", `attachment; filename="${filename}"`);
    } else {
      respHeaders.set("content-type", "text/plain; charset=utf-8");
      respHeaders.set("content-disposition", `inline; filename="${filename}"`);
    }

    respHeaders.set("x-content-type-options", "nosniff");
    respHeaders.set("x-finedesk-origin", "github-release");

    if (upstream.status === 200 || upstream.status === 206) {
      respHeaders.set("cache-control", "public, max-age=86400, immutable");
    } else {
      respHeaders.set("cache-control", "no-store");
    }

    return new Response(method === "HEAD" ? null : upstream.body, {
      status: upstream.status,
      headers: respHeaders,
    });
  },
};

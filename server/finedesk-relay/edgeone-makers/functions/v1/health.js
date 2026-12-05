export function onRequestGet() {
  return new Response(
    JSON.stringify({ status: "ok", service: "finedesk-relay", version: 1 }),
    {
      status: 200,
      headers: {
        "Content-Type": "application/json; charset=utf-8",
        "Cache-Control": "no-store",
        "Access-Control-Allow-Origin": "*",
      },
    },
  );
}

// POST /api/log on casio-unlocked.pages.dev: the installer sends its log here (src/log.rs) and this passes it
// on to the 🧾・install-logs Discord webhook. The webhook URL is a Pages secret (LOG_HOOK), so it never ships
// in the app: anyone holding a webhook URL can delete the webhook, which is what happened to 0.5.0's.
// Only the installer's own shape gets through: a "VERSION OS ARCH: why" line and one text log under 3 MB.
const HEAD = /^\d+\.\d+\.\d+ (windows|linux|macos) [a-z0-9_]+: /;
const MAX = 3 << 20;
const seen = new Map(); // per-IP sends in this isolate, a light brake on floods

export async function onRequestPost({ request, env }) {
  if (!env.LOG_HOOK) return new Response("not set up", { status: 503 });
  if (Number(request.headers.get("content-length") || 0) > MAX + 65536) return new Response("too big", { status: 413 });
  const ip = request.headers.get("cf-connecting-ip") || "";
  const now = Date.now();
  const recent = (seen.get(ip) || []).filter((t) => now - t < 600000);
  if (recent.length >= 30) return new Response("slow down", { status: 429 });
  recent.push(now);
  seen.set(ip, recent);
  if (seen.size > 5000) seen.clear();

  let form;
  try { form = await request.formData(); } catch { return new Response("bad form", { status: 400 }); }
  let content;
  try { content = JSON.parse(form.get("payload_json")).content; } catch { return new Response("bad payload", { status: 400 }); }
  const file = form.get("files[0]");
  if (typeof content !== "string" || !HEAD.test(content)) return new Response("bad head", { status: 400 });
  if (!file || typeof file === "string" || file.size === 0 || file.size > MAX) return new Response("bad file", { status: 400 });

  const out = new FormData();
  out.append("payload_json", JSON.stringify({ content: content.slice(0, 400), allowed_mentions: { parse: [] } }));
  out.append("files[0]", new Blob([await file.arrayBuffer()], { type: "text/plain" }), "casio-unlocked.log");
  const r = await fetch(env.LOG_HOOK, { method: "POST", body: out });
  return new Response(r.ok ? "ok" : "discord " + r.status, { status: r.ok ? 200 : 502 });
}

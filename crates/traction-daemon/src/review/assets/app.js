// The Review & Redact page. No dependencies, no build step. Every text is
// set with textContent; nothing from the daemon is parsed as HTML.
"use strict";

(function () {
  const api = "/submit/api";
  const marked = new Set();
  let strip = null;
  let exportId = null;

  const $ = (id) => document.getElementById(id);

  function status(text, isError) {
    const el = $("status");
    el.textContent = text;
    el.classList.toggle("error", Boolean(isError));
  }

  async function call(method, path, body) {
    const init = { method, credentials: "same-origin", headers: {} };
    if (body !== undefined) {
      init.headers["Content-Type"] = "application/json";
      init.body = JSON.stringify(body);
    }
    const response = await fetch(api + path, init);
    let value = null;
    try { value = await response.json(); } catch (_) { value = null; }
    if (response.status === 401) {
      throw new Error("The review session ended. Run `traction-daemon submit --review` again.");
    }
    if (value && value.error === "redaction_pending") {
      throw new Error("The Redaction is queued and will still be applied. Reload in a moment.");
    }
    if (response.status === 409 && value && value.error === "unanchored_tail_too_large") {
      exportId = null;
      renderStats();
      throw new Error(
        "Too many Sealed Windows are waiting to sync. Reconnect and keep Traction running until " +
        "it syncs. Reload this page, review the Frames, export a fresh bundle, and submit it. " +
        "Your previous Redactions are saved."
      );
    }
    if (!response.ok) {
      throw new Error((value && value.error) || ("request failed (" + response.status + ")"));
    }
    return value;
  }

  function pct(n, total) {
    return total === 0 ? "0.00" : (n * 100 / total).toFixed(2);
  }

  function renderStats() {
    if (!strip) return;
    const total = strip.frame_count;
    $("count").textContent = String(total);
    $("redacted-pct").textContent = pct(strip.redacted_user + marked.size, total);
    $("expired-pct").textContent = pct(strip.expired, total);
    $("pending").textContent = String(marked.size);
    $("apply").disabled = marked.size === 0;
    $("export").disabled = marked.size !== 0;
    $("submit").disabled = exportId === null || marked.size !== 0;
  }

  function badge(text, cls) {
    const el = document.createElement("span");
    el.className = "badge " + cls;
    el.textContent = text;
    return el;
  }

  function renderFrame(frame) {
    const card = document.createElement("button");
    card.type = "button";
    card.className = "frame";
    card.dataset.frameId = frame.frame_id;
    if (frame.pixels === "present") {
      const img = document.createElement("img");
      img.loading = "lazy";
      img.alt = "Frame captured at " + new Date(frame.captured_at_ms).toLocaleString();
      img.src = api + "/frames/" + encodeURIComponent(frame.frame_id);
      card.appendChild(img);
      card.addEventListener("click", () => {
        if (marked.has(frame.frame_id)) marked.delete(frame.frame_id);
        else marked.add(frame.frame_id);
        card.classList.toggle("marked", marked.has(frame.frame_id));
        card.setAttribute("aria-pressed", String(marked.has(frame.frame_id)));
        renderStats();
      });
      card.setAttribute("aria-pressed", "false");
    } else {
      const blank = document.createElement("div");
      blank.className = "blank";
      card.appendChild(blank);
      card.disabled = true;
      card.appendChild(frame.pixels === "expired" ? badge("EXPIRED", "expired") : badge("REDACTED", "redacted"));
    }
    const time = document.createElement("span");
    time.className = "time";
    time.textContent = new Date(frame.captured_at_ms).toLocaleString() + " · " + frame.trigger;
    card.appendChild(time);
    return card;
  }

  async function load() {
    strip = await call("GET", "/frames");
    marked.clear();
    $("project").textContent = strip.project_id;
    const root = $("filmstrip");
    root.replaceChildren(...strip.frames.map(renderFrame));
    if (strip.frames.length === 0) {
      const empty = document.createElement("p");
      empty.className = "muted";
      empty.textContent = "No sealed Frames yet.";
      root.appendChild(empty);
    }
    renderStats();
  }

  async function apply() {
    const ids = Array.from(marked);
    const ok = window.confirm(
      "Permanently delete the pixels of " + ids.length + " Frame(s)?\n\n" +
      "This cannot be undone. The Frame Records stay in the chain and count as redacted."
    );
    if (!ok) return;
    status("Redacting…");
    const result = await call("POST", "/redact", { frame_ids: ids, confirm: true });
    exportId = null;
    await load();
    status("Redacted " + result.redacted + " Frame(s) for good.");
  }

  function exportPath(id) {
    const dir = document.body.dataset.exportsDir || "";
    const sep = dir.includes("\\") ? "\\" : "/";
    return dir + sep + id + ".traction-bundle";
  }

  async function doExport() {
    status("Exporting…");
    const result = await call("POST", "/export");
    exportId = result.export_id;
    renderStats();
    status(
      "Exported to " + exportPath(exportId) + " (" + result.frame_count + " Frames, " +
      result.redacted_user_pct.toFixed(2) + "% redacted by you, " +
      result.expired_pct.toFixed(2) + "% expired)."
    );
  }

  async function submit() {
    if (exportId === null) return;
    if (!window.confirm("Submit this export to the Traction server?")) return;
    status("Submitting…");
    const result = await call("POST", "/submit", { export_id: exportId });
    status("Submitted (bundle " + result.bundle_id + ").");
  }

  function guard(action) {
    return () => action().catch((error) => status(error.message, true));
  }

  document.addEventListener("DOMContentLoaded", () => {
    $("apply").addEventListener("click", guard(apply));
    $("export").addEventListener("click", guard(doExport));
    $("submit").addEventListener("click", guard(submit));
    guard(load)();
  });
})();

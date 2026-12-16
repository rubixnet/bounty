"use strict";
(function () {
  var MINUTE = 60000;
  var MAX_COLUMNS = 600;
  var status = document.getElementById("status");

  // ---- small DOM helpers (text only: nothing is ever parsed as markup) ----

  function el(tag, className, text) {
    var node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined && text !== null) node.textContent = String(text);
    return node;
  }

  function clear(node) {
    while (node.firstChild) node.removeChild(node.firstChild);
  }

  function csrf() {
    var match = document.cookie.match(/(?:^|; )traction_review_csrf=([^;]*)/);
    return match ? match[1] : "";
  }

  function stamp(ms, seconds) {
    return new Date(ms).toISOString().slice(0, seconds ? 19 : 16).replace("T", " ") + " UTC";
  }

  function pct(n) {
    return new Intl.NumberFormat(undefined, { style: "percent", maximumFractionDigits: 3 }).format(n);
  }

  function milli(n) {
    return n === null || n === undefined ? "n/a" : (n / 10).toFixed(1) + "%";
  }

  // ---- list page (/review/) ----

  function listPage() {
    var who = document.getElementById("who");
    var signin = document.getElementById("signin");
    var signout = document.getElementById("signout");
    var list = document.getElementById("submissions");
    var more = document.getElementById("load-more");
    var nextOffset = 0;
    var listRequest = 0;

    function signedOut(text) {
      ++listRequest;
      clear(list);
      more.hidden = true;
      status.textContent = text;
      signin.hidden = false;
      signout.hidden = true;
      who.textContent = "";
    }

    function showList() {
      var request = ++listRequest;
      more.disabled = true;
      return fetch("/v1/review/submissions?offset=" + nextOffset, { credentials: "same-origin" })
        .then(function (r) {
          if (!r.ok) throw new Error("submissions");
          return r.json();
        })
        .then(function (body) {
          if (request !== listRequest) return;
          body.submissions.forEach(function (s) {
            var item = el("li");
            var link = el("a", "", (s.project_name || s.project_id) + " ");
            link.href = "/review/submissions/" + encodeURIComponent(s.bundle_id);
            item.appendChild(link);
            item.appendChild(el("strong", "colour colour-" + s.colour, s.colour));
            item.appendChild(el("span", "", " " + s.pin_count + " pins, " +
              (s.submitted_sec / 3600).toFixed(1) + " h, " + s.verdict_state));
            list.appendChild(item);
          });
          if (!list.firstChild) list.appendChild(el("li", "", "No submissions yet."));
          nextOffset = body.next_offset;
          more.hidden = nextOffset === null;
          status.textContent = "Signed in.";
        })
        .catch(function () {
          if (request !== listRequest) return;
          status.textContent = "Submissions could not be loaded.";
          more.hidden = false;
        })
        .finally(function () {
          if (request === listRequest) more.disabled = false;
        });
    }

    more.addEventListener("click", showList);

    fetch("/v1/review/me", { credentials: "same-origin" })
      .then(function (response) {
        if (response.status === 401) return signedOut("You are not signed in.");
        if (response.status === 403) return signedOut("This account is not a reviewer.");
        if (!response.ok) throw new Error("session");
        return response.json().then(function (me) {
          who.textContent = me.display_name + " (" + me.role + ")";
          status.textContent = "Signed in.";
          signin.hidden = true;
          signout.hidden = false;
          return showList();
        });
      })
      .catch(function () { signedOut("The server could not be reached."); });

    signout.addEventListener("click", function () {
      signout.disabled = true;
      fetch("/v1/review/logout", {
        method: "POST",
        credentials: "same-origin",
        headers: { "X-CSRF-Token": csrf() },
      }).then(function (response) {
        if (!response.ok) throw new Error("logout");
        signedOut("Signed out.");
      }).catch(function () {
        status.textContent = "Sign-out failed. Try again.";
      }).finally(function () {
        signout.disabled = false;
      });
    });
  }

  // ---- submission page: shared cursor, zoom, four tracks, scrubber ----

  function submissionPage(bundle) {
    var tracks = document.getElementById("tracks");
    var stripBox = document.getElementById("strip");
    var scrubber = document.getElementById("scrubber");
    var previous = document.getElementById("previous-page");
    var next = document.getElementById("next-page");
    var facts = document.getElementById("report-facts");
    var base = "/v1/review/submissions/" + encodeURIComponent(bundle);
    var pinButtons = Array.prototype.slice.call(document.querySelectorAll("#pin-list button"));
    var pins = pinButtons.map(function (b) {
      return {
        start: Number(b.getAttribute("data-start-ms")),
        end: Number(b.getAttribute("data-end-ms")),
        label: b.querySelector(".pin-title").textContent,
      };
    });
    var model = null;
    var rows = [];
    var view = { from: 0, to: 0 };
    var cursor = 0;
    var frameToken = 0;
    var frames = [];
    var page = null;
    var loading = null;
    var requestId = 0;

    function rowAt(ms) {
      var start = Math.floor(ms / MINUTE) * MINUTE;
      return rows.find(function (r) { return r.minute_start_ms === start; }) || null;
    }

    function clampView(from, to) {
      var min = model.from;
      var max = model.to;
      var span = Math.min(max - min, model.pageSpan, Math.max(MINUTE, Math.ceil((to - from) / MINUTE) * MINUTE));
      from = Math.floor(from / MINUTE) * MINUTE;
      from = Math.max(min, Math.min(from, max - span));
      view = { from: from, to: from + span };
    }

    function setCursor(ms) {
      cursor = Math.max(model.from, Math.min(Math.floor(ms), model.to - 1));
      if (cursor < view.from || cursor >= view.to) {
        var span = view.to - view.from;
        clampView(cursor - span / 2, cursor + span / 2);
      }
      render();
    }

    function zoomTo(from, to, at) {
      clampView(from, to);
      if (at < view.from || at >= view.to) {
        var span = view.to - view.from;
        clampView(at - span / 2, at + span / 2);
      }
      cursor = Math.max(view.from, Math.min(at, view.to - 1));
      render();
    }

    function movePage(direction) {
      var span = view.to - view.from;
      var from = direction > 0 ? view.to : view.from - span;
      zoomTo(from, from + span, direction > 0 ? view.to : view.from - MINUTE);
    }

    previous.addEventListener("click", function () { movePage(-1); });
    next.addEventListener("click", function () { movePage(1); });

    // Aggregate the visible minutes into at most MAX_COLUMNS columns.
    function columns() {
      var visible = rows.filter(function (r) {
        return r.minute_start_ms >= view.from && r.minute_start_ms < view.to;
      });
      var minutes = Math.max(1, Math.round((view.to - view.from) / MINUTE));
      var per = Math.max(1, Math.ceil(minutes / MAX_COLUMNS));
      var count = Math.ceil(minutes / per);
      var out = [];
      for (var i = 0; i < count; i++) {
        out.push({ offset: i * per, per: Math.min(per, minutes - i * per), rows: [] });
      }
      visible.forEach(function (r) {
        var i = Math.floor((r.minute_start_ms - view.from) / MINUTE / per);
        if (out[i]) out[i].rows.push(r);
      });
      return out;
    }

    function sum(list, key) {
      return list.reduce(function (n, r) { return n + (r[key] || 0); }, 0);
    }

    function sumUnsigned(list, key) {
      return list.reduce(function (n, r) { return n + (r.unsigned[key] || 0); }, 0);
    }

    function place(node, column, span) {
      node.style.left = (column.offset * MINUTE / span * 100) + "%";
      node.style.width = (column.per * MINUTE / span * 100) + "%";
    }

    function lane(name, caption) {
      var wrap = el("div", "lane");
      wrap.appendChild(el("div", "lane-name", name));
      if (caption) wrap.appendChild(el("div", "lane-note", caption));
      var body = el("div", "lane-body");
      wrap.appendChild(body);
      return { wrap: wrap, body: body };
    }

    function bar(parent, className, heightFraction, title) {
      var node = el("div", className);
      node.style.height = Math.max(0, Math.min(1, heightFraction)) * 100 + "%";
      if (title) node.title = title;
      parent.appendChild(node);
      return node;
    }

    function renderTracks() {
      clear(tracks);
      var cols = columns();
      var span = view.to - view.from;

      // Track 1: Human / Agent / Unverified Autonomous (signed, merged under 60 s).
      var t1 = lane("Human, Verified Agent, Unverified Autonomous", "Each minute capped at 60 s");
      // Track 2: Change Velocity.
      var t2 = lane("Change Velocity",
        "signed file mutations and commits; dashed bars are unsigned Timeline Marks (unsigned)");
      // Track 3: Friction Arcs.
      var t3 = lane("Friction Arcs",
        "signed friction; hatched ticks are TOOL_FAIL marks (unsigned)");
      var maxChange = 1;
      var maxFail = 1;
      cols.forEach(function (c) {
        var changes = (sum(c.rows, "file_mutations") + sum(c.rows, "commits_human") +
          sum(c.rows, "commits_agent")) / c.per;
        var marks = (sumUnsigned(c.rows, "mutations_manual") + sumUnsigned(c.rows, "mutations_harness")) / c.per;
        maxChange = Math.max(maxChange, changes, marks);
        maxFail = Math.max(maxFail, sumUnsigned(c.rows, "tool_failures") / c.per);
      });
      cols.forEach(function (c) {
        if (!c.rows.length) return;
        var n = c.per;
        var cell1 = el("div", "cell");
        place(cell1, c, span);
        var stack = el("div", "stack");
        cell1.appendChild(stack);
        bar(stack, "seg unverified", sum(c.rows, "unverified_sec") / (60 * n),
          "Unverified Autonomous Time (signed)");
        bar(stack, "seg agent", sum(c.rows, "agent_sec") / (60 * n), "Verified Agent time (capped)");
        bar(stack, "seg human", sum(c.rows, "human_sec") / (60 * n), "Human Active Time (signed)");
        t1.body.appendChild(cell1);

        var cell2 = el("div", "cell");
        place(cell2, c, span);
        var changes = (sum(c.rows, "file_mutations") + sum(c.rows, "commits_human") +
          sum(c.rows, "commits_agent")) / n;
        var evidence = c.rows.some(function (r) { return r.file_mutations !== null; });
        bar(cell2, evidence ? "chg" : "chg no-evidence", changes / maxChange,
          evidence ? "file mutations and commits (signed)" : "no signed change evidence");
        bar(cell2, "chg unsigned",
          (sumUnsigned(c.rows, "mutations_manual") + sumUnsigned(c.rows, "mutations_harness")) / n / maxChange,
          "mutations from Timeline Marks (unsigned)");
        if (sum(c.rows, "github_commits") > 0) {
          cell2.appendChild(el("div", "commit", "◆"));
        }
        t2.body.appendChild(cell2);

        var cell3 = el("div", "cell");
        place(cell3, c, span);
        var friction = Math.max.apply(null, c.rows.map(function (r) { return r.friction; }));
        bar(cell3, "fric", friction / 1000, "friction (signed)");
        bar(cell3, "fric unsigned", sumUnsigned(c.rows, "tool_failures") / n / maxFail,
          "TOOL_FAIL marks (unsigned)");
        t3.body.appendChild(cell3);
      });

      // Track 4: Anomaly Pins.
      var t4 = lane("Anomaly Pins", "ranked as listed above");
      pins.forEach(function (p, i) {
        var from = Math.max(p.start, view.from);
        var to = Math.min(p.end || p.start + MINUTE, view.to);
        if (to <= from) return;
        var node = el("div", "pinbar", "#" + (i + 1));
        node.style.left = ((from - view.from) / span * 100) + "%";
        node.style.width = Math.max(0.4, (to - from) / span * 100) + "%";
        node.title = p.label;
        t4.body.appendChild(node);
      });

      var stackWrap = el("div", "lanes");
      [t1, t2, t3, t4].forEach(function (t) { stackWrap.appendChild(t.wrap); });
      var line = el("div", "cursor");
      line.style.left = ((cursor - view.from) / span * 100) + "%";
      stackWrap.appendChild(line);
      stackWrap.addEventListener("click", function (event) {
        var box = stackWrap.getBoundingClientRect();
        var laneLeft = box.left;
        var width = box.width;
        var body = stackWrap.querySelector(".lane-body");
        if (body) {
          var b = body.getBoundingClientRect();
          laneLeft = b.left;
          width = b.width;
        }
        if (width > 0) setCursor(view.from + (event.clientX - laneLeft) / width * span);
        tracks.focus();
      });
      tracks.appendChild(stackWrap);
      var axis = el("div", "axis");
      axis.appendChild(el("span", "", stamp(view.from)));
      axis.appendChild(el("span", "", "cursor " + stamp(cursor, true)));
      axis.appendChild(el("span", "", stamp(view.to)));
      tracks.appendChild(axis);
    }

    function renderStrip() {
      clear(stripBox);
      var s = page.strip;
      var share = s.category_share_milli;
      var items = [
        ["Window-switch rate", s.window_switch_rate_milli === null ? "n/a" :
          (s.window_switch_rate_milli / 1000).toFixed(2) + " per minute"],
        ["Category share", "IDE " + milli(share.ide) + ", terminal " + milli(share.terminal) +
          ", browser " + milli(share.browser) + ", AI desktop " + milli(share.ai_desktop) +
          ", other " + milli(share.other)],
        ["Cadence entropy", s.cadence_entropy_milli === null ? "n/a" :
          (s.cadence_entropy_milli / 1000).toFixed(2)],
        ["HID-injection ratio", milli(s.hid_injection_ratio_milli) + " (" +
          s.injected_hid_minutes + " flagged minutes)"],
        ["Telemetry tier", s.telemetry_tier || "n/a"],
      ];
      var dl = el("dl", "strip");
      items.forEach(function (item) {
        dl.appendChild(el("dt", "", item[0]));
        dl.appendChild(el("dd", "", item[1]));
      });
      stripBox.appendChild(dl);
    }

    function fact(table, name, value, unsigned) {
      var tr = el("tr", unsigned ? "unsigned" : "");
      tr.appendChild(el("th", "", name + (unsigned ? " (unsigned)" : "")));
      tr.appendChild(el("td", "", value));
      table.appendChild(tr);
    }

    function renderScrubber() {
      clear(scrubber);
      var row = rowAt(cursor);
      scrubber.appendChild(el("p", "", stamp(cursor, true)));
      var frameBox = el("div", "frame");
      scrubber.appendChild(frameBox);
      var table = el("table");
      scrubber.appendChild(table);
      if (!row) {
        fact(table, "Signed bucket", "no work bucket in this minute", false);
      } else {
        fact(table, "Human Active", row.human_sec + " s", false);
        fact(table, "Agent Compute", row.agent_compute_sec + " s", false);
        fact(table, "Unverified Autonomous", row.idle_autonomous_sec + " s", false);
        fact(table, "File mutations", row.file_mutations === null ? "no evidence" : row.file_mutations, false);
        fact(table, "Commits (human, agent)", row.commits_human + ", " + row.commits_agent, false);
        fact(table, "GitHub commits", row.github_commits, false);
        fact(table, "Friction", row.friction + " / 1000", false);
        fact(table, "Flags", row.flags.length ? row.flags.join(", ") : "none", false);
        fact(table, "Harnesses", row.unsigned.harnesses.length ? row.unsigned.harnesses.join(", ") : "none", true);
        fact(table, "TOOL_FAIL count", row.unsigned.tool_failures, true);
        fact(table, "Mutations (manual, harness)",
          row.unsigned.mutations_manual + ", " + row.unsigned.mutations_harness, true);
      }
      showFrame(frameBox);
    }

    function showFrame(box) {
      var token = ++frameToken;
      var meta = frames.reduce(function (closest, frame) {
        return !closest ||
          Math.abs(frame.captured_at_ms - cursor) < Math.abs(closest.captured_at_ms - cursor)
          ? frame : closest;
      }, null);
      if (!meta) {
        box.textContent = "No verified Frames are available for this submission.";
        return;
      }
      var near = Math.round(Math.abs(meta.captured_at_ms - cursor) / 1000);
      var note = el("p", "frame-note", "Nearest Frame, " + near + " s from the cursor.");
      box.textContent = "Loading the Frame.";
      if (meta.badge) {
        box.textContent = "";
        box.appendChild(el("p", "badge badge-" + meta.badge.toLowerCase(), meta.badge));
        box.appendChild(note);
        return;
      }
      fetch(base + "/frames/" + encodeURIComponent(meta.frame_id), { credentials: "same-origin" })
        .then(function (response) {
          var type = response.headers.get("content-type") || "";
          if (response.ok && type.split(";")[0] === "image/webp") {
            return response.arrayBuffer().then(function (buffer) {
              // A data: image (img-src allows 'self' and data:).
              var bytes = new Uint8Array(buffer);
              var text = "";
              for (var i = 0; i < bytes.length; i += 8192) {
                text += String.fromCharCode.apply(null, bytes.subarray(i, i + 8192));
              }
              return { image: "data:" + type.split(";")[0] + ";base64," + btoa(text) };
            });
          }
          return response.json();
        })
        .then(function (body) {
          if (token !== frameToken) return;
          box.textContent = "";
          if (body.image) {
            var img = el("img", "frame-img");
            img.alt = "Verified screen Frame";
            img.addEventListener("error", function () {
              img.replaceWith(el("p", "badge badge-frame_unverified", "frame_unverified"));
            });
            img.src = body.image;
            box.appendChild(img);
          } else {
            var state = body.state || "frame_unverified";
            box.appendChild(el("p", "badge badge-" + state.toLowerCase(), state));
          }
          box.appendChild(note);
        })
        .catch(function () {
          if (token === frameToken) box.textContent = "The Frame could not be loaded.";
        });
    }

    function render() {
      previous.disabled = view.from === model.from;
      next.disabled = view.to === model.to;
      if (page && view.from >= page.from_ms && view.to <= page.to_ms) {
        ++requestId;
        loading = null;
        rows = page.minutes;
        status.textContent = pins.length ? "Select a finding to zoom to its time range." : "";
        renderStrip();
        renderTracks();
        renderScrubber();
        return;
      }
      if (loading && loading.from === view.from && loading.to === view.to) return;
      var request = ++requestId;
      loading = { from: view.from, to: view.to };
      status.textContent = "Loading this part of the timeline.";
      clear(tracks);
      clear(stripBox);
      clear(scrubber);
      ++frameToken;
      fetch(base + "/view?from_ms=" + loading.from + "&to_ms=" + loading.to, { credentials: "same-origin" })
        .then(readView)
        .then(function (body) {
          if (request !== requestId) return;
          page = body.series;
          render();
        })
        .catch(function () {
          if (request !== requestId) return;
          loading = null;
          status.textContent = "This part of the timeline could not be loaded.";
        });
    }

    function readView(response) {
      if (!response.ok) throw new Error("status " + response.status);
      return response.json();
    }

    function renderReport(report) {
      var verification = report.verification;
      facts.appendChild(el("li", "", "User-redacted Frames: " + pct(verification.redacted_owner_pct / 100)));
      facts.appendChild(el("li", "", "Expired Frames: " + pct(verification.expired_pct / 100)));
      if (report.flags.repo_visibility_changed) {
        facts.appendChild(el("li", "", "The submitted repository’s visibility changed."));
      }
    }

    pinButtons.forEach(function (button, i) {
      button.addEventListener("click", function () {
        var p = pins[i];
        if (!model || p.end <= p.start) return;
        var end = p.end;
        var pad = Math.max(MINUTE, (end - p.start) / 10);
        zoomTo(p.start - pad, end + pad, p.start);
        tracks.focus();
      });
    });

    tracks.addEventListener("keydown", function (event) {
      if (!model) return;
      var step = event.shiftKey ? 10 * MINUTE : MINUTE;
      var span = view.to - view.from;
      switch (event.key) {
        case "ArrowLeft": setCursor(cursor - step); break;
        case "ArrowRight": setCursor(cursor + step); break;
        case "Home": setCursor(model.from); break;
        case "End": setCursor(model.to - MINUTE); break;
        case "PageUp": movePage(-1); break;
        case "PageDown": movePage(1); break;
        case "+":
        case "=":
          clampView(cursor - span / 4, cursor + span / 4);
          render();
          break;
        case "-":
          clampView(cursor - span, cursor + span);
          render();
          break;
        case "Escape":
        case "0":
          zoomTo(model.from, model.from + model.pageSpan, model.from);
          break;
        default: return;
      }
      event.preventDefault();
    });

    fetch(base + "/view", { credentials: "same-origin" })
      .then(readView)
      .then(function (body) {
        renderReport(body.report);
        frames = body.frames;
        if (!body.extent) {
          status.textContent = body.timeline_available ? "This submission has no minutes to draw." :
            "Verified timeline evidence is unavailable for this submission.";
          return;
        }
        page = body.series;
        model = { from: body.extent.from_ms, to: body.extent.to_ms, pageSpan: page.to_ms - page.from_ms };
        previous.hidden = false;
        next.hidden = false;
        var pin = pins.find(function (p) { return p.end > p.start; });
        var at = pin ? pin.start : model.from;
        zoomTo(page.from_ms, page.to_ms, at);
      })
      .catch(function () {
        status.textContent = "The tracks could not be loaded. The pins above are still valid.";
      });
  }

  // ---- Verdict form and history (append-only; the latest one wins) ----

  var REASONS = [
    "verified_clean", "zero_change_stretch", "impossible_offline_cloud_session",
    "synthetic_input", "chain_failure", "repo_visibility_changed",
    "visual_proof_failure", "other_reviewed",
  ];
  var KINDS = ["approve", "deflate", "flag"];
  // The server's `[review] note_max_chars`, rendered into the page.
  var NOTE_MAX = Number(document.body.getAttribute("data-note-max")) || 2000;
  var VERDICT_ERRORS = {
    self_review: "You cannot give a Verdict on your own submission.",
    reason_required: "Pick at least one reason.",
    approved_sec_required: "A deflation needs the approved minutes.",
    approved_sec_not_below_submitted: "Approved time must be less than the submitted time.",
    approved_sec_not_allowed: "Only a deflation carries approved minutes.",
    note_too_long: "The note is too long.",
    forbidden: "The request was refused. Reload the page and sign in again.",
    unauthorized: "You are not signed in.",
  };

  function verdictPanel(bundle) {
    var box = document.getElementById("verdict");
    var base = "/v1/review/submissions/" + encodeURIComponent(bundle) + "/verdicts";
    var submitted = 0;

    function entry(v) {
      var item = el("li");
      item.appendChild(el("strong", "", v.kind));
      var detail = " by " + v.reviewer + " at " + stamp(v.created_at_ms) + ": " + v.reasons.join(", ");
      if (v.approved_sec !== null && v.approved_sec !== undefined) {
        detail += " (approved " + (v.approved_sec / 60).toFixed(1) + " of " +
          (submitted / 60).toFixed(1) + " min)";
      }
      item.appendChild(el("span", "", detail));
      if (v.note) item.appendChild(el("p", "note", v.note));
      return item;
    }

    function form(message) {
      var f = el("form", "verdict-form");
      var kind = el("select");
      kind.setAttribute("aria-label", "Verdict");
      KINDS.forEach(function (k) {
        var o = el("option", "", k);
        o.value = k;
        kind.appendChild(o);
      });
      f.appendChild(kind);
      var minutes = el("input");
      minutes.type = "number";
      minutes.min = "0";
      minutes.step = "0.1";
      minutes.placeholder = "approved minutes";
      minutes.setAttribute("aria-label", "Approved minutes");
      minutes.hidden = true;
      f.appendChild(minutes);
      kind.addEventListener("change", function () { minutes.hidden = kind.value !== "deflate"; });
      var reasons = el("fieldset");
      reasons.appendChild(el("legend", "", "Reasons"));
      var boxes = REASONS.map(function (code) {
        var label = el("label");
        var cb = el("input");
        cb.type = "checkbox";
        cb.value = code;
        label.appendChild(cb);
        label.appendChild(document.createTextNode(" " + code));
        reasons.appendChild(label);
        return cb;
      });
      f.appendChild(reasons);
      var note = el("textarea");
      note.maxLength = NOTE_MAX;
      note.rows = 3;
      note.placeholder = "Optional note for the Fraud Squad (never exported)";
      note.setAttribute("aria-label", "Note");
      f.appendChild(note);
      var send = el("button", "", "Record Verdict");
      send.type = "submit";
      f.appendChild(send);
      var out = el("p", "verdict-message", message || "");
      out.setAttribute("role", "status");
      f.appendChild(out);
      f.addEventListener("submit", function (event) {
        event.preventDefault();
        var body = {
          kind: kind.value,
          reasons: boxes.filter(function (b) { return b.checked; }).map(function (b) { return b.value; }),
        };
        if (kind.value === "deflate" && minutes.value !== "") {
          body.approved_sec = Math.round(Number(minutes.value) * 60);
        }
        if (note.value.trim()) body.note = note.value;
        send.disabled = true;
        fetch(base, {
          method: "POST",
          credentials: "same-origin",
          headers: { "Content-Type": "application/json", "X-CSRF-Token": csrf() },
          body: JSON.stringify(body),
        })
          .then(function (response) {
            return response.json().then(function (data) { return { ok: response.ok, data: data }; });
          })
          .then(function (result) {
            if (!result.ok) {
              send.disabled = false;
              out.textContent = VERDICT_ERRORS[result.data.error] || "The Verdict was not recorded.";
              return;
            }
            show(result.data, "Verdict recorded.");
          })
          .catch(function () {
            send.disabled = false;
            out.textContent = "The server could not be reached.";
          });
      });
      return f;
    }

    function show(data, message) {
      if (data.submitted_sec !== undefined) submitted = data.submitted_sec;
      clear(box);
      box.appendChild(el("p", "", "Current: " + data.verdict_state + ". Submitted " +
        (submitted / 60).toFixed(1) + " min."));
      var history = el("ol", "verdict-history");
      data.verdicts.forEach(function (v) { history.appendChild(entry(v)); });
      if (!data.verdicts.length) history.appendChild(el("li", "", "No Verdict yet."));
      box.appendChild(history);
      box.appendChild(form(message));
    }

    fetch(base, { credentials: "same-origin" })
      .then(function (response) {
        if (!response.ok) throw new Error("status " + response.status);
        return response.json();
      })
      .then(function (data) { show(data, ""); })
      .catch(function () { box.textContent = "The Verdict log could not be loaded."; });
  }

  var bundle = document.body.getAttribute("data-bundle");
  if (bundle) {
    submissionPage(bundle);
    if (document.getElementById("verdict")) verdictPanel(bundle);
  } else {
    listPage();
  }
})();

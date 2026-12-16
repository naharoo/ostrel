// Prototype behaviour only: what htmx and the server would do in the real UI.
(() => {
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => [...r.querySelectorAll(s)];
  const store = (k, v) => { try { v == null ? localStorage.removeItem(k) : localStorage.setItem(k, v); } catch (_) {} };
  const LEVEL = { viewer: 0, operator: 1, admin: 2 };

  // Theme: two-state toggle over the system preference (system <-> the opposite of what is shown).
  const meta = $('meta[name="color-scheme"]');
  const systemDark = matchMedia("(prefers-color-scheme: dark)");
  const shown = () => meta.content === "light dark" ? (systemDark.matches ? "dark" : "light") : meta.content;
  const syncTheme = () => $$("[data-theme-toggle]").forEach(b => {
    const next = shown() === "dark" ? "light" : "dark";
    b.setAttribute("aria-label", `Switch to ${next} theme`);
    b.dataset.shown = shown();
  });
  $$("[data-theme-toggle]").forEach(b => b.addEventListener("click", () => {
    const target = shown() === "dark" ? "light" : "dark";
    const sys = systemDark.matches ? "dark" : "light";
    meta.content = target === sys ? "light dark" : target;
    store("ostrel-proto-scheme", target === sys ? null : target);
    syncTheme();
  }));
  systemDark.addEventListener("change", syncTheme);
  syncTheme();

  // Role preview: what the server would render for each role.
  const applyRole = role => {
    document.documentElement.dataset.role = role;
    $$("[data-role-select]").forEach(s => { s.value = role; });
    $$("[data-role-name]").forEach(n => { n.textContent = role; });
    $$(".gate").forEach(g => {
      const denied = LEVEL[role] < LEVEL[g.dataset.needs];
      const note = $(".role-note", g);
      note.hidden = !denied;
      if (!note.id) note.id = "rn-" + Math.random().toString(36).slice(2, 8);
      $$("button, a.btn", g).forEach(b => {
        if (b.closest(".role-note")) return;
        if (b.tagName === "BUTTON") b.disabled = denied;
        if (denied) { b.setAttribute("aria-describedby", note.id); b.setAttribute("aria-disabled", "true"); }
        else { b.removeAttribute("aria-describedby"); b.removeAttribute("aria-disabled"); }
      });
    });
    $$("[data-page-needs]").forEach(p => {
      const ok = LEVEL[role] >= LEVEL[p.dataset.pageNeeds];
      $(".gate-allowed", p).hidden = !ok;
      $(".gate-denied", p).hidden = ok;
    });
  };
  const setRole = r => { store("ostrel-proto-role", r); applyRole(r); };
  $$("[data-role-select]").forEach(s => s.addEventListener("change", () => setRole(s.value)));
  document.addEventListener("click", ev => { const b = ev.target.closest("[data-set-role]"); if (b) setRole(b.dataset.setRole); });
  applyRole(document.documentElement.dataset.role || "operator");

  // Invoker commands where the browser has none yet.
  if (!("commandForElement" in HTMLButtonElement.prototype)) {
    document.addEventListener("click", ev => {
      const b = ev.target.closest("button[commandfor]");
      if (!b || b.disabled) return;
      const d = document.getElementById(b.getAttribute("commandfor"));
      const c = b.getAttribute("command");
      if (c === "show-modal") d.showModal(); else if (c === "close") d.close();
    });
  }

  const toast = msg => {
    const t = $(".toast"); if (!t) return;
    t.textContent = msg; t.hidden = false;
    clearTimeout(t._h); t._h = setTimeout(() => { t.hidden = true; }, 6000);
  };
  $$("dialog.dlg").forEach(d => d.addEventListener("close", () => {
    if (d.returnValue === "confirm") toast(d.dataset.result);
    d.returnValue = "";
    const f = $("form", d); if (f) f.reset();
    $$("[data-counter]", d).forEach(c => { document.getElementById(c.dataset.counter).textContent = "0 / 256"; });
  }));
  document.addEventListener("click", ev => {
    const b = ev.target.closest("[data-reg]");
    if (b) $$('[data-fill="reg"]').forEach(n => { n.textContent = b.dataset.reg; });
  });
  $$("[data-counter]").forEach(t => t.addEventListener("input", () => {
    document.getElementById(t.dataset.counter).textContent = `${t.value.length} / 256`;
  }));

  // Copy buttons.
  document.addEventListener("click", async ev => {
    const b = ev.target.closest("[data-copy]"); if (!b) return;
    try { await navigator.clipboard.writeText(b.dataset.copy); toast("Copied " + b.dataset.copy); } catch (_) { toast("Copy is not allowed here"); }
  });

  // Live refresh: htmx would poll every 2 s; here the age ticks and the queue grows.
  let paused = false, age = 2;
  $$("[data-live-toggle]").forEach(b => b.addEventListener("click", () => {
    paused = !paused;
    $$("[data-live-toggle]").forEach(x => { x.setAttribute("aria-pressed", String(paused)); $("span", x).textContent = paused ? "Resume" : "Pause"; });
    $$("[data-live]").forEach(l => l.classList.toggle("is-paused", paused));
  }));
  if ($("[data-live]") || $("[data-tick]")) setInterval(() => {
    if (paused) return;
    age = age >= 2 ? 0 : age + 1;
    $$("[data-live-age]").forEach(n => { n.textContent = `${age} s`; });
    if (age === 0) $$("[data-tick]").forEach(n => {
      const v = Number(n.dataset.value) + Number(n.dataset.tick);
      n.dataset.value = v; n.textContent = v;
    });
  }, 1000);

  // Payload reveal (admin, audited).
  $$("[data-reveal-btn]").forEach(b => b.addEventListener("click", () => {
    const out = $(`[data-reveal-out="${b.dataset.revealBtn}"]`); out.hidden = false; out.focus();
    toast(`Revealed the ${b.dataset.revealBtn}; recorded as payload.viewed.`);
  }));

  // Dedup lookup: show the loading state the htmx indicator would.
  $$("form[data-dedup]").forEach(f => f.addEventListener("submit", ev => {
    ev.preventDefault();
    const l = $("[data-dedup-loading]"), r = $("[data-dedup-result]");
    l.hidden = false; r.hidden = true;
    setTimeout(() => { l.hidden = true; r.hidden = false; }, 900);
  }));

  // Keyboard: "/" focuses the filter; palettes and shortcuts where a prototype has them.
  const typing = el => el && (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName));
  const palette = $("#palette");
  let pending = null;
  document.addEventListener("keydown", ev => {
    if (palette && (ev.key === "k" && (ev.metaKey || ev.ctrlKey))) { ev.preventDefault(); palette.showModal(); return; }
    if (typing(document.activeElement) || ev.metaKey || ev.ctrlKey || ev.altKey) return;
    if (ev.key === "/") { const f = $("[data-slash-focus]"); if (f) { ev.preventDefault(); f.focus(); } return; }
    if (palette && ev.key === ":") { ev.preventDefault(); palette.showModal(); return; }
    const help = $("#help"); if (help && ev.key === "?") { help.showModal(); return; }
    if (document.body.dataset.shortcuts === "on") {
      if (pending === "g") {
        const link = $(`[data-key="${ev.key}"]`); pending = null;
        if (link) { ev.preventDefault(); location.href = link.getAttribute("href"); }
        return;
      }
      if (ev.key === "g") { pending = "g"; setTimeout(() => { pending = null; }, 1200); return; }
      if (ev.key === "j" || ev.key === "k") {
        const rows = $$("table.tbl tbody tr:not(.row-group)"); if (!rows.length) return;
        const i = rows.findIndex(r => r.classList.contains("is-cursor"));
        const n = Math.max(0, Math.min(rows.length - 1, i + (ev.key === "j" ? 1 : -1)));
        rows.forEach(r => r.classList.remove("is-cursor")); rows[n].classList.add("is-cursor");
        const a = $("a", rows[n]); (a || rows[n]).scrollIntoView({ block: "nearest" });
        return;
      }
      if (ev.key === "Enter") { const r = $("tr.is-cursor a"); if (r) r.click(); }
    }
  });
  if (palette) {
    const input = $("input", palette), items = $$("li", palette);
    const filter = () => {
      const q = input.value.trim().toLowerCase(); let first = true;
      items.forEach(li => { const show = li.textContent.toLowerCase().includes(q); li.hidden = !show; li.classList.toggle("is-first", show && first); if (show) first = false; });
    };
    input.addEventListener("input", filter);
    input.addEventListener("keydown", ev => { if (ev.key === "Enter") { const a = $("li.is-first a", palette); if (a) { ev.preventDefault(); location.href = a.getAttribute("href"); } } });
    palette.addEventListener("close", () => { input.value = ""; filter(); });
    filter();
  }

  // Collapsible side rail where a prototype has one.
  $$("[data-rail-toggle]").forEach(b => {
    const set = c => { document.body.classList.toggle("rail-collapsed", c); b.setAttribute("aria-expanded", String(!c)); };
    try { set(localStorage.getItem("ostrel-proto-rail") === "collapsed"); } catch (_) {}
    b.addEventListener("click", () => { const c = !document.body.classList.contains("rail-collapsed"); set(c); store("ostrel-proto-rail", c ? "collapsed" : null); });
  });
})();

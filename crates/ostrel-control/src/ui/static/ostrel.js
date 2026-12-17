(() => {
  const $ = (selector, root = document) => root.querySelector(selector);
  const $$ = (selector, root = document) => [...root.querySelectorAll(selector)];
  const store = (key, value) => {
    try {
      if (value === null) localStorage.removeItem(key);
      else localStorage.setItem(key, value);
    } catch (_) {
      /* a browser that keeps nothing keeps the system theme */
    }
  };
  const read = key => {
    try {
      return localStorage.getItem(key);
    } catch (_) {
      return null;
    }
  };

  // What went wrong in the page, which the browser tests read: a script error, a rejected promise or a
  // violation of the content security policy.
  const problems = (window.__ostrelProblems = []);
  window.addEventListener("error", event => problems.push(`error: ${event.message}`));
  window.addEventListener("unhandledrejection", event => problems.push(`rejection: ${event.reason}`));
  document.addEventListener("securitypolicyviolation", event =>
    problems.push(`csp: ${event.violatedDirective} ${event.blockedURI}`),
  );

  const meta = $('meta[name="color-scheme"]');
  const saved = read("ostrel-scheme");
  if (meta && (saved === "light" || saved === "dark")) meta.content = saved;

  let paused = false;
  let age = 0;

  document.addEventListener("DOMContentLoaded", () => {
    const systemDark = matchMedia("(prefers-color-scheme: dark)");
    const shown = () =>
      meta.content === "light dark" ? (systemDark.matches ? "dark" : "light") : meta.content;
    const syncTheme = () =>
      $$("[data-theme-toggle]").forEach(button => {
        const next = shown() === "dark" ? "light" : "dark";
        button.setAttribute("aria-label", `Switch to ${next} theme`);
        button.dataset.shown = shown();
      });
    $$("[data-theme-toggle]").forEach(button =>
      button.addEventListener("click", () => {
        const target = shown() === "dark" ? "light" : "dark";
        const system = systemDark.matches ? "dark" : "light";
        meta.content = target === system ? "light dark" : target;
        store("ostrel-scheme", target === system ? null : target);
        syncTheme();
      }),
    );
    systemDark.addEventListener("change", syncTheme);
    syncTheme();

    $$("[data-rail-toggle]").forEach(button => {
      const set = collapsed => {
        document.body.classList.toggle("rail-collapsed", collapsed);
        button.setAttribute("aria-expanded", String(!collapsed));
      };
      set(read("ostrel-rail") === "collapsed");
      button.addEventListener("click", () => {
        const collapsed = !document.body.classList.contains("rail-collapsed");
        set(collapsed);
        store("ostrel-rail", collapsed ? "collapsed" : null);
      });
    });

    setInterval(() => {
      if (paused || document.hidden) return;
      age += 1;
      $$("[data-live-age]").forEach(node => {
        node.textContent = `${age} s`;
      });
    }, 1000);
  });

  // Dialogs: the browser's invoker commands where it has them, and the same two commands where it has not.
  document.addEventListener("click", event => {
    const button = event.target.closest("button[commandfor]");
    if (!button || button.disabled) return;
    if ("commandForElement" in HTMLButtonElement.prototype) return;
    const dialog = document.getElementById(button.getAttribute("commandfor"));
    const command = button.getAttribute("command");
    if (!dialog) return;
    if (command === "show-modal") dialog.showModal();
    else if (command === "close") dialog.close();
  });

  // The registration a removal dialog names, which the row that opened it says.
  document.addEventListener("click", event => {
    const button = event.target.closest("[data-remove]");
    if (!button || button.disabled) return;
    const form = $("[data-remove-form]");
    if (!form) return;
    form.setAttribute("hx-post", `/ui/registrations/${encodeURIComponent(button.dataset.remove)}/remove`);
    const name = $("[data-remove-name]", form.closest("dialog"));
    if (name) name.textContent = button.dataset.removeLabel;
    const result = $("#remove-result");
    if (result) result.textContent = "";
    if (window.htmx) window.htmx.process(form);
  });

  document.addEventListener("click", async event => {
    const button = event.target.closest("[data-copy]");
    if (!button) return;
    try {
      await navigator.clipboard.writeText(button.dataset.copy);
    } catch (_) {
      /* a page that may not write to the clipboard says nothing */
    }
  });

  // Polling pauses while the tab is hidden or the person pressed Pause.
  document.addEventListener("htmx:beforeRequest", event => {
    const element = event.detail.elt;
    if (element && element.hasAttribute("hx-trigger") && (document.hidden || paused)) {
      event.preventDefault();
    }
  });
  document.addEventListener("htmx:afterSwap", () => {
    age = 0;
    $$("[data-live-age]").forEach(node => {
      node.textContent = "0 s";
    });
    $$("[data-live-toggle]").forEach(button => {
      button.setAttribute("aria-pressed", String(paused));
      const label = $("span", button);
      if (label) label.textContent = paused ? "Resume" : "Pause";
    });
  });
  document.addEventListener("click", event => {
    const toggle = event.target.closest("[data-live-toggle]");
    if (!toggle) return;
    paused = !paused;
    toggle.setAttribute("aria-pressed", String(paused));
    const label = $("span", toggle);
    if (label) label.textContent = paused ? "Resume" : "Pause";
    const live = toggle.closest("[data-live]");
    if (live) live.classList.toggle("is-paused", paused);
  });

  // The answer of an action is shown in place whether it is a success or a problem.
  document.addEventListener("htmx:beforeSwap", event => {
    const status = event.detail.xhr.status;
    if (status >= 400 && event.detail.target.closest("dialog, #reveal-out, #check-result")) {
      event.detail.shouldSwap = true;
      event.detail.isError = false;
    }
  });
})();

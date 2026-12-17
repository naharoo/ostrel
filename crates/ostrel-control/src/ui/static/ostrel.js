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

  const meta = $('meta[name="color-scheme"]');
  const saved = read("ostrel-scheme");
  if (meta && (saved === "light" || saved === "dark")) meta.content = saved;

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
  });
})();

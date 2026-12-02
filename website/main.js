// YTDugem landing page: small progressive enhancements. The page works without this file.
(() => {
  const one = (s, r = document) => r.querySelector(s);
  const all = (s, r = document) => Array.from(r.querySelectorAll(s));

  // Sticky nav gains a background once the page scrolls.
  const nav = one("[data-nav]");
  const onScroll = () => nav.classList.toggle("is-scrolled", window.scrollY > 8);
  onScroll();
  window.addEventListener("scroll", onScroll, { passive: true });

  // Reveal on scroll, staggered among siblings that enter together.
  const revealables = all("[data-reveal]");
  if ("IntersectionObserver" in window) {
    const io = new IntersectionObserver(
      (entries) => {
        entries
          .filter((e) => e.isIntersecting)
          .forEach((e, i) => {
            e.target.style.setProperty("--d", `${Math.min(i, 5) * 60}ms`);
            e.target.classList.add("is-in");
            io.unobserve(e.target);
          });
      },
      { rootMargin: "0px 0px -8% 0px", threshold: 0.08 }
    );
    revealables.forEach((el) => io.observe(el));
  } else {
    revealables.forEach((el) => el.classList.add("is-in"));
  }

  // Latest release version from GitHub; the page reads fine if this fails.
  fetch("https://api.github.com/repos/TazakiN/YTDugem/releases/latest", { headers: { Accept: "application/vnd.github+json" } })
    .then((r) => (r.ok ? r.json() : Promise.reject(r.status)))
    .then((rel) => {
      const tag = String(rel.tag_name || "").replace(/^v/, "");
      if (!/^[\w.-]{1,32}$/.test(tag)) return;
      all("[data-version]").forEach((el) => (el.textContent = `v${tag} is out`));
      const date = rel.published_at
        ? new Date(rel.published_at).toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" })
        : "";
      all("[data-version-line]").forEach((el) => (el.textContent = `Version ${tag}${date ? `, released ${date}` : ""}`));
    })
    .catch(() => {});

  // Image stacks: theme preview and screenshot tour.
  const show = (imgs, attr, key) => imgs.forEach((img) => img.classList.toggle("is-active", img.getAttribute(attr) === key));

  const themeBtns = all("[data-theme-btn]");
  const themeImgs = all("[data-theme-img]");
  themeBtns.forEach((btn) =>
    btn.addEventListener("click", () => {
      themeBtns.forEach((b) => b.setAttribute("aria-pressed", String(b === btn)));
      show(themeImgs, "data-theme-img", btn.dataset.themeBtn);
    })
  );

  const tabs = all("[role=tab][data-shot]");
  const shots = all("[data-shot-img]");
  const panel = one("#tour-panel");
  const select = (tab, focus) => {
    tabs.forEach((t) => {
      const on = t === tab;
      t.setAttribute("aria-selected", String(on));
      t.tabIndex = on ? 0 : -1;
    });
    panel.setAttribute("aria-labelledby", tab.id);
    show(shots, "data-shot-img", tab.dataset.shot);
    if (focus) {
      tab.focus();
      tab.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
  };
  tabs.forEach((tab, i) => {
    tab.addEventListener("click", () => select(tab, false));
    tab.addEventListener("keydown", (e) => {
      const step = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
      if (step) {
        e.preventDefault();
        select(tabs[(i + step + tabs.length) % tabs.length], true);
      } else if (e.key === "Home" || e.key === "End") {
        e.preventDefault();
        select(tabs[e.key === "Home" ? 0 : tabs.length - 1], true);
      }
    });
  });

  // Shortcuts: light up the matching row while the key is held.
  const keyRow = (e) => {
    if (e.key === " ") return "space";
    if (e.altKey && (e.key === "ArrowLeft" || e.key === "ArrowRight")) return "arrows";
    if (e.key === "F11") return "f11";
    if (e.key === "Escape") return "esc";
    const k = e.key.toLowerCase();
    if (e.ctrlKey || e.metaKey) return { f: "f", k: "k", ",": "comma" }[k] || null;
    if (k === "l" || k === "q") return "lq";
    return null;
  };
  const rows = new Map(all("[data-key]").map((li) => [li.dataset.key, li]));
  const keysSection = one("#shortcuts");
  let keysVisible = false;
  if ("IntersectionObserver" in window) {
    new IntersectionObserver(([e]) => (keysVisible = e.isIntersecting), { threshold: 0.3 }).observe(keysSection);
  }
  const typing = (t) => t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName));
  document.addEventListener("keydown", (e) => {
    if (!keysVisible || typing(e.target)) return;
    const li = rows.get(keyRow(e));
    if (!li) return;
    // Only swallow keys that would otherwise scroll or open browser UI while the demo is on screen.
    if (e.key === " " || (e.ctrlKey && /^[fk,]$/i.test(e.key))) {
      if (!(e.target instanceof HTMLButtonElement) && !(e.target instanceof HTMLAnchorElement)) e.preventDefault();
    }
    li.classList.add("is-hit");
    clearTimeout(li._t);
    li._t = setTimeout(() => li.classList.remove("is-hit"), 600);
  });

  // Copy button for the build commands.
  all("[data-copy]").forEach((btn) =>
    btn.addEventListener("click", async () => {
      try {
        await navigator.clipboard.writeText(btn.dataset.copy);
        btn.textContent = "Copied";
        btn.classList.add("is-done");
      } catch {
        btn.textContent = "Press Ctrl+C";
      }
      clearTimeout(btn._t);
      btn._t = setTimeout(() => {
        btn.textContent = "Copy";
        btn.classList.remove("is-done");
      }, 1600);
    })
  );
})();

// Picks light or dark before the page is drawn, so it does not flash. The choice is kept in this browser
// only. With none, it follows the computer. The same as Jackfield VSC.
(() => {
  const root = document.documentElement;
  const system = matchMedia("(prefers-color-scheme: dark)");
  const saved = () => { try { return localStorage.getItem("theme") } catch { return null } };
  const pick = () => {
    const s = saved();
    root.dataset.theme = s === "light" || s === "dark" ? s : system.matches ? "dark" : "light";
  };
  pick();
  system.addEventListener("change", pick);
  addEventListener("DOMContentLoaded", () => {
    document.getElementById("theme").onclick = () => {
      const next = root.dataset.theme === "dark" ? "light" : "dark";
      try { localStorage.setItem("theme", next) } catch {}
      root.dataset.theme = next;
    };
  });
})();

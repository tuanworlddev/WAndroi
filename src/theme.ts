/** Apply the theme setting by toggling the `dark` class on <html>. */
export function applyTheme(theme: string) {
  const dark =
    theme === "dark" ||
    (theme !== "light" &&
      window.matchMedia("(prefers-color-scheme: dark)").matches);
  document.documentElement.classList.toggle("dark", dark);
}

/** Follow OS theme changes while the setting is "system". */
export function watchSystemTheme(getTheme: () => string) {
  const mq = window.matchMedia("(prefers-color-scheme: dark)");
  const listener = () => {
    if ((getTheme() || "system") === "system") applyTheme("system");
  };
  mq.addEventListener("change", listener);
  return () => mq.removeEventListener("change", listener);
}

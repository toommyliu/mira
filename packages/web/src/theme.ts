export const THEMES = ["system", "light", "dark"] as const;

export type Theme = (typeof THEMES)[number];

const THEME = "mira.theme";

const themeOf = (value: string | null | undefined): Theme =>
  THEMES.find((theme) => theme === value) ?? "system";

export const shownTheme = () => themeOf(document.documentElement.dataset.theme);

export function savedTheme(): Theme {
  try {
    return themeOf(localStorage.getItem(THEME));
  } catch {
    return "system";
  }
}

export function showTheme(theme: Theme): void {
  const root = document.documentElement;
  if (theme === "system") delete root.dataset.theme;
  else root.dataset.theme = theme;
  for (const meta of document.querySelectorAll<HTMLMetaElement>("meta[data-scheme]")) {
    const { scheme } = meta.dataset;
    const forced = theme === scheme ? "all" : "not all";
    meta.setAttribute("media", theme === "system" ? `(prefers-color-scheme: ${scheme})` : forced);
  }
}

export function chooseTheme(theme: Theme): void {
  showTheme(theme);
  if (theme === "system") localStorage.removeItem(THEME);
  else localStorage.setItem(THEME, theme);
}

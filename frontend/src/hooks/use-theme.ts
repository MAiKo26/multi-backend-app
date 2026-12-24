import {useEffect, useState, useSyncExternalStore} from "react";

type Theme = "light" | "dark" | "system";

const systemThemeQuery = "(prefers-color-scheme: dark)";

function subscribeToSystemTheme(callback: () => void) {
  const query = window.matchMedia(systemThemeQuery);
  query.addEventListener("change", callback);
  return () => query.removeEventListener("change", callback);
}

function isSystemDark() {
  return window.matchMedia(systemThemeQuery).matches;
}

export const useTheme = () => {
  const [theme, setTheme] = useState<Theme>(() => {
    const savedTheme = localStorage.getItem("theme") as Theme | null;
    return savedTheme || "system";
  });
  const systemDark = useSyncExternalStore(subscribeToSystemTheme, isSystemDark);
  const resolvedTheme = theme === "system" ? (systemDark ? "dark" : "light") : theme;

  useEffect(() => {
    localStorage.setItem("theme", theme);
    document.documentElement.classList.toggle("dark", resolvedTheme === "dark");
  }, [theme, resolvedTheme]);

  return {theme, setTheme, resolvedTheme};
};

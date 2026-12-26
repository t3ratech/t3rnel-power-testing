import { useCallback, useState } from "react";

export type ThemePref = "auto" | "light" | "dark";
const KEY = "t3-theme";

function read(): ThemePref {
  try {
    const v = localStorage.getItem(KEY);
    return v === "light" || v === "dark" ? v : "auto";
  } catch {
    return "auto";
  }
}

function apply(pref: ThemePref) {
  const root = document.documentElement;
  root.classList.remove("t3-dark", "t3-light");
  if (pref === "dark") root.classList.add("t3-dark");
  if (pref === "light") root.classList.add("t3-light");
}

export function useTheme(): [ThemePref, (p: ThemePref) => void] {
  const [pref, setPref] = useState<ThemePref>(read);
  const set = useCallback((p: ThemePref) => {
    setPref(p);
    try {
      if (p === "auto") localStorage.removeItem(KEY);
      else localStorage.setItem(KEY, p);
    } catch {
      /* storage unavailable: theme still applies for this session */
    }
    apply(p);
  }, []);
  return [pref, set];
}

import { create } from "zustand";
import { persist } from "zustand/middleware";
import type { Locale } from "../i18n/catalog";
type Language = Locale | "system";
type Theme = "system" | "dark" | "light";
interface Preferences {
  language: Language;
  theme: Theme;
  setLanguage: (value: Language) => void;
  setTheme: (value: Theme) => void;
}
export const usePreferences = create<Preferences>()(
  persist(
    (set) => ({
      language: "system",
      theme: "dark",
      setLanguage: (language) => set({ language }),
      setTheme: (theme) => set({ theme }),
    }),
    { name: "aurelix-preferences" },
  ),
);
export function useLocale(): Locale {
  const language = usePreferences((s) => s.language);
  return language === "system"
    ? navigator.language.startsWith("zh")
      ? "zh-Hans"
      : "en"
    : language;
}

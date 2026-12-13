import { defineStore } from "pinia";
import { ref } from "vue";

export type ThemePreference = "system" | "light" | "dark";

const STORAGE_KEY = "mise-desktop:theme";

function resolveSystemTheme(): Exclude<ThemePreference, "system"> {
  return window.matchMedia("(prefers-color-scheme: dark)").matches
    ? "dark"
    : "light";
}

export const useThemeStore = defineStore("theme", () => {
  const preference = ref<ThemePreference>(
    (localStorage.getItem(STORAGE_KEY) as ThemePreference | null) ?? "system",
  );
  const resolved = ref<Exclude<ThemePreference, "system">>(
    preference.value === "system" ? resolveSystemTheme() : preference.value,
  );

  function apply() {
    resolved.value =
      preference.value === "system" ? resolveSystemTheme() : preference.value;
    document.documentElement.classList.toggle("dark", resolved.value === "dark");
  }

  function init() {
    apply();
    window
      .matchMedia("(prefers-color-scheme: dark)")
      .addEventListener("change", () => {
        if (preference.value === "system") {
          apply();
        }
      });
  }

  function set(next: ThemePreference) {
    preference.value = next;
    localStorage.setItem(STORAGE_KEY, next);
    apply();
  }

  return { preference, resolved, init, set };
});

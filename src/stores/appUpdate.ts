import { defineStore } from "pinia";
import { ref } from "vue";
import { check as checkForAppUpdate, type Update } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";

export type AppUpdatePhase =
  "idle" | "checking" | "available" | "downloading" | "ready" | "uptodate" | "failed";

async function restart(): Promise<void> {
  await relaunch();
}

/** 应用自更新(tauri-plugin-updater)。 */
export const useAppUpdateStore = defineStore("appUpdate", () => {
  const phase = ref<AppUpdatePhase>("idle");
  const version = ref<string | null>(null);
  const notes = ref<string | null>(null);
  const downloadedBytes = ref(0);
  const totalBytes = ref(0);
  const message = ref<string | null>(null);

  let pending: Update | null = null;

  function reset() {
    phase.value = "idle";
    version.value = null;
    notes.value = null;
    downloadedBytes.value = 0;
    totalBytes.value = 0;
    message.value = null;
    pending = null;
  }

  async function check(): Promise<boolean> {
    if (phase.value === "checking" || phase.value === "downloading") return false;
    phase.value = "checking";
    message.value = null;
    try {
      const update: Update | null = await checkForAppUpdate();
      if (!update) {
        phase.value = "uptodate";
        return false;
      }
      pending = update;
      version.value = update.version;
      notes.value = update.body ?? null;
      phase.value = "available";
      return true;
    } catch (error) {
      phase.value = "failed";
      message.value = error instanceof Error ? error.message : String(error);
      return false;
    }
  }

  async function downloadAndInstall(): Promise<void> {
    if (!pending) return;
    phase.value = "downloading";
    try {
      let notifiedStart = false;
      await pending.downloadAndInstall((event) => {
        if (event.event === "Started") {
          notifiedStart = true;
          totalBytes.value = event.data.contentLength ?? 0;
          downloadedBytes.value = 0;
        } else if (event.event === "Progress") {
          downloadedBytes.value += event.data.chunkLength;
        } else if (event.event === "Finished") {
          phase.value = "ready";
        }
      });
      if (!notifiedStart) {
        phase.value = "ready";
      }
    } catch (error) {
      phase.value = "failed";
      message.value = error instanceof Error ? error.message : String(error);
    }
  }

  return {
    phase,
    version,
    notes,
    downloadedBytes,
    totalBytes,
    message,
    reset,
    check,
    downloadAndInstall,
    restart,
  };
});

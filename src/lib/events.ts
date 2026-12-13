/** Tauri event names emitted by the Rust side (commands + config watcher). */
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { MiseActionProgressEvent } from "./mise";

export const CONFIG_CHANGED_EVENT = "mise-config-changed";
export const ACTION_PROGRESS_EVENT = "mise-action-progress";

export async function onConfigChanged(handler: () => void): Promise<UnlistenFn> {
  return listen(CONFIG_CHANGED_EVENT, handler);
}

export async function onActionProgress(
  handler: (event: MiseActionProgressEvent) => void,
): Promise<UnlistenFn> {
  return listen<MiseActionProgressEvent>(ACTION_PROGRESS_EVENT, (event) => handler(event.payload));
}

import { invoke } from "@tauri-apps/api/core";

export interface MiseVersionInfo {
  raw: string;
  exitCode: number;
}

export async function fetchMiseVersion(): Promise<MiseVersionInfo> {
  return invoke<MiseVersionInfo>("mise_version");
}

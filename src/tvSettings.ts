import { invoke } from "./diagnostics";

export type TvApp = { packageName: string; label: string };
export type TvSettings = {
  tv: boolean;
  mode: "auto" | "on" | "off";
  startPage: "app" | "yangshipin" | "browser" | "camera";
  boot: boolean;
  home: boolean;
  selected: boolean;
  unsupported: boolean;
  device?: string;
  xiaomi?: boolean;
  wake?: boolean;
  liveRecovery?: boolean;
  liveAccess?: boolean;
  accessibilityOn?: boolean;
  liveBound?: boolean;
  delay?: number;
  launch?: "boot" | "home" | "manual" | "wake";
  homeMismatch?: boolean;
  backgroundRestricted?: boolean;
  bootPermission?: boolean;
  network?: boolean;
  events?: string[];
  apps?: TvApp[];
};

export function updateTvSettings(action: string) {
  return invoke<TvSettings>("tv_startup", { action });
}

export function readTvSettings() {
  return updateTvSettings("status");
}

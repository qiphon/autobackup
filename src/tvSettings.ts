import { invoke } from "./diagnostics";

export type TvApp = { packageName: string; label: string };
export type TvSettings = {
  tv: boolean;
  mode: "auto" | "on" | "off";
  startPage: "app" | "yangshipin" | "browser";
  boot: boolean;
  home: boolean;
  selected: boolean;
  unsupported: boolean;
  apps?: TvApp[];
};

export function updateTvSettings(action: string) {
  return invoke<TvSettings>("tv_startup", { action });
}

export function readTvSettings() {
  return updateTvSettings("status");
}

import { invoke, record } from "./diagnostics";
import { enableTvNavigation } from "./tvNavigation";
import "./theme.css";
import { createApp } from "vue";
import { onBackButtonPress } from "@tauri-apps/api/app";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App.vue";
import ScreenCast from "./ScreenCast.vue";

record("startup");
window.addEventListener("error", () => record("frontend", "error"));
window.addEventListener("unhandledrejection", () => record("frontend", "error"));
const viewer = "__TAURI_INTERNALS__" in window && getCurrentWindow().label.startsWith("cast-viewer-");
if (viewer) {
  createApp(ScreenCast, { standalone: true, peers: [] }).mount("#app");
} else {
  // With native drag/drop disabled, keep files dropped outside a receiver
  // from replacing the application document.
  const preventFileNavigation = (event: DragEvent) => {
    if (event.dataTransfer?.types.includes("Files")) event.preventDefault();
  };
  window.addEventListener("dragover", preventFileNavigation);
  window.addEventListener("drop", preventFileNavigation);
  createApp(App).mount("#app");
}

if (!viewer && /Android TV|GoogleTV|SmartTV/i.test(navigator.userAgent)) enableTvNavigation();
if (!viewer && "__TAURI_INTERNALS__" in window) {
  void invoke<boolean>("television_mode").catch(() => false).then(tv => {
    if (tv) enableTvNavigation();
  });
  const requestExit = () => window.dispatchEvent(new Event("autobackup-exit"));
  void onBackButtonPress(() => {
    if (window.dispatchEvent(new Event("autobackup-back", { cancelable: true }))) requestExit();
  }).catch(() => console.warn("当前平台未启用系统返回键"));
  void getCurrentWindow().onCloseRequested(event => {
    event.preventDefault();
    requestExit();
  });
}

import { enableTvNavigation } from "./tvNavigation";
import { invoke, record } from "./diagnostics";
import "./theme.css";
import { createApp } from "vue";
import { onBackButtonPress } from "@tauri-apps/api/app";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App.vue";
import EdgeWindow from "./EdgeWindow.vue";

record("startup");
window.addEventListener("error", () => record("frontend", "error"));
window.addEventListener("unhandledrejection", () => record("frontend", "error"));
const edge = "__TAURI_INTERNALS__" in window && getCurrentWindow().label === "input-edge";
createApp(edge ? EdgeWindow : App).mount("#app");

if (!edge && "__TAURI_INTERNALS__" in window) {
  void invoke<boolean>("television_mode").catch(() => false).then(tv => {
    if (tv || /Android TV|GoogleTV|SmartTV/i.test(navigator.userAgent)) enableTvNavigation();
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

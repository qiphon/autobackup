import type { ComputedRef, InjectionKey, Ref } from "vue";
import { invalidName } from "./driveFiles";

export const cameraCloudKey: InjectionKey<{
  connected: ComputedRef<boolean>;
  backupFolder: Ref<string>;
  openReplay: (folder: string) => void;
}> = Symbol("cameraCloud");

const key = "autobackup.camera.recording-folder";

export function validCameraFolder(folder: string): boolean {
  return new TextEncoder().encode(folder).length <= 768 &&
    folder.split("/").every(part => !invalidName(part));
}

export function readCameraFolder(base: string): string {
  try {
    const folder = localStorage.getItem(key);
    if (folder && validCameraFolder(folder)) return folder;
  } catch { /* The drive can still be used without local preferences. */ }
  const fallback = base + "/摄像头";
  return validCameraFolder(fallback) ? fallback : "AutoBackup/摄像头";
}

export function saveCameraFolder(folder: string): void {
  if (!validCameraFolder(folder)) return;
  try { localStorage.setItem(key, folder); } catch { /* Keep using the entered path. */ }
}

export function clearCameraFolder(): void {
  try { localStorage.removeItem(key); } catch { /* Storage may be unavailable. */ }
}

// Use the whole wall for numbering, including cameras still waiting for a frame.
// The replay filter groups by the camera label in the MP4 filename.
export function recordingLabels(names: string[]): string[] {
  const safe = names.map(name => {
    if (/[\\/:*?"<>|@=%]|\d+\.\d+\.\d+\.\d+/.test(name)) return "";
    return Array.from(name.replace(/[^\p{L}\p{N} _-]/gu, "")).slice(0, 48).join("").replace(/^[ _-]+|[ _-]+$/g, "");
  });
  return safe.map((label,index) => {
    if (!label) return "画面" + (index + 1);
    if (label === "ONVIF 摄像头" || safe.indexOf(label) !== safe.lastIndexOf(label))
      return "画面" + (index + 1) + " " + label;
    return label;
  });
}

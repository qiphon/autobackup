import { ref } from "vue";
import { child, type DriveChange } from "./driveFiles";

const key = "autobackup.drive.favorites";

// Keep the original directory string, including spaces and literal URL characters.
// The same path rules are checked again by the drive API.
function isFolder(path: unknown): path is string {
  return typeof path === "string" && path.startsWith("/") && !/[\\\x00-\x1f\x7f-\x9f]/.test(path)
    && path.slice(1).split("/").every(part => part && part !== "." && part !== "..");
}

function readFavorites(): string[] {
  try {
    const saved = JSON.parse(localStorage.getItem(key) ?? "[]");
    if (Array.isArray(saved)) return [...new Set(saved.filter(isFolder))];
  } catch { /* A damaged preference must not block browsing. */ }
  return [];
}

export function clearDriveFavorites() {
  try { localStorage.removeItem(key); } catch { /* Storage may be unavailable. */ }
}

export function useDriveFavorites(enabled: boolean) {
  const favorites = ref(new Set(enabled ? readFavorites() : []));
  const storageNotice = ref("");

  function save(paths: string[]) {
    favorites.value = new Set(paths);
    try {
      if (favorites.value.size) localStorage.setItem(key, JSON.stringify([...favorites.value]));
      else localStorage.removeItem(key);
      storageNotice.value = "";
    } catch {
      storageNotice.value = "无法保存到本机，本次收藏更改仅在当前页面有效。";
    }
  }

  function toggle(path: string) {
    if (!enabled || !isFolder(path)) return;
    const paths = [...favorites.value];
    save(favorites.value.has(path) ? paths.filter(item => item !== path) : [path, ...paths]);
  }

  // Only follow confirmed folder operations. A partial listing is never evidence
  // that a favorite was deleted, and copying should not create a second shortcut.
  function follow(directory: string, change: DriveChange) {
    if (change.action === "mkdir" || change.action === "copy" || !change.file.folder) return;
    const source = child(directory, change.file.name);
    const target = change.action === "rename" ? child(directory, change.newName)
      : change.action === "move" ? child(change.destination, change.file.name) : null;
    const paths = [...favorites.value];
    const affected = (path: string) => path === source || path.startsWith(source + "/");
    if (paths.some(affected)) {
      save(paths.flatMap(path => !affected(path) ? [path] : target ? [target + path.slice(source.length)] : []));
    }
  }

  return { favorites, storageNotice, toggle, follow };
}

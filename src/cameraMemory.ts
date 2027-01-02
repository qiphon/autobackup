import type { InjectionKey } from "vue";
import { invoke } from "./diagnostics";

export const pageSize = 9;
export type Camera = { name: string; address: string };
type Subnet = { network: string; prefix: number };
export type CameraSession = { id: string; subnet: Subnet };
export type Login = { username: string; password: string; subnet?: Subnet };
export type CameraView = { layout: "list" | "nine" | "featured"; page: number; featured: string[] };
export type Playback = CameraView & { streams: Camera[] };

export type CameraNetwork = {
  interfaces?: { name: string; ip: string }[];
  address?: string;
  network_changed?: boolean;
};

// Keep return intent and interface preferences in this App instance only.
export const cameraTabKey: InjectionKey<{
  source?: "lan" | "360";
  cloudSelection?: string[];
  // Undefined permits the first vault lookup. Null records a consumed return.
  watched?: { addresses: Set<string>; selection: string } | null;
  selection?: string;
  lanSelection?: string;
  liveNetwork?: CameraNetwork;
}> = Symbol("cameraTab");

export function listView(): CameraView {
  return { layout: "list", page: 0, featured: [] };
}

// An offline or stopped channel may move subsequent channels to another page.
// Keep selections by address rather than accidentally promoting a neighbour.
export function cameraView(view: CameraView, cameras: Camera[]): CameraView {
  const pages = Math.ceil(cameras.length / pageSize);
  const page = Math.max(0, Math.min(view.page, pages - 1));
  const selected = new Set(view.featured);
  const featured = Array.from({length: pages}, (_, i) => {
    const group = cameras.slice(i * pageSize, (i + 1) * pageSize);
    return group.find(c => c.address === view.featured[i])?.address
      ?? group.find(c => selected.has(c.address))?.address ?? group[0].address;
  });
  return { layout: view.layout, page, featured };
}

// Serialize updates across unmount/remount. A fast return must see the last
// layout change or stop, even if the platform key store was still busy.
let pending = Promise.resolve();
export async function waitForPlaybackSave() {
  await pending;
}
export async function loadPlayback(localIp: string | undefined) {
  await waitForPlaybackSave();
  return invoke<Playback | null>("camera_memory", {action:"load", localIp:localIp || null});
}

type Update = CameraView & { streams: (Camera & Partial<Login>)[] };

// Bursting first frames or repeated remote presses only need one queued write.
// Fold new logins into that write by exact address, never by display position.
export function createPlaybackSaver() {
  let queued: { localIp?: string; snapshot: Update | null; done: Promise<void> } | undefined;
  return (localIp: string | undefined, snapshot: Update | null) => {
    if (queued && queued.localIp === localIp && queued.snapshot && snapshot) {
      const previous = new Map(queued.snapshot.streams.map(camera => [camera.address, camera]));
      for (const camera of snapshot.streams) {
        const old = previous.get(camera.address);
        if (camera.username === undefined && old?.username !== undefined) {
          camera.username = old.username;
          camera.password = old.password;
          camera.subnet = old.subnet;
        }
      }
      queued.snapshot = snapshot;
      return queued.done;
    }
    const write = {localIp, snapshot, done:pending};
    queued = write;
    write.done = pending.then(() => {
      if (queued === write) queued = undefined;
      return invoke<void>("camera_memory", {
        localIp: localIp || null, ...(write.snapshot ? {action:"save", snapshot:write.snapshot} : {action:"clear"}),
      });
    });
    pending = write.done.catch(() => {});
    return write.done;
  };
}

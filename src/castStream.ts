import { soundControl } from "./castAudio";
import { reactive } from "vue";
import { invoke } from "./diagnostics";

// Include IPC, encoding and network time. A slow read never queues the next one.
export function frameDelay(start: number, budget: number) {
  return Math.max(5, budget - (performance.now() - start));
}

export function castReader(link: string) {
  const sound = reactive(soundControl());
  let after = 0;
  let image = "";
  let closed = false;
  function revoke() {
    if (image.startsWith("blob:")) URL.revokeObjectURL(image);
    image = "";
    after = 0;
  }
  return {
    sound,
    close() { closed = true; sound.close(); revoke(); },
    clear() { sound.close(); revoke(); },
    async read(viewers = 1) {
      const reply = await invoke<ArrayBuffer | number[] | string>("screen_read", after ? { link, after } : { link });
      if (closed) return;
      // Tauri's postMessage fallback serializes raw bytes as a JSON array.
      const frame = Array.isArray(reply) ? Uint8Array.from(reply).buffer : reply;
      if (typeof frame === "string") {
        if (!frame) throw "等待对方投屏…";
        revoke();
        sound.receive(frame);
        image = "data:image/jpeg;base64," + frame;
        return { image, interval: 0 };
      }
      // The trailer is also returned on a live, unchanged frame (no JPEG bytes).
      if (frame.byteLength < 16) throw "投屏数据无效。";
      const size = frame.byteLength - 16;
      const trailer = new DataView(frame, size);
      const seq = trailer.getUint32(0) * 0x100000000 + trailer.getUint32(4);
      if (!Number.isSafeInteger(seq)) throw "投屏数据无效。";
      const age = trailer.getUint32(8);
      const interval = trailer.getUint32(12);
      if (size) {
        const bytes = new Uint8Array(frame, 0, size);
        sound.receive(bytes);
        const url = URL.createObjectURL(new Blob([bytes], { type: "image/jpeg" }));
        revoke();
        image = url;
        after = seq;
      } else if (!image || !after || after !== seq) {
        throw "投屏数据无效。";
      }
      // A static screen still has a valid lease. Avoid a tight retry loop if a
      // busy sender answered without holding the long poll.
      return { image, interval: size ? interval * viewers : Math.min(500, age) };
    },
  };
}

export async function captureJpeg(canvas: HTMLCanvasElement, edge: number, pressure: number, limit = 1_125_000) {
  const preferred = (edge === 960 ? 0.65 : edge === 1440 ? 0.8 : 0.9) - pressure * 0.12;
  for (const q of new Set([Math.max(0.45, preferred), 0.45, 0.2, 0.09])) {
    const blob = await new Promise<Blob | null>(resolve => canvas.toBlob(resolve, "image/jpeg", q));
    if (blob && blob.size <= limit) return new Uint8Array(await blob.arrayBuffer());
  }
  throw "投屏画面过大。";
}

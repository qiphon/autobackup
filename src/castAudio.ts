// Optional ABA1 JPEG segment. Never decode the full base64 image just for audio.
function segment(source: Uint8Array | string) {
  let frame: Uint8Array;
  if (typeof source === "string") {
    if (!source.startsWith("/9j/7")) return;
    try {
      frame = Uint8Array.from(atob(source.slice(0, 10948)), char => char.charCodeAt(0));
    } catch { return; }
  } else frame = source;
  if (frame.length < 17) return;
  const data = new DataView(frame.buffer, frame.byteOffset, frame.length);
  if (data.getUint32(0) !== 0xffd8ffef || data.getUint32(6) !== 0x41424131) return;
  const count = (data.getUint16(4) - 10) / 2;
  if (!Number.isInteger(count) || count < 1 || count > 4096 || frame[14 + 2 * count] !== 0xff) return;
  return { data, end: data.getUint32(10), count };
}

export function castAudio() {
  let context: AudioContext | undefined;
  let cursor: number | undefined;
  let next = 0;
  function close() {
    void context?.close().catch(() => {});
    context = undefined;
    cursor = undefined;
    next = 0;
  }
  return {
    close,
    async enable() {
      const active = context ??= new AudioContext();
      try {
        await active.resume();
        return context === active && active.state === "running";
      } catch {
        if (active === context) close();
        return false;
      }
    },
    // Returning true only advertises a sound switch. Playback requires an
    // explicit action on this viewer, even for a well-formed incoming packet.
    accept(source: Uint8Array | string) {
      const chunk = segment(source);
      if (!chunk) return false;
      if (!context || context.state !== "running") return true;
      const { data, end, count } = chunk;
      const delta = cursor == null ? Math.min(count, 2048) : (end - cursor) >>> 0;
      cursor = end;
      const now = context.currentTime;
      if (!delta || next > now + 0.35) return true;
      const length = Math.min(count, delta);
      try {
        const buffer = context.createBuffer(1, length, 16000);
        const samples = buffer.getChannelData(0);
        for (let i = 0; i < length; i++)
          samples[i] = data.getInt16(14 + 2 * (count - length + i), true) / 32768;
        const node = context.createBufferSource();
        node.buffer = buffer;
        node.connect(context.destination);
        if (next <= now) next = now + 0.045;
        node.start(next);
        next += buffer.duration;
      } catch { /* An interrupted audio device must not interrupt the picture. */ }
      return true;
    }
  };
}

export function soundControl() {
  const player = castAudio();
  let generation = 0;
  return {
    available: false,
    playing: false,
    error: false,
    receive(frame: Uint8Array | string) {
      if (player.accept(frame)) this.available = true;
    },
    async toggle() {
      if (this.playing) {
        this.close();
        this.available = true;
        return;
      }
      const id = ++generation;
      const started = await player.enable().catch(() => false);
      if (generation !== id) return;
      this.playing = started;
      this.error = !started;
    },
    close() {
      generation++;
      player.close();
      this.available = this.playing = this.error = false;
    }
  };
}

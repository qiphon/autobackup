// Shared by the desktop app and the browser room. Never open a microphone.
// APP15 keeps the JPEG decodable by older receivers. Overlap lets a slow
// reader skip pictures without losing the audio in between (up to 256 ms).
export function capturePlayback(stream) {
  if (!stream.getAudioTracks?.().length) return;
  let context;
  try {
    context = new AudioContext({ sampleRate: 16000 });
    if (context.sampleRate !== 16000) throw Error("unsupported sample rate");
    const input = context.createMediaStreamSource(stream);
    const processor = context.createScriptProcessor(512, 1, 1);
    const samples = new Int16Array(4096);
    let end = 0, sent = 0;
    processor.onaudioprocess = event => {
      for (const value of event.inputBuffer.getChannelData(0)) {
        samples[end++ % samples.length] = Math.max(-32768, Math.min(32767, value * 32768));
      }
    };
    // ScriptProcessor runs on older WebViews and produces a silent output.
    input.connect(processor);
    processor.connect(context.destination);
    void context.resume().catch(() => {});
    return {
      attach(jpeg, limit) {
        if (sent === end || jpeg[0] !== 255 || jpeg[1] !== 216) return jpeg;
        const count = Math.min(samples.length, end, Math.floor((limit - jpeg.length - 12) / 2));
        if (count < 1) return jpeg;
        let silent = true;
        for (let i = Math.max(sent, end - count); i < end; i++) {
          if (samples[i % samples.length]) { silent = false; break; }
        }
        sent = end;
        if (silent) return jpeg;
        const bytes = new Uint8Array(jpeg.length + 12 + count * 2);
        const data = new DataView(bytes.buffer);
        bytes.set([255, 216, 255, 239, 0, 0, 65, 66, 65, 49]);
        data.setUint16(4, 10 + count * 2);
        data.setUint32(10, end);
        for (let i = 0; i < count; i++)
          data.setInt16(14 + i * 2, samples[(end - count + i) % samples.length], true);
        bytes.set(jpeg.subarray(2), 14 + count * 2);
        return bytes;
      },
      close() {
        processor.onaudioprocess = null;
        input.disconnect();
        processor.disconnect();
        void context.close().catch(() => {});
      },
    };
  } catch {
    void context?.close().catch(() => {});
  }
}

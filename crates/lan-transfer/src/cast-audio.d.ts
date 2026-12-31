export function capturePlayback(stream: MediaStream): {
  attach(jpeg: Uint8Array, limit: number): Uint8Array;
  close(): void;
} | undefined;

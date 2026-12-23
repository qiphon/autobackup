import { ref, watch, type Ref } from "vue";
import { invoke } from "./diagnostics";

export function useSharedInput(selected: Ref<string>, platform: Ref<string>, stop: (msg:string)=>void) {
  const keyboard = ref(false);
  const clips = ref(false);
  const clipError = ref("");
  let timer: ReturnType<typeof setTimeout>;
  let generation = 0;
  const starting = ref(false);
  const strokes: { key: string; primary: boolean; shift: boolean; alt: boolean; ctrl: boolean }[] = [];
  function endClips() {
    generation++;
    clearTimeout(timer);
    if (clips.value) void invoke("clip_lease", { stop: true }).catch(() => {});
    clips.value = false;
  }
  function reset() {
    endClips();
    keyboard.value = false;
    strokes.length = 0;
  }
  watch(selected, () => { reset(); clipError.value = ""; });
  async function toggleClips() {
    clipError.value = "";
    if (clips.value) return endClips();
    if (!selected.value || starting.value) return;
    starting.value = true;
    const id = ++generation;
    clips.value = true;
    function failed() {
      if (generation !== id) return;
      endClips();
      clipError.value = "剪贴板同步已停止。请检查两端是否已开启同步及系统剪贴板权限。";
    }
    async function renew() {
      if (id !== generation) return;
      try {
        if (!await invoke("clip_lease", { stop:false })) return failed();
        if (id === generation) timer = setTimeout(renew, 500);
      } catch { failed(); }
    }
    try {
      await invoke("clip_start", {link:selected.value});
      if (id === generation) await renew();
      else if (!clips.value) void invoke("clip_lease", {stop:true}).catch(() => {});
    } catch { failed(); } finally { starting.value = false; }
  }
  function enqueue(key: string, e?: KeyboardEvent) {
    if (!keyboard.value) return;
    if (strokes.length >= 128) return stop("输入积压，已停止控制。");
    const mac = platform.value === "macos";
    strokes.push({key, primary: !!(mac ? e?.metaKey : e?.ctrlKey), ctrl: mac && !!e?.ctrlKey,
      alt: !!e?.altKey, shift: !!e?.shiftKey});
  }
  function forwardKey(e: KeyboardEvent) {
    if (e.isComposing || e.keyCode === 229) return;
    if (!/^(Enter|Tab|Delete|Backspace|Arrow(Left|Right|Up|Down)|Home|End|PageUp|PageDown)$/.test(e.key)
        && Array.from(e.key).length !== 1) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    enqueue(e.key, e);
  }
  function insertText(event: InputEvent) {
    if (event.isComposing || event.inputType !== "insertText" || !event.data) return;
    event.preventDefault();
    for (const key of event.data) enqueue(key);
  }
  function composed(event: CompositionEvent) {
    for (const key of event.data || "") enqueue(key);
    (event.target as HTMLTextAreaElement).value = "";
  }
  return {keyboard, starting, clips, clipError, strokes, toggleClips, reset, forwardKey, insertText, composed};
}

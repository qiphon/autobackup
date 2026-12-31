import { ref, watch, type Ref } from "vue";
import { invoke } from "./diagnostics";

// Only links authenticated by a saved local pairing appear here. A null
// value is a trusted device without a remembered input grant.
export const modifierBits = {shift:1, ctrl:2, alt:4, meta:8};
export type HoldKey = keyof typeof modifierBits;
export type InputPreference =
  | {mode:"send"; keyboard:boolean; clipboard:boolean; hold?:HoldKey; swap?:true; reverse?:true}
  | {mode:"receive"; keyboard:boolean; clipboard:boolean; swipes?:true}
  | {mode:"typing"; clipboard:boolean}
  | {mode:"clipboard"};
export type InputPreferences = Record<string, InputPreference | null>;

// The main window has one native clipboard slot. Order starts and stops even
// across a component remount, without waiting for an outstanding heartbeat.
let clipChange: Promise<void> | undefined;
function changeClipWorker(change: () => Promise<void>) {
  const pending = clipChange ? clipChange.then(change) : change();
  clipChange = pending;
  void pending.then(() => { if (clipChange === pending) clipChange = undefined; });
}

export function useSharedInput(selected: Ref<string>, platform: Ref<string>, stop: (msg:string)=>void,
  canRestoreClips: () => boolean, onStroke?: () => void, swapKeys = () => false) {
  const keyboard = ref(false);
  const swipes = ref(false);
  // Persist the user's choice independently of the worker's current health.
  const clips = ref(false);
  const clipStatus = ref("");
  const clipError = ref("");
  let timer: ReturnType<typeof setTimeout>;
  let generation = 0;
  const strokes: { key: string; primary: boolean; meta?: boolean; shift: boolean; alt: boolean; ctrl: boolean; physical: boolean }[] = [];
  function releaseClips() {
    changeClipWorker(async () => {
      await invoke("clip_lease", {stop:true}).catch(() => {});
    });
  }
  function endClips() {
    generation++;
    clearTimeout(timer);
    if (clips.value) releaseClips();
    clips.value = false;
    clipStatus.value = clipError.value = "";
  }
  function reset(keepClipboard = false) {
    if (!keepClipboard) endClips();
    keyboard.value = false;
    swipes.value = false;
    strokes.length = 0;
  }
  watch(selected, () => reset());
  function setClips(enabled: boolean) {
    if (!enabled) return endClips();
    const link = selected.value;
    if (!link || clips.value) return;
    const id = ++generation;
    const current = () => id === generation && selected.value === link;
    clips.value = true;
    clipStatus.value = "正在连接剪贴板";
    clipError.value = "";
    let delay = 1000;
    function failed() {
      if (!current()) return;
      if (!canRestoreClips()) {
        endClips();
        clipError.value = "剪贴板同步已停止。请检查两端是否已开启同步及系统剪贴板权限。";
        return;
      }
      releaseClips();
      clipStatus.value = "剪贴板等待重连";
      clipError.value = "剪贴板同步暂时中断，将自动重试。请确认双方已开启同步并允许访问剪贴板。";
      timer = setTimeout(() => {
        if (!current()) return;
        if (!canRestoreClips()) return endClips();
        start();
      }, delay);
      delay = Math.min(delay * 2, 15000);
    }
    async function renew() {
      if (!current()) return;
      try {
        if (!await invoke("clip_lease", {stop:false})) return failed();
        if (!current()) return;
        clipStatus.value = "剪贴板同步中";
        clipError.value = "";
        delay = 1000;
        if (["macos","windows"].includes(platform.value) && "__TAURI_INTERNALS__" in window) void renew();
        else timer = setTimeout(renew, 500);
      } catch { failed(); }
    }
    function start() {
      changeClipWorker(async () => {
        if (!current()) return;
        try {
          await invoke("clip_start", {link});
          void renew();
        } catch { failed(); }
      });
    }
    start();
  }
  function enqueue(key: string, e?: KeyboardEvent) {
    if (!keyboard.value) return;
    if (strokes.length >= 128) return stop("输入积压，已停止控制。");
    const mac = platform.value === "macos";
    const modifiers = e && swapKeys()
      ? {primary:false, ctrl:e.metaKey, ...(e.ctrlKey ? {meta:true} : {})}
      : {primary:!!(mac ? e?.metaKey : e?.ctrlKey), ctrl:mac && !!e?.ctrlKey};
    strokes.push({key, physical: !!e, ...modifiers, alt: !!e?.altKey, shift: !!e?.shiftKey});
    onStroke?.();
  }
  function forwardKey(e: KeyboardEvent) {
    if (!keyboard.value || e.isComposing || e.key === "Dead") return;
    const shortcut = e.ctrlKey || e.metaKey || e.altKey;
    const named = /^(Enter|Tab|Delete|Backspace|Arrow(Left|Right|Up|Down)|Home|End|PageUp|PageDown|F([1-9]|1[0-2]))$/;
    let key = e.key;
    // WebView can report Process/229 or a control character for Ctrl/Command chords.
    // Never infer uncommitted IME letters from physical key codes.
    if (shortcut && /^Key[A-Z]$/.test(e.code) && !e.getModifierState("AltGraph")) {
      key = e.code.slice(3).toLowerCase();
    } else if (key === "Unidentified" || !key) {
      if (named.test(e.code)) key = e.code;
      else if (e.code === "NumpadEnter") key = "Enter";
      else if (e.code === "Space" && e.keyCode !== 229) key = " ";
    }
    if (!named.test(key) && (Array.from(key || "").length !== 1 || /[\x00-\x1f\x7f]/.test(key))) return;
    if (e.keyCode === 229 && !shortcut && !named.test(key)) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    enqueue(key, e.getModifierState("AltGraph") ? undefined : e);
  }
  function insertText(event: InputEvent) {
    if (event.isComposing || !event.cancelable) return;
    const mapped: Record<string, string> = {
      deleteContentBackward: "Backspace", deleteContentForward: "Delete",
      insertLineBreak: "Enter", insertParagraph: "Enter"
    };
    const key = mapped[event.inputType];
    if (!key && event.inputType !== "insertText") return;
    event.preventDefault();
    if (key) enqueue(key);
    else commit(event.data);
  }
  function commit(text: string | null) {
    for (const key of text || "") {
      if (key === "\n") enqueue("Enter");
      else if (key === "\t") enqueue("Tab");
      else if (!/[\x00-\x1f\x7f]/.test(key)) enqueue(key);
    }
  }
  function inputFallback(event: Event) {
    const e = event as InputEvent;
    if (e.isComposing || e.inputType === "insertCompositionText") return;
    const field = e.target as HTMLTextAreaElement;
    if (e.inputType === "insertText" || !e.inputType) commit(e.data || field.value);
    field.value = "";
  }
  function composed(event: CompositionEvent) {
    commit(event.data);
    (event.target as HTMLTextAreaElement).value = "";
  }
  return {keyboard, swipes, clips, clipStatus, clipError, strokes, setClips, reset, forwardKey, insertText, inputFallback, composed};
}

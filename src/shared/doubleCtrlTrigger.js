/**
 * v4.2-Step 2: double-tap **Left Ctrl** while our own drawer page has focus
 * (the low-level hook sees it too; Rust debounces toggles by 150 ms). Mirrors
 * `kbd_hook::DoubleCtrlState`: a tap is solo when held ≤ 350 ms with no other
 * key / pointer press while down; two solo taps whose releases are ≤ 420 ms
 * apart toggle. Never calls preventDefault, so Ctrl+C / V / Z stay native.
 */
export const MAX_TAP_HOLD_MS = 350;
export const MAX_DOUBLE_GAP_MS = 420;

export function createDoubleCtrlTrigger({ isEnabled = () => true, onToggle }) {
  let downAt = null;
  let dirty = false;
  let lastSoloUp = null;
  const breakPair = () => {
    if (downAt != null) dirty = true;
    lastSoloUp = null;
  };
  return {
    keydown(e) {
      if (e.code !== 'ControlLeft') return breakPair();
      if (downAt == null) {
        downAt = e.timeStamp;
        dirty = false;
      }
    },
    keyup(e) {
      if (e.code !== 'ControlLeft' || downAt == null) return;
      const solo = !dirty && e.timeStamp - downAt <= MAX_TAP_HOLD_MS && !e.isComposing;
      downAt = null;
      dirty = false;
      if (!solo || !isEnabled()) {
        lastSoloUp = null;
        return;
      }
      if (lastSoloUp != null && e.timeStamp - lastSoloUp <= MAX_DOUBLE_GAP_MS) {
        lastSoloUp = null;
        onToggle?.();
      } else lastSoloUp = e.timeStamp;
    },
    pointer: breakPair,
    blur() {
      downAt = null;
      dirty = false;
      lastSoloUp = null;
    },
  };
}

/** Wires a trigger to `window` (capture phase); returns the cleanup. */
export function attachDoubleCtrlTrigger(call, isEnabled = () => true) {
  const t = createDoubleCtrlTrigger({ isEnabled, onToggle: () => call('double_ctrl_toggle_drawer') });
  const on = [
    ['keydown', (e) => t.keydown(e), true],
    ['keyup', (e) => t.keyup(e), true],
    ['pointerdown', () => t.pointer(), true],
    ['wheel', () => t.pointer(), { capture: true, passive: true }],
    ['blur', () => t.blur(), false],
  ];
  on.forEach(([n, f, o]) => window.addEventListener(n, f, o));
  return () => on.forEach(([n, f, o]) => window.removeEventListener(n, f, o));
}

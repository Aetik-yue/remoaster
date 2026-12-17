import { KeyboardGamepadMap } from "./types";

export const DEFAULT_KEYMAP: KeyboardGamepadMap = {
  ls_up: 87,
  ls_down: 83,
  ls_left: 65,
  ls_right: 68,
  rs_up: 38,
  rs_down: 40,
  rs_left: 37,
  rs_right: 39,
  dpad_up: 49,
  dpad_down: 50,
  dpad_left: 51,
  dpad_right: 52,
  btn_a: 32,
  btn_b: 75,
  btn_x: 74,
  btn_y: 76,
  btn_lb: 81,
  btn_rb: 69,
  btn_lt: 160,
  btn_rt: 70,
  btn_start: 13,
  btn_back: 8,
};

export const KEYMAP_FIELDS: Array<{ key: keyof KeyboardGamepadMap; label: string }> = [
  { key: "ls_up", label: "左摇杆 ↑" },
  { key: "ls_down", label: "左摇杆 ↓" },
  { key: "ls_left", label: "左摇杆 ←" },
  { key: "ls_right", label: "左摇杆 →" },
  { key: "rs_up", label: "右摇杆 ↑" },
  { key: "rs_down", label: "右摇杆 ↓" },
  { key: "rs_left", label: "右摇杆 ←" },
  { key: "rs_right", label: "右摇杆 →" },
  { key: "dpad_up", label: "十字键 ↑" },
  { key: "dpad_down", label: "十字键 ↓" },
  { key: "dpad_left", label: "十字键 ←" },
  { key: "dpad_right", label: "十字键 →" },
  { key: "btn_a", label: "A 键" },
  { key: "btn_b", label: "B 键" },
  { key: "btn_x", label: "X 键" },
  { key: "btn_y", label: "Y 键" },
  { key: "btn_lb", label: "LB 左肩键" },
  { key: "btn_rb", label: "RB 右肩键" },
  { key: "btn_lt", label: "LT 左扳机" },
  { key: "btn_rt", label: "RT 右扳机" },
  { key: "btn_start", label: "Start 菜单" },
  { key: "btn_back", label: "Back 返回" },
];

export function formatVk(vk: number): string {
  const map: Record<number, string> = {
    8: "Backspace",
    9: "Tab",
    13: "Enter",
    16: "Shift",
    17: "Ctrl",
    18: "Alt",
    27: "Esc",
    32: "Space",
    37: "←",
    38: "↑",
    39: "→",
    40: "↓",
    160: "LShift",
    161: "RShift",
    162: "LCtrl",
    163: "RCtrl",
    164: "LAlt",
    165: "RAlt",
  };
  if (map[vk]) return map[vk];
  if (vk >= 65 && vk <= 90) return String.fromCharCode(vk);
  if (vk >= 48 && vk <= 57) return String.fromCharCode(vk);
  if (vk >= 112 && vk <= 123) return `F${vk - 111}`;
  return `VK(${vk})`;
}

export function browserEventToVk(e: KeyboardEvent): number {
  if (e.code === "ShiftLeft") return 160;
  if (e.code === "ShiftRight") return 161;
  if (e.code === "ControlLeft") return 162;
  if (e.code === "ControlRight") return 163;
  if (e.code === "AltLeft") return 164;
  if (e.code === "AltRight") return 165;
  return e.keyCode;
}

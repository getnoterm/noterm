import type { LogicalPosition, PhysicalPosition } from "@tauri-apps/api/dpi"
import { Menu } from "@tauri-apps/api/menu"

export type NativeMenuEntry =
  | { type: "separator" }
  | {
      type: "item"
      id: string
      label: string
      disabled?: boolean
      /** 已存在的全局快捷键（如 "CmdOrCtrl+N"）：macOS 在条目右侧渲染字形。
       *  只标真实注册过的快捷键——菜单里的字形容应与实际键位一致 */
      accelerator?: string
    }

/** 当前挂着的菜单实例：新弹窗前关闭上一个，避免菜单资源在注册表里累积 */
let openMenu: Menu | null = null

/** 弹出原生上下文菜单（macOS = NSMenu，系统渲染与交互：vibrancy、键盘导航、
 *  深浅色自适应全部白送）。`at` 缺省在指针当前位置弹出（右键菜单惯例）；
 *  传坐标则锚定该点（按钮菜单：按钮下方、左缘对齐），越出屏幕由系统回收。
 *  动作经 id 回调分发，调用方以闭包捕获上下文。 */
export async function popupNativeMenu(
  entries: NativeMenuEntry[],
  onAction: (id: string) => void,
  at?: LogicalPosition | PhysicalPosition,
): Promise<void> {
  const items = entries.map((entry) =>
    entry.type === "separator"
      ? { item: "Separator" as const }
      : {
          id: entry.id,
          text: entry.label,
          enabled: !entry.disabled,
          accelerator: entry.accelerator,
          action: () => onAction(entry.id),
        },
  )
  if (openMenu) {
    try {
      await openMenu.close()
    } catch {
      /* 上一个已随选中销毁 */
    }
    openMenu = null
  }
  const menu = await Menu.new({ items })
  openMenu = menu
  await menu.popup(at)
}

import type { LogicalPosition, PhysicalPosition } from "@tauri-apps/api/dpi"
import { Menu, MenuItem } from "@tauri-apps/api/menu"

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

/** 当前挂着的菜单（含条目实例）：新弹窗前整体关闭上一个，避免菜单资源与
 *  动作通道在注册表里累积。条目实例必须一并 close——tauri 2.12.1 起条目
 *  drop 会反注册其动作通道（remove_menu_channel），留着会泄漏资源表。 */
let openMenu: { menu: Menu; items: MenuItem[] } | null = null

/** 弹出原生上下文菜单（macOS = NSMenu，系统渲染与交互：vibrancy、键盘导航、
 *  深浅色自适应全部白送）。`at` 缺省在指针当前位置弹出（右键菜单惯例）；
 *  传坐标则锚定该点（按钮菜单：按钮下方、左缘对齐），越出屏幕由系统回收。
 *  动作经 id 回调分发，调用方以闭包捕获上下文。
 *
 *  条目必须先逐条 `MenuItem.new` 建成实例、再把实例交给 `Menu.new`——
 *  不能直接在 MenuOptions.items 里传带 action 的条目配置：tauri 2.12.1
 *  回归（tauri#16229，修复 #16231 未随 2.12.1 发布）——内联配置条目在
 *  命令收尾被临时 drop，2.12 新增的 remove_menu_channel 会顺手移除刚注册
 *  的动作通道，条目能显示、点击永远落空。分隔线无动作通道，不受影响，
 *  继续用内置 Predefined 形式。升级到含 #16231 的版本后可改回直接传配置。 */
export async function popupNativeMenu(
  entries: NativeMenuEntry[],
  onAction: (id: string) => void,
  at?: LogicalPosition | PhysicalPosition,
): Promise<void> {
  if (openMenu) {
    const prev = openMenu
    openMenu = null
    try {
      await prev.menu.close()
    } catch {
      /* 上一个已随选中销毁 */
    }
    for (const item of prev.items) {
      try {
        await item.close()
      } catch {
        /* 同上 */
      }
    }
  }
  const items: MenuItem[] = []
  const options: Array<MenuItem | { item: "Separator" }> = []
  for (const entry of entries) {
    if (entry.type === "separator") {
      options.push({ item: "Separator" })
      continue
    }
    const item = await MenuItem.new({
      id: entry.id,
      text: entry.label,
      enabled: !entry.disabled,
      accelerator: entry.accelerator,
      action: () => onAction(entry.id),
    })
    items.push(item)
    options.push(item)
  }
  const menu = await Menu.new({ items: options })
  openMenu = { menu, items }
  await menu.popup(at)
}

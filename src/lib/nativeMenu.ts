import type { LogicalPosition, PhysicalPosition } from "@tauri-apps/api/dpi"
import { Menu, MenuItem } from "@tauri-apps/api/menu"

export type NativeMenuEntry =
  | { type: "separator" }
  | {
      type: "item"
      id: string
      label: string
      disabled?: boolean
      /** An existing global shortcut (e.g. "CmdOrCtrl+N"): macOS renders the
       *  glyph on the right of the item. Only mark shortcuts that are
       *  actually registered — menu glyphs must match the real key binding */
      accelerator?: string
    }

/** The currently open menu (including item instances): close the previous
 *  one entirely before popping a new one, so menu resources and action
 *  channels don't accumulate in the registry. Item instances must be closed
 *  too — since tauri 2.12.1, dropping an item unregisters its action channel
 *  (remove_menu_channel); leaving them around leaks the resource table. */
let openMenu: { menu: Menu; items: MenuItem[] } | null = null

/** Pop up a native context menu (macOS = NSMenu, system-rendered and
 *  system-interactive: vibrancy, keyboard navigation, and dark/light
 *  adaptation all come for free). Without `at`, pops at the current pointer
 *  position (right-click menu convention); with coordinates, anchors to that
 *  point (button menus: below the button, left-edge aligned), and the system
 *  pulls it back when it overflows the screen. Actions are dispatched
 *  through the id callback; callers capture context via closures.
 *
 *  Entries must be built as instances one by one via `MenuItem.new` and then
 *  handed to `Menu.new` — entry configs with actions must not be passed
 *  directly in MenuOptions.items: a tauri 2.12.1 regression (tauri#16229;
 *  the fix #16231 didn't ship with 2.12.1) — inline-config entries get
 *  dropped transiently when the command finishes, and the remove_menu_channel
 *  added in 2.12 removes the just-registered action channel along the way:
 *  the item renders, but clicks never land. Separators have no action
 *  channel, are unaffected, and keep using the built-in Predefined form.
 *  Once upgraded to a release containing #16231, configs can be passed
 *  directly again. */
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
      /* The previous one already died with the selection */
    }
    for (const item of prev.items) {
      try {
        await item.close()
      } catch {
        /* Same as above */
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

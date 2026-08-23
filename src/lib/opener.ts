import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener"

/** 调系统浏览器打开访问入口；失败抛出由调用方呈现 */
export async function openExternal(url: string): Promise<void> {
  await openUrl(url)
}

/** 在 Finder 中显示项目目录 */
export async function revealInFinder(path: string): Promise<void> {
  await revealItemInDir(path)
}

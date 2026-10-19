import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener"

/** Open the access URL in the system browser; failures throw for the caller to present */
export async function openExternal(url: string): Promise<void> {
  await openUrl(url)
}

/** Reveal the project directory in Finder */
export async function revealInFinder(path: string): Promise<void> {
  await revealItemInDir(path)
}

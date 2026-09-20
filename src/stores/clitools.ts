import { listen } from "@tauri-apps/api/event"
import { defineStore } from "pinia"
import { computed, ref } from "vue"
import type { CliEntry, CliEvent, CliSnapshot, CliUserPatch } from "@/lib/cliTypes"
import { api } from "@/lib/commands"

/**
 * CLI 工具清单：引擎侧快照的唯一前端镜像（与 projects store 同构）。
 * 事件只带 seq：收到即全量重拉（清单小，不搞增量协议）；seq 单调丢弃乱序。
 */
export const useCliToolsStore = defineStore("clitools", () => {
  const tools = ref<CliEntry[]>([])
  const loaded = ref(false)
  const scanning = ref(false)
  let inited = false
  let lastSeq = 0

  /** 可更新数量（状态栏计数与侧栏徽标） */
  const updatableCount = computed(
    () => tools.value.filter((t) => t.status === "update_available").length,
  )

  /** AI 安装数量（Agent 上报 + 人工标记为 AI） */
  const aiInstalledCount = computed(
    () =>
      tools.value.filter(
        (t) =>
          t.tool.attribution.kind === "agent" ||
          (t.tool.attribution.kind === "manual" && t.tool.attribution.agent),
      ).length,
  )

  /** 按来源计数（侧栏来源分组） */
  const sourceCounts = computed(() => {
    const counts = new Map<string, number>()
    for (const t of tools.value) {
      counts.set(t.tool.source, (counts.get(t.tool.source) ?? 0) + 1)
    }
    return counts
  })

  function applyEvent(ev: CliEvent) {
    if (ev.seq > lastSeq) {
      lastSeq = ev.seq
      refresh().catch(() => {})
    }
  }

  async function init() {
    if (inited) return
    inited = true
    await listen<CliEvent>("cli-event", (e) => applyEvent(e.payload))
    await refresh()
  }

  async function refresh() {
    const snap: CliSnapshot = await api.cliSnapshot()
    // 事件驱动的重拉可能与并发的命令回推交错：seq 回退的快照直接丢弃
    if (snap.seq < lastSeq) return
    lastSeq = snap.seq
    tools.value = snap.tools
    loaded.value = true
  }

  /** 触发后台重扫（防重入；结果经 cli-event 回流） */
  async function rescan() {
    scanning.value = true
    try {
      const started = await api.cliRescan()
      // 已有扫描在进行时也视为扫描中，等事件回流自然清零
      scanning.value = started
      if (!started) {
        // 立刻问一次真实状态兜底（事件可能早已发过）
        setTimeout(() => {
          scanning.value = false
        }, 1500)
      }
    } catch {
      scanning.value = false
    }
  }

  /** 查询全部工具最新版本（网络动作显式触发；结果经 cli-event 回流） */
  async function checkUpdates() {
    await api.cliCheckUpdates()
  }

  /** 人工层写入后引擎会广播 cli-event，无需本地乐观更新 */
  async function setUser(key: string, patch: CliUserPatch) {
    await api.cliSetUser(key, patch)
  }

  return {
    tools,
    loaded,
    scanning,
    updatableCount,
    aiInstalledCount,
    sourceCounts,
    init,
    refresh,
    applyEvent,
    rescan,
    checkUpdates,
    setUser,
  }
})

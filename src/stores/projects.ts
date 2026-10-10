import { listen } from "@tauri-apps/api/event"
import { defineStore } from "pinia"
import { computed, ref } from "vue"
import { api } from "@/lib/commands"
import type { ConfigEvent, NewProjectInput, ServiceEvent, ServiceSnapshot } from "@/lib/types"

/**
 * 项目画廊：引擎侧列表快照的唯一前端镜像。
 * 状态以 service-event 增量更新（seq 丢弃乱序），冷启动与兜底走 list_projects 全量刷新。
 */
export const useProjectsStore = defineStore("projects", () => {
  const snapshots = ref<ServiceSnapshot[]>([])
  const loaded = ref(false)
  let inited = false
  let refreshPromise: Promise<void> | null = null
  let refreshRequested = false
  let eventRevision = 0

  /** 运行中数量（含 starting/booting 展示窗口——"正在启动"对人也算"在跑"） */
  const runningCount = computed(
    () =>
      snapshots.value.filter((s) => s.state.status === "running" || s.state.status === "starting")
        .length,
  )

  /** id → 名称映射（日志面板渲染用） */
  function nameOf(id: string): string {
    if (id === "system") return "system"
    return snapshots.value.find((s) => s.config.id === id)?.config.name ?? id.slice(0, 6)
  }

  function applyEvent(ev: ServiceEvent) {
    eventRevision++
    const idx = snapshots.value.findIndex((s) => s.config.id === ev.project_id)
    if (idx < 0) {
      // 新增项目的事件先于首次刷新到达：全量拉一次对齐
      refresh().catch(() => {})
      return
    }
    const current = snapshots.value[idx]
    if (ev.state.seq > current.state.seq) {
      snapshots.value[idx] = { ...current, state: ev.state }
    }
  }

  /** 访问入口自动识别（service-config）：原地更新对应项目的 url */
  function applyConfigEvent(ev: ConfigEvent) {
    eventRevision++
    const idx = snapshots.value.findIndex((s) => s.config.id === ev.project_id)
    if (idx < 0) return
    const current = snapshots.value[idx]
    snapshots.value[idx] = {
      ...current,
      config: { ...current.config, url: ev.url ?? undefined, url_auto: true },
    }
  }

  async function init() {
    if (inited) return
    inited = true
    await listen<ServiceEvent>("service-event", (e) => applyEvent(e.payload))
    await listen<ConfigEvent>("service-config", (e) => applyConfigEvent(e.payload))
    await listen("projects-changed", () => {
      refresh().catch(() => {})
    })
    await refresh()
  }

  function refresh(): Promise<void> {
    refreshRequested = true
    if (refreshPromise) return refreshPromise
    refreshPromise = (async () => {
      while (refreshRequested) {
        refreshRequested = false
        const revision = eventRevision
        const next = await api.listProjects()
        // 读取期间的事件或刷新请求说明快照可能过期，重新读取后再替换。
        if (refreshRequested || revision !== eventRevision) {
          refreshRequested = true
          continue
        }
        snapshots.value = next
        loaded.value = true
      }
    })().finally(() => {
      refreshPromise = null
    })
    return refreshPromise
  }

  async function add(input: NewProjectInput): Promise<string> {
    const id = await api.addProject(input)
    await refresh()
    return id
  }

  async function update(input: NewProjectInput & { id: string }): Promise<void> {
    await api.updateProject(input)
    await refresh()
  }

  async function remove(id: string): Promise<void> {
    await api.removeProject(id)
    snapshots.value = snapshots.value.filter((s) => s.config.id !== id)
  }

  return {
    snapshots,
    loaded,
    runningCount,
    nameOf,
    init,
    refresh,
    applyEvent,
    applyConfigEvent,
    add,
    update,
    remove,
  }
})

/** 生命周期操作（start/stop/restart 不改配置，直接走命令层，事件回推状态） */
export const serviceActions = {
  async start(id: string): Promise<void> {
    await api.startService(id)
  },
  async stop(id: string): Promise<void> {
    await api.stopService(id)
  },
  async restart(id: string): Promise<void> {
    await api.restartService(id)
  },
}

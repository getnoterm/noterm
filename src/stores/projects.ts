import { listen } from "@tauri-apps/api/event"
import { defineStore } from "pinia"
import { computed, ref } from "vue"
import { api } from "@/lib/commands"
import type { ConfigEvent, NewProjectInput, ServiceEvent, ServiceSnapshot } from "@/lib/types"

/**
 * Project gallery: the single frontend mirror of the engine-side list
 * snapshot. State updates incrementally via service-event (out-of-order
 * events dropped by seq); cold start and fallback go through a full
 * list_projects refresh.
 */
export const useProjectsStore = defineStore("projects", () => {
  const snapshots = ref<ServiceSnapshot[]>([])
  const loaded = ref(false)
  let inited = false
  let refreshPromise: Promise<void> | null = null
  let refreshRequested = false
  let eventRevision = 0

  /** Running count (including the starting/booting display window —
   *  "starting" also counts as "running" to humans) */
  const runningCount = computed(
    () =>
      snapshots.value.filter((s) => s.state.status === "running" || s.state.status === "starting")
        .length,
  )

  /** id → name mapping (for log panel rendering) */
  function nameOf(id: string): string {
    if (id === "system") return "system"
    return snapshots.value.find((s) => s.config.id === id)?.config.name ?? id.slice(0, 6)
  }

  function applyEvent(ev: ServiceEvent) {
    eventRevision++
    const idx = snapshots.value.findIndex((s) => s.config.id === ev.project_id)
    if (idx < 0) {
      // An event for a newly added project arrives before the first
      // refresh: pull everything once to align
      refresh().catch(() => {})
      return
    }
    const current = snapshots.value[idx]
    if (ev.state.seq > current.state.seq) {
      snapshots.value[idx] = { ...current, state: ev.state }
    }
  }

  /** Access-entry auto-detection (service-config): update the matching
   *  project's url in place */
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
        // Events or refresh requests during the read mean the snapshot may
        // be stale; read again before replacing.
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

/** Lifecycle operations (start/stop/restart don't touch config; they go
 * straight to the command layer, and state flows back via events) */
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

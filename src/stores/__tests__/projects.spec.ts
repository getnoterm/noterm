import { createPinia, setActivePinia } from "pinia"
import { beforeEach, describe, expect, it, vi } from "vitest"
import type { ServiceSnapshot } from "@/lib/types"
import { useProjectsStore } from "@/stores/projects"

// Tauri 命令层与事件层的 mock：store 单测不触碰真实 IPC
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
}))

vi.mock("@/lib/commands", () => ({
  api: {
    listProjects: vi.fn(async () => []),
    addProject: vi.fn(async () => "new-id"),
    updateProject: vi.fn(async () => undefined),
    removeProject: vi.fn(async () => undefined),
    startService: vi.fn(),
    stopService: vi.fn(),
    restartService: vi.fn(),
  },
}))

import { api } from "@/lib/commands"

function snapshot(id: string, seq: number, status: ServiceSnapshot["state"]["status"]) {
  return {
    config: {
      id,
      name: `项目-${id}`,
      path: "/tmp",
      command: "true",
      env: {},
    },
    state: { status, seq },
  } as ServiceSnapshot
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
  vi.mocked(api.listProjects).mockResolvedValue([])
})

describe("applyEvent", () => {
  it("新 seq 覆盖旧状态", () => {
    const store = useProjectsStore()
    store.snapshots = [snapshot("a", 1, "running")]
    store.applyEvent({ project_id: "a", state: { status: "stopped", seq: 2 } })
    expect(store.snapshots[0].state.status).toBe("stopped")
    expect(store.snapshots[0].state.seq).toBe(2)
  })

  it("乱序旧事件（seq 更小）被丢弃", () => {
    const store = useProjectsStore()
    store.snapshots = [snapshot("a", 5, "running")]
    store.applyEvent({ project_id: "a", state: { status: "stopped", seq: 4 } })
    expect(store.snapshots[0].state.status).toBe("running")
  })

  it("未知项目的事件触发一次全量刷新自愈", async () => {
    const store = useProjectsStore()
    vi.mocked(api.listProjects).mockResolvedValue([snapshot("b", 1, "running")])
    store.applyEvent({ project_id: "ghost", state: { status: "running", seq: 1 } })
    await vi.waitFor(() => {
      expect(api.listProjects).toHaveBeenCalled()
      expect(store.snapshots.map((s) => s.config.id)).toEqual(["b"])
    })
  })
})

describe("applyConfigEvent", () => {
  it("原地更新访问入口并标记 auto", () => {
    const store = useProjectsStore()
    store.snapshots = [snapshot("a", 1, "running")]
    store.applyConfigEvent({ project_id: "a", url: "http://127.0.0.1:3000" })
    expect(store.snapshots[0].config.url).toBe("http://127.0.0.1:3000")
    expect(store.snapshots[0].config.url_auto).toBe(true)
  })
})

describe("增删改", () => {
  it("add 返回引擎生成的 id 并刷新列表", async () => {
    const store = useProjectsStore()
    vi.mocked(api.listProjects).mockResolvedValue([snapshot("new-id", 0, "stopped")])
    const id = await store.add({ name: "x", path: "/tmp", command: "true", env: {} })
    expect(id).toBe("new-id")
    expect(api.addProject).toHaveBeenCalled()
    expect(store.snapshots).toHaveLength(1)
  })

  it("remove 从本地镜像中移除", async () => {
    const store = useProjectsStore()
    store.snapshots = [snapshot("a", 1, "stopped"), snapshot("b", 1, "stopped")]
    await store.remove("a")
    expect(api.removeProject).toHaveBeenCalledWith("a")
    expect(store.snapshots.map((s) => s.config.id)).toEqual(["b"])
  })
})

describe("nameOf", () => {
  it("项目名优先，未知 id 截断展示，system 原样", () => {
    const store = useProjectsStore()
    store.snapshots = [snapshot("abcdef1234567890", 1, "stopped")]
    expect(store.nameOf("abcdef1234567890")).toBe("项目-abcdef1234567890")
    expect(store.nameOf("deadbeef")).toBe("deadbe")
    expect(store.nameOf("system")).toBe("system")
  })
})

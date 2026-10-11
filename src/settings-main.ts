// 设置独立窗口的入口（settings.html）：与主窗口完全隔离的 JS 上下文——
// 无 Pinia（设置数据全部走 Tauri 命令自取）、无路由，i18n 独立初始化并经
// locale-changed 事件与主窗口双向跟随（localStorage 同源共享，事件管即时性）
import { createApp } from "vue"
import SettingsWindow from "@/components/SettingsWindow.vue"
import { initI18n } from "@/lib/i18n"
import "@/style.css"

// 对账完成后再挂载：设置窗口若带着错误语言首绘再翻转，标题栏文案会闪变
initI18n().finally(() => createApp(SettingsWindow).mount("#app"))

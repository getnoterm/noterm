// Entry for the standalone settings window (settings.html): a JS context fully
// isolated from the main window — no Pinia (settings data is fetched over
// Tauri commands), no router; i18n initializes independently and follows the
// main window both ways via the locale-changed event (localStorage is shared
// same-origin; the event handles immediacy)
import { createApp } from "vue"
import SettingsWindow from "@/components/SettingsWindow.vue"
import { initI18n } from "@/lib/i18n"
import "@/style.css"

// Mount after reconciliation completes: if the settings window first-painted
// with the wrong locale and then flipped, the title bar text would flash
initI18n().finally(() => createApp(SettingsWindow).mount("#app"))

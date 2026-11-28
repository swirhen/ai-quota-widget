import "./style.css";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { EnabledProviders, ProviderSnapshot, WidgetSettings } from "./types";

const WIDGET_WIDTH = 296;
const DEFAULT_INTERVAL_SEC = 300;
const DEFAULT_OPACITY = 0.78;

const widgetEl = document.getElementById("widget") as HTMLElement;
const providersEl = document.getElementById("providers") as HTMLElement;
const updatedLabelEl = document.getElementById("updated-label") as HTMLElement;
const globalDotEl = document.getElementById("global-dot") as HTMLElement;
const pinBtn = document.getElementById("btn-pin") as HTMLButtonElement;
const settingsBtn = document.getElementById("btn-settings") as HTMLButtonElement;
const settingsPanelEl = document.getElementById("settings-panel") as HTMLElement;
const opacityRangeEl = document.getElementById("opacity-range") as HTMLInputElement;
const opacityValueEl = document.getElementById("opacity-value") as HTMLElement;
const refreshBtn = document.getElementById("btn-refresh") as HTMLButtonElement;
const hideBtn = document.getElementById("btn-hide") as HTMLButtonElement;
const toggleClaude = document.getElementById("toggle-claude") as HTMLInputElement;
const toggleAntigravity = document.getElementById("toggle-antigravity") as HTMLInputElement;
const toggleGeminiWeb = document.getElementById("toggle-gemini-web") as HTMLInputElement;
const toggleCodex = document.getElementById("toggle-codex") as HTMLInputElement;

let snapshots: ProviderSnapshot[] = [];
let expandedProviders = new Set<string>();
let alwaysOnTop = true;
let widgetOpacity = DEFAULT_OPACITY;
let enabledProviders: EnabledProviders = {
  claude: true,
  antigravity: true,
  geminiWeb: true,
  codex: false,
};
let isFetching = false;
let lastFetchedMs = 0;

function formatResetCountdown(iso: string | null): string {
  if (!iso) return "";
  const target = Date.parse(iso);
  if (Number.isNaN(target)) return "";
  const diffSec = Math.floor((target - Date.now()) / 1000);
  if (diffSec <= 0) return "まもなく回復";
  const days = Math.floor(diffSec / 86400);
  const hours = Math.floor((diffSec % 86400) / 3600);
  const mins = Math.floor((diffSec % 3600) / 60);
  if (days > 0) return `あと${days}d ${hours}h`;
  if (hours > 0) return `あと${hours}h ${mins}m`;
  return `あと${Math.max(1, mins)}m`;
}

function formatTime(ms: number): string {
  const d = new Date(ms);
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  return `${hh}:${mm} 更新`;
}

function applyOpacity(opacity: number): void {
  widgetOpacity = Math.max(0.25, Math.min(1, opacity));
  const pct = Math.round(widgetOpacity * 100);
  document.documentElement.style.setProperty("--widget-opacity", String(widgetOpacity));
  opacityRangeEl.value = String(pct);
  opacityValueEl.textContent = `${pct}%`;
}

async function syncWindowHeight(): Promise<void> {
  await new Promise((r) => requestAnimationFrame(r));
  const height = Math.max(120, Math.ceil(widgetEl.getBoundingClientRect().height));
  try {
    await invoke("resize_and_clamp", { width: WIDGET_WIDTH, height });
  } catch {
    // ブラウザ単体プレビュー時などは無視
  }
}

function updateGlobalDot(): void {
  globalDotEl.className = "status-dot";
  if (snapshots.length === 0) return;
  const hasError = snapshots.some((s) => s.status === "error");
  const hasOk = snapshots.some((s) => s.status === "ok");
  if (hasOk && !hasError) {
    globalDotEl.classList.add("ok");
  } else if (hasOk && hasError) {
    globalDotEl.classList.add("warn");
  } else if (hasError) {
    globalDotEl.classList.add("error");
  }
}

function render(): void {
  providersEl.innerHTML = "";
  updateGlobalDot();

  if (snapshots.length === 0) {
    const empty = document.createElement("div");
    empty.className = "loading";
    empty.textContent = "表示するサービスを設定（歯車）から選んでください";
    providersEl.appendChild(empty);
    void syncWindowHeight();
    return;
  }

  for (const snap of snapshots) {
    const card = document.createElement("article");
    card.className = `provider-card provider-${snap.id}`;

    const head = document.createElement("div");
    head.className = "provider-head";
    head.addEventListener("click", () => {
      if (snap.id === "gemini_web" && snap.status !== "ok") {
        void invoke("open_gemini_login");
        return;
      }
      if (expandedProviders.has(snap.id)) {
        expandedProviders.delete(snap.id);
      } else {
        expandedProviders.add(snap.id);
      }
      render();
    });

    const nameWrap = document.createElement("div");
    nameWrap.className = "provider-name-wrap";

    const brandDot = document.createElement("span");
    brandDot.className = "provider-brand-dot";
    brandDot.setAttribute("aria-hidden", "true");
    nameWrap.appendChild(brandDot);

    const nameEl = document.createElement("span");
    nameEl.className = "provider-name";
    nameEl.textContent = snap.name;
    nameWrap.appendChild(nameEl);

    if (snap.subtitle) {
      const subEl = document.createElement("span");
      subEl.className = "provider-sub";
      subEl.textContent = snap.subtitle;
      nameWrap.appendChild(subEl);
    }

    const badge = document.createElement("span");
    badge.className = "provider-badge";
    const isExpanded = expandedProviders.has(snap.id);
    badge.textContent = snap.metrics.length > 0 ? (isExpanded ? "▾" : "▸") : "";

    head.appendChild(nameWrap);
    head.appendChild(badge);
    card.appendChild(head);

    if (snap.status === "ok" && snap.metrics.length > 0) {
      const metricsEl = document.createElement("div");
      metricsEl.className = "metrics";

      // Antigravity は通常時 Gemini（5時間・週間）のみ表示し、クリック展開で Claude + GPT 等を表示
      let visibleMetrics = snap.metrics;
      if (!isExpanded) {
        if (snap.id === "antigravity") {
          const geminiOnly = snap.metrics.filter((m) => m.id.startsWith("gemini"));
          visibleMetrics = geminiOnly.length > 0 ? geminiOnly : snap.metrics.slice(0, 2);
        } else {
          visibleMetrics = snap.metrics.slice(0, 5);
        }
      }
      for (const m of visibleMetrics) {
        const row = document.createElement("div");
        row.className = "metric-row";

        const top = document.createElement("div");
        top.className = "metric-top";

        const label = document.createElement("span");
        label.className = "metric-label";
        label.textContent = m.label;

        const values = document.createElement("div");
        values.className = "metric-values";

        const countdown = formatResetCountdown(m.resetAt);
        if (countdown) {
          const resetEl = document.createElement("span");
          resetEl.className = "metric-reset";
          resetEl.textContent = countdown;
          values.appendChild(resetEl);
        }

        const pctEl = document.createElement("span");
        pctEl.className = "metric-pct";
        pctEl.textContent = `${Math.round(m.remainingPercent)}%`;
        values.appendChild(pctEl);

        top.appendChild(label);
        top.appendChild(values);

        const track = document.createElement("div");
        track.className = "bar-track";
        const fill = document.createElement("div");
        fill.className = "bar-fill";
        fill.style.width = `${Math.max(0, Math.min(100, m.remainingPercent))}%`;
        track.appendChild(fill);

        row.appendChild(top);
        row.appendChild(track);

        if (isExpanded && m.detail) {
          const detailEl = document.createElement("div");
          detailEl.className = "metric-detail";
          detailEl.textContent = m.detail;
          row.appendChild(detailEl);
        }

        metricsEl.appendChild(row);
      }

      if (!isExpanded && snap.id !== "antigravity" && snap.metrics.length > visibleMetrics.length) {
        const moreEl = document.createElement("div");
        moreEl.className = "metric-detail";
        moreEl.textContent = `他 ${snap.metrics.length - visibleMetrics.length} モデル（クリックで展開）`;
        metricsEl.appendChild(moreEl);
      }

      card.appendChild(metricsEl);
    } else {
      const msg = document.createElement("p");
      const isGeminiLogin = snap.id === "gemini_web";
      msg.className = `provider-msg ${snap.status === "error" ? "error" : ""} ${isGeminiLogin ? "clickable" : ""}`;
      msg.textContent = snap.error ?? "データなし";
      if (isGeminiLogin) {
        msg.addEventListener("click", () => {
          void invoke("open_gemini_login");
        });
      }
      card.appendChild(msg);
    }

    providersEl.appendChild(card);
  }

  if (lastFetchedMs > 0) {
    updatedLabelEl.textContent = formatTime(lastFetchedMs);
  }
  void syncWindowHeight();
}

function updatePinUi(): void {
  pinBtn.classList.toggle("active", alwaysOnTop);
  pinBtn.setAttribute("aria-pressed", String(alwaysOnTop));
  pinBtn.title = alwaysOnTop ? "常に最前面：ON" : "常に最前面：OFF";
}

async function refreshQuotas(): Promise<void> {
  if (isFetching) return;
  isFetching = true;
  refreshBtn.classList.add("spinning");
  try {
    snapshots = await invoke<ProviderSnapshot[]>("fetch_quotas");
    lastFetchedMs = Date.now();
    render();
  } catch (err) {
    providersEl.innerHTML = `<p class="provider-msg error">取得エラー: ${String(err)}</p>`;
    void syncWindowHeight();
  } finally {
    isFetching = false;
    refreshBtn.classList.remove("spinning");
  }
}

function syncToggleCheckboxes(): void {
  toggleClaude.checked = enabledProviders.claude;
  toggleAntigravity.checked = enabledProviders.antigravity;
  toggleGeminiWeb.checked = enabledProviders.geminiWeb;
  toggleCodex.checked = enabledProviders.codex;
}

async function init(): Promise<void> {
  let intervalSec = DEFAULT_INTERVAL_SEC;
  try {
    const settings = await invoke<WidgetSettings>("get_settings");
    alwaysOnTop = settings.alwaysOnTop;
    intervalSec = Math.max(60, settings.refreshIntervalSec || DEFAULT_INTERVAL_SEC);
    applyOpacity(settings.opacity ?? DEFAULT_OPACITY);
    if (settings.enabledProviders) {
      enabledProviders = { ...enabledProviders, ...settings.enabledProviders };
    }
  } catch {
    applyOpacity(DEFAULT_OPACITY);
  }
  updatePinUi();
  syncToggleCheckboxes();

  const onProviderToggle = async () => {
    enabledProviders = {
      claude: toggleClaude.checked,
      antigravity: toggleAntigravity.checked,
      geminiWeb: toggleGeminiWeb.checked,
      codex: toggleCodex.checked,
    };
    try {
      await invoke("set_enabled_providers", { enabled: enabledProviders });
    } catch {
      // ignore
    }
    void refreshQuotas();
  };
  toggleClaude.addEventListener("change", onProviderToggle);
  toggleAntigravity.addEventListener("change", onProviderToggle);
  toggleGeminiWeb.addEventListener("change", onProviderToggle);
  toggleCodex.addEventListener("change", onProviderToggle);

  pinBtn.addEventListener("click", async () => {
    alwaysOnTop = !alwaysOnTop;
    updatePinUi();
    try {
      await invoke("set_always_on_top", { enabled: alwaysOnTop });
    } catch {
      alwaysOnTop = !alwaysOnTop;
      updatePinUi();
    }
  });

  settingsBtn.addEventListener("click", () => {
    const nextOpen = settingsPanelEl.hidden;
    settingsPanelEl.hidden = !nextOpen;
    settingsBtn.classList.toggle("active", nextOpen);
    settingsBtn.setAttribute("aria-expanded", String(nextOpen));
    void syncWindowHeight();
  });

  opacityRangeEl.addEventListener("input", () => {
    widgetEl.classList.add("previewing-opacity");
    applyOpacity(Number(opacityRangeEl.value) / 100);
  });

  const commitOpacity = () => {
    widgetEl.classList.remove("previewing-opacity");
    void invoke("set_opacity", { opacity: widgetOpacity });
  };
  opacityRangeEl.addEventListener("change", commitOpacity);
  opacityRangeEl.addEventListener("pointerup", commitOpacity);

  refreshBtn.addEventListener("click", () => {
    void refreshQuotas();
  });

  hideBtn.addEventListener("click", () => {
    void invoke("hide_to_tray");
  });

  window.addEventListener("focus", () => {
    if (Date.now() - lastFetchedMs >= 60_000) {
      void refreshQuotas();
    }
  });

  try {
    await listen<ProviderSnapshot>("gemini-updated", (event) => {
      if (!enabledProviders.geminiWeb) return;
      const idx = snapshots.findIndex((s) => s.id === "gemini_web");
      if (idx >= 0) {
        snapshots[idx] = event.payload;
      } else {
        snapshots.push(event.payload);
      }
      lastFetchedMs = Date.now();
      render();
    });
  } catch {
    // ブラウザ単体プレビュー時などは無視
  }

  await refreshQuotas();

  // 定期ポーリング
  window.setInterval(() => {
    void refreshQuotas();
  }, intervalSec * 1000);

  // カウントダウン表示だけ毎分更新
  window.setInterval(() => {
    if (snapshots.length > 0) render();
  }, 60_000);
}

void init();

export type ProviderStatus = "ok" | "error" | "unconfigured";

export interface QuotaMetric {
  id: string;
  label: string;
  remainingPercent: number;
  resetAt: string | null;
  detail: string | null;
}

export interface ProviderSnapshot {
  id: string;
  name: string;
  subtitle: string | null;
  status: ProviderStatus;
  metrics: QuotaMetric[];
  error: string | null;
  updatedAt: string;
}

export interface EnabledProviders {
  claude: boolean;
  antigravity: boolean;
  geminiWeb: boolean;
  codex: boolean;
}

export interface WidgetSettings {
  x: number | null;
  y: number | null;
  alwaysOnTop: boolean;
  refreshIntervalSec: number;
  opacity: number;
  enabledProviders?: EnabledProviders;
}

import type { Provider } from "@/types";
import type { AppId } from "@/lib/api/types";
import { extractProviderBaseUrl } from "@/utils/codexConfigUtils";
export function hasNativeXinduUsage(provider: Provider, app: AppId): boolean {
  if (app !== "claude" && app !== "codex") return false;
  try {
    const url = new URL(extractProviderBaseUrl(provider.settingsConfig) ?? "");
    return (
      url.protocol === "https:" &&
      url.hostname === "xindu.xyz" &&
      (!url.port || url.port === "443") &&
      !url.username &&
      !url.password
    );
  } catch {
    return false;
  }
}

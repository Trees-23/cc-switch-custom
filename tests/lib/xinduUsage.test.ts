import { describe, expect, it } from "vitest";
import { hasNativeXinduUsage } from "@/lib/xinduUsage";
import type { Provider } from "@/types";
describe("built-in XinDu quota", () => {
  const provider = (base: string, tool: "claude" | "codex"): Provider => ({
    id: "new",
    name: "Any name",
    settingsConfig:
      tool === "claude"
        ? {
            env: {
              ANTHROPIC_BASE_URL: base,
              ANTHROPIC_AUTH_TOKEN: "synthetic",
            },
          }
        : {
            auth: { OPENAI_API_KEY: "synthetic" },
            config: `model_provider='custom'\n[model_providers.custom]\nbase_url='${base}'\n`,
          },
  });
  it("enables new Claude and Codex providers without generated scripts", () => {
    for (const tool of ["claude", "codex"] as const)
      for (const base of [
        "https://xindu.xyz",
        "https://xindu.xyz/v1",
        "https://xindu.xyz/v1/",
      ])
        expect(hasNativeXinduUsage(provider(base, tool), tool)).toBe(true);
  });
  it("rejects similar hosts, insecure URLs and other tools", () => {
    for (const base of [
      "https://xindu.xyz.evil.invalid/v1",
      "http://xindu.xyz/v1",
      "https://name:password@xindu.xyz/v1",
      "https://xindu.xyz:8443/v1",
    ])
      expect(hasNativeXinduUsage(provider(base, "claude"), "claude")).toBe(
        false,
      );
    expect(
      hasNativeXinduUsage(provider("https://xindu.xyz", "claude"), "gemini"),
    ).toBe(false);
  });
});

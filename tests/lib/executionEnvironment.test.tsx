import { subscriptionApi } from "@/lib/api/subscription";
import type { ReactNode } from "react";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import {
  initializeExecutionEnvironments,
  selectExecutionEnvironment,
  environmentFor,
  executionEnvironmentSnapshot,
} from "@/lib/executionEnvironment";
import { providersApi } from "@/lib/api/providers";
import { proxyApi } from "@/lib/api/proxy";
import { usageApi } from "@/lib/api/usage";
import { providersQueryOptions } from "@/lib/query/queries";
import { checkAllEnvConflicts } from "@/lib/api/env";
import { syncModelsDevPricingOnStartup } from "@/lib/modelsDevAutoSync";
import { usageKeys } from "@/lib/query/usage";
import { EnvironmentSelector } from "@/components/shell/EnvironmentSelector";
import { createEditProviderStore } from "@/components/providers/editProviderStore";
import type { Provider } from "@/types";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const call = vi.mocked(invoke);
const provider: Provider = {
  id: "source-id",
  name: "XinDu-GPT · 备用",
  settingsConfig: {
    auth: { OPENAI_API_KEY: "synthetic" },
    config: "model='example'",
  },
};

async function initialize(enabled = true) {
  call.mockResolvedValueOnce({ enabled, initial: "wsl", wslAvailable: true });
  await initializeExecutionEnvironments();
  call.mockClear();
}

beforeEach(async () => {
  call.mockReset();
  await initialize();
});
afterEach(async () => {
  call.mockReset();
  await initialize(false);
});

describe("execution environment integration", () => {
  it("uses Win in the collapsed sidebar and preserves the full accessible environment name", () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const view = render(
      <QueryClientProvider client={client}>
        <EnvironmentSelector collapsed />
      </QueryClientProvider>,
    );
    expect(screen.getByRole("button", { name: "Windows" })).toHaveTextContent(
      /^Win$/,
    );
    expect(screen.getByRole("button", { name: "WSL" })).toHaveTextContent(
      /^WSL$/,
    );
    view.rerender(
      <QueryClientProvider client={client}>
        <EnvironmentSelector collapsed={false} />
      </QueryClientProvider>,
    );
    expect(screen.getByRole("button", { name: "Windows" })).toHaveTextContent(
      /^Windows$/,
    );
  });
  it("BrimDeck import captures the viewed environment without switching a provider", async () => {
    call.mockResolvedValue(true);
    await providersApi.addToBrimDeck("source-id", "codex");
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenLastCalledWith("add_provider_to_brimdeck", {
      environment: "wsl",
      tool: "codex",
      id: "source-id",
    });
    selectExecutionEnvironment("windows");
    await providersApi.addToBrimDeck("source-id", "claude");
    expect(call).toHaveBeenLastCalledWith("add_provider_to_brimdeck", {
      environment: "windows",
      tool: "claude",
      id: "source-id",
    });
  });
  it("does not prefetch unsupported tools through legacy paths or legacy cache keys", async () => {
    const options = providersQueryOptions("zcode");
    expect(options.enabled).toBe(false);
    expect(options.queryKey).toEqual([
      "providers",
      "zcode",
      "environment",
      "unsupported",
    ]);
    expect(await options.queryFn()).toEqual({
      providers: {},
      currentProviderId: "",
    });
    expect(call).not.toHaveBeenCalled();
  });

  it("pauses legacy automatic pricing sync and host environment scans", async () => {
    expect(await syncModelsDevPricingOnStartup()).toMatchObject({
      skipped: true,
    });
    expect(await checkAllEnvConflicts()).toEqual({
      claude: [],
      codex: [],
      gemini: [],
      grokbuild: [],
    });
    expect(call).not.toHaveBeenCalled();
  });

  it("view selection does not invoke a credential switch", () => {
    expect(environmentFor("codex")).toBe("wsl");
    selectExecutionEnvironment("windows");
    expect(environmentFor("claude")).toBe("windows");
    expect(environmentFor("gemini")).toBeUndefined();
    expect(call).not.toHaveBeenCalled();
  });

  it("original Use sends only the selected target and stable supplier id", async () => {
    call.mockResolvedValueOnce({ warnings: [] });
    await providersApi.switch(provider.id, "codex");
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith("switch_environment_provider", {
      environment: "wsl",
      tool: "codex",
      id: "source-id",
    });
  });

  it("keeps the target fixed while an operation is in flight", async () => {
    let finish!: (value: unknown) => void;
    call.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    const pending = providersApi.switch(provider.id, "codex");
    expect(executionEnvironmentSnapshot().busy).toBe(true);
    selectExecutionEnvironment("windows");
    expect(environmentFor("codex")).toBe("wsl");
    finish({ warnings: [] });
    await pending;
    selectExecutionEnvironment("windows");
    expect(environmentFor("codex")).toBe("windows");
  });

  it("uses original source names and editor bases for add/update", async () => {
    const editor = { base: { config: "model='before'" } };
    call.mockResolvedValue({ clientConfigChanged: false });
    await providersApi.add(provider, "codex", false, editor);
    expect(call).toHaveBeenLastCalledWith("save_environment_provider", {
      environment: "wsl",
      tool: "codex",
      provider,
      editor,
      adding: true,
    });
    selectExecutionEnvironment("windows");
    await providersApi.update(provider, "codex", undefined, editor);
    expect(call).toHaveBeenLastCalledWith("save_environment_provider", {
      environment: "windows",
      tool: "codex",
      provider,
      editor,
      adding: false,
    });
  });

  it("a failed scoped operation never retries a legacy command", async () => {
    call.mockRejectedValueOnce(new Error("WSL unavailable"));
    await expect(providersApi.switch(provider.id, "codex")).rejects.toThrow(
      "WSL unavailable",
    );
    expect(call).toHaveBeenCalledTimes(1);
    expect(executionEnvironmentSnapshot().busy).toBe(false);
  });

  it("query functions capture the target and caches separate environments", async () => {
    const wsl = providersQueryOptions("codex");
    const wslUsage = usageKeys.script(provider.id, "codex");
    selectExecutionEnvironment("windows");
    const windows = providersQueryOptions("codex");
    expect(wsl.queryKey).not.toEqual(windows.queryKey);
    expect(wslUsage).not.toEqual(usageKeys.script(provider.id, "codex"));
    call.mockResolvedValueOnce({
      providers: { [provider.id]: provider },
      currentProviderId: provider.id,
    });
    const result = await wsl.queryFn();
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith("get_environment_providers", {
      environment: "wsl",
      tool: "codex",
    });
    expect(result.currentProviderId).toBe(provider.id);
    expect(result.providers[provider.id].name).toBe(provider.name);
  });

  it("usage queries refer to the selected environment instead of legacy credential lookup", async () => {
    call.mockResolvedValueOnce({ success: true, data: [] });
    await usageApi.query(provider.id, "codex");
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith("query_environment_provider_usage", {
      environment: "wsl",
      tool: "codex",
      id: provider.id,
    });
  });

  it("sort and script test use the selected supplier library", async () => {
    call.mockResolvedValue(true);
    await providersApi.updateSortOrder(
      [{ id: provider.id, sortIndex: 2 }],
      "codex",
    );
    expect(call).toHaveBeenLastCalledWith(
      "update_environment_providers_sort_order",
      {
        environment: "wsl",
        tool: "codex",
        updates: [{ id: provider.id, sortIndex: 2 }],
      },
    );
    await usageApi.testScript(provider.id, "codex", "synthetic script");
    expect(call).toHaveBeenLastCalledWith(
      "test_environment_usage_script",
      expect.objectContaining({
        environment: "wsl",
        tool: "codex",
        id: provider.id,
        scriptCode: "synthetic script",
      }),
    );
    expect(call.mock.calls.some(([name]) => name === "testUsageScript")).toBe(
      false,
    );
  });

  it("Claude plan calls pin the query environment and keep legacy signature", async () => {
    selectExecutionEnvironment("windows");
    call.mockResolvedValue(null);
    await subscriptionApi.getClaudeDefaultPlan("wsl");
    expect(call).toHaveBeenLastCalledWith(
      "get_environment_claude_default_plan",
      { environment: "wsl" },
    );
    await subscriptionApi.getClaudeDefaultPlan(null);
    expect(call).toHaveBeenLastCalledWith("get_claude_default_plan");
  });

  it("unadapted route actions cannot reach the legacy mutation endpoints", async () => {
    await expect(
      proxyApi.setProxyTakeoverForApp("codex", true),
    ).rejects.toThrow("双环境适配");
    expect(call).not.toHaveBeenCalled();
  });

  it("terminal and live import retain the target captured at invocation", async () => {
    call.mockResolvedValue(true);
    await providersApi.openTerminal(provider.id, "codex", {
      cwd: "D:/synthetic",
      extraArgs: "--synthetic",
    });
    expect(call).toHaveBeenLastCalledWith(
      "open_environment_provider_terminal",
      expect.objectContaining({
        environment: "wsl",
        tool: "codex",
        id: provider.id,
        cwd: "D:/synthetic",
        extraArgs: "--synthetic",
      }),
    );
    selectExecutionEnvironment("windows");
    await providersApi.importDefault("claude");
    expect(call).toHaveBeenLastCalledWith("import_environment_default_config", {
      environment: "windows",
      tool: "claude",
    });
  });

  it("managed account quota keys also carry an explicit environment", async () => {
    call.mockResolvedValue({ success: false, tiers: [] });
    await subscriptionApi.getCodexOauthQuota("synthetic-account", "wsl");
    expect(call).toHaveBeenLastCalledWith(
      "get_environment_codex_account_quota",
      { environment: "wsl", accountId: "synthetic-account" },
    );
    selectExecutionEnvironment("windows");
    await subscriptionApi.getClaudeAccountQuota("synthetic-account", "wsl");
    expect(call).toHaveBeenLastCalledWith(
      "get_environment_claude_account_quota",
      { environment: "wsl", accountId: "synthetic-account" },
    );
  });

  it("official quota reads carry the selected target and never call the host quota endpoint", async () => {
    call.mockResolvedValueOnce({
      success: false,
      tiers: [],
      credentialStatus: "not_found",
    });
    await subscriptionApi.getQuota("codex");
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith("get_environment_subscription_quota", {
      environment: "wsl",
      tool: "codex",
    });
  });

  it("quota callers may pin the environment captured by their query key", async () => {
    selectExecutionEnvironment("windows");
    call.mockResolvedValueOnce({ success: false, tiers: [] });
    await subscriptionApi.getQuota("codex", undefined, "wsl");
    expect(call).toHaveBeenCalledWith("get_environment_subscription_quota", {
      environment: "wsl",
      tool: "codex",
    });
  });

  it("normal launches retain original provider commands", async () => {
    await initialize(false);
    call.mockResolvedValueOnce({ warnings: [] });
    await providersApi.switch(provider.id, "codex");
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith("switch_provider", {
      id: provider.id,
      app: "codex",
    });
  });

  it("shows only Windows/WSL and blocks environment changes while the original editor is open", () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const store = createEditProviderStore();
    const wrapper = ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
    const view = render(
      <EnvironmentSelector collapsed={false} editStore={store} />,
      {
        wrapper,
      },
    );
    expect(screen.queryByText(/Ubuntu/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "WSL" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    act(() => store.open(provider));
    expect(screen.getByRole("button", { name: "Windows" })).toBeDisabled();
    act(() => store.close());
    fireEvent.click(screen.getByRole("button", { name: "Windows" }));
    expect(screen.getByRole("button", { name: "Windows" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    expect(call).not.toHaveBeenCalled();
    view.unmount();
  });
});

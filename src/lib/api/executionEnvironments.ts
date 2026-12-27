import { invoke } from "@tauri-apps/api/core";

export type ExecutionEnvironmentId =
  | { kind: "windows" }
  | { kind: "wsl"; distribution: string; user: string };

export type EnvironmentTool = "claude" | "codex";

export interface LegacyEnvironmentBinding {
  tool: EnvironmentTool;
  environment: ExecutionEnvironmentId;
  directory: string;
  providerId: string | null;
}

/** Shared library metadata; contains no credentials or implicit display binding. */
export interface EnvironmentProviderReference {
  tool: EnvironmentTool;
  id: string;
  name: string;
  official: boolean;
}

export const executionEnvironmentsApi = {
  previewMigration(): Promise<LegacyEnvironmentBinding[]> {
    return invoke("get_execution_environment_legacy_plan");
  },
  getProviderCatalog(): Promise<EnvironmentProviderReference[]> {
    return invoke("get_execution_environment_provider_catalog");
  },
};

export interface EnvironmentAvailability {
  enabled: boolean;
  initial: "windows" | "wsl";
  wslAvailable: boolean;
}
export interface EnvironmentProviderSnapshot {
  providers: Record<string, import("@/types").Provider>;
  currentProviderId: string;
}
export const environmentProviderApi = {
  availability: () =>
    invoke<EnvironmentAvailability>("get_execution_environments"),
  get: (environment: "windows" | "wsl", tool: EnvironmentTool) =>
    invoke<EnvironmentProviderSnapshot>("get_environment_providers", {
      environment,
      tool,
    }),
  switch: (environment: "windows" | "wsl", tool: EnvironmentTool, id: string) =>
    invoke<import("./providers").SwitchResult>("switch_environment_provider", {
      environment,
      tool,
      id,
    }),
  save: (
    environment: "windows" | "wsl",
    tool: EnvironmentTool,
    provider: import("@/types").Provider,
    editor: unknown,
    adding: boolean,
  ) =>
    invoke<import("./providers").ProviderMutationResult>(
      "save_environment_provider",
      { environment, tool, provider, editor, adding },
    ),
  updateSortOrder: (
    environment: "windows" | "wsl",
    tool: EnvironmentTool,
    updates: import("./providers").ProviderSortUpdate[],
  ) =>
    invoke<boolean>("update_environment_providers_sort_order", {
      environment,
      tool,
      updates,
    }),
  delete: (environment: "windows" | "wsl", tool: EnvironmentTool, id: string) =>
    invoke<boolean>("delete_environment_provider", { environment, tool, id }),
  editorView: (
    environment: "windows" | "wsl",
    tool: EnvironmentTool,
    settings: unknown,
    category?: string,
    meta?: unknown,
    providerId?: string,
  ) =>
    invoke<import("./providers").ProviderEditorView>(
      "get_environment_provider_editor_view",
      { environment, tool, settings, category, meta, providerId },
    ),
};

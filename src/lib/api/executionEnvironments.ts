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

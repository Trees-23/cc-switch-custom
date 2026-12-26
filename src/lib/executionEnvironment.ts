import { useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import type {
  EnvironmentAvailability,
  EnvironmentTool,
} from "./api/executionEnvironments";

export type EnvironmentSelection = "windows" | "wsl";
type SelectionState = {
  enabled: boolean;
  selection: EnvironmentSelection;
  wslAvailable: boolean;
  busy: boolean;
};
let current: SelectionState = {
  enabled: false,
  selection: "windows",
  wslAvailable: false,
  busy: false,
};
const listeners = new Set<() => void>();
const emit = () => listeners.forEach((listener) => listener());
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};

/** Initialized before App mounts; a scoped launch never briefly queries legacy state. */
export async function initializeExecutionEnvironments(): Promise<void> {
  const availability = await invoke<EnvironmentAvailability>(
    "get_execution_environments",
  );
  current = {
    enabled: availability.enabled,
    selection: availability.initial,
    wslAvailable: availability.wslAvailable,
    busy: false,
  };
  emit();
}

export const useExecutionEnvironment = () =>
  useSyncExternalStore(subscribe, () => current);
export const executionEnvironmentSnapshot = () => current;
export const environmentFor = (
  app: string,
): EnvironmentSelection | undefined =>
  current.enabled && (app === "claude" || app === "codex")
    ? current.selection
    : undefined;
export const environmentTool = (app: string): EnvironmentTool => {
  if (app !== "claude" && app !== "codex")
    throw new Error("该工具尚未接入双环境配置");
  return app;
};

export function selectExecutionEnvironment(
  selection: EnvironmentSelection,
): void {
  if (!current.enabled || current.busy || selection === current.selection)
    return;
  if (selection === "wsl" && !current.wslAvailable)
    throw new Error("尚未绑定 WSL 配置目录");
  current = { ...current, selection };
  emit();
}

/** Keep environment selection stable until a mutating invoke has settled. */
export async function runEnvironmentMutation<T>(
  action: () => Promise<T>,
): Promise<T> {
  if (current.busy) throw new Error("当前环境操作尚未完成，请稍后重试");
  current = { ...current, busy: true };
  emit();
  try {
    return await action();
  } finally {
    current = { ...current, busy: false };
    emit();
  }
}

export function refuseUnscopedEnvironmentAction(app: string): void {
  if (environmentFor(app))
    throw new Error("此功能的双环境适配尚未完成，当前未执行任何操作");
}

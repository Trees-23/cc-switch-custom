import { useSyncExternalStore } from "react";
import { useIsMutating } from "@tanstack/react-query";
import {
  useExecutionEnvironment,
  selectExecutionEnvironment,
} from "@/lib/executionEnvironment";
import type { EditProviderStore } from "@/components/providers/editProviderStore";
import { cn } from "@/lib/utils";

export function EnvironmentSelector({
  collapsed,
  disabled,
  editStore,
}: {
  collapsed: boolean;
  disabled?: boolean;
  editStore?: EditProviderStore;
}) {
  const state = useExecutionEnvironment();
  const mutations = useIsMutating();
  const editing = useSyncExternalStore(
    editStore?.subscribe ?? (() => () => {}),
    editStore?.getSnapshot ?? (() => null),
  );
  if (!state.enabled) return null;
  const blocked = disabled || state.busy || Boolean(editing) || mutations > 0;
  return (
    <div className="mx-2 mb-2 shrink-0" role="group" aria-label="配置环境">
      <div
        className={cn(
          "relative isolate flex rounded-control bg-subtle p-0.5",
          collapsed && "flex-col",
        )}
      >
        <span
          aria-hidden="true"
          className={cn(
            "pointer-events-none absolute -z-10 rounded-control bg-surface shadow-v7-sm transition-transform motion-reduce:transition-none",
            collapsed
              ? "inset-x-0.5 top-0.5 h-[calc(50%-2px)]"
              : "inset-y-0.5 start-0.5 w-[calc(50%-2px)]",
            state.selection === "wsl" &&
              (collapsed ? "translate-y-full" : "translate-x-full"),
          )}
        />
        {(["windows", "wsl"] as const).map((environment) => (
          <button
            type="button"
            key={environment}
            aria-pressed={state.selection === environment}
            aria-label={environment === "windows" ? "Windows" : "WSL"}
            title={environment === "windows" ? "Windows" : "WSL"}
            disabled={blocked || (environment === "wsl" && !state.wslAvailable)}
            onClick={() => selectExecutionEnvironment(environment)}
            className={cn(
              "min-w-0 flex-1 rounded-control px-1 py-1 text-caption transition-colors disabled:cursor-default disabled:opacity-50",
              state.selection === environment ? "text-fg-1" : "text-fg-3",
            )}
          >
            {environment === "windows"
              ? collapsed
                ? "Win"
                : "Windows"
              : "WSL"}
          </button>
        ))}
      </div>
    </div>
  );
}

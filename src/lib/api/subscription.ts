import { environmentFor, environmentTool } from "@/lib/executionEnvironment";
import { invoke } from "@tauri-apps/api/core";
import type {
  AgyAccountQuota,
  ClaudeAccountPlan,
  ClaudeAccountQuota,
  SubscriptionQuota,
} from "@/types/subscription";

export const subscriptionApi = {
  getQuota: (
    tool: string,
    options?: { force?: boolean; maxAgeSecs?: number },
    target: "windows" | "wsl" | null | undefined = environmentFor(tool),
  ): Promise<SubscriptionQuota> =>
    target
      ? invoke("get_environment_subscription_quota", {
          environment: target,
          tool: environmentTool(tool),
        })
      : invoke("get_subscription_quota", { tool, ...options }),
  getCodexOauthQuota: (
    accountId: string | null,
    target: "windows" | "wsl" | null | undefined = environmentFor("codex"),
  ): Promise<SubscriptionQuota> =>
    target
      ? invoke("get_environment_codex_account_quota", {
          environment: target,
          accountId,
        })
      : invoke("get_codex_oauth_quota", { accountId }),
  getXaiOauthQuota: (accountId: string | null): Promise<SubscriptionQuota> =>
    invoke("get_xai_oauth_quota", { accountId }),
  /** 绑了账号的 Claude 官方卡：按那个账号自己的登录查，带上它的套餐 */
  getClaudeAccountQuota: (
    accountId: string,
    target: "windows" | "wsl" | null | undefined = environmentFor("claude"),
  ): Promise<ClaudeAccountQuota> =>
    target
      ? invoke("get_environment_claude_account_quota", {
          environment: target,
          accountId,
        })
      : invoke("get_claude_account_quota", { accountId }),
  /** Claude Code 默认登录的套餐（没绑账号的官方卡显示） */
  getClaudeDefaultPlan: (
    target: "windows" | "wsl" | null | undefined = environmentFor("claude"),
  ): Promise<ClaudeAccountPlan | null> =>
    target
      ? invoke("get_environment_claude_default_plan", { environment: target })
      : invoke("get_claude_default_plan"),
  getAgyAccountQuota: (
    accountId: string,
    force = false,
    maxAgeSecs?: number,
  ): Promise<AgyAccountQuota> =>
    invoke("agy_account_quota", {
      accountId,
      ...(force ? { force } : {}),
      ...(maxAgeSecs !== undefined ? { maxAgeSecs } : {}),
    }),
  /** 只读本地保存的 Antigravity 额度快照，不读钥匙串、不启动 `agy`。 */
  getAgyAccountLastQuota: (
    accountId: string,
  ): Promise<SubscriptionQuota | null> =>
    invoke("agy_account_last_quota", { accountId }),
  getCodingPlanQuota: (
    baseUrl: string,
    apiKey: string,
    // 火山方舟用账号 AK/SK 签名查询用量；其他供应商不传。
    accessKeyId?: string,
    secretAccessKey?: string,
    // 智谱团队版（zhipu_team）靠显式标识路由（base_url 与个人版相同无法区分）。
    codingPlanProvider?: string,
    teamOrganizationId?: string,
    teamProjectId?: string,
  ): Promise<SubscriptionQuota> =>
    invoke("get_coding_plan_quota", {
      baseUrl,
      apiKey,
      accessKeyId,
      secretAccessKey,
      codingPlanProvider,
      teamOrganizationId,
      teamProjectId,
    }),
  getBalance: (
    baseUrl: string,
    apiKey: string,
  ): Promise<import("@/types").UsageResult> =>
    invoke("get_balance", { baseUrl, apiKey }),
};

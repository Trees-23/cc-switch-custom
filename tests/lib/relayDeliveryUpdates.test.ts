import { beforeEach, describe, expect, it, vi } from "vitest";
const mocks = vi.hoisted(() => ({ invoke: vi.fn(), check: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/app", () => ({ getVersion: async () => "4.0.61" }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: mocks.check }));
import { checkForUpdate } from "@/lib/updater";
describe("personal delivery updates", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });
  it("never loads the official updater for a manual delivery profile", async () => {
    mocks.invoke.mockResolvedValue({ manualUpdatesOnly: true });
    expect(await checkForUpdate()).toEqual({ status: "up-to-date" });
    expect(mocks.check).not.toHaveBeenCalled();
  });
  it("preserves the ordinary updater when no personal profile is active", async () => {
    mocks.invoke.mockResolvedValue({ manualUpdatesOnly: false });
    mocks.check.mockResolvedValue(null);
    await checkForUpdate();
    expect(mocks.check).toHaveBeenCalledTimes(1);
  });
});

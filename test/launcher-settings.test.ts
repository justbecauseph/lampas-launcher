import {
  afterAll,
  afterEach,
  beforeEach,
  describe,
  expect,
  mock,
  spyOn,
  test,
} from "bun:test";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { zipSync } from "fflate";

const testRoot = fs.mkdtempSync(
  path.join(os.tmpdir(), "lampas-launcher-test-"),
);
const userDataDir = path.join(testRoot, "user-data");

mock.module("electron", () => ({
  app: { getPath: () => userDataDir },
  shell: { openExternal: async () => undefined },
}));

const { ConfigManager, PortalPolicy } = await import("../src/config");
const { CredentialStore } = await import("../src/credential-store");
const { ClientModManager, ResourcePackManager, ShaderPackManager } =
  await import("../src/client-mods");
const { parseJavaArgs } = await import("../src/game-runner");
const { LauncherLogger } = await import("../src/logger");

beforeEach(() => {
  PortalPolicy.configureDevelopmentPolicy({ allowLoopback: true });
  // Keep credentials in this file's user-data folder, so a session another
  // test file saved is never restored into these configs.
  CredentialStore.resetForTesting();
  ConfigManager.resetForTesting();
  ConfigManager.set({
    gameDir: path.join(testRoot, "game"),
    customClientMods: [],
    customShaderPacks: [],
    disabledClientMods: [],
  });
});

// The import check only reads the ZIP local-file-header signature (PK).
function writeZip(target: string): void {
  fs.writeFileSync(
    target,
    Buffer.concat([Buffer.from([0x50, 0x4b, 0x03, 0x04]), Buffer.alloc(26)]),
  );
}

afterAll(() => {
  PortalPolicy.resetForTesting();
  if (path.resolve(testRoot).startsWith(path.resolve(os.tmpdir()))) {
    fs.rmSync(testRoot, { recursive: true, force: true });
  }
});

describe("launcher settings", () => {
  test("parses quoted Java arguments without corrupting Windows paths", () => {
    expect(
      parseJavaArgs(
        '-Dlabel="Lampas client" -Dpath=C:\\Games\\Lampas -XX:+UseStringDeduplication',
      ),
    ).toEqual([
      "-Dlabel=Lampas client",
      "-Dpath=C:\\Games\\Lampas",
      "-XX:+UseStringDeduplication",
    ]);
    expect(() => parseJavaArgs('-Dlabel="unfinished')).toThrow(
      "A quote in the Java arguments isn't closed.",
    );
  });

  test("tracks, disables, and removes an imported local mod", () => {
    const source = path.join(testRoot, "example-client.jar");
    fs.writeFileSync(source, "test mod");

    ClientModManager.add([source]);
    const enabledPath = path.join(
      testRoot,
      "game",
      "mods",
      "example-client.jar",
    );
    const disabledPath = `${enabledPath}.disabled`;
    expect(fs.existsSync(enabledPath)).toBe(true);
    expect(ConfigManager.get().customClientMods?.[0]?.enabled).toBe(true);

    ClientModManager.setEnabled("example-client.jar", false);
    expect(fs.existsSync(enabledPath)).toBe(false);
    expect(fs.existsSync(disabledPath)).toBe(true);

    ClientModManager.remove("example-client.jar");
    expect(fs.existsSync(disabledPath)).toBe(false);
    expect(ConfigManager.get().customClientMods).toEqual([]);
  });

  test("imports and removes a local shader pack in shaderpacks/", () => {
    const source = path.join(testRoot, "Complementary.zip");
    writeZip(source);

    ShaderPackManager.add([source]);
    const installed = path.join(
      testRoot,
      "game",
      "shaderpacks",
      "Complementary.zip",
    );
    expect(fs.existsSync(installed)).toBe(true);
    expect(ConfigManager.get().customShaderPacks?.[0]?.filename).toBe(
      "Complementary.zip",
    );

    // Re-importing the same pack replaces it instead of failing.
    ShaderPackManager.add([source]);
    expect(ConfigManager.get().customShaderPacks).toHaveLength(1);
    expect(
      fs
        .readdirSync(path.dirname(installed))
        .filter((f) => f.startsWith(".importing-") || f.endsWith(".bak")),
    ).toEqual([]);

    ShaderPackManager.remove("Complementary.zip");
    expect(fs.existsSync(installed)).toBe(false);
    expect(ConfigManager.get().customShaderPacks).toEqual([]);
  });

  test("a selection with a rejected file copies nothing, so it can be retried", () => {
    const modsDir = path.join(testRoot, "game", "mods");
    const goodMod = path.join(testRoot, "batch-good.jar");
    fs.writeFileSync(goodMod, "good mod");
    expect(() =>
      ClientModManager.add([goodMod, path.join(testRoot, "batch-missing.jar")]),
    ).toThrow("Mod file not found");
    expect(fs.existsSync(path.join(modsDir, "batch-good.jar"))).toBe(false);
    expect(ConfigManager.get().customClientMods).toEqual([]);
    ClientModManager.add([goodMod]);
    expect(
      ConfigManager.get().customClientMods?.map((mod) => mod.filename),
    ).toEqual(["batch-good.jar"]);

    const shaderDir = path.join(testRoot, "game", "shaderpacks");
    const goodPack = path.join(testRoot, "Batch.zip");
    writeZip(goodPack);
    const notZip = path.join(testRoot, "Batch-broken.zip");
    fs.writeFileSync(notZip, "plain text");
    expect(() => ShaderPackManager.add([goodPack, notZip])).toThrow(
      "not a valid shader pack",
    );
    expect(fs.existsSync(path.join(shaderDir, "Batch.zip"))).toBe(false);
    expect(ConfigManager.get().customShaderPacks).toEqual([]);
    ShaderPackManager.add([goodPack]);
    expect(
      ConfigManager.get().customShaderPacks?.map((pack) => pack.filename),
    ).toEqual(["Batch.zip"]);
  });

  test("a copy that fails midway removes the files copied in that call", () => {
    const shaderDir = path.join(testRoot, "game", "shaderpacks");
    const first = path.join(testRoot, "Midway-a.zip");
    const second = path.join(testRoot, "Midway-b.zip");
    writeZip(first);
    writeZip(second);

    const originalRename = fs.renameSync.bind(fs);
    const renameSpy = spyOn(fs, "renameSync").mockImplementation(
      (oldP: any, newP: any) => {
        if (
          path.basename(String(newP)) === "Midway-b.zip" &&
          path.basename(String(oldP)).startsWith(".importing-")
        ) {
          throw new Error(
            "Simulated disk failure during shader pack promotion",
          );
        }
        return originalRename(oldP, newP);
      },
    );
    try {
      expect(() => ShaderPackManager.add([first, second])).toThrow(
        "Simulated disk failure during shader pack promotion",
      );
    } finally {
      renameSpy.mockRestore();
    }

    expect(fs.existsSync(path.join(shaderDir, "Midway-a.zip"))).toBe(false);
    expect(
      fs.readdirSync(shaderDir).filter((f) => f.startsWith(".importing-")),
    ).toEqual([]);
    expect(ConfigManager.get().customShaderPacks).toEqual([]);
    ShaderPackManager.add([first]);
    expect(
      ConfigManager.get().customShaderPacks?.map((pack) => pack.filename),
    ).toEqual(["Midway-a.zip"]);
  });

  test("rejects shader packs that are not ZIP archives or would overwrite pack files", () => {
    const fake = path.join(testRoot, "not-really.zip");
    fs.writeFileSync(fake, "plain text");
    expect(() => ShaderPackManager.add([fake])).toThrow(
      "not a valid shader pack",
    );

    const jar = path.join(testRoot, "wrong-type.jar");
    writeZip(jar);
    expect(() => ShaderPackManager.add([jar])).toThrow(
      "Only local .zip files can be added as shader packs.",
    );

    const shaderDir = path.join(testRoot, "game", "shaderpacks");
    fs.mkdirSync(shaderDir, { recursive: true });
    writeZip(path.join(shaderDir, "PackManaged.zip"));
    const source = path.join(testRoot, "PackManaged.zip");
    writeZip(source);
    expect(() => ShaderPackManager.add([source])).toThrow(
      "not a launcher-managed local shader pack",
    );
    expect(() => ShaderPackManager.remove("../PackManaged.zip")).toThrow(
      "Unknown local shader pack",
    );
  });

  test("rejects path traversal in local mod operations", () => {
    ConfigManager.set({
      customClientMods: [
        {
          filename: "../example-client.jar",
          enabled: true,
          addedAt: new Date().toISOString(),
          size: 1,
        },
      ],
    });
    expect(() => ClientModManager.remove("../example-client.jar")).toThrow(
      "Invalid local mod filename",
    );
    ConfigManager.set({ customClientMods: [] });
  });

  test("normalizes portal URLs and upgrades HTTP to HTTPS for remote portals", () => {
    const { normalizePortalUrl } = require("../src/config");
    expect(normalizePortalUrl("http://dev.lampas.town")).toBe(
      "https://dev.lampas.town",
    );
    expect(normalizePortalUrl("dev.lampas.town")).toBe(
      "https://dev.lampas.town",
    );
    expect(normalizePortalUrl("http://dev.lampas.town/")).toBe(
      "https://dev.lampas.town",
    );
    expect(normalizePortalUrl("https://dev.lampas.town")).toBe(
      "https://dev.lampas.town",
    );
    expect(normalizePortalUrl("http://localhost:3000")).toBe(
      "http://localhost:3000",
    );
    expect(normalizePortalUrl("http://127.0.0.1:3000")).toBe(
      "http://127.0.0.1:3000",
    );
  });

  test("resolves default gameDir when unconfigured", () => {
    const { getDefaultGameDir } = require("../src/config");
    process.env.LAMPAS_DEFAULT_GAME_DIR = path.join(
      testRoot,
      "default-env-game",
    );
    ConfigManager.resetForTesting();
    expect(getDefaultGameDir()).toBe(path.join(testRoot, "default-env-game"));
    delete process.env.LAMPAS_DEFAULT_GAME_DIR;
  });

  test("generic config update sanitization preserves gameDir and gameDirConfigured", () => {
    ConfigManager.set({
      gameDir: path.join(testRoot, "initial-dir"),
      gameDirConfigured: true,
    });
    const payload: any = {
      gameDir: path.join(testRoot, "malicious-change"),
      gameDirConfigured: false,
      allocatedRamGb: 8,
    };
    delete payload.gameDir;
    delete payload.gameDirConfigured;
    ConfigManager.set(payload);

    const updated = ConfigManager.get();
    expect(updated.gameDir).toBe(path.join(testRoot, "initial-dir"));
    expect(updated.gameDirConfigured).toBe(true);
    expect(updated.allocatedRamGb).toBe(8);
  });

  test("external avatars and mod icons are on by default", () => {
    ConfigManager.resetForTesting();
    expect(ConfigManager.get().externalImages).toBe(true);
  });

  test("closing the launcher once Minecraft starts is off by default", () => {
    ConfigManager.resetForTesting();
    expect(ConfigManager.get().closeOnGameStart).toBe(false);
  });

  test("skipping auto-join to the server is off by default", () => {
    ConfigManager.resetForTesting();
    expect(ConfigManager.get().skipAutoJoin).toBe(false);
  });

  test("skipAutoJoin set to true persists across re-reading from disk", () => {
    ConfigManager.set({ skipAutoJoin: true });
    expect(ConfigManager.get().skipAutoJoin).toBe(true);

    ConfigManager.resetForTesting();
    expect(ConfigManager.get().skipAutoJoin).toBe(true);

    ConfigManager.set({ skipAutoJoin: false });
    ConfigManager.resetForTesting();
    expect(ConfigManager.get().skipAutoJoin).toBe(false);
  });

  test("moving the launcher to the tray once Minecraft starts is off by default", () => {
    ConfigManager.resetForTesting();
    expect(ConfigManager.get().trayOnGameStart).toBe(false);
  });

  test("turning on trayOnGameStart turns off closeOnGameStart, and the reverse", () => {
    ConfigManager.set({ closeOnGameStart: true });
    let config = ConfigManager.set({ trayOnGameStart: true });
    expect(config.trayOnGameStart).toBe(true);
    expect(config.closeOnGameStart).toBe(false);

    ConfigManager.resetForTesting();
    config = ConfigManager.get();
    expect(config.trayOnGameStart).toBe(true);
    expect(config.closeOnGameStart).toBe(false);

    config = ConfigManager.set({ closeOnGameStart: true });
    expect(config.closeOnGameStart).toBe(true);
    expect(config.trayOnGameStart).toBe(false);

    // Turning one off leaves the other off.
    config = ConfigManager.set({ closeOnGameStart: false });
    expect(config.closeOnGameStart).toBe(false);
    expect(config.trayOnGameStart).toBe(false);
  });

  test("minimizing to the tray is off by default and persists when turned on", () => {
    ConfigManager.resetForTesting();
    expect(ConfigManager.get().minimizeToTray).toBe(false);

    ConfigManager.set({ minimizeToTray: true });
    ConfigManager.resetForTesting();
    expect(ConfigManager.get().minimizeToTray).toBe(true);

    ConfigManager.set({ minimizeToTray: false });
    ConfigManager.resetForTesting();
    expect(ConfigManager.get().minimizeToTray).toBe(false);
  });

  test("closeOnGameStart set to true persists across re-reading from disk", () => {
    ConfigManager.set({ closeOnGameStart: true });
    expect(ConfigManager.get().closeOnGameStart).toBe(true);

    ConfigManager.resetForTesting();
    expect(ConfigManager.get().closeOnGameStart).toBe(true);

    ConfigManager.set({ closeOnGameStart: false });
    ConfigManager.resetForTesting();
    expect(ConfigManager.get().closeOnGameStart).toBe(false);
  });

  test("noSync defaults to false (off by default) and toggles cleanly", () => {
    ConfigManager.resetForTesting();
    // Default config check
    expect(ConfigManager.get().noSync).toBe(false);

    // Toggle on
    ConfigManager.set({ noSync: true });
    expect(ConfigManager.get().noSync).toBe(true);

    // Persists across re-reading from disk
    ConfigManager.resetForTesting();
    expect(ConfigManager.get().noSync).toBe(true);

    // Toggle off
    ConfigManager.set({ noSync: false });
    expect(ConfigManager.get().noSync).toBe(false);

    ConfigManager.resetForTesting();
    expect(ConfigManager.get().noSync).toBe(false);
  });
});

describe("config.json shape validation on load", () => {
  const addedAt = "2025-01-02T03:04:05.000Z";
  let warnSpy: ReturnType<typeof spyOn>;

  beforeEach(() => {
    warnSpy = spyOn(LauncherLogger, "warn").mockImplementation(() => {});
  });

  afterEach(() => {
    warnSpy.mockRestore();
  });

  /** Writes `raw` as the whole config.json, then loads it fresh. */
  function loadFromDisk(raw: unknown) {
    const configPath = ConfigManager.getConfigPath();
    fs.writeFileSync(
      configPath,
      typeof raw === "string" ? raw : JSON.stringify(raw),
    );
    ConfigManager.resetForTesting();
    return ConfigManager.get();
  }

  function ignoredSettingsWarnings(): string[] {
    return warnSpy.mock.calls
      .map((call: unknown[]) => String(call[0]))
      .filter((message: string) =>
        message.startsWith("[Config] Ignored invalid settings:"),
      );
  }

  test("drops a local mod with a non-string filename and keeps valid siblings", () => {
    const config = loadFromDisk({
      customClientMods: [
        { filename: 123, enabled: true, addedAt, size: 5 },
        { filename: "good.jar", enabled: true, addedAt, size: 10 },
        { filename: "../escape.jar", enabled: true, addedAt, size: 1 },
        { filename: "readme.txt", enabled: true, addedAt, size: 1 },
        "not-an-object",
        null,
        { filename: "Other.JAR", enabled: 0, addedAt: 7, size: -3 },
      ],
    });

    expect(config.customClientMods).toEqual([
      { filename: "good.jar", enabled: true, addedAt, size: 10 },
      { filename: "Other.JAR", enabled: false, addedAt: "", size: 0 },
    ]);
  });

  test("drops shader packs that are malformed or not .zip files", () => {
    const config = loadFromDisk({
      customShaderPacks: [
        { filename: ["Pack.zip"], addedAt, size: 5 },
        { filename: "Pack.zip", addedAt, size: 20 },
        { filename: "nested/Pack.zip", addedAt, size: 20 },
        { filename: "Pack.jar", addedAt, size: 20 },
        { filename: "Loose.zip", addedAt: null, size: "big" },
      ],
    });

    expect(config.customShaderPacks).toEqual([
      { filename: "Pack.zip", addedAt, size: 20 },
      { filename: "Loose.zip", addedAt: "", size: 0 },
    ]);
  });

  test("drops resource packs that are malformed or not .zip files", () => {
    const config = loadFromDisk({
      customResourcePacks: [
        { filename: "Faithful.zip", addedAt, size: 20 },
        { filename: "../Faithful.zip", addedAt, size: 20 },
        { filename: "Faithful.jar", addedAt, size: 20 },
        "Faithful.zip",
      ],
    });

    expect(config.customResourcePacks).toEqual([
      { filename: "Faithful.zip", addedAt, size: 20 },
    ]);
    expect(ignoredSettingsWarnings()[0]).toContain("customResourcePacks");
  });

  test("replaces non-array mod lists with empty lists and keeps only string items", () => {
    const notArrays = loadFromDisk({
      disabledClientMods: "foo",
      customClientMods: { filename: "a.jar" },
      customShaderPacks: 7,
    });
    expect(notArrays.disabledClientMods).toEqual([]);
    expect(notArrays.customClientMods).toEqual([]);
    expect(notArrays.customShaderPacks).toEqual([]);

    const mixed = loadFromDisk({
      disabledClientMods: ["a.jar", 5, null, "b.jar", { x: 1 }],
    });
    expect(mixed.disabledClientMods).toEqual(["a.jar", "b.jar"]);
  });

  test("falls back to the default 8 GB when allocatedRamGb is not an integer from 2 to 64", () => {
    for (const bad of [1, 65, 0, -4, 8.5, "lots", null, true, [8]]) {
      expect(loadFromDisk({ allocatedRamGb: bad }).allocatedRamGb).toBe(8);
    }
    expect(loadFromDisk({ allocatedRamGb: 2 }).allocatedRamGb).toBe(2);
    expect(loadFromDisk({ allocatedRamGb: 64 }).allocatedRamGb).toBe(64);
  });

  test("falls back to the stable channel when selectedChannel is not stable, beta, or dev", () => {
    expect(loadFromDisk({ selectedChannel: "nightly" }).selectedChannel).toBe(
      "stable",
    );
    expect(loadFromDisk({ selectedChannel: 3 }).selectedChannel).toBe("stable");
    expect(loadFromDisk({ selectedChannel: "beta" }).selectedChannel).toBe(
      "beta",
    );
    expect(loadFromDisk({ selectedChannel: "dev" }).selectedChannel).toBe(
      "dev",
    );
  });

  test("ignores wrongly typed scalar settings so the defaults apply", () => {
    const defaultGameDir = path.join(testRoot, "default-for-bad-types");
    process.env.LAMPAS_DEFAULT_GAME_DIR = defaultGameDir;
    try {
      const config = loadFromDisk({
        portalUrl: "",
        gameDir: 42,
        javaArgs: 42,
        javaPath: { path: "java" },
        noSync: "yes",
        externalImages: "no",
      });
      expect(config.portalUrl).toBe("https://dev.lampas.town");
      expect(config.gameDir).toBe(defaultGameDir);
      expect(config.javaArgs).toBe("");
      expect(config.javaPath).toBeUndefined();
      expect(config.noSync).toBe(false);
      expect(config.externalImages).toBe(true);
    } finally {
      delete process.env.LAMPAS_DEFAULT_GAME_DIR;
    }
  });

  test("drops a non-boolean closeOnGameStart and loads the default off", () => {
    for (const bad of ["yes", "true", 1, 0, null, ["true"]]) {
      expect(loadFromDisk({ closeOnGameStart: bad }).closeOnGameStart).toBe(
        false,
      );
    }
    expect(loadFromDisk({ closeOnGameStart: true }).closeOnGameStart).toBe(
      true,
    );
  });

  test("drops a non-boolean trayOnGameStart and loads the default off", () => {
    for (const bad of ["yes", "true", 1, 0, null, ["true"]]) {
      expect(loadFromDisk({ trayOnGameStart: bad }).trayOnGameStart).toBe(
        false,
      );
    }
    expect(loadFromDisk({ trayOnGameStart: true }).trayOnGameStart).toBe(true);
  });

  test("a config file with both closeOnGameStart and trayOnGameStart on keeps only the close", () => {
    const config = loadFromDisk({
      closeOnGameStart: true,
      trayOnGameStart: true,
    });
    expect(config.closeOnGameStart).toBe(true);
    expect(config.trayOnGameStart).toBe(false);
  });

  test("drops a non-boolean minimizeToTray and loads the default off", () => {
    for (const bad of ["yes", "true", 1, 0, null, ["true"]]) {
      expect(loadFromDisk({ minimizeToTray: bad }).minimizeToTray).toBe(false);
    }
    expect(loadFromDisk({ minimizeToTray: true }).minimizeToTray).toBe(true);
  });

  test("drops a non-boolean skipAutoJoin and loads the default off", () => {
    for (const bad of ["yes", "true", 1, 0, null, ["true"]]) {
      expect(loadFromDisk({ skipAutoJoin: bad }).skipAutoJoin).toBe(false);
    }
    expect(loadFromDisk({ skipAutoJoin: true }).skipAutoJoin).toBe(true);
  });

  test("does not carry unknown keys onto the loaded config", () => {
    // Raw JSON, because an object literal's __proto__ would not serialize.
    const config = loadFromDisk(
      '{"allocatedRamGb":6,"somethingElse":"x","__proto__":{"polluted":true}}',
    ) as Record<string, unknown>;

    expect(config.allocatedRamGb).toBe(6);
    expect("somethingElse" in config).toBe(false);
    expect(Object.hasOwn(config, "__proto__")).toBe(false);
    expect(config.polluted).toBeUndefined();
  });

  test("a non-object config.json loads as the defaults", () => {
    for (const raw of ["[1, 2]", '"text"', "null", "42"]) {
      const config = loadFromDisk(raw);
      expect(config.selectedChannel).toBe("stable");
      expect(config.allocatedRamGb).toBe(8);
      expect(config.customClientMods).toEqual([]);
    }
  });

  test("a non-boolean gameDirConfigured is treated as missing by the legacy migration", () => {
    const defaultGameDir = path.join(testRoot, "no-install-here");
    process.env.LAMPAS_DEFAULT_GAME_DIR = defaultGameDir;
    try {
      // A chosen game folder marks an old config as configured.
      expect(
        loadFromDisk({
          gameDirConfigured: "yes",
          gameDir: path.join(testRoot, "chosen"),
        }).gameDirConfigured,
      ).toBe(true);
      // No chosen folder and no installation: not configured.
      expect(loadFromDisk({ gameDirConfigured: "yes" }).gameDirConfigured).toBe(
        false,
      );
      // A real boolean is kept as written.
      expect(
        loadFromDisk({ gameDirConfigured: false, gameDir: "C:\\chosen" })
          .gameDirConfigured,
      ).toBe(false);
    } finally {
      delete process.env.LAMPAS_DEFAULT_GAME_DIR;
    }
  });

  test("a valid config.json loads unchanged without a warning", () => {
    const valid = {
      portalUrl: "https://dev.lampas.town",
      selectedChannel: "beta",
      allocatedRamGb: 12,
      gameDir: path.join(testRoot, "valid-game"),
      gameDirConfigured: true,
      gameDirPreexistingEntries: ["saves", "options.txt"],
      javaPath: "C:\\Java\\bin\\javaw.exe",
      javaArgs: "-XX:+UseG1GC",
      disabledClientMods: ["a.jar", "b.jar"],
      customClientMods: [
        { filename: "mine.jar", enabled: false, addedAt, size: 1234 },
      ],
      customShaderPacks: [{ filename: "Shaders.zip", addedAt, size: 99 }],
      customResourcePacks: [{ filename: "Faithful.zip", addedAt, size: 77 }],
      noSync: true,
      externalImages: false,
      closeOnGameStart: true,
      trayOnGameStart: false,
      minimizeToTray: true,
      skipAutoJoin: true,
    };

    expect(loadFromDisk(valid)).toEqual(valid);
    expect(ignoredSettingsWarnings()).toEqual([]);
  });

  test("logs one warning naming the ignored keys and never their values", () => {
    loadFromDisk({
      allocatedRamGb: "secret-looking-value",
      selectedChannel: "nightly-value",
      mysteryKey: "mystery-value",
      customClientMods: [{ filename: 123 }],
      javaArgs: "-Xmx1G",
    });

    const warnings = ignoredSettingsWarnings();
    expect(warnings).toHaveLength(1);
    for (const name of [
      "allocatedRamGb",
      "selectedChannel",
      "mysteryKey",
      "customClientMods",
    ]) {
      expect(warnings[0]).toContain(name);
    }
    expect(warnings[0]).not.toContain("javaArgs");
    for (const value of [
      "secret-looking-value",
      "nightly-value",
      "mystery-value",
    ]) {
      expect(warnings[0]).not.toContain(value);
    }
  });
});

describe("resource packs tab", () => {
  let gameDir: string;
  const modern = { min_format: 88, max_format: 88 };

  beforeEach(() => {
    gameDir = fs.mkdtempSync(path.join(testRoot, "rp-game-"));
    ConfigManager.set({ gameDir, customResourcePacks: [] });
  });

  function writePack(name: string, pack: object = modern): string {
    const dir = fs.mkdtempSync(path.join(testRoot, "rp-src-"));
    const target = path.join(dir, name);
    fs.writeFileSync(
      target,
      zipSync({
        "pack.mcmeta": new TextEncoder().encode(
          JSON.stringify({ pack: { description: "test", ...pack } }),
        ),
      }),
    );
    return target;
  }

  function writeOptions(packs: string[] = ["vanilla"]): void {
    fs.writeFileSync(
      path.join(gameDir, "options.txt"),
      `version:4903\nresourcePacks:${JSON.stringify(packs)}\n`,
    );
  }

  function writeRelease(packs: { id: string; filename: string }[]): void {
    fs.mkdirSync(path.join(gameDir, ".lampas"), { recursive: true });
    fs.writeFileSync(
      path.join(gameDir, ".lampas", "release.json"),
      JSON.stringify({
        version: "2.0.0",
        minecraft: "26.2",
        launch: {
          requiredResourcePacks: packs.map((p) => ({
            ...p,
            path: `resourcepacks/${p.filename}`,
            sha256: "0".repeat(64),
          })),
        },
      }),
    );
  }

  function optionsList(key: string): string[] | undefined {
    const line = fs
      .readFileSync(path.join(gameDir, "options.txt"), "utf-8")
      .split(/\r?\n/)
      .find((l) => l.startsWith(`${key}:`));
    return line === undefined
      ? undefined
      : JSON.parse(line.substring(key.length + 1));
  }

  test("adds a pack to resourcepacks/, turns it on below the server's pack, and lists both", () => {
    writeRelease([{ id: "lampas-resources", filename: "Lampas.zip" }]);
    fs.mkdirSync(path.join(gameDir, "resourcepacks"));
    fs.writeFileSync(path.join(gameDir, "resourcepacks", "Lampas.zip"), "x");
    writeOptions(["vanilla", "file/Lampas.zip"]);
    const source = writePack("Faithful.zip");

    const listing = ResourcePackManager.add([source]);

    expect(
      fs.existsSync(path.join(gameDir, "resourcepacks", "Faithful.zip")),
    ).toBe(true);
    expect(optionsList("resourcePacks")).toEqual([
      "vanilla",
      "file/Faithful.zip",
      "file/Lampas.zip",
    ]);
    expect(optionsList("incompatibleResourcePacks")).toBeUndefined();
    expect(listing).toEqual({
      optionsReadable: true,
      gameOptionsExist: true,
      packs: [
        {
          filename: "Lampas.zip",
          id: "lampas-resources",
          source: "pack",
          enabled: true,
          installed: true,
          size: 1,
        },
        {
          filename: "Faithful.zip",
          source: "custom",
          enabled: true,
          installed: true,
          size: fs.statSync(source).size,
          compatibility: "compatible",
        },
      ],
    });
  });

  test("a pack made for an older version is turned on through incompatibleResourcePacks", () => {
    writeRelease([]);
    writeOptions();
    const listing = ResourcePackManager.add([
      writePack("Classic.zip", { pack_format: 34 }),
    ]);
    expect(optionsList("resourcePacks")).toEqual([
      "vanilla",
      "file/Classic.zip",
    ]);
    expect(optionsList("incompatibleResourcePacks")).toEqual([
      "file/Classic.zip",
    ]);
    expect(listing.packs[0]).toMatchObject({
      enabled: true,
      compatibility: "old",
    });

    ResourcePackManager.setEnabled("Classic.zip", false);
    expect(optionsList("resourcePacks")).toEqual(["vanilla"]);
    expect(optionsList("incompatibleResourcePacks")).toEqual([]);
  });

  test("before the first Play the pack is added but stays off, and options.txt is not created", () => {
    const listing = ResourcePackManager.add([writePack("Early.zip")]);
    expect(
      fs.existsSync(path.join(gameDir, "resourcepacks", "Early.zip")),
    ).toBe(true);
    expect(fs.existsSync(path.join(gameDir, "options.txt"))).toBe(false);
    expect(listing.gameOptionsExist).toBe(false);
    expect(listing.message).toContain("Press Play once");
    expect(listing.packs[0].enabled).toBe(false);
    expect(() => ResourcePackManager.setEnabled("Early.zip", true)).toThrow(
      "Press Play once",
    );
  });

  test("turns a player pack off and on, and removes it from disk and options.txt", () => {
    writeOptions();
    ResourcePackManager.add([writePack("Mine.zip")]);

    let listing = ResourcePackManager.setEnabled("Mine.zip", false);
    expect(listing.packs[0].enabled).toBe(false);
    expect(optionsList("resourcePacks")).toEqual(["vanilla"]);

    listing = ResourcePackManager.setEnabled("Mine.zip", true);
    expect(listing.packs[0].enabled).toBe(true);

    listing = ResourcePackManager.remove("Mine.zip");
    expect(listing.packs).toEqual([]);
    expect(optionsList("resourcePacks")).toEqual(["vanilla"]);
    expect(fs.existsSync(path.join(gameDir, "resourcepacks", "Mine.zip"))).toBe(
      false,
    );
    expect(ConfigManager.get().customResourcePacks).toEqual([]);
  });

  test("re-adding a pack under another letter case moves its options entry to the new name", () => {
    writeOptions();
    ResourcePackManager.add([writePack("faithful.zip")]);
    const listing = ResourcePackManager.add([writePack("Faithful.zip")]);
    expect(ConfigManager.get().customResourcePacks?.[0]?.filename).toBe(
      "Faithful.zip",
    );
    expect(optionsList("resourcePacks")).toEqual([
      "vanilla",
      "file/Faithful.zip",
    ]);
    expect(listing.packs).toHaveLength(1);
  });

  test("only the player's own packs can be turned on or off", () => {
    writeRelease([{ id: "lampas-resources", filename: "Lampas.zip" }]);
    expect(() => ResourcePackManager.setEnabled("Lampas.zip", false)).toThrow(
      "Unknown local resource pack",
    );
    expect(() => ResourcePackManager.remove("Lampas.zip")).toThrow(
      "Unknown local resource pack",
    );
  });

  test("a player pack that a later release ships under the same name is the server's", () => {
    writeOptions();
    ResourcePackManager.add([writePack("Shared.zip")]);
    writeRelease([{ id: "shared", filename: "Shared.zip" }]);

    const listing = ResourcePackManager.list();
    expect(listing.packs.map((p) => `${p.source}:${p.filename}`)).toEqual([
      "pack:Shared.zip",
    ]);
    expect(() => ResourcePackManager.remove("Shared.zip")).toThrow(
      "now one of the server's resource packs",
    );
    expect(() => ResourcePackManager.setEnabled("Shared.zip", false)).toThrow(
      "now one of the server's resource packs",
    );
    expect(
      fs.existsSync(path.join(gameDir, "resourcepacks", "Shared.zip")),
    ).toBe(true);
  });

  test("refuses a pack named like one of the server's, even before it is downloaded", () => {
    writeRelease([{ id: "lampas-resources", filename: "Lampas.zip" }]);
    expect(() => ResourcePackManager.add([writePack("Lampas.zip")])).toThrow(
      "same name as one of the server's resource packs",
    );
    expect(
      fs.existsSync(path.join(gameDir, "resourcepacks", "Lampas.zip")),
    ).toBe(false);
  });

  test("refuses archives that are not resource packs and leaves nothing behind", () => {
    const good = writePack("Good.zip");
    const nestedDir = fs.mkdtempSync(path.join(testRoot, "rp-src-"));
    const nested = path.join(nestedDir, "Folder.zip");
    fs.writeFileSync(
      nested,
      zipSync({ "Folder/pack.mcmeta": new TextEncoder().encode("{}") }),
    );
    expect(() => ResourcePackManager.add([good, nested])).toThrow(
      "pack.mcmeta inside a folder",
    );
    expect(fs.readdirSync(path.join(gameDir, "resourcepacks"))).toEqual([]);
    expect(ConfigManager.get().customResourcePacks).toEqual([]);
  });

  test("refuses to take over a file already in resourcepacks/", () => {
    fs.mkdirSync(path.join(gameDir, "resourcepacks"));
    fs.writeFileSync(path.join(gameDir, "resourcepacks", "Old.zip"), "x");
    expect(() => ResourcePackManager.add([writePack("Old.zip")])).toThrow(
      "not a launcher-managed local resource pack",
    );
  });

  test("marks a player pack whose file is gone as not installed", () => {
    writeOptions();
    ResourcePackManager.add([writePack("Gone.zip")]);
    fs.rmSync(path.join(gameDir, "resourcepacks", "Gone.zip"));
    expect(ResourcePackManager.list().packs[0]).toMatchObject({
      filename: "Gone.zip",
      installed: false,
    });
  });
});
